//! Reaching the daemon (spec §2): read `daemon.json`, and start `agentdeckd` detached when
//! no daemon runs there. A live daemon this process can't connect to, as from inside a
//! sandbox with no network, is an error rather than a reason to start another. The CLI and
//! the GUI both connect through [`connect`], and
//! [`restart`] replaces a daemon older than them. A daemon a client starts is its child, so a
//! thread waits on it and reaps it whenever it exits: a long-lived client such as the GUI
//! never keeps it as a zombie.

use std::ffi::OsString;
use std::fs::{File, TryLockError};
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitStatus, Stdio};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use agentdeck_core::DaemonInfo;
use nix::errno::Errno;
use nix::sys::signal::{Signal, kill};
use nix::unistd::Pid;

use crate::Client;

/// Replaces the `agentdeckd` a client starts, for tests and unusual installs.
pub const DAEMON_VAR: &str = "AGENTDECK_DAEMON";

/// How long a started daemon gets to serve. It may first wait up to 10 s for a daemon that is
/// shutting down to let go of the lock (spec §2), then 10 s to start.
const START_TIMEOUT: Duration = Duration::from_secs(20);

/// How long to keep looking after the started daemon exited, in case another client's daemon
/// won the lock and is still starting.
const LOST_RACE_GRACE: Duration = Duration::from_secs(2);

/// How long a stopped daemon gets to exit: it hangs up its panes and finishes the queries in
/// flight first.
const STOP_TIMEOUT: Duration = Duration::from_secs(10);

const POLL: Duration = Duration::from_millis(25);

/// How long the daemon in `daemon.json` gets to answer `/v1/health`, as the daemon's own check
/// gives it (spec §2). A stopped or hung daemon still accepts connections and never answers.
const HEALTH_TIMEOUT: Duration = Duration::from_secs(1);

/// How long a live daemon that holds the lock but can't be reached gets to exit, as one that
/// was killed does while the kernel closes its files, before [`connect`] gives up on it.
const HOLDER_EXIT_GRACE: Duration = Duration::from_secs(2);

/// The running daemon: a client for its API, and the `daemon.json` it was reached through,
/// whose port and token also open its WebSocket.
#[derive(Debug, Clone)]
pub struct Daemon {
    /// A client that sends the daemon's bearer token.
    pub client: Client,
    /// What `daemon.json` held.
    pub info: DaemonInfo,
}

/// Why [`connect`] couldn't reach a daemon.
#[derive(Debug, thiserror::Error)]
pub enum DaemonError {
    /// The daemon refuses to start without an absolute `XDG_RUNTIME_DIR`, so clients do too.
    #[error("XDG_RUNTIME_DIR is not set to an absolute path")]
    NoRuntimeDir,
    /// `agentdeckd` couldn't be run.
    #[error("starting {}", program.display())]
    Spawn {
        /// The program that was run.
        program: PathBuf,
        /// Why it couldn't be.
        #[source]
        source: std::io::Error,
    },
    /// Waiting on the started `agentdeckd` failed.
    #[error("polling {}", program.display())]
    Poll {
        /// The program that was run.
        program: PathBuf,
        /// Why waiting failed.
        #[source]
        source: std::io::Error,
    },
    /// The started `agentdeckd` exited, and no other daemon answered either.
    #[error(
        "{} exited with {status} before it served; its log is \
         $XDG_STATE_HOME/agentdeck/agentdeckd.log",
        program.display()
    )]
    Exited {
        /// The program that was run.
        program: PathBuf,
        /// How it exited.
        status: ExitStatus,
    },
    /// SIGTERM couldn't be sent to the daemon being restarted.
    #[error("stopping agentdeckd (pid {pid})")]
    Stop {
        /// The daemon's pid.
        pid: u32,
        /// Why the signal wasn't sent.
        #[source]
        source: Errno,
    },
    /// The daemon being restarted was still running 10 s after SIGTERM.
    #[error("agentdeckd (pid {pid}) was still running {STOP_TIMEOUT:?} after it was asked to stop")]
    StillRunning {
        /// The daemon's pid.
        pid: u32,
    },
    /// `daemon.json` names a live daemon that holds the lock, and this process can't reach it.
    /// Another daemon couldn't start beside it, so none is started.
    #[error(
        "agentdeckd is running (pid {pid}) but this process can't connect to 127.0.0.1:{port} \
         ({why}). A sandbox may block local network: let it reach 127.0.0.1, or run agentdeck \
         outside it"
    )]
    Unreachable {
        /// The running daemon's pid.
        pid: u32,
        /// The port `daemon.json` gives.
        port: u16,
        /// Why the health check failed: the innermost error, or that it timed out.
        why: String,
    },
    /// The started `agentdeckd` exited, and the directory its lock goes in is on a file system
    /// this process can only read, as inside a sandbox.
    #[error(
        "can't start agentdeckd: {} is read-only to this process. A sandbox may make it so: \
         start agentdeckd outside it first, or run agentdeck outside it",
        dir.display()
    )]
    ReadOnly {
        /// The read-only directory: `$XDG_RUNTIME_DIR/agentdeck`, or `$XDG_RUNTIME_DIR` while
        /// that doesn't exist yet.
        dir: PathBuf,
    },
    /// The started `agentdeckd` is still running but never answered.
    #[error("{} didn't write {} in {START_TIMEOUT:?}", program.display(), daemon_json.display())]
    Timeout {
        /// The program that was run.
        program: PathBuf,
        /// Where it should have written `daemon.json`.
        daemon_json: PathBuf,
    },
}

