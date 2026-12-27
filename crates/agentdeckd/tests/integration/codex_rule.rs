//! The rule that lets Codex post without asking: `/v1/codex/rule` (spec §14).

use std::path::PathBuf;

use agentdeck_client::ApiError;
use agentdeck_core::ws::{Entity, ServerMessage};

use crate::support::ws::Ws;
use crate::support::{TestDaemon, set_daemon_env};

/// The rule as Codex reads it.
const LINE: &str = "prefix_rule(pattern = [\"agentdeck\", \"send\"], decision = \"allow\")";

/// Where agentdeck adds it, in the daemon's `$HOME`.
fn rules_file(daemon: &TestDaemon) -> PathBuf {
    daemon.home().join(".codex/rules/agentdeck.rules")
}

mod adding {
    use super::*;

    #[tokio::test]
    async fn should_add_it_once_and_tell_every_client() {
        let daemon = TestDaemon::start().await;
        let file = rules_file(&daemon);
        let before = agentdeck_client::codex::rule(&daemon.client).await;
        let before = before.unwrap().expect("this daemon has the route");
        assert_eq!((before.line.as_str(), before.added), (LINE, false));
        assert_eq!(before.path, file.display().to_string());
        assert!(!file.exists(), "reading adds nothing");
        let mut ws = Ws::connect(&daemon).await;

        for _ in 0..2 {
            let added = daemon.client.codex_rule_put().send().await.unwrap();
            assert!(added.added);
        }

        assert_eq!(std::fs::read_to_string(&file).unwrap(), format!("{LINE}\n"));
        ws.expect(ServerMessage::Changed {
            entity: Entity::CodexRule,
            id: "rule".into(),
        })
        .await;
        let after = daemon.client.codex_rule_get().send().await.unwrap();
        assert!(after.added);
    }

    #[tokio::test]
    async fn should_follow_codex_home() {
        let dirs = tempfile::tempdir().expect("a temp dir");
        let home = dirs.path().join("codex");
        set_daemon_env(dirs.path(), &[("CODEX_HOME", home.to_str().unwrap())]);
        let daemon = TestDaemon::start_in(dirs).await;

        daemon.client.codex_rule_put().send().await.unwrap();

        assert!(home.join("rules/agentdeck.rules").is_file());
        assert!(!rules_file(&daemon).exists());
    }

    #[tokio::test]
    async fn should_say_why_it_cant_500() {
        let daemon = TestDaemon::start().await;
        std::fs::write(daemon.home().join(".codex"), "not a folder").unwrap();

        let err = daemon.client.codex_rule_put().send().await.unwrap_err();

        let err = ApiError::from(err);
        assert_eq!(err.code.as_deref(), Some("codex_rule"));
        let file = rules_file(&daemon).display().to_string();
        assert!(
            err.message.starts_with(&format!("couldn't write {file}: ")),
            "{}",
            err.message
        );
    }
}
