//! `agentdeck_client::channels`: what the GUI's channel and agent panels do, against a real
//! daemon with the stub agents.

use agentdeck_client::channels::{leave, post, posts, send_to_agent};
use agentdeck_client::types::{Channel, NewChannel, NewMember};
use agentdeck_client::{ApiError, Client};
use agentdeck_core::{Agent, AgentState, ChannelId, ChannelRole, PaneId, WorkspaceId};

use crate::support::TestDaemon;
use crate::support::agents::typed;
use crate::support::terminal::{Place, eventually, in_state, sh};

/// `#review` in `workspace`, with the agent in `pane`.
async fn review(client: &Client, workspace: WorkspaceId, pane: PaneId) -> Channel {
    let role = ChannelRole::Member;
    let body = NewChannel {
        name: "review".into(),
        members: vec![NewMember { pane, role }],
    };
    let made = client.channel_create().id(workspace).body(body).send();
    made.await.expect("make a channel").into_inner()
}

/// An idle stub Claude Code.
async fn idle(daemon: &TestDaemon, place: &Place) -> PaneId {
    let pane = place.launch(&daemon.client, Agent::Claude).await.id;
    in_state(&daemon.client, pane, AgentState::Idle).await;
    pane
}

fn code(refused: Result<(), ApiError>) -> Option<String> {
    refused.expect_err("a refusal").code
}

mod post {
    use super::*;

    #[tokio::test]
    async fn should_reach_a_member_as_the_users() {
        let daemon = TestDaemon::start().await;
        let place = Place::new(&daemon).await;
        let pane = idle(&daemon, &place).await;
        let channel = review(&daemon.client, place.workspace.id, pane).await;

        post(&daemon.client, channel.id, "Two\nlines".into())
            .await
            .expect("post");

        eventually("the post is typed", || async {
            (typed(&daemon, pane).starts_with("#review (user): Two\nlines\n(")).then_some(())
        })
        .await;
    }

    #[tokio::test]
    async fn should_say_why_it_was_refused() {
        let daemon = TestDaemon::start().await;

        let gone: ChannelId = "00000000-0000-7000-8000-000000000001".parse().unwrap();
        let refused = post(&daemon.client, gone, "hello".into()).await;

        assert_eq!(code(refused).as_deref(), Some("not_found"));
    }
}

mod posts {
    use super::*;

    #[tokio::test]
    async fn should_page_back_from_the_newest() {
        let daemon = TestDaemon::start().await;
        let client = &daemon.client;
        let place = Place::new(&daemon).await;
        let pane = place.launch(client, Agent::Claude).await.id;
        let channel = review(client, place.workspace.id, pane).await.id;
        for n in 1..=5 {
            post(client, channel, format!("post {n}"))
                .await
                .expect("post");
        }

        let newest = posts(client, channel, None, 2).await.expect("the newest");
        let before = posts(client, channel, Some(newest[0].id), 2).await;
        let before = before.expect("the ones before");

        let texts = |page: &[agentdeck_client::types::Message]| -> Vec<String> {
            page.iter().map(|post| post.text.clone()).collect()
        };
        assert_eq!(texts(&newest), ["post 4", "post 5"]);
        assert_eq!(texts(&before), ["post 2", "post 3"]);
    }
}

mod leave {
    use super::*;

    #[tokio::test]
    async fn should_take_the_agent_out() {
        let daemon = TestDaemon::start().await;
        let client = &daemon.client;
        let place = Place::new(&daemon).await;
        let pane = place.launch(client, Agent::Claude).await.id;
        let channel = review(client, place.workspace.id, pane).await.id;

        leave(client, channel, pane).await.expect("leave");

        let left = client.channel_get().id(channel).send().await;
        assert!(left.expect("read the channel").members.is_empty());
        let again = leave(client, channel, pane).await;
        assert_eq!(code(again).as_deref(), Some("not_found"));
    }
}

mod send_to_agent {
    use super::*;

    #[tokio::test]
    async fn should_submit_the_text_to_an_idle_agent() {
        let daemon = TestDaemon::start().await;
        let place = Place::new(&daemon).await;
        let pane = idle(&daemon, &place).await;

        send_to_agent(&daemon.client, pane, "Run the tests".into())
            .await
            .expect("send");

        eventually("the text is submitted", || async {
            (typed(&daemon, pane) == "Run the tests\n").then_some(())
        })
        .await;
    }

    #[tokio::test]
    async fn should_say_a_pane_has_exited() {
        let daemon = TestDaemon::start().await;
        let place = Place::new(&daemon).await;
        let pane = place.spawn(&daemon.client, &sh("exit 0")).await.id;
        in_state(&daemon.client, pane, AgentState::Exited).await;

        let refused = send_to_agent(&daemon.client, pane, "hello".into()).await;

        assert_eq!(code(refused).as_deref(), Some("exited"));
    }
}
