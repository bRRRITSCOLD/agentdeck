//! `agentdeck_client::github`: checking the GitHub sign-in again, as Settings does when it
//! opens and on Check again, against a real daemon with httpmock as GitHub and the stub `gh`.
//! The GUI's fake API answers the same way (spec §12).

use agentdeck_client::github::recheck;
use agentdeck_client::types::TokenSource;
use httpmock::MockServer;

use crate::support::github::{mock_viewer, set_gh_token};
use crate::support::{TestDaemon, set_daemon_env};

const TOKEN: &str = "gho_test";

mod recheck {
    use super::*;

    #[tokio::test]
    async fn should_answer_with_the_sign_in_as_github_says_it_is_now() {
        let github = MockServer::start_async().await;
        mock_viewer(&github, TOKEN, "octocat", Some("repo"));
        let dirs = tempfile::tempdir().expect("a temp dir");
        set_daemon_env(dirs.path(), &[("AGENTDECK_KEYRING", "memory")]);
        let daemon = TestDaemon::start_with_github(dirs, &github.url("/graphql")).await;
        set_gh_token(daemon.root(), Some(TOKEN));

        let auth = recheck(&daemon.client).await.expect("rechecked");

        let auth = auth.expect("a daemon with the route");
        assert_eq!(auth.source, TokenSource::Gh);
        assert_eq!(auth.login.as_deref(), Some("octocat"));
    }

    #[tokio::test]
    async fn should_answer_none_from_a_daemon_older_than_the_route() {
        let daemon = TestDaemon::start().await;
        // Under a prefix, every route the client knows is one the daemon lacks.
        let older = agentdeck_client::authenticated(
            &format!("{}/later", daemon.base_url()),
            &daemon.info.token,
        )
        .expect("a client");

        let auth = recheck(&older).await.expect("no failure");

        assert_eq!(auth, None);
    }

    #[tokio::test]
    async fn should_fail_with_the_daemons_words_when_it_refuses_the_token() {
        let daemon = TestDaemon::start().await;
        let stranger =
            agentdeck_client::authenticated(&daemon.base_url(), "not-the-token").expect("a client");

        let err = recheck(&stranger).await.expect_err("a refusal");

        assert_eq!(err.code.as_deref(), Some("unauthorized"));
    }
}