/// The running daemon, started first when none runs at `daemon.json`. A live daemon there
/// that holds the lock but can't be reached gets 2 s to exit, then is
/// [`DaemonError::Unreachable`]. Polls with `tokio::time`, so it runs inside a tokio runtime.
pub async fn connect() -> Result<Daemon, DaemonError> {
    let daemon_json = daemon_json(runtime_dir())?;
    let deadline = Instant::now() + HOLDER_EXIT_GRACE;
    loop {
        match probe(&daemon_json).await {
            Probe::Serves(daemon) => return Ok(daemon),
            Probe::NoDaemon => break,
            Probe::Unreachable { info, why } => {
                if !holds_lock(&daemon_json.with_file_name("lock")) {
                    break;
                }
                if Instant::now() >= deadline {
                    return Err(DaemonError::Unreachable {
                        pid: info.pid,
                        port: info.port,
                        why,
                    });
                }
            }
        }
        tokio::time::sleep(POLL).await;
    }
    let program = program(
        std::env::var_os(DAEMON_VAR),
        std::env::current_exe().ok(),
        |path| path.is_file(),
    );
    start(&program, &daemon_json).await
}

/// Stops the daemon `connected` names, as `kill -TERM <pid>` would, then reaches a new one
/// through [`connect`], which starts it; its panes resume (spec §6). Only that daemon is
/// signalled, and only while `daemon.json` still names it: once another has replaced it,
/// this connects to that one. Never called on its own: the user chooses when, since every
/// running agent is re-spawned.
pub async fn restart(connected: &DaemonInfo) -> Result<Daemon, DaemonError> {
    let daemon_json = daemon_json(runtime_dir())?;
    if let Some(pid) = to_stop(read(&daemon_json), connected) {
        stop(pid).await?;
    }
    connect().await
}

/// The pid to stop: `connected`'s, while `daemon.json` still names that daemon by its pid and
/// token. A pid alone could have been reused by another process since.
fn to_stop(current: Option<DaemonInfo>, connected: &DaemonInfo) -> Option<u32> {
    current
        .filter(|current| current.pid == connected.pid && current.token == connected.token)
        .map(|current| current.pid)
}

/// Whether the executable process `pid` runs from has been replaced or removed on disk since
/// it started, as `cargo build` or a reinstall does to a running daemon (spec §2). Linux shows
/// its `/proc/<pid>/exe` link as `<path> (deleted)` once that file is gone. A link that can't be
/// read (no such process, another user's) reads as `false`.
pub fn binary_replaced(pid: u32) -> bool {
    std::fs::read_link(format!("/proc/{pid}/exe"))
        .is_ok_and(|link| link.as_os_str().as_encoded_bytes().ends_with(b" (deleted)"))
}

