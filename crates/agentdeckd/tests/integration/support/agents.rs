//! Stub `claude` and `codex` CLIs on the daemon's `PATH`, ahead of any real one, so no test
//! ever runs a real agent. Each records what it was launched with (its argv), the folder it
//! started in and what is typed into it under `<root>/agents/<pane id>/`.

use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};

use agentdeck_core::PaneId;

use super::TestDaemon;

/// Records its folder and argv; then sets the idle title and reads what is typed as
/// [`READ_LIKE_A_TUI`] does. It stays in the foreground (no `exec`), so the pane's foreground
/// process is `claude` and the claude rules apply.
///
/// When its folder holds a file named `lost-session`, a resume (`--resume <id>`) prints what
/// Claude Code prints for a session it can't find and exits 1 at once; with a file named
/// `broken`, every start does. Unless resuming, it writes a session file as Claude Code
/// does, `$CLAUDE_CONFIG_DIR/projects/<folder, each character but letters and digits a ->/
/// <id>.jsonl` (default `$HOME/.claude`), for its `--session-id` or a new id, which it records
/// in `claude-session`.
const STUB_CLAUDE: &str = r#"#!/bin/sh
log="$(dirname "$0")/../agents/$AGENTDECK_PANE"
mkdir -p "$log"
pwd >> "$log/cwd"
tty > "$log/tty"
{ for arg in "$@"; do printf '%s\0' "$arg"; done; printf '\036'; } >> "$log/argv"
session=; chosen=; previous=
for arg in "$@"; do
  [ "$previous" = --resume ] && session=$arg
  [ "$previous" = --session-id ] && chosen=$arg
  previous=$arg
done
if [ -e broken ] || { [ -n "$session" ] && [ -e lost-session ]; }; then
  printf 'No conversation found with session ID: %s\r\n' "$session"
  exit 1
fi
if [ -z "$session" ]; then
  id=${chosen:-$(cat /proc/sys/kernel/random/uuid 2>/dev/null || uuidgen | tr A-Z a-z)}
  project="${CLAUDE_CONFIG_DIR:-$HOME/.claude}/projects/$(pwd -P | sed 's/[^A-Za-z0-9]/-/g')"
  mkdir -p "$project"
  : > "$project/$id.jsonl"
  printf '%s' "$id" > "$log/claude-session"
fi
stty raw -echo
printf '\033[?2004h\033]0;\342\234\263 Claude Code\007> '
"#;

/// Records its folder and argv; unless resuming (a `resume` argument), writes a
/// session file as Codex does, under `$CODEX_HOME/sessions` (default `$HOME/.codex/sessions`),
/// its first line the `session_meta` recording its folder, and records the id in `session`;
/// then reads what is typed as [`READ_LIKE_A_TUI`] does. A resume first redraws the session's
/// history for a second, then sends OSC 7501 `idle` at its prompt, as codex-cli 0.177.4 does.
///
/// When its folder holds a file named `lost-session`, a resume (`resume <id>`) does what
/// codex-cli 0.169.0 does for a session it can't find (#262): prints its error, after its
/// TUI's first frame, and exits 1 within a second, rather than showing it in a TUI that stays.
const STUB_CODEX: &str = r#"#!/bin/sh
log="$(dirname "$0")/../agents/$AGENTDECK_PANE"
mkdir -p "$log"
pwd >> "$log/cwd"
tty > "$log/tty"
{ for arg in "$@"; do printf '%s\0' "$arg"; done; printf '\036'; } >> "$log/argv"
resuming=; session=; previous=
for arg in "$@"; do
  [ "$arg" = resume ] && resuming=1
  [ "$previous" = resume ] && session=$arg
  previous=$arg
done
if [ -n "$session" ] && [ -e lost-session ]; then
  printf '>_ OpenAI Codex\r\nResuming session\342\200\246\r\n'
  printf 'ERROR: No saved session found with ID %s. Run `codex resume` without an ID to choose from existing sessions.\r\n' "$session"
  exit 1
fi
if [ -z "$resuming" ]; then
  id=$(cat /proc/sys/kernel/random/uuid 2>/dev/null || uuidgen | tr A-Z a-z)
  dir="${CODEX_HOME:-$HOME/.codex}/sessions/2026/11/11"
  mkdir -p "$dir"
  printf '{"type":"session_meta","payload":{"id":"%s","cwd":"%s"}}\n' "$id" "$(pwd -P)" \
    > "$dir/rollout-2026-11-11T09-00-00-$id.jsonl"
  printf '%s' "$id" > "$log/session"
fi
if [ -n "$resuming" ]; then
  for line in 1 2 3 4 5; do printf 'history %s\r\n' "$line"; sleep 0.2; done
fi
stty raw -echo
printf '\033[?2004h\033]0;codex\007'
[ -n "$resuming" ] && printf '\033]7501;state=idle:app=codex\007'
"#;

