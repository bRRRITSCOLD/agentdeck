//! The rule that lets Codex post (spec §14, What an agent is told). Codex's sandbox can't
//! connect to the daemon, so without it Codex asks the user before each `agentdeck send`, and
//! `codex exec`, which can't ask, fails.
//!
//! Codex reads every `*.rules` file in `$CODEX_HOME/rules` as it starts. agentdeck writes only
//! [`FILE`] there, only when the user asks, and only ever adds its one line to it.

use std::fs::OpenOptions;
use std::io::{self, Write as _};
use std::path::{Path, PathBuf};

use crate::model::CodexRule;

/// The rule: `agentdeck send` runs outside the sandbox without asking, and nothing else does.
pub const LINE: &str = r#"prefix_rule(pattern = ["agentdeck", "send"], decision = "allow")"#;

/// The file agentdeck adds [`LINE`] to.
pub const FILE: &str = "agentdeck.rules";

/// The dir under Codex's `home` it reads its rules from.
fn rules_dir(home: &Path) -> PathBuf {
    home.join("rules")
}

/// Whether the rules under Codex's `home` hold [`LINE`], in agentdeck's file or another. A file
/// that can't be read holds none.
pub fn read(home: &Path) -> CodexRule {
    let dir = rules_dir(home);
    let files = std::fs::read_dir(&dir).into_iter().flatten().flatten();
    let added = files
        .map(|file| file.path())
        .filter(|path| path.extension().is_some_and(|ext| ext == "rules"))
        .any(|path| std::fs::read_to_string(path).is_ok_and(|text| holds(&text)));
    CodexRule {
        path: dir.join(FILE).display().to_string(),
        line: LINE.to_owned(),
        added,
    }
}

/// Adds [`LINE`] to [`FILE`] under Codex's `home`, after whatever the file holds, unless a rules
/// file there has it already.
pub fn add(home: &Path) -> io::Result<CodexRule> {
    let rule = read(home);
    if rule.added {
        return Ok(rule);
    }
    let dir = rules_dir(home);
    std::fs::create_dir_all(&dir)?;
    let path = dir.join(FILE);
    let mid_line = std::fs::read(&path).is_ok_and(|text| text.last().is_some_and(|b| *b != b'\n'));
    let before = if mid_line { "\n" } else { "" };
    let mut file = OpenOptions::new().append(true).create(true).open(&path)?;
    file.write_all(format!("{before}{LINE}\n").as_bytes())?;
    Ok(CodexRule {
        added: true,
        ..rule
    })
}

/// Whether a line of `text` is [`LINE`], however it is spaced.
fn holds(text: &str) -> bool {
    let bare = |line: &str| line.split_whitespace().collect::<String>();
    let wanted = bare(LINE);
    text.lines().any(|line| bare(line) == wanted)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A Codex home whose rules dir holds `files`: each one's name and text.
    fn home(files: &[(&str, &str)]) -> tempfile::TempDir {
        let home = tempfile::tempdir().unwrap();
        std::fs::create_dir(home.path().join("rules")).unwrap();
        for (name, text) in files {
            std::fs::write(home.path().join("rules").join(name), text).unwrap();
        }
        home
    }

    fn text(home: &tempfile::TempDir) -> String {
        std::fs::read_to_string(home.path().join("rules").join(FILE)).unwrap()
    }

    mod read {
        use super::*;

        #[test]
        fn should_say_where_the_rule_goes_and_that_it_isnt_there() {
            let home = tempfile::tempdir().unwrap();

            let rule = read(home.path());

            assert_eq!(rule.line, LINE);
            assert!(rule.path.ends_with("/rules/agentdeck.rules"));
            assert!(!rule.added);
            assert!(!home.path().join("rules").exists(), "reading makes nothing");
        }

        #[test]
        fn should_find_it_in_any_rules_file_however_it_is_spaced() {
            let spaced = "prefix_rule(pattern=[\"agentdeck\",\"send\"],  decision=\"allow\")";
            for name in [FILE, "default.rules"] {
                let home = home(&[(name, &format!("# mine\n{spaced}\n"))]);

                assert!(read(home.path()).added, "{name}");
            }
        }

        #[test]
        fn should_not_take_another_rule_or_another_kind_of_file_for_it() {
            let ask = LINE.replace("allow", "prompt");
            let wider = LINE.replace(", \"send\"", "");
            let commented = format!("# {LINE}");
            for (name, line) in [
                (FILE, ask.as_str()),
                (FILE, &wider),
                (FILE, &commented),
                ("agentdeck.rules.bak", LINE),
            ] {
                assert!(!read(home(&[(name, line)]).path()).added, "{name}: {line}");
            }
        }
    }

    mod add {
        use super::*;

        #[test]
        fn should_make_the_file_and_the_folders_it_needs() {
            let home = tempfile::tempdir().unwrap();
            let codex = home.path().join(".codex");

            let rule = add(&codex).unwrap();

            assert!(rule.added);
            assert_eq!(
                std::fs::read_to_string(&rule.path).unwrap(),
                format!("{LINE}\n")
            );
            assert!(read(&codex).added);
        }

        #[test]
        fn should_keep_what_the_file_holds() {
            for (held, then) in [("# mine\n", "# mine\n"), ("# mine", "# mine\n")] {
                let home = home(&[(FILE, held)]);

                add(home.path()).unwrap();

                assert_eq!(text(&home), format!("{then}{LINE}\n"));
            }
        }

        #[test]
        fn should_write_nothing_once_it_is_there() {
            let home = home(&[("default.rules", LINE)]);

            assert!(add(home.path()).unwrap().added);

            assert!(!home.path().join("rules").join(FILE).exists());
        }

        #[test]
        fn should_fail_when_the_rules_folder_cant_be_made() {
            let home = tempfile::tempdir().unwrap();
            std::fs::write(home.path().join("rules"), "not a folder").unwrap();

            assert!(add(home.path()).is_err());
        }
    }
}