/// Whether the daemon `info` names is older than this client: its API version is lower, or
/// it still runs from a binary that has since been rebuilt or reinstalled (spec §2).
pub fn is_older(info: &DaemonInfo) -> bool {
    info.predates_client() || binary_replaced(info.pid)
}

/// Sends SIGTERM to `pid` and waits until it has exited, so its lock is free for the next
/// daemon.
async fn stop(pid: u32) -> Result<(), DaemonError> {
    let Ok(raw) = i32::try_from(pid) else {
        return Ok(());
    };
    match kill(Pid::from_raw(raw), Signal::SIGTERM) {
        Ok(()) | Err(Errno::ESRCH) => {}
        Err(source) => return Err(DaemonError::Stop { pid, source }),
    }
    let deadline = Instant::now() + STOP_TIMEOUT;
    while alive(pid) {
        if Instant::now() >= deadline {
            return Err(DaemonError::StillRunning { pid });
        }
        tokio::time::sleep(POLL).await;
    }
    Ok(())
}

/// RESEARCH STUB (531, never merged): an app started from the Dock has no XDG variables, so on
/// macOS the rough build falls back to the folders `~/agentdeck-mac/rough/run.sh` uses.
fn rough_home() -> Option<PathBuf> {
    std::env::var_os("HOME").map(|home| PathBuf::from(home).join("agentdeck-mac/rough"))
}

fn runtime_dir() -> Option<OsString> {
    std::env::var_os("XDG_RUNTIME_DIR").or_else(|| {
        if cfg!(target_os = "macos") {
            rough_home().map(|home| home.join("run").into_os_string())
        } else {
            None
        }
    })
}

/// RESEARCH STUB (531): the daemon gets the rough folders, gh's own config folder, and the login
/// shell's PATH (a crude form of 528), so panes find Homebrew programs when the app starts from
/// the Dock.
fn rough_env(command: &mut Command) {
    if !cfg!(target_os = "macos") || std::env::var_os("XDG_RUNTIME_DIR").is_some() {
        return;
    }
    let Some(home) = rough_home() else { return };
    let _ = std::fs::create_dir_all(home.join("run"));
    command
        .env("XDG_RUNTIME_DIR", home.join("run"))
        .env("XDG_DATA_HOME", home.join("data"))
        .env("XDG_STATE_HOME", home.join("state"))
        .env("XDG_CONFIG_HOME", home.join("config"));
    if let Some(user_home) = std::env::var_os("HOME") {
        command.env("GH_CONFIG_DIR", PathBuf::from(user_home).join(".config/gh"));
    }
    let shell = std::env::var_os("SHELL").unwrap_or_else(|| "/bin/zsh".into());
    if let Ok(out) = Command::new(shell)
        .args(["-l", "-c", "printf %s \"$PATH\""])
        .stdin(Stdio::null())
        .output()
        && out.status.success()
        && !out.stdout.is_empty()
    {
        command.env("PATH", String::from_utf8_lossy(&out.stdout).into_owned());
    }
}

/// `$XDG_RUNTIME_DIR/agentdeck/daemon.json`.
fn daemon_json(runtime_dir: Option<OsString>) -> Result<PathBuf, DaemonError> {
    match runtime_dir.map(PathBuf::from) {
        Some(dir) if dir.is_absolute() => Ok(dir.join("agentdeck").join("daemon.json")),
        _ => Err(DaemonError::NoRuntimeDir),
    }
}

/// Which `agentdeckd` to start: `$AGENTDECK_DAEMON`, else the one beside this executable,
/// else whichever `agentdeckd` is on `PATH`.
fn program(
    override_var: Option<OsString>,
    current_exe: Option<PathBuf>,
    is_file: impl Fn(&Path) -> bool,
) -> PathBuf {
    if let Some(program) = override_var.filter(|value| !value.is_empty()) {
        return program.into();
    }
    current_exe
        .and_then(|exe| Some(exe.parent()?.join("agentdeckd")))
        .filter(|sibling| is_file(sibling))
        .unwrap_or_else(|| "agentdeckd".into())
}

