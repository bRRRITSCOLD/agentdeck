# Reading another program's name, folder and state on macOS

Research for [issue 524](https://github.com/bRRRITSCOLD/agentdeck/issues/524), a ticket of [the macOS map](https://github.com/bRRRITSCOLD/agentdeck/issues/521). It gathers facts; it decides nothing. Written 2026-12-27.

agentdeck reads these facts from `/proc` on Linux, and macOS has no `/proc`. **Every one of them can be read on macOS for the user's own processes, with no root and no entitlement.** The work is in five differences, listed under [Traps](#traps-that-change-agentdecks-behaviour).

How each claim is known:

- **[D]** documented: Apple's published source or a manual says so. Kernel links are to `xnu-12377.121.6`, which [Apple's macOS 26.5 release](https://github.com/apple-oss-distributions/distribution-macOS/tree/macos-265) pins.
- **[M]** measured on a GitHub `macos-26` runner: macOS 26.7.3 (25G342), Darwin 25.6.0, an Apple M1 virtual machine with 3 cores, about 500 processes. See [How it was measured](#how-it-was-measured).
- **[I]** inferred from the two, not observed.

The runner had System Integrity Protection **off**; a MacBook normally has it on. [Still open](#still-open-needs-the-macbook) says what that could change.

## Needed fact → API → crate → traps

| Needed fact | Used today in | macOS API | Safe crate | Traps |
|---|---|---|---|---|
| Name | `foreground`, every tick | `proc_pidinfo` with `PROC_PIDT_SHORTBSDINFO` (15 characters) or `PROC_PIDTBSDINFO` (31) | `libproc::proc_pid::name` | It is the name of the file **after following symlinks**: a native Claude Code is `2.1.352`. A script is its interpreter |
| Command line | `foreground`, every tick | `sysctl` `KERN_PROCARGS2` | `sysinfo` | Fails with `EINVAL`, not `ESRCH`. A program can overwrite it. `sysinfo` drops empty arguments |
| Working directory | `process_cwd`, up to once a second | `proc_pidinfo` with `PROC_PIDVNODEPATHINFO` | `sysinfo`; not `libproc` | Physical path: `/tmp` reads as `/private/tmp`. A removed folder reads as its old path, unmarked |
| Executable path | not read on its own today | `proc_pidpath` | `libproc::proc_pid::pidpath` | Follows a rename. Fails with `ENOENT` once the file is removed |
| Executable replaced or removed | `binary_replaced` | `PROC_PIDREGIONPATHINFO` at address 0: the running file's inode and link count, compared with the file now at that path | `libproc`, two ways: see [Executable](#executable-path-and-whether-it-was-replaced) | `proc_pidpath` alone **can't tell**: it returns the same path after a replacement |
| Zombie | `alive` | `getsid(pid)` fails with `ESRCH` while `kill(pid, 0)` succeeds; or `SHORTBSDINFO` with `arg` 1 and status 5 | `nix` (already a dependency), or `libproc` | With `arg` 0, `proc_pidinfo` says "no such process" for a zombie |
| Session | `hang_up` | `getsid(pid)` | `nix`, feature `process`, already on | Survives the leader's exit; no call lists a session, so list the pids and ask each |
| Holders of a terminal | `hang_up`, `kill_holders` | `PROC_PIDLISTFDS`, then `PROC_PIDFDVNODEINFO` and compare the device | `proc_pidinfo`, or `libproc::processes::pids_by_path` (about ten times slower) | **Empty once the shell has exited**: macOS revokes the terminal |
| Foreground group | every tick, and each output chunk while an agent is hosted | `tcgetpgrp` on the master side | `portable-pty`, as today | None found: same call, same answers |
| Hostname | `this_host`, cached | `gethostname` | `nix` (feature `hostname`), or `gethostname`, already in `Cargo.lock` | Can change while the daemon runs [I] |

## Traps that change agentdeck's behaviour

1. **A native Claude Code is named after its version.** The kernel names a process after the last part of the path once symlinks are followed [D: [`kern_exec.c` L947–975](https://github.com/apple-oss-distributions/xnu/blob/xnu-12377.121.6/bsd/kern/kern_exec.c#L947-L975), looked up with `FOLLOW`, [`kern_exec.c` L2987](https://github.com/apple-oss-distributions/xnu/blob/xnu-12377.121.6/bsd/kern/kern_exec.c#L2987)]. The installer makes `~/.local/bin/claude` "a symlink into `~/.local/share/claude/versions/`" ([setup docs](https://code.claude.com/docs/en/setup)). A copy of that layout ran with the name `2.1.352` [M], and users report the same of the real one ([claude-code#12433](https://github.com/anthropics/claude-code/issues/12433)). Linux keeps the name as typed [M, on Linux 7.0]. `hosted_agent` starts with `rules.names_process(name)`, so **on macOS it would miss Claude in a shell pane** [I]. The typed name does survive in `KERN_PROCARGS2`, as `argv[0]` and as the last part of the launch path [M].
2. **When the shell exits, the terminal closes at once, whoever still holds it.** The kernel sends `SIGHUP` to the foreground group, waits for the output to be read, then revokes the terminal from every process [D: [`kern_exit.c` L2427–2497](https://github.com/apple-oss-distributions/xnu/blob/xnu-12377.121.6/bsd/kern/kern_exit.c#L2427-L2497)]. A child left behind in a group or session of its own stayed alive, its descriptors dead, and the master read end-of-file immediately [M]. On Linux the same child keeps the terminal open [M, on Linux 7.0]. agentdeck runs `hang_up` only when the terminal is still open 1 s after the exit ([`pane.rs` L585–620](https://github.com/bRRRITSCOLD/agentdeck/blob/fc60f2035d50633fc40ffdcde060d6c953c97ed6/crates/agentdeckd/src/terminal/pane.rs#L585-L620)), so **on macOS it would never run, and those children would outlive the pane** [I].
3. **A shell can't finish exiting while its output is unread.** That wait is part of the same kernel path. A shell that printed 3,000 bytes and exited was still not reapable after 3 s, and was as soon as the bytes were read [M]. Linux reaps it regardless [M, on Linux 7.0].
4. **There is no `(deleted)`.** After a replacement `proc_pidpath` gives the same path as before [M], so the check has to compare inodes.
5. **Folders are physical paths.** `cd /tmp` reads as `/private/tmp` [M], and OSC 7 reports `$PWD`, which is the path as typed: `/tmp` [M]. Claude's and Codex's session files are found by comparing folder strings, so the two forms must not be mixed [I].

## Name, command line, folder, executable

### Name

| Started as | `SHORTBSDINFO` | `proc_name` | `argv` in `KERN_PROCARGS2` |
|---|---|---|---|
| symlink `claude` → `versions/2.1.352` | `2.1.352` | `2.1.352` | `claude --resume x` |
| a file named `a-program-name-of-more-than-32-characters` | `a-program-name-` | `a-program-name-of-more-than-32-` | whole |
| `argv[0]` set to `-zsh` by the caller | `probe` | `probe` | `-zsh sleep 30` |
| a `#!/bin/sh` script named `claude` | `bash` | `bash` | `/bin/sh …/claude arg` |
| a `#!/usr/bin/env node` script, through npm's kind of symlink | `node` | `node` | `node …/npm/claude --continue` |
| node, with `process.title = 'claude'` | `node` | `node` | `claude`, then an empty argument |

All [M].

- Lengths: `pbi_comm` keeps 15 characters and `pbi_name` 31 [D: [`proc_info.c` L705–708](https://github.com/apple-oss-distributions/xnu/blob/xnu-12377.121.6/bsd/kern/proc_info.c#L705-L708); M].
- `proc_name` returns `pbi_name`, and fails with `ENOMEM` for a buffer under 32 bytes [D: [`libproc.c` L209–232](https://github.com/apple-oss-distributions/xnu/blob/xnu-12377.121.6/libsyscall/wrappers/libproc/libproc.c#L209-L232)].
- `/bin/sh` starts `/bin/bash` in its place, so `sh` is always named `bash` [M].
- **Setting `process.title` doesn't change the name but destroys the command line**: libuv writes the title over the arguments and clears the rest ([`proctitle.c` L101–129](https://github.com/libuv/libuv/blob/44a28327d156ae18ef3787ff6abae544d40c810b/src/unix/proctitle.c#L101-L129)) [M]. A node-based agent that does so shows neither its script nor `--resume <id>`. On Linux the title also becomes the name [M, on Linux 7.0], which is how agentdeck can still find such an agent there.

### Command line

- `sysctl [CTL_KERN, KERN_PROCARGS2, pid]` returns `argc`, the path it was launched by, the arguments, then the environment [D: [`kern_sysctl.c` L1303–1326](https://github.com/apple-oss-distributions/xnu/blob/xnu-12377.121.6/bsd/kern/kern_sysctl.c#L1303-L1326); M].
- Ask for the size first, or pass a big buffer: with one that is too small the kernel returns the **end** of the block, not the beginning [D: [`kern_sysctl.c` L1652–1704](https://github.com/apple-oss-distributions/xnu/blob/xnu-12377.121.6/bsd/kern/kern_sysctl.c#L1652-L1704)].
- `EINVAL` covers every failure: gone, zombie, another user's [D: [`kern_sysctl.c` L1456–1469](https://github.com/apple-oss-distributions/xnu/blob/xnu-12377.121.6/bsd/kern/kern_sysctl.c#L1456-L1469), [`kern_sysctl.c` L1554–1558](https://github.com/apple-oss-distributions/xnu/blob/xnu-12377.121.6/bsd/kern/kern_sysctl.c#L1554-L1558); M].
- For Apple's own protected programs the environment is left out [D: [`kern_sysctl.c` L1480–1499](https://github.com/apple-oss-distributions/xnu/blob/xnu-12377.121.6/bsd/kern/kern_sysctl.c#L1480-L1499)]. That touches only agentdeck's integration tests, which read `/proc/<pid>/environ`.
- The answer can hold secrets, as the environment follows the arguments. `sysinfo` makes that easy to get wrong: it skips empty arguments without counting them ([`process.rs` L702–732](https://github.com/GuillaumeGomez/sysinfo/blob/e416a0ee7009dee5d6f67f77c2ae4eda21c0a1b0/src/unix/apple/macos/process.rs#L702-L732)), so for `probe sleep 30 "" last` its `cmd()` was `probe`, `sleep`, `30`, `last` **and then the first environment variable, `PATH=…`** [M]. The same happened to the node program that set its title [M].

### Working directory

- `PROC_PIDVNODEPATHINFO` returns the path of the folder itself, at most 1,023 bytes [D: [`proc_info.c` L1347–1408](https://github.com/apple-oss-distributions/xnu/blob/xnu-12377.121.6/bsd/kern/proc_info.c#L1347-L1408)].
- Through a symlink: the real folder. After a rename: the new path. After a removal: the old path, with nothing to show it is gone [all M]. That last one matches what agentdeck does on Linux, where it strips ` (deleted)`.
- `spec.md` §6 says of macOS "there only OSC 7 moves a pane". That is not a limit of macOS: the folder can be read at any time, as on Linux.

### Executable path, and whether it was replaced

| What happened to the file | `proc_pidpath` | Running file (`PROC_PIDREGIONPATHINFO`) |
|---|---|---|
| nothing | its path | same inode as the file there |
| removed | fails, `ENOENT` | old path, link count 0 |
| another file renamed over it | **same path, no sign** | other inode than the file there, link count 0 |
| removed, then copied again | **same path, no sign** | other inode than the file there, link count 0 |
| moved | the new path | same inode as the file there |

All [M]. The rule that covers every row: **replaced or removed when the file at the original path is missing or has another inode than the running one.** The link count alone isn't enough when a second hard link exists, and cargo makes one between `target/debug/deps/` and `target/debug/` ([`paths.rs` L624–671](https://github.com/rust-lang/cargo/blob/547f5f31a464845475af9b51faf3260e3c292762/crates/cargo-util/src/paths.rs#L624-L671)). In that case the link count was still 1 after the replacement and `proc_pidpath` moved to the other link, `deps/agentdeckd-0123456789abcdef` [M]. So the path to check is the one the daemon was started by, never the one `proc_pidpath` gives now.

Two ways without `unsafe` of our own:

- `libproc::processes::pids_by_type_and_path(ByProgramGroup { daemon's pid }, path)`: a daemon that a client starts leads its own group, so it is in the list only while the file at `path` is the one it runs. It listed the untouched daemon, and returned an error in every other row and in the hard-link case [M]: `Ok` holding the daemon's pid means "same file", anything else means it was replaced, removed or moved. Median 13 to 23 µs [M].
- `libproc::proc_pid::pidinfo` with a struct of our own for `PROC_PIDREGIONPATHINFO`, which gave the right inode and link count in every case [M].

A third way needs no process call: the daemon records its own executable's inode in `daemon.json` when it starts, and the client compares.

`std::env::current_exe` also differs. On macOS it is the path the program was launched by, possibly a symlink, and isn't checked again ([`unix.rs` L295–313](https://github.com/rust-lang/rust/blob/1.101.0/library/std/src/sys/paths/unix.rs#L295-L313); Apple's manual: "the path may be a symbolic link and not the real file", [dyld.3](https://github.com/apple-oss-distributions/dyld/blob/main/doc/man/man3/dyld.3)) [D]. Started through a symlink it gave the symlink, and still did after the file was removed [M]. `daemon_dir()` and the client's search for `agentdeckd` beside itself use it.

## Zombies, sessions, terminal holders

- **Zombie.** `kill(pid, 0)` succeeds on one [D: [`kern_sig.c` L1395–1404](https://github.com/apple-oss-distributions/xnu/blob/xnu-12377.121.6/bsd/kern/kern_sig.c#L1395-L1404); M]. `getsid` fails with `ESRCH` [D: [`kern_prot.c` L259–276](https://github.com/apple-oss-distributions/xnu/blob/xnu-12377.121.6/bsd/kern/kern_prot.c#L259-L276); M]. `proc_pidinfo` finds it only with `arg` 1, and then says status 5, `SZOMB` [D: [`proc_info.c` L2198–2217](https://github.com/apple-oss-distributions/xnu/blob/xnu-12377.121.6/bsd/kern/proc_info.c#L2198-L2217); M]. So `kill` succeeding and `getsid` failing means "a zombie, or about to be one", using only calls `nix` already gives the workspace.
- **Session.** `getsid` works for any process, root's too [D, M], and still names the old session after its leader has exited [M]. `sysctl KERN_PROC_SESSION` is declared but fails (`ENOENT`) [M]. Listing all pids and asking each takes about 0.1 ms [M].
- **Holders.** Walk `PROC_PIDLISTFDS` and compare each descriptor's device with the terminal's: 3 to 5 ms for every process, and the `proc_pidinfo` crate found the same three holders in 3.7 ms [M]. `proc_listpidspath`, and `libproc::processes::pids_by_path` over it, finds the same ones in 35 ms, because it also walks every mapped region ([`proc_listpidspath.c`](https://github.com/apple-oss-distributions/xnu/blob/xnu-12377.121.6/libsyscall/wrappers/libproc/proc_listpidspath.c)) [M]. `PROC_TTY_ONLY` lists the processes *controlled by* the terminal instead: it includes one that holds only `/dev/tty`, and leaves out one that moved to a session of its own [M, D].
- **After the leader exits** there are no holders: their descriptors answer `ENOENT` [M]. Finding what a pane left behind therefore has to go by session or by parentage, or happen **before** the exit. A child that called `setsid` has neither the old session nor, once orphaned, the old parent (its parent is 1) [M].
- `killpg` on a group that holds only zombies fails with `EPERM` [D: [`kern_sig.c` L1708–1719](https://github.com/apple-oss-distributions/xnu/blob/xnu-12377.121.6/bsd/kern/kern_sig.c#L1708-L1719); M]. On Linux it succeeds [M, on Linux 7.0].

What happens to a background job when the pane's shell ends [M]:

| The shell | The job |
|---|---|
| interactive zsh, by `exit` or by `SIGHUP` | dies: zsh passes the `SIGHUP` on |
| interactive zsh, by `SIGKILL` | **survives** |
| `bash -c` with the job in a group of its own, also under `nohup` | **survives** |
| `bash -c` with the job in the shell's own group | dies: the kernel's `SIGHUP` |

The jobs that survived in the shell's session still had it as their session after the exit: listing all pids and asking `getsid` of each found exactly them, from a crate with no `unsafe` [M]. It can't find a child that called `setsid`.

## Foreground group and hostname

- `tcgetpgrp` on the master side returns the foreground group [D: [`tty_dev.c` L1022–1031](https://github.com/apple-oss-distributions/xnu/blob/xnu-12377.121.6/bsd/kern/tty_dev.c#L1022-L1031); M], which is what `portable-pty`'s `process_group_leader` calls ([`unix.rs` L374–379](https://github.com/wezterm/wezterm/blob/f8921727a11b9f8b073e8c24821d72fd41283500/pty/src/unix.rs#L374-L379)). After the leader has exited it returns 0 [M], which `portable-pty` turns into `None`.
- `gethostname`, `uname -n`, zsh's `$HOST` and bash's `$HOSTNAME` were all equal [M], so agentdeck's OSC 7 host check works. A shell keeps the name from when it started and agentdeck caches its own, so a MacBook whose name changes with the network could reject its own shells' reports [I]. Ghostty asks again each time, and notes that a Mac's name can be one like "Foo's MacBook Pro" ([`hostname.zig` L10–33](https://github.com/ghostty-org/ghostty/blob/277bf810a6c08c4e8460c2afd7d2d00ce92bfb6d/src/os/hostname.zig#L10-L33)).

## Rights, exited processes and cost

| Call | Own process | Another user's | Zombie | Reaped | Median / p99 |
|---|---|---|---|---|---|
| `tcgetpgrp(master)` | yes | yes | – | – | 3.0 / 9.2 µs |
| `SHORTBSDINFO` | yes | yes | `ESRCH`; with `arg` 1 status 5 | `ESRCH` | 0.3 / 0.4 µs |
| `TBSDINFO`, `proc_name` | yes | `EPERM` | the same (`proc_name`: `ESRCH`) | `ESRCH` | 0.3 / 0.5 µs |
| `KERN_PROCARGS2` | yes | `EINVAL` | `EINVAL` | `EINVAL` | 3.8 / 8.0 µs; 5.9 / 85 in the second run |
| `VNODEPATHINFO` (folder) | yes | `EPERM` | `ESRCH` | `ESRCH` | 0.9 / 1.3 µs |
| `proc_pidpath` | yes | yes | `ESRCH` | `ESRCH` | 1.2 / 1.6 µs |
| `REGIONPATHINFO` | yes | `EPERM` | `ESRCH` | `ESRCH` | 1.2 / 1.6 µs |
| `getsid` | yes | yes | `ESRCH` | `ESRCH` | 0.2 / 0.3 µs |
| `kill(pid, 0)` | yes | `EPERM` | succeeds | `ESRCH` | – |
| `gethostname` | – | – | – | – | 0.5 / 0.7 µs |
| list all pids | – | all listed | listed | – | 4.3 / 9.6 µs |
| holders of one terminal, all pids | – | skipped | – | – | 2.7 / 7.8 ms |

All [M]; the costs are the first run's, and the medians of the two later ones were within twice of them. They agree with the kernel's rule: every flavour but five checks for the same user [D: [`proc_info.c` L2228–2245](https://github.com/apple-oss-distributions/xnu/blob/xnu-12377.121.6/bsd/kern/proc_info.c#L2228-L2245), [`proc_info.c` L3192–3235](https://github.com/apple-oss-distributions/xnu/blob/xnu-12377.121.6/bsd/kern/proc_info.c#L3192-L3235)].

- **What runs on a tick costs about 10 µs a pane** through the calls themselves (`tcgetpgrp`, name, command line, folder), so nothing here needs a cache. Through `sysinfo`, one process takes 47 to 55 µs with a `System` kept between ticks and 66 to 122 µs with a new one [M]. WezTerm caches for 300 ms because "it can take 700us to tcgetpgrp" ([`localpane.rs` L61–69](https://github.com/wezterm/wezterm/blob/5bd1a6af071cb65279e1bd0bd2aa2b455adb0050/mux/src/localpane.rs#L61-L69)); that didn't show here, on an idle virtual machine.
- A pid can be reused between two calls. `TBSDINFO` gives the start time, and `PROC_PIDUNIQIDENTIFIERINFO` an id of its own for every process, though only a private header declares that one [D: [`proc_info_private.h` L47](https://github.com/apple-oss-distributions/xnu/blob/xnu-12377.121.6/bsd/sys/proc_info_private.h#L47)].
- The setuid `login` that some terminals, such as Alacritty, put in front of a shell is root's: its folder and command line can't be read, while its child shell's can [M]. agentdeck starts `$SHELL` itself, so it isn't affected.
- Apple's header calls these "private interfaces" that are "subject to change in future releases" [D: [`libproc.h` L41–44](https://github.com/apple-oss-distributions/xnu/blob/xnu-12377.121.6/libsyscall/wrappers/libproc/libproc.h#L41-L44)]. They have been there since macOS 10.5 [D: [`libproc.h` L85–104](https://github.com/apple-oss-distributions/xnu/blob/xnu-12377.121.6/libsyscall/wrappers/libproc/libproc.h#L85-L104)], and every terminal below relies on them.

## Crates

Versions and dates are from crates.io on 2026-12-27.

| Crate | Latest | Licence | Upkeep | What it gives on macOS without `unsafe` of ours |
|---|---|---|---|---|
| [`nix`](https://crates.io/crates/nix) | 0.32.0, 2026-11-14 (the workspace pins 0.28.0) | MIT | active | `getsid` ([`unistd.rs` L354](https://github.com/nix-rust/nix/blob/21ab06ef23de214174ddb039be5b5f08750d19e6/src/unistd.rs#L354), in the `process` feature the workspace already turns on), `kill`, `killpg`; `tcgetpgrp` and `gethostname` behind the `term` and `hostname` features. Nothing from `libproc`, no command line |
| [`rustix`](https://crates.io/crates/rustix) | 1.1.7, 2026-12-22 | Apache-2.0 WITH LLVM-exception OR Apache-2.0 OR MIT | active | `getsid` ([`id.rs` L215](https://github.com/bytecodealliance/rustix/blob/643f13e6173ddcc439a5cd732c09088be1d1915a/src/process/id.rs#L215)), `tcgetpgrp`, `test_kill_process`, `kill_process_group`, `uname`. Nothing from `libproc` |
| [`libproc`](https://crates.io/crates/libproc) | 0.15.0, 2026-11-04 | MIT | active, one maintainer | name, executable path, `BSDInfo` for zombies too ([`proc_pid.rs` L304](https://github.com/andrewdavidmackenzie/libproc-rs/blob/2a25b2d32816b1f904f180b159bce1a47303552d/src/libproc/proc_pid.rs#L304), `arg` 1), `kproc_info` ([`proc_pid.rs` L649](https://github.com/andrewdavidmackenzie/libproc-rs/blob/2a25b2d32816b1f904f180b159bce1a47303552d/src/libproc/proc_pid.rs#L649)), listing by group, terminal or parent, and `pids_by_type_and_path` ([`processes.rs` L176–184](https://github.com/andrewdavidmackenzie/libproc-rs/blob/2a25b2d32816b1f904f180b159bce1a47303552d/src/processes.rs#L176-L184)). **Working directory: always an error on macOS** ([`proc_pid.rs` L670–672](https://github.com/andrewdavidmackenzie/libproc-rs/blob/2a25b2d32816b1f904f180b159bce1a47303552d/src/libproc/proc_pid.rs#L670-L672)). No command line. Errors are strings. Also `pids_by_type_and_path` returns an error, not an empty list, when nothing matches [M]. Its build script runs `bindgen` ([`build.rs` L24–48](https://github.com/andrewdavidmackenzie/libproc-rs/blob/2a25b2d32816b1f904f180b159bce1a47303552d/build.rs#L24-L48)), so building needs libclang and the SDK headers |
| [`sysinfo`](https://crates.io/crates/sysinfo) | 0.40.5, 2026-11-30 | MIT | very active | command line, folder, launch path, name, session. Its name is the last part of the launch path, so a symlinked Claude **is** `claude` [M]. After an `exec` in the same process a kept `System` still gives the old name, with the new path and arguments [M]. Can report an environment variable as an argument ([above](#command-line)). No zombies, no holders of a terminal. Asking for one process still lists every pid ([`system.rs` L250–307](https://github.com/GuillaumeGomez/sysinfo/blob/e416a0ee7009dee5d6f67f77c2ae4eda21c0a1b0/src/unix/apple/system.rs#L250-L307)). `default-features = false, features = ["system"]` is enough |
| [`proc_pidinfo`](https://crates.io/crates/proc_pidinfo) | 0.1.4, 2025-06-03 | MIT OR Apache-2.0 | small, quiet | `BSDInfo`, descriptor lists and each descriptor's device and path, which is what finds a terminal's holders. No folder, no command line, no zombies |
| [`darwin-libproc`](https://crates.io/crates/darwin-libproc) | 0.2.0, 2020-06-17 | Apache-2.0 OR MIT | **unmaintained**: last push 2023-10-16 | the only small safe crate with the folder of another process ([`pid_cwd.rs`](https://docs.rs/crate/darwin-libproc/0.2.0/source/src/pid_cwd.rs)); also name, path and pid lists |
| [`gethostname`](https://crates.io/crates/gethostname) | 1.1.0, 2025-10-14 | Apache-2.0 | active | the hostname; already in `Cargo.lock` |
| [`psutil`](https://crates.io/crates/psutil) | 5.4.1, 2026-12-26 | MIT | repository archived | **panics**: the macOS functions are `todo!()` ([`process.rs` L84–131](https://github.com/borntyping/rust-psutil/blob/ab2a4dce48157137308940b70ff0e936bf9a78fa/src/process/sys/macos/process.rs#L84-L131)) |
| [`libc`](https://crates.io/crates/libc) | 0.2.192, 2026-12-20 | MIT OR Apache-2.0 | active | nothing safe: it declares the functions and structs, every call is `unsafe` |

- **No safe crate covers everything.** Command line and folder come from `sysinfo`; zombies, a terminal's holders and the replaced executable come from `libproc` or `proc_pidinfo`; session and foreground group from `nix` and `portable-pty`, which the workspace already has.
- **`forbid(unsafe_code)` is per crate, not per workspace.** A crate opts in with `[lints] workspace = true`. One small crate of our own that declares the four calls through `libc` is therefore possible, and is how WezTerm ([`macos.rs`](https://github.com/wezterm/wezterm/blob/5bd1a6af071cb65279e1bd0bd2aa2b455adb0050/procinfo/src/macos.rs)) and Alacritty ([`macos.rs`](https://github.com/alacritty/alacritty/blob/407c3980a89f5e938d0bc3facfa2222fe0af2a79/alacritty_terminal/src/tty/unix/macos.rs)) do it. Whether to allow that is the decision this document feeds.
- **`libproc` can be extended without `unsafe`.** Its `PIDInfo` trait is public and safe ([`proc_pid.rs` L60–66](https://github.com/andrewdavidmackenzie/libproc-rs/blob/2a25b2d32816b1f904f180b159bce1a47303552d/src/libproc/proc_pid.rs#L60-L66)), so a `#[repr(C)]` copy of `proc_vnodepathinfo` with an `impl PIDInfo` reads the folder from a crate that forbids `unsafe`. It worked for the folder and for the running executable [M]. A wrong layout would be undefined behaviour that the lint doesn't catch.

## How other terminals do it

| Program | Folder | Foreground program | Notes |
|---|---|---|---|
| WezTerm | OSC 7, else `PROC_PIDVNODEPATHINFO` of the foreground leader ([`macos.rs` L21–50](https://github.com/wezterm/wezterm/blob/5bd1a6af071cb65279e1bd0bd2aa2b455adb0050/procinfo/src/macos.rs#L21-L50)) | `tcgetpgrp`, then `proc_pidpath` ([`localpane.rs` L542–550](https://github.com/wezterm/wezterm/blob/5bd1a6af071cb65279e1bd0bd2aa2b455adb0050/mux/src/localpane.rs#L542-L550)); arguments from `KERN_PROCARGS2` ([`macos.rs` L133–159](https://github.com/wezterm/wezterm/blob/5bd1a6af071cb65279e1bd0bd2aa2b455adb0050/procinfo/src/macos.rs#L133-L159)) | caches the answer for 300 ms, because "it can take 700us to tcgetpgrp" ([`localpane.rs` L61–69](https://github.com/wezterm/wezterm/blob/5bd1a6af071cb65279e1bd0bd2aa2b455adb0050/mux/src/localpane.rs#L61-L69)) |
| tmux | `PROC_PIDVNODEPATHINFO` of the foreground leader, else of the session leader ([`osdep-darwin.c` L38–96](https://github.com/tmux/tmux/blob/0731f0dc0d71e412716c5e01c919610456bbb5b5/osdep-darwin.c#L38-L96)) | `tcgetpgrp`, then `PROC_PIDT_SHORTBSDINFO`'s `pbsi_comm` (same file) | this is where users see Claude Code named after its version |
| Alacritty | `PROC_PIDVNODEPATHINFO` ([`macos.rs` L54–69](https://github.com/alacritty/alacritty/blob/407c3980a89f5e938d0bc3facfa2222fe0af2a79/alacritty_terminal/src/tty/unix/macos.rs#L54-L69)) | `tcgetpgrp`, else the shell ([`mod.rs` L460–486](https://github.com/alacritty/alacritty/blob/407c3980a89f5e938d0bc3facfa2222fe0af2a79/alacritty_terminal/src/tty/unix/mod.rs#L460-L486)) | starts the shell through setuid `/usr/bin/login` ([`mod.rs` L171–197](https://github.com/alacritty/alacritty/blob/407c3980a89f5e938d0bc3facfa2222fe0af2a79/alacritty_terminal/src/tty/unix/mod.rs#L171-L197)), so its direct child is root's |
| Zellij | `sysinfo` 0.39 | `tcgetpgrp`, then `sysinfo`'s command line ([`os_input_output.rs` L595–720](https://github.com/zellij-org/zellij/blob/f9f665b2fd9246c91a6071ac755ba2aca4de28fe/zellij-server/src/os_input_output.rs#L595-L720)) | keeps it off the screen thread, as `sysinfo` scans the process list |
| kitty | `PROC_PIDVNODEPATHINFO` | `KERN_PROCARGS2` ([`macos_process_info.c` L135–175](https://github.com/kovidgoyal/kitty/blob/d15812d5c92e6078e03ba8f39602e783b53c6992/kitty/macos_process_info.c#L135-L175)) | |

All of them rest on the calls measured above, directly or through `sysinfo`.

## Which shells report their folder with OSC 7

| Shell | Out of the box on macOS | In an agentdeck pane, with no setup |
|---|---|---|
| zsh, the default | Only when `TERM_PROGRAM=Apple_Terminal`. `/etc/zshrc` sources `/etc/zshrc_$TERM_PROGRAM` ([`zshrc` L73–74](https://github.com/apple-oss-distributions/zsh/blob/zsh-118/zshrc#L73-L74)), and Apple ships that file for its own Terminal alone; it sends `file://$HOST$PWD` at each prompt [M] | **Nothing** [M] |
| bash 3.2 | The same with `/etc/bashrc_$TERM_PROGRAM` ([`bashrc` L10](https://github.com/apple-oss-distributions/bash/blob/bash-144/bashrc#L10)), and only as a login shell, since `/etc/profile` is what reads `/etc/bashrc` ([`profile` L7–9](https://github.com/apple-oss-distributions/bash/blob/bash-144/profile#L7-L9)) [M] | **Nothing** [M] |
| sh | Never [M] | Nothing [M] |
| fish, not shipped with macOS | **Always**, on each change of folder and each prompt, unless `TERM=dumb` ([`__fish_config_interactive.fish` L146–175](https://github.com/fish-shell/fish-shell/blob/f3a384229114c3802675fef4cdfe99013ddece04/share/functions/__fish_config_interactive.fish#L146-L175)) [D] | Reports [D; not run on a Mac] |

- "In an agentdeck pane" means the environment `terminal/env.rs` builds: no `TERM_PROGRAM`. Tried as `zsh -i`, `-zsh`, `bash -i`, `-bash` and `sh -i`.
- So on a stock Mac OSC 7 alone would leave a pane's folder where it started. The working directory has to come from `PROC_PIDVNODEPATHINFO`.
- Apple's two files are not in its open-source repositories; they were read on the runner. They also save and restore shell sessions, which setting `TERM_PROGRAM=Apple_Terminal` would switch on too.

## Still open: needs the MacBook

Each is a short test on the machine agentdeck will run on.

1. **What the real Claude Code and Codex look like.** Start each in a terminal and, from another, run `ps -axo pid,ucomm,command | grep -iE 'claude|codex|[0-9]+\.[0-9]+\.[0-9]+'`. `ucomm` is the kernel's name ([`ps`'s source](https://github.com/apple-oss-distributions/adv_cmds/blob/main/ps/print.c#L415-L423)), `command` the arguments. It settles whether they overwrite their own arguments, and so whether `--resume <id>` can be read. By how they are installed: native, `2.1.352`-like (reported by users); Homebrew casks, `claude` and `codex`, since the cask links a file of that name [I]; npm's Codex, `node` [I]; npm's Claude Code, `claude.exe`, the name of the file its `claude` link points to [I].
2. **The same measurements with System Integrity Protection on.** Check out commit `5dd104f` and follow the steps of its workflow file (it needs Python 3.11 or newer, and opens no window). Expected to differ: the environment of `/bin/zsh` and other Apple programs is no longer readable. Everything else should match, as tmux, WezTerm, Alacritty and kitty make the same calls on ordinary Macs.
3. **fish**: `fish -c 'true'` isn't enough, it must be interactive. Start it in a pane, `cd /tmp`, and see whether the pane's folder follows.
4. **A hostname that changes**: note `hostname`, join another network, run it again. If it differs, agentdeck's cached name rejects the reports of shells started since.
5. **The MacBook's macOS version.** Everything here is macOS 26. If the MacBook runs a newer one, item 2 covers it.

## Questions this raises

- **How does agentdeck recognise an agent on macOS?** The kernel's name doesn't work for a native Claude. The launch path and `argv[0]` do.
- **What ends the programs a pane leaves behind?** `hang_up`'s trigger, a terminal still open 1 s after the exit, doesn't happen.
- **How does the client learn the daemon's file was replaced?** By inode, but from which side: the client asking the kernel, or the daemon writing its own inode to `daemon.json` (which changes that file's format)?
- **Which form of a folder does agentdeck store**, physical or as typed, now that OSC 7 and the kernel can disagree (`/tmp` and `/private/tmp`)?
- **Two or three crates, or one small crate of our own that may use `unsafe`?** See [Crates](#crates).
- `spec.md` §2 and §6 describe the Linux mechanisms and say that on macOS only OSC 7 moves a pane. Both need rewording.
- Integration tests read `/proc/<pid>/environ`, `/proc/<pid>/task` and `/proc/sys/kernel/random/uuid`. They need a macOS way or a Linux-only mark.

## How it was measured

A throwaway C program, a Rust program with `#![forbid(unsafe_code)]` for the crates, and a Python script to set the scenes, run by a workflow on this branch. They were removed once the results were in, and stay readable in the history:

- Sources: [`research-probe/` at `5dd104f`](https://github.com/bRRRITSCOLD/agentdeck/tree/5dd104f142208cbc65ab2a42e0b6fc9ff24cd458/research-probe) and [the workflow](https://github.com/bRRRITSCOLD/agentdeck/blob/5dd104f142208cbc65ab2a42e0b6fc9ff24cd458/.github/workflows/research-macos-processes.yml).
- Runs, whose logs GitHub deletes after a while: [first](https://github.com/bRRRITSCOLD/agentdeck/actions/runs/52161564632), C only, as the Rust program didn't compile; [second](https://github.com/bRRRITSCOLD/agentdeck/actions/runs/52167710715); [third](https://github.com/bRRRITSCOLD/agentdeck/actions/runs/52168712923), which adds the untouched executable and the crates' lists.
- Costs are of single calls in a tight loop on an idle virtual machine: good for comparing calls with each other, not a promise for a loaded laptop.
- The Linux comparisons marked [M] come from the same Python script, or from one-line checks, on Linux 7.0.