/// The end of both stubs: reads what is typed as Claude Code's and Codex's TUIs do. Each stub
/// turns raw mode and bracketed paste on before its idle title, so nothing reaches it
/// earlier, cooked. A read that is a lone CR is Enter: it submits the prompt, appending it and
/// a newline to `stdin` in one write, so a test never reads half of it. Any other read, CRs
/// included, is a paste: it goes into the prompt, less the paste's brackets, and submits
/// nothing, so text typed with its Enter in one write
/// is never submitted (issue #184). A submitted `/exit` ends it as it ends Claude Code and
/// Codex, handing the terminal back cooked, so a shell it was started from carries on (#183).
/// Its twin is in `agentdeck/tests/integration/support`.
const READ_LIKE_A_TUI: &str = r#"
: > "$log/prompt"
while dd bs=65536 count=1 of="$log/read" 2>/dev/null && [ -s "$log/read" ]; do
  if [ "$(od -An -tx1 "$log/read" | tr -d ' \n')" = 0d ]; then
    [ "$(cat "$log/prompt")" = /exit ] && break
    echo >> "$log/prompt"
    cat "$log/prompt" >> "$log/stdin"
    : > "$log/prompt"
  else
    sed 's/\x1b\[20[01]~//g' "$log/read" >> "$log/prompt"
  fi
done
stty sane 2>/dev/null
printf '\033[?2004l\033]0;\007' 2>/dev/null
"#;

/// Writes the stub agents into `bin`, the dir the stub `gh` is in.
pub fn install(bin: &Path) {
    for (name, script) in [("claude", STUB_CLAUDE), ("codex", STUB_CODEX)] {
        let path = bin.join(name);
        std::fs::write(&path, format!("{script}{READ_LIKE_A_TUI}")).expect("writing a stub agent");
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755))
            .expect("making a stub agent executable");
    }
}

fn log(daemon: &TestDaemon, pane: PaneId) -> PathBuf {
    daemon.root().join("agents").join(pane.to_string())
}

/// The flag Claude Code is told about channels with, and what follows it.
const BRIEF_FLAG: &str = "--append-system-prompt";

/// Every argv the pane's stub agent was started with, oldest first: the program's name is left
/// out, and so is what it was told about channels, which [`briefs`] gives.
pub fn launches(daemon: &TestDaemon, pane: PaneId) -> Vec<Vec<String>> {
    let mut launches = whole_launches(daemon, pane);
    for argv in &mut launches {
        if let Some(at) = argv.iter().position(|arg| arg == BRIEF_FLAG) {
            argv.drain(at..at + 2);
        }
    }
    launches
}

/// What the pane's stub agent was told about channels at each launch, oldest first.
pub fn briefs(daemon: &TestDaemon, pane: PaneId) -> Vec<Option<String>> {
    (whole_launches(daemon, pane).into_iter())
        .map(|argv| argv.into_iter().skip_while(|arg| arg != BRIEF_FLAG).nth(1))
        .collect()
}

fn whole_launches(daemon: &TestDaemon, pane: PaneId) -> Vec<Vec<String>> {
    let bytes = std::fs::read(log(daemon, pane).join("argv")).unwrap_or_default();
    argv_records(&String::from_utf8(bytes).expect("UTF-8 argv"))
}

/// The complete records in a stub's argv file. Whatever follows the last `\036` is a launch
/// the stub is still writing, so it is left out until its terminator lands.
fn argv_records(text: &str) -> Vec<Vec<String>> {
    let complete = text.rfind('\u{1e}').map_or("", |end| &text[..=end]);
    complete
        .split_terminator('\u{1e}')
        .map(|record| record.split_terminator('\0').map(str::to_owned).collect())
        .collect()
}

/// The folder the pane's stub agent started in at each launch, oldest first. Each stub
/// records it before its argv, so it is there for every launch [`launches`] returns.
pub fn launch_folders(daemon: &TestDaemon, pane: PaneId) -> Vec<PathBuf> {
    let text = std::fs::read_to_string(log(daemon, pane).join("cwd")).unwrap_or_default();
    text.lines().map(PathBuf::from).collect()
}

/// Every prompt the pane's stub agent submitted, each ended by `\n`.
pub fn typed(daemon: &TestDaemon, pane: PaneId) -> String {
    std::fs::read_to_string(log(daemon, pane).join("stdin")).unwrap_or_default()
}

/// Prints `bytes` in the pane as if its stub agent had, once it has started: a title or a
/// program status puts it in another state.
pub fn print(daemon: &TestDaemon, pane: PaneId, bytes: &str) {
    let tty = std::fs::read_to_string(log(daemon, pane).join("tty")).expect("a started stub");
    std::fs::write(tty.trim_end(), bytes).expect("writing to the pane's terminal");
}

/// An argv as the stub agents record it, program name left out.
pub fn args(args: &[&str]) -> Vec<String> {
    args.iter().map(|arg| (*arg).to_owned()).collect()
}

/// The session id the pane's stub claude last wrote a session file for.
pub fn claude_session(daemon: &TestDaemon, pane: PaneId) -> Option<String> {
    std::fs::read_to_string(log(daemon, pane).join("claude-session")).ok()
}

/// The session id the pane's stub codex wrote a session file for.
pub fn codex_session(daemon: &TestDaemon, pane: PaneId) -> Option<String> {
    std::fs::read_to_string(log(daemon, pane).join("session")).ok()
}

mod tests {
    use super::*;

    mod argv_records {
        use super::*;

        #[test]
        fn should_leave_out_a_record_the_stub_is_still_writing() {
            assert_eq!(
                argv_records("a\0\u{1e}--session-id\0"),
                vec![vec!["a".to_owned()]]
            );
        }

        #[test]
        fn should_give_every_terminated_record_oldest_first() {
            assert_eq!(
                argv_records("a\0\u{1e}\u{1e}"),
                vec![vec!["a".to_owned()], Vec::new()]
            );
        }
    }
}