/// What `daemon.json` leads to.
enum Probe {
    /// A daemon that answers `/v1/health`.
    Serves(Daemon),
    /// A missing or unreadable file, or a pid that isn't running while the lock is free.
    NoDaemon,
    /// A live pid that doesn't answer `/v1/health` within [`HEALTH_TIMEOUT`]: a refused
    /// connection, one a sandbox forbids, or no answer in time.
    Unreachable {
        /// What `daemon.json` held.
        info: DaemonInfo,
        /// Why it didn't answer.
        why: String,
    },
}

/// Reads `daemon_json` and asks the live daemon it names for `/v1/health`.
async fn probe(daemon_json: &Path) -> Probe {
    let Some(info) = read(daemon_json) else {
        return Probe::NoDaemon;
    };
    if !may_run(
        info.pid,
        &daemon_json.with_file_name("lock"),
        alive,
        holds_lock,
    ) {
        return Probe::NoDaemon;
    }
    let client = match crate::authenticated(&info.base_url(), &info.token) {
        Ok(client) => client,
        Err(err) => {
            let why = innermost(&err);
            return Probe::Unreachable { info, why };
        }
    };
    let why = match tokio::time::timeout(HEALTH_TIMEOUT, client.health().send()).await {
        Ok(Ok(_)) => return Probe::Serves(Daemon { client, info }),
        Ok(Err(err)) => innermost(&err),
        Err(_) => format!("no answer in {HEALTH_TIMEOUT:?}"),
    };
    Probe::Unreachable { info, why }
}

/// The daemon, when `daemon.json` names a live process that answers `/v1/health`.
async fn reachable(daemon_json: &Path) -> Option<Daemon> {
    match probe(daemon_json).await {
        Probe::Serves(daemon) => Some(daemon),
        Probe::NoDaemon | Probe::Unreachable { .. } => None,
    }
}

