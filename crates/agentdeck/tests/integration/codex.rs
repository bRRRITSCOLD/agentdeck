//! `agentdeck codex allow-send` (spec §10, §14).

use std::ffi::OsString;
use std::path::PathBuf;

use crate::support::pty::run_answering;
use crate::support::{TestEnv, text};

const LINE: &str = "prefix_rule(pattern = [\"agentdeck\", \"send\"], decision = \"allow\")";

/// Where the rule goes in `env`'s `$HOME`.
fn rules_file(env: &TestEnv) -> PathBuf {
    env.root().join("home/.codex/rules/agentdeck.rules")
}

mod allow_send {
    use super::*;

    #[test]
    fn should_show_the_rule_and_add_it_on_y() {
        let env = TestEnv::new();
        let file = rules_file(&env);

        let run = run_answering(&env, &["codex", "allow-send"], "[y/N]", "y");

        assert!(run.success, "{}", run.output);
        let shown = run.output.replace('\r', "");
        assert!(
            shown.contains(&format!("{}:\n  {LINE}\n", file.display())),
            "{shown}"
        );
        assert!(
            shown.contains(&format!("added the rule to {}", file.display())),
            "{shown}"
        );
        assert_eq!(std::fs::read_to_string(&file).unwrap(), format!("{LINE}\n"));
        assert_eq!(
            env.ok(&["codex", "allow-send"]),
            "Codex already posts without asking\n"
        );
    }

    #[test]
    fn should_change_nothing_on_any_answer_but_y() {
        let env = TestEnv::new();

        let run = run_answering(&env, &["codex", "allow-send"], "[y/N]", "");

        assert!(run.success, "{}", run.output);
        assert!(run.output.contains("Changed nothing"), "{}", run.output);
        assert!(!rules_file(&env).exists());
    }

    #[test]
    fn should_need_yes_without_a_terminal() {
        let env = TestEnv::new();

        let refused = env.run(&["codex", "allow-send"]);
        assert!(!refused.success);
        assert!(refused.stderr.contains("--yes"), "{}", refused.stderr);
        assert!(!rules_file(&env).exists());

        let added = env.json(&["codex", "allow-send", "--yes"]);
        assert_eq!(added["added"], true);
        assert!(rules_file(&env).is_file());
    }

    #[test]
    fn should_refuse_an_agent() {
        let env = TestEnv::new();
        env.workspace("web");
        let pane = env.json(&["agent", "new", "--ws", "web"]);

        let refused = env.run_with(
            &["codex", "allow-send", "--yes"],
            &[("AGENTDECK_PANE", &OsString::from(text(&pane, "id")))],
        );

        assert!(!refused.success);
        assert_eq!(
            refused.stderr,
            "agentdeck: only the user can let Codex post without asking\n"
        );
        assert!(!rules_file(&env).exists());
    }
}