/// The message of the innermost error in `err`'s chain, which names the cause ("Connection
/// refused (os error 111)") where the outer ones name only the request.
fn innermost(err: &(dyn std::error::Error + 'static)) -> String {
    let mut inner = err;
    while let Some(source) = inner.source() {
        inner = source;
    }
    inner.to_string()
}

/// Whether a daemon holds `lock` (spec §2), tried with a shared lock that is let go at once.
/// A missing file is free. A file that can't be opened or locked counts as held, so the pid
/// alone decides: this process can't tell.
fn holds_lock(lock: &Path) -> bool {
    let file = match File::open(lock) {
        Ok(file) => file,
        Err(err) => return err.kind() != std::io::ErrorKind::NotFound,
    };
    match file.try_lock_shared() {
        Ok(()) => false,
        Err(TryLockError::WouldBlock | TryLockError::Error(_)) => true,
    }
}

/// Whether the daemon with this pid may still run: its pid is alive, or this process can't see
/// it while somebody holds `lock`. A sandbox with a pid namespace of its own hides every
/// process outside it and their `/proc` entries, so there `kill(pid, 0)` finds no running
/// daemon; only the lock tells.
fn may_run(
    pid: u32,
    lock: &Path,
    alive: impl FnOnce(u32) -> bool,
    holds_lock: impl FnOnce(&Path) -> bool,
) -> bool {
    alive(pid) || holds_lock(lock)
}

/// What `daemon_json` holds; `None` when it is missing or unreadable.
fn read(daemon_json: &Path) -> Option<DaemonInfo> {
    let text = std::fs::read_to_string(daemon_json).ok()?;
    serde_json::from_str(&text).ok()
}

/// Whether a process with this pid is running, as far as `kill(pid, 0)` tells ([`found`]). A
/// zombie doesn't: it has exited, though `kill(pid, 0)` finds it until its parent reaps it.
fn alive(pid: u32) -> bool {
    let Ok(raw) = i32::try_from(pid) else {
        return false;
    };
    found(kill(Pid::from_raw(raw), None)) && !zombie(pid)
}

/// Whether `kill(pid, 0)`'s answer leaves the pid running. Only ESRCH says no process has it.
/// EPERM is another user's process, and any other error (a sandbox's seccomp filter refusing
/// the call) means this process can't check, so it counts as running.
fn found(answer: nix::Result<()>) -> bool {
    !matches!(answer, Err(Errno::ESRCH))
}

/// Why the started daemon exited before it served. [`DaemonError::ReadOnly`] when the
/// daemon's runtime dir, or `$XDG_RUNTIME_DIR` while that is missing, is on a file system
/// this process can only read, since the daemon can't take its lock there;
/// [`DaemonError::Exited`] otherwise. `writable` is `access(dir, W_OK)`.
fn exit_error(
    program: PathBuf,
    status: ExitStatus,
    dir: &Path,
    writable: impl Fn(&Path) -> nix::Result<()>,
) -> DaemonError {
    let answer = match writable(dir) {
        Err(Errno::ENOENT) => dir.parent().map(|parent| (parent, writable(parent))),
        answer => Some((dir, answer)),
    };
    match answer {
        Some((dir, Err(Errno::EROFS))) => DaemonError::ReadOnly {
            dir: dir.to_owned(),
        },
        _ => DaemonError::Exited { program, status },
    }
}

/// `access(dir, W_OK)`.
fn writable(dir: &Path) -> nix::Result<()> {
    nix::unistd::access(dir, nix::unistd::AccessFlags::W_OK)
}

/// Whether `/proc/<pid>/stat` gives the process's state as `Z`. The command name before the
/// state is in parentheses and may itself hold `)` or spaces.
fn zombie(pid: u32) -> bool {
    // Research stub (issue #523).
    #[cfg(target_os = "macos")]
    if true {
        return Command::new("/bin/ps")
            .args(["-o", "stat=", "-p", &pid.to_string()])
            .output()
            .is_ok_and(|out| out.stdout.trim_ascii_start().starts_with(b"Z"));
    }
    std::fs::read_to_string(format!("/proc/{pid}/stat"))
        .ok()
        .and_then(|stat| Some(stat.rsplit_once(')')?.1.trim_start().starts_with('Z')))
        .unwrap_or(false)
}

/// Waits on `child` on a thread of its own, so it is reaped the moment it exits, whether it
/// stops, crashes or is killed. The handle gives how it exited; dropping it leaves the thread
/// waiting.
fn reap(mut child: Child) -> std::io::Result<JoinHandle<std::io::Result<ExitStatus>>> {
    std::thread::Builder::new()
        .name("agentdeckd-reaper".into())
        .spawn(move || child.wait())
}

/// Starts `program` in its own process group, with no terminal, and waits until a daemon
/// answers at `daemon_json`. The started daemon is reaped once it exits, whenever that is.
async fn start(program: &Path, daemon_json: &Path) -> Result<Daemon, DaemonError> {
    let poll_error = |source| DaemonError::Poll {
        program: program.to_owned(),
        source,
    };
    let mut command = Command::new(program);
    rough_env(&mut command);
    let child = command
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .process_group(0)
        .spawn()
        .map_err(|source| DaemonError::Spawn {
            program: program.to_owned(),
            source,
        })?;
    let mut reaper = Some(reap(child).map_err(poll_error)?);
    let mut deadline = Instant::now() + START_TIMEOUT;
    let mut exited = None;
    loop {
        if let Some(daemon) = reachable(daemon_json).await {
            return Ok(daemon);
        }
        if let Some(finished) = reaper.take_if(|reaper| reaper.is_finished()) {
            let status = finished
                .join()
                .unwrap_or_else(|panic| std::panic::resume_unwind(panic))
                .map_err(poll_error)?;
            exited = Some(status);
            deadline = deadline.min(Instant::now() + LOST_RACE_GRACE);
        }
        if Instant::now() >= deadline {
            let program = program.to_owned();
            return Err(match exited {
                Some(status) => exit_error(
                    program,
                    status,
                    daemon_json.parent().unwrap_or(daemon_json),
                    writable,
                ),
                None => DaemonError::Timeout {
                    program,
                    daemon_json: daemon_json.to_owned(),
                },
            });
        }
        tokio::time::sleep(POLL).await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    mod daemon_json {
        use super::*;

        #[test]
        fn should_be_under_the_runtime_dir() {
            assert_eq!(
                daemon_json(Some("/run/user/1000".into())).unwrap(),
                PathBuf::from("/run/user/1000/agentdeck/daemon.json")
            );
        }

        #[test]
        fn should_fail_without_an_absolute_runtime_dir() {
            assert!(matches!(daemon_json(None), Err(DaemonError::NoRuntimeDir)));
            assert!(matches!(
                daemon_json(Some("relative".into())),
                Err(DaemonError::NoRuntimeDir)
            ));
        }
    }

    mod program {
        use super::*;

        const EXE: &str = "/opt/agentdeck/bin/agentdeck";

        #[test]
        fn should_prefer_the_override() {
            let program = program(Some("/custom/agentdeckd".into()), Some(EXE.into()), |_| {
                true
            });

            assert_eq!(program, PathBuf::from("/custom/agentdeckd"));
        }

        #[test]
        fn should_use_the_daemon_beside_the_cli() {
            let program = program(None, Some(EXE.into()), |path| {
                path == Path::new("/opt/agentdeck/bin/agentdeckd")
            });

            assert_eq!(program, PathBuf::from("/opt/agentdeck/bin/agentdeckd"));
        }

        #[test]
        fn should_fall_back_to_path() {
            let program = program(Some(OsString::new()), Some(EXE.into()), |_| false);

            assert_eq!(program, PathBuf::from("agentdeckd"));
        }
    }

    mod to_stop {
        use super::*;

        fn info(pid: u32, token: &str) -> DaemonInfo {
            DaemonInfo {
                port: 4242,
                token: token.into(),
                pid,
                version: "0.1.0".into(),
                api_version: 0,
            }
        }

        #[test]
        fn should_be_the_daemon_connected_to_while_daemon_json_still_names_it() {
            let connected = info(7, "t0k");

            assert_eq!(to_stop(Some(info(7, "t0k")), &connected), Some(7));
        }

        #[test]
        fn should_be_none_once_another_daemon_replaced_it() {
            let connected = info(7, "t0k");

            assert_eq!(to_stop(Some(info(8, "new")), &connected), None);
        }

        #[test]
        fn should_be_none_when_a_reused_pid_carries_another_token() {
            let connected = info(7, "t0k");

            assert_eq!(to_stop(Some(info(7, "new")), &connected), None);
        }

        #[test]
        fn should_be_none_without_a_daemon_json() {
            assert_eq!(to_stop(None, &info(7, "t0k")), None);
        }
    }

    mod reap {
        use super::*;

        #[test]
        fn should_reap_the_child_once_it_exits_and_give_its_status() {
            let child = Command::new("false").spawn().expect("running false");
            let stat = format!("/proc/{}/stat", child.id());

            let status = reap(child)
                .expect("starting the reaper")
                .join()
                .expect("the reaper didn't panic")
                .expect("waiting on false");

            assert_eq!(status.code(), Some(1));
            assert!(
                !Path::new(&stat).exists(),
                "false is still in /proc after its reaper finished"
            );
        }
    }

    mod binary_replaced {
        use super::*;

        /// `sleep 30` run from a copy of `sleep` in a fresh dir; the dir is returned to remove.
        fn sleep_from_a_copy(name: &str) -> (Child, PathBuf) {
            let dir = std::env::temp_dir().join(format!(
                "agentdeck-binary-replaced-{name}-{}",
                std::process::id()
            ));
            std::fs::create_dir_all(&dir).expect("making the temp dir");
            let sleep = dir.join("sleep");
            let installed = ["/usr/bin/sleep", "/bin/sleep"]
                .into_iter()
                .find(|path| Path::new(path).exists())
                .expect("a sleep");
            std::fs::copy(installed, &sleep).expect("copying sleep");
            let child = Command::new(&sleep)
                .arg("30")
                .spawn()
                .expect("running the copy of sleep");
            (child, dir)
        }

        #[test]
        fn should_not_say_so_of_a_process_whose_binary_is_still_there() {
            let (mut child, dir) = sleep_from_a_copy("kept");

            let replaced = binary_replaced(child.id());
            let _ = child.kill();
            let _ = child.wait();
            let _ = std::fs::remove_dir_all(&dir);

            assert!(!replaced);
        }

        #[test]
        fn should_say_so_once_its_binary_is_removed() {
            let (mut child, dir) = sleep_from_a_copy("removed");
            std::fs::remove_file(dir.join("sleep")).expect("removing the copy");

            let replaced = binary_replaced(child.id());
            let _ = child.kill();
            let _ = child.wait();
            let _ = std::fs::remove_dir_all(&dir);

            assert!(replaced);
        }

        #[test]
        fn should_not_say_so_of_a_pid_out_of_range() {
            assert!(!binary_replaced(u32::MAX));
        }
    }

    mod holds_lock {
        use super::*;

        /// A fresh dir for one test's lock file; the caller removes it.
        fn lock_in(name: &str) -> (PathBuf, PathBuf) {
            let dir = std::env::temp_dir().join(format!(
                "agentdeck-holds-lock-{name}-{}",
                std::process::id()
            ));
            std::fs::create_dir_all(&dir).expect("making the temp dir");
            let lock = dir.join("lock");
            (dir, lock)
        }

        #[test]
        fn should_be_false_without_a_lock_file() {
            let (dir, lock) = lock_in("missing");

            let held = holds_lock(&lock);
            let _ = std::fs::remove_dir_all(&dir);

            assert!(!held);
        }

        #[test]
        fn should_be_false_while_nobody_holds_it() {
            let (dir, lock) = lock_in("free");
            File::create(&lock).expect("creating the lock file");

            let held = holds_lock(&lock);
            let _ = std::fs::remove_dir_all(&dir);

            assert!(!held);
        }

        #[test]
        fn should_be_true_while_a_daemon_holds_it() {
            let (dir, lock) = lock_in("held");
            let daemon = File::create(&lock).expect("creating the lock file");
            daemon
                .try_lock()
                .expect("taking the lock as a daemon would");

            let held = holds_lock(&lock);
            drop(daemon);
            let _ = std::fs::remove_dir_all(&dir);

            assert!(held);
        }

        #[test]
        fn should_let_go_of_it_at_once() {
            let (dir, lock) = lock_in("released");
            File::create(&lock).expect("creating the lock file");

            holds_lock(&lock);
            let taken = File::open(&lock).expect("opening the lock").try_lock();
            let _ = std::fs::remove_dir_all(&dir);

            assert!(taken.is_ok(), "the check kept the lock: {taken:?}");
        }
    }

    mod innermost {
        use super::*;

        #[test]
        fn should_give_the_cause_at_the_bottom_of_the_chain() {
            let cause = std::io::Error::from(std::io::ErrorKind::ConnectionRefused);
            let err = DaemonError::Poll {
                program: "agentdeckd".into(),
                source: cause,
            };

            assert_eq!(innermost(&err), "connection refused");
        }
    }

    mod found {
        use super::*;

        #[test]
        fn should_find_a_pid_the_signal_reaches() {
            assert!(found(Ok(())));
        }

        #[test]
        fn should_find_another_users_process() {
            assert!(found(Err(Errno::EPERM)));
        }

        #[test]
        fn should_find_a_pid_this_process_cant_check() {
            // A sandbox's seccomp filter may refuse the call itself.
            assert!(found(Err(Errno::ENOSYS)));
        }

        #[test]
        fn should_not_find_a_pid_no_process_has() {
            assert!(!found(Err(Errno::ESRCH)));
        }
    }

    mod may_run {
        use super::*;

        const LOCK: &str = "/run/user/1000/agentdeck/lock";

        #[test]
        fn should_run_while_its_pid_is_alive() {
            let runs = may_run(42, Path::new(LOCK), |_| true, |_| false);

            assert!(runs);
        }

        #[test]
        fn should_run_while_the_lock_is_held_though_its_pid_cant_be_seen() {
            // A sandbox with its own pid namespace hides the daemon's pid and /proc entry.
            let runs = may_run(
                42,
                Path::new(LOCK),
                |_| false,
                |lock| lock == Path::new(LOCK),
            );

            assert!(runs);
        }

        #[test]
        fn should_not_run_once_its_pid_is_gone_and_the_lock_is_free() {
            let runs = may_run(42, Path::new(LOCK), |_| false, |_| false);

            assert!(!runs);
        }
    }

    mod exit_error {
        use super::*;
        use std::os::unix::process::ExitStatusExt;

        const DIR: &str = "/run/user/1000/agentdeck";

        fn failed() -> ExitStatus {
            ExitStatus::from_raw(1 << 8)
        }

        #[test]
        fn should_say_the_runtime_dir_is_read_only() {
            let err = exit_error("agentdeckd".into(), failed(), Path::new(DIR), |_| {
                Err(Errno::EROFS)
            });

            assert!(
                matches!(&err, DaemonError::ReadOnly { dir } if dir == Path::new(DIR)),
                "{err:?}"
            );
            assert_eq!(
                err.to_string(),
                "can't start agentdeckd: /run/user/1000/agentdeck is read-only to this process. \
                 A sandbox may make it so: start agentdeckd outside it first, or run \
                 agentdeck outside it"
            );
        }

        #[test]
        fn should_check_the_runtime_dir_while_its_agentdeck_dir_is_missing() {
            let err = exit_error(
                "agentdeckd".into(),
                failed(),
                Path::new(DIR),
                |dir| match dir.to_str() {
                    Some(DIR) => Err(Errno::ENOENT),
                    _ => Err(Errno::EROFS),
                },
            );

            assert!(
                matches!(&err, DaemonError::ReadOnly { dir } if dir == Path::new("/run/user/1000")),
                "{err:?}"
            );
        }

        #[test]
        fn should_point_at_the_log_when_the_dir_is_writable() {
            let err = exit_error("agentdeckd".into(), failed(), Path::new(DIR), |_| Ok(()));

            assert!(matches!(err, DaemonError::Exited { .. }), "{err:?}");
        }

        #[test]
        fn should_find_a_writable_temp_dir_writable() {
            let err = exit_error(
                "agentdeckd".into(),
                failed(),
                &std::env::temp_dir(),
                writable,
            );

            assert!(matches!(err, DaemonError::Exited { .. }), "{err:?}");
        }
    }

    mod alive {
        use super::*;

        #[test]
        fn should_see_this_process() {
            assert!(alive(std::process::id()));
        }

        #[test]
        fn should_not_see_a_pid_out_of_range() {
            assert!(!alive(u32::MAX));
        }

        #[test]
        fn should_not_see_a_zombie() {
            // Not waited on until the end, so once it exits it is a zombie, which
            // `kill(pid, 0)` still finds.
            let mut child = Command::new("true").spawn().expect("running true");
            let stat = format!("/proc/{}/stat", child.id());
            let deadline = Instant::now() + Duration::from_secs(5);
            #[cfg(target_os = "macos")]
            std::thread::sleep(Duration::from_secs(1));
            while cfg!(not(target_os = "macos"))
                && !std::fs::read_to_string(&stat)
                    .expect("an unreaped child keeps its /proc entry")
                    .rsplit_once(')')
                    .is_some_and(|(_, state)| state.trim_start().starts_with('Z'))
            {
                assert!(Instant::now() < deadline, "true never exited");
                std::thread::sleep(Duration::from_millis(10));
            }

            let seen = alive(child.id());
            child.wait().expect("reaping true");

            assert!(!seen, "a zombie counted as alive");
        }
    }
}
