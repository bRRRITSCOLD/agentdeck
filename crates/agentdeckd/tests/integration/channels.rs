//! Channels, their members and messages, and the names agents go by (spec §14), and which are
//! orchestrators (§16), with the stub agents: the rows, the events, and what is typed into each
//! member's pane.

use std::time::Duration;

use agentdeck_client::types::{
    Channel, ChannelPatch, ChannelsPatch, InputWhen, MemberRole, Message, NewChannel, NewMember,
    NewMessage, Pane, PaneInput, PanePatch, PaneRespawn, PaneRun, PostedMessage, SettingsPatch,
};
use agentdeck_client::{Client, Error, ResponseValue};
use agentdeck_core::ws::{ClientMessage, Entity, ServerMessage};
use agentdeck_core::{Agent, AgentState, ChannelId, ChannelRole, PaneId, WorkspaceId};

use crate::support::agents::{print, typed};
use crate::support::terminal::{Place, eventually, holds_for, in_state, printed, sh};
use crate::support::ws::{Frame, Ws};
use crate::support::{TestDaemon, error_response};

fn new_channel(name: &str, members: &[(PaneId, ChannelRole)]) -> NewChannel {
    NewChannel {
        name: name.into(),
        members: (members.iter())
            .map(|&(pane, role)| NewMember { pane, role })
            .collect(),
    }
}

/// A refusal: its status and `error_code`.
type Refused = (u16, Option<String>);

/// What the daemon answered, or how it refused.
fn answer<T: std::fmt::Debug>(
    response: Result<ResponseValue<T>, Error<agentdeck_client::types::Error>>,
) -> Result<T, Refused> {
    match response {
        Ok(value) => Ok(value.into_inner()),
        err => {
            let (status, body) = error_response(err);
            Err((status, body.error_code))
        }
    }
}

async fn make(
    client: &Client,
    workspace: WorkspaceId,
    name: &str,
    members: &[(PaneId, ChannelRole)],
) -> Channel {
    client
        .channel_create()
        .id(workspace)
        .body(new_channel(name, members))
        .send()
        .await
        .expect("make a channel")
        .into_inner()
}

async fn get(client: &Client, id: ChannelId) -> Channel {
    let channel = client.channel_get().id(id).send().await;
    channel.expect("read the channel").into_inner()
}

async fn join(
    client: &Client,
    id: ChannelId,
    pane: PaneId,
    role: ChannelRole,
) -> Result<Channel, Refused> {
    let joined = client
        .channel_member_put()
        .id(id)
        .pane(pane)
        .body(MemberRole { role })
        .send()
        .await;
    answer(joined)
}

/// Posts `text` as the agent in `pane`, or as the user.
async fn post(
    client: &Client,
    id: ChannelId,
    pane: Option<PaneId>,
    text: &str,
) -> Result<Message, Refused> {
    let posted = posted(client, id, pane, text).await;
    posted.map(|posted| posted.message)
}

/// As [`post`], with whether the channel holds it.
async fn posted(
    client: &Client,
    id: ChannelId,
    pane: Option<PaneId>,
    text: &str,
) -> Result<PostedMessage, Refused> {
    let posted = client
        .channel_post()
        .id(id)
        .body(NewMessage {
            text: text.into(),
            pane,
        })
        .send()
        .await;
    answer(posted)
}

async fn history(client: &Client, id: ChannelId) -> Vec<(String, String)> {
    let messages = client.channel_messages().id(id).send().await;
    (messages.expect("read the history").into_inner().into_iter())
        .map(|message| (message.author, message.text))
        .collect()
}

fn refused(status: u16, code: &str) -> Result<Message, Refused> {
    Err((status, Some(code.to_owned())))
}

fn members(channel: &Channel) -> Vec<(&str, ChannelRole)> {
    (channel.members.iter())
        .map(|member| (member.name.as_str(), member.role))
        .collect()
}

/// Waits until the daemon says channel `id` changed.
async fn channel_changed(ws: &mut Ws, id: ChannelId) {
    ws.until(|frame| match frame {
        Frame::Message(ServerMessage::Changed {
            entity: Entity::Channel,
            id: changed,
        }) if changed == id.to_string() => Some(()),
        _ => None,
    })
    .await;
}

/// Deletes `pane`'s row, for the cases about what is left of it.
async fn close(client: &Client, pane: PaneId) {
    let closed = client.pane_delete().id(pane).send().await;
    closed.expect("close the pane");
}

async fn rename(client: &Client, pane: PaneId, name: &str) -> Result<Pane, Refused> {
    let patch = PanePatch {
        name: Some(name.into()),
        orchestrator: None,
    };
    change(client, pane, patch).await
}

/// Marks `pane`'s agent as an orchestrator, or takes the mark off.
async fn mark(client: &Client, pane: PaneId, orchestrator: bool) -> Result<Pane, Refused> {
    let patch = PanePatch {
        name: None,
        orchestrator: Some(orchestrator),
    };
    change(client, pane, patch).await
}

async fn change(client: &Client, pane: PaneId, patch: PanePatch) -> Result<Pane, Refused> {
    answer(client.pane_update().id(pane).body(patch).send().await)
}

mod agent_names {
    use super::*;

    #[tokio::test]
    async fn should_name_agents_after_their_cli_and_leave_a_shell_without_one() {
        let daemon = TestDaemon::start().await;
        let place = Place::new(&daemon).await;

        let claude = place.launch(&daemon.client, Agent::Claude).await;
        let second = place.launch(&daemon.client, Agent::Claude).await;
        let codex = place.launch(&daemon.client, Agent::Codex).await;
        let shell = place.spawn(&daemon.client, &sh("sleep 60")).await;

        assert_eq!(claude.name.as_deref(), Some("claude"));
        assert_eq!(second.name.as_deref(), Some("claude-2"));
        assert_eq!(codex.name.as_deref(), Some("codex"));
        assert_eq!(shell.name, None);
    }

    #[tokio::test]
    async fn should_name_a_shell_when_it_first_hosts_an_agent() {
        let daemon = TestDaemon::start().await;
        let place = Place::new(&daemon).await;
        place.launch(&daemon.client, Agent::Claude).await;
        let shell = place.spawn(&daemon.client, &["sh"]).await;
        printed(&daemon.client, shell.id, "$ ").await;

        daemon
            .client
            .pane_input()
            .id(shell.id)
            .body_map(|input| input.text("claude\r"))
            .send()
            .await
            .expect("start claude in the shell");

        let hosting = eventually("the shell to host claude", || async {
            let pane = daemon.client.pane_get().id(shell.id).send().await;
            let pane = pane.expect("read the pane").into_inner();
            pane.name.is_some().then_some(pane)
        })
        .await;
        assert_eq!(hosting.name.as_deref(), Some("claude-2"));
    }

    #[tokio::test]
    async fn should_take_the_name_asked_for() {
        let daemon = TestDaemon::start().await;
        let place = Place::new(&daemon).await;
        let mut new = place.new_agent(Agent::Claude);
        new.name = Some("lead".into());

        let pane = daemon.client.pane_create().body(new).send().await;

        let pane = pane.expect("launch an agent").into_inner();
        assert_eq!(pane.name.as_deref(), Some("lead"));
    }

    #[tokio::test]
    async fn should_refuse_a_new_pane_a_name_it_cannot_have_4xx() {
        let daemon = TestDaemon::start().await;
        let place = Place::new(&daemon).await;
        place.launch(&daemon.client, Agent::Claude).await;
        let mut shell = place.new_pane(&["sh"]);
        shell.name = Some("lead".into());
        let named = |name: &str| {
            let mut new = place.new_agent(Agent::Codex);
            new.name = Some(name.into());
            new
        };

        for (new, status, code) in [
            (named("claude"), 409, "name_taken"),
            (named("user"), 400, "invalid_name"),
            (named("Lead"), 400, "invalid_name"),
            (shell, 400, "unsupported_kind"),
        ] {
            let refused = error_response(daemon.client.pane_create().body(new).send().await);
            assert_eq!(
                (refused.0, refused.1.error_code.as_deref()),
                (status, Some(code))
            );
        }
    }

    #[tokio::test]
    async fn should_rename_an_agent_and_tell_its_channels() {
        let daemon = TestDaemon::start().await;
        let client = &daemon.client;
        let place = Place::new(&daemon).await;
        let pane = place.launch(client, Agent::Claude).await;
        let member = [(pane.id, ChannelRole::Member)];
        let channel = make(client, place.workspace.id, "impl", &member).await;
        let mut ws = Ws::connect(&daemon).await;

        let renamed = rename(client, pane.id, "lead").await.expect("rename");

        assert_eq!(renamed.name.as_deref(), Some("lead"));
        channel_changed(&mut ws, channel.id).await;
        assert_eq!(
            members(&get(client, channel.id).await),
            [("lead", ChannelRole::Member)]
        );
    }

    #[tokio::test]
    async fn should_refuse_a_rename_to_a_name_it_cannot_have_4xx() {
        let daemon = TestDaemon::start().await;
        let client = &daemon.client;
        let place = Place::new(&daemon).await;
        let claude = place.launch(client, Agent::Claude).await;
        place.launch(client, Agent::Codex).await;
        let shell = place.spawn(client, &sh("sleep 60")).await;

        for (pane, name, status, code) in [
            (claude.id, "codex", 409, "name_taken"),
            (claude.id, "user", 400, "invalid_name"),
            (shell.id, "lead", 409, "no_agent"),
        ] {
            let refused = rename(client, pane, name).await.map(|pane| pane.name);
            assert_eq!(refused, Err((status, Some(code.to_owned()))), "{name}");
        }
        let kept = rename(client, claude.id, "claude")
            .await
            .expect("its own name");
        assert_eq!(kept.name.as_deref(), Some("claude"));
    }
}

mod orchestrators {
    use super::*;

    async fn read(daemon: &TestDaemon, pane: PaneId) -> Pane {
        let pane = daemon.client.pane_get().id(pane).send().await;
        pane.expect("read the pane").into_inner()
    }

    async fn pane_changed(ws: &mut Ws, pane: PaneId) {
        ws.until(|frame| match frame {
            Frame::Message(ServerMessage::Changed {
                entity: Entity::Pane,
                id,
            }) if id == pane.to_string() => Some(()),
            _ => None,
        })
        .await;
    }

    #[tokio::test]
    async fn should_mark_an_agent_and_take_the_mark_off_200() {
        let daemon = TestDaemon::start().await;
        let client = &daemon.client;
        let place = Place::new(&daemon).await;
        let lead = place.launch(client, Agent::Claude).await;
        assert!(!lead.orchestrator, "none is one until marked");
        let mut ws = Ws::connect(&daemon).await;

        let marked = mark(client, lead.id, true).await.expect("mark it");

        assert!(marked.orchestrator);
        assert_eq!(marked.name.as_deref(), Some("claude"), "its name stays");
        pane_changed(&mut ws, lead.id).await;
        assert!(read(&daemon, lead.id).await.orchestrator);

        let plain = mark(client, lead.id, false).await.expect("take it off");

        assert!(!plain.orchestrator);
        pane_changed(&mut ws, lead.id).await;
        assert!(!read(&daemon, lead.id).await.orchestrator);
    }

    #[tokio::test]
    async fn should_keep_the_mark_when_its_agent_restarts_and_when_the_daemon_does() {
        let daemon = TestDaemon::start().await;
        let place = Place::new(&daemon).await;
        let lead = place.launch(&daemon.client, Agent::Claude).await;
        in_state(&daemon.client, lead.id, AgentState::Idle).await;
        mark(&daemon.client, lead.id, true).await.expect("mark it");

        let stopped = daemon.client.pane_stop().id(lead.id).send().await;
        stopped.expect("stop the agent");
        in_state(&daemon.client, lead.id, AgentState::Exited).await;
        let again = PaneRespawn {
            run: PaneRun::Agent,
        };
        let respawned = (daemon.client.pane_respawn().id(lead.id).body(again))
            .send()
            .await
            .expect("restart the agent");
        assert!(respawned.orchestrator);

        let (_, dirs) = daemon.terminate();
        let daemon = TestDaemon::start_in(dirs).await;

        assert!(read(&daemon, lead.id).await.orchestrator);
    }

    #[tokio::test]
    async fn should_refuse_a_shell_that_never_ran_an_agent_409() {
        let daemon = TestDaemon::start().await;
        let place = Place::new(&daemon).await;
        let shell = place.spawn(&daemon.client, &sh("sleep 60")).await;

        let refused = mark(&daemon.client, shell.id, true).await;

        assert_eq!(
            refused.map(|pane| pane.orchestrator),
            Err((409, Some("no_agent".to_owned())))
        );
    }

    #[tokio::test]
    async fn should_change_the_name_and_the_mark_together_or_neither() {
        let daemon = TestDaemon::start().await;
        let client = &daemon.client;
        let place = Place::new(&daemon).await;
        let claude = place.launch(client, Agent::Claude).await;
        place.launch(client, Agent::Codex).await;
        let both = |name: &str| PanePatch {
            name: Some(name.into()),
            orchestrator: Some(true),
        };

        let refused = change(client, claude.id, both("codex")).await;

        assert_eq!(
            refused.map(|pane| pane.name),
            Err((409, Some("name_taken".to_owned())))
        );
        assert!(!read(&daemon, claude.id).await.orchestrator);

        let lead = change(client, claude.id, both("lead")).await.expect("both");

        assert_eq!(
            (lead.name.as_deref(), lead.orchestrator),
            (Some("lead"), true)
        );
    }

    #[tokio::test]
    async fn should_refuse_a_change_of_nothing_400() {
        let daemon = TestDaemon::start().await;
        let place = Place::new(&daemon).await;
        let claude = place.launch(&daemon.client, Agent::Claude).await;
        let nothing = PanePatch {
            name: None,
            orchestrator: None,
        };

        let refused = change(&daemon.client, claude.id, nothing).await;

        assert_eq!(
            refused.map(|pane| pane.name),
            Err((400, Some("empty_patch".to_owned())))
        );
    }
}

mod lifecycle {
    use super::*;

    #[tokio::test]
    async fn should_make_one_with_its_first_member_201() {
        let daemon = TestDaemon::start().await;
        let place = Place::new(&daemon).await;
        let pane = place.launch(&daemon.client, Agent::Claude).await;
        let mut ws = Ws::connect(&daemon).await;

        let response = daemon
            .client
            .channel_create()
            .id(place.workspace.id)
            .body(new_channel("docs", &[(pane.id, ChannelRole::Listener)]))
            .send()
            .await
            .expect("make a channel");

        assert_eq!(response.status().as_u16(), 201);
        let channel = response.into_inner();
        assert_eq!(channel.name, "docs");
        assert_eq!(channel.workspace_id, place.workspace.id);
        assert_eq!(members(&channel), [("claude", ChannelRole::Listener)]);
        assert_eq!(channel.last_post_at, None);
        channel_changed(&mut ws, channel.id).await;
    }

    #[tokio::test]
    async fn should_make_nothing_when_a_member_cannot_join_409() {
        let daemon = TestDaemon::start().await;
        let place = Place::new(&daemon).await;
        let agent = place.launch(&daemon.client, Agent::Claude).await;
        let shell = place.spawn(&daemon.client, &sh("sleep 60")).await;
        let members = [
            (agent.id, ChannelRole::Member),
            (shell.id, ChannelRole::Member),
        ];

        let refused = daemon
            .client
            .channel_create()
            .id(place.workspace.id)
            .body(new_channel("docs", &members))
            .send()
            .await;

        let (status, body) = error_response(refused);
        assert_eq!(
            (status, body.error_code.as_deref()),
            (409, Some("no_agent"))
        );
        let channels = daemon.client.channel_list().send().await.expect("list");
        assert!(channels.is_empty());
    }

    #[tokio::test]
    async fn should_keep_names_unique_in_a_workspace_only() {
        let daemon = TestDaemon::start().await;
        let client = &daemon.client;
        let (web, api) = (Place::new(&daemon).await, Place::new(&daemon).await);
        make(client, web.workspace.id, "impl", &[]).await;
        make(client, api.workspace.id, "impl", &[]).await;

        for (name, status, code) in [("impl", 409, "name_taken"), ("#impl", 400, "invalid_name")] {
            let refused = client
                .channel_create()
                .id(web.workspace.id)
                .body(new_channel(name, &[]))
                .send()
                .await;
            let (got, body) = error_response(refused);
            assert_eq!((got, body.error_code.as_deref()), (status, Some(code)));
        }
    }

    #[tokio::test]
    async fn should_list_them_by_workspace_then_name() {
        let daemon = TestDaemon::start().await;
        let client = &daemon.client;
        let (web, api) = (Place::new(&daemon).await, Place::new(&daemon).await);
        make(client, api.workspace.id, "alpha", &[]).await;
        make(client, web.workspace.id, "review", &[]).await;
        make(client, web.workspace.id, "impl", &[]).await;

        let names = |channels: Vec<Channel>| -> Vec<String> {
            channels.into_iter().map(|channel| channel.name).collect()
        };
        let all = client.channel_list().send().await.expect("list all");
        let webs = client.channel_list().workspace(web.workspace.id);
        let webs = webs.send().await.expect("list one workspace's");
        assert_eq!(names(all.into_inner()), ["impl", "review", "alpha"]);
        assert_eq!(names(webs.into_inner()), ["impl", "review"]);

        let nowhere: WorkspaceId = uuid::Uuid::now_v7().into();
        let (status, body) = error_response(client.channel_list().workspace(nowhere).send().await);
        assert_eq!(status, 400);
        assert_eq!(body.error_code.as_deref(), Some("unknown_workspace"));
    }

    #[tokio::test]
    async fn should_rename_one_unless_the_name_is_taken() {
        let daemon = TestDaemon::start().await;
        let client = &daemon.client;
        let place = Place::new(&daemon).await;
        let channel = make(client, place.workspace.id, "impl", &[]).await;
        make(client, place.workspace.id, "review", &[]).await;
        let patch = |name: &str| {
            let body = ChannelPatch { name: name.into() };
            client.channel_update().id(channel.id).body(body).send()
        };

        let renamed = patch("build").await.expect("rename").into_inner();
        assert_eq!(renamed.name, "build");

        let (status, body) = error_response(patch("review").await);
        assert_eq!(
            (status, body.error_code.as_deref()),
            (409, Some("name_taken"))
        );
    }

    #[tokio::test]
    async fn should_delete_one_with_its_history() {
        let daemon = TestDaemon::start().await;
        let client = &daemon.client;
        let place = Place::new(&daemon).await;
        let channel = make(client, place.workspace.id, "impl", &[]).await;
        post(client, channel.id, None, "hello").await.expect("post");

        let deleted = client.channel_delete().id(channel.id).send().await;
        deleted.expect("delete the channel");

        for response in [
            error_response(client.channel_get().id(channel.id).send().await).0,
            error_response(client.channel_messages().id(channel.id).send().await).0,
            error_response(client.channel_delete().id(channel.id).send().await).0,
        ] {
            assert_eq!(response, 404);
        }
    }

    #[tokio::test]
    async fn should_go_with_their_workspace() {
        let daemon = TestDaemon::start().await;
        let client = &daemon.client;
        let place = Place::new(&daemon).await;
        make(client, place.workspace.id, "impl", &[]).await;

        let deleted = client
            .workspace_delete()
            .id(place.workspace.id)
            .send()
            .await;
        deleted.expect("delete the workspace");

        assert!(client.channel_list().send().await.expect("list").is_empty());
    }
}

mod members {
    use super::*;

    #[tokio::test]
    async fn should_join_then_change_role_then_leave() {
        let daemon = TestDaemon::start().await;
        let client = &daemon.client;
        let place = Place::new(&daemon).await;
        let first = place.launch(client, Agent::Codex).await;
        let second = place.launch(client, Agent::Claude).await;
        let channel = make(client, place.workspace.id, "impl", &[]).await;

        for pane in [first.id, second.id] {
            let joined = join(client, channel.id, pane, ChannelRole::Member).await;
            joined.expect("join");
        }
        let changed = join(client, channel.id, first.id, ChannelRole::Listener).await;
        assert_eq!(
            members(&changed.expect("change role")),
            [
                ("codex", ChannelRole::Listener),
                ("claude", ChannelRole::Member)
            ],
            "in the order they joined"
        );

        let leave = || {
            let request = client.channel_member_delete().id(channel.id);
            request.pane(first.id).send()
        };
        leave().await.expect("leave");
        assert_eq!(
            members(&get(client, channel.id).await),
            [("claude", ChannelRole::Member)]
        );
        assert_eq!(error_response(leave().await).0, 404, "already out");
    }

    #[tokio::test]
    async fn should_refuse_a_shell_and_another_workspaces_agent_4xx() {
        let daemon = TestDaemon::start().await;
        let client = &daemon.client;
        let (web, api) = (Place::new(&daemon).await, Place::new(&daemon).await);
        let shell = web.spawn(client, &sh("sleep 60")).await;
        let elsewhere = api.launch(client, Agent::Claude).await;
        let channel = make(client, web.workspace.id, "impl", &[]).await;

        for (pane, status, code) in [
            (shell.id, 409, "no_agent"),
            (elsewhere.id, 400, "unknown_pane"),
        ] {
            let refused = join(client, channel.id, pane, ChannelRole::Member).await;
            assert_eq!(refused, Err((status, Some(code.to_owned()))));
        }
    }

    #[tokio::test]
    async fn should_drop_a_closed_pane_and_keep_what_it_posted() {
        let daemon = TestDaemon::start().await;
        let client = &daemon.client;
        let place = Place::new(&daemon).await;
        let pane = place.launch(client, Agent::Claude).await;
        let member = [(pane.id, ChannelRole::Member)];
        let channel = make(client, place.workspace.id, "impl", &member).await;
        post(client, channel.id, Some(pane.id), "done")
            .await
            .expect("post");
        let mut ws = Ws::connect(&daemon).await;

        close(client, pane.id).await;

        channel_changed(&mut ws, channel.id).await;
        assert!(get(client, channel.id).await.members.is_empty());
        let messages = client.channel_messages().id(channel.id).send().await;
        let messages = messages.expect("read the history").into_inner();
        assert_eq!(messages.len(), 1);
        assert_eq!(
            (messages[0].author.as_str(), messages[0].pane),
            ("claude", None)
        );
    }

    #[tokio::test]
    async fn should_say_a_channel_changed_when_a_members_tab_is_deleted() {
        let daemon = TestDaemon::start().await;
        let client = &daemon.client;
        let place = Place::new(&daemon).await;
        let pane = place.launch(client, Agent::Claude).await;
        let member = [(pane.id, ChannelRole::Member)];
        let channel = make(client, place.workspace.id, "impl", &member).await;
        let mut ws = Ws::connect(&daemon).await;

        let deleted = client.tab_delete().id(place.tab.id).send().await;
        deleted.expect("delete the tab");

        channel_changed(&mut ws, channel.id).await;
        assert!(get(client, channel.id).await.members.is_empty());
    }
}

mod messages {
    use super::*;

    #[tokio::test]
    async fn should_store_the_users_and_a_members_posts_in_order() {
        let daemon = TestDaemon::start().await;
        let client = &daemon.client;
        let place = Place::new(&daemon).await;
        let pane = place.launch(client, Agent::Claude).await;
        let member = [(pane.id, ChannelRole::Member)];
        let channel = make(client, place.workspace.id, "impl", &member).await;
        let mut ws = Ws::connect(&daemon).await;

        let asked = post(client, channel.id, None, "Who takes this?\nIt's short.").await;
        channel_changed(&mut ws, channel.id).await;
        let answered = post(client, channel.id, Some(pane.id), "I do").await;

        let (asked, answered) = (asked.expect("post"), answered.expect("post"));
        assert_eq!((asked.author.as_str(), asked.pane), ("user", None));
        assert_eq!(answered.pane, Some(pane.id));
        assert!(answered.id > asked.id);
        rename(client, pane.id, "lead").await.expect("rename");
        assert_eq!(
            history(client, channel.id).await,
            [
                ("user".into(), "Who takes this?\nIt's short.".into()),
                ("claude".into(), "I do".into())
            ],
            "by the name it had"
        );
        let last = get(client, channel.id).await.last_post_at;
        assert_eq!(last, Some(answered.created_at));
    }

    #[tokio::test]
    async fn should_refuse_a_post_that_cannot_be_made_4xx() {
        let daemon = TestDaemon::start().await;
        let client = &daemon.client;
        let place = Place::new(&daemon).await;
        let listener = place.launch(client, Agent::Claude).await;
        let outsider = place.launch(client, Agent::Codex).await;
        let shell = place.spawn(client, &sh("sleep 60")).await;
        let listens = [(listener.id, ChannelRole::Listener)];
        let channel = make(client, place.workspace.id, "impl", &listens).await;
        let long = "a".repeat(agentdeck_core::channel::POST_MAX + 1);

        for (pane, text, status, code) in [
            (Some(listener.id), "hi", 409, "listen_only"),
            (Some(outsider.id), "hi", 409, "not_member"),
            (Some(shell.id), "hi", 409, "no_agent"),
            (Some(uuid::Uuid::now_v7().into()), "hi", 400, "unknown_pane"),
            (None, " \n", 400, "invalid_message"),
            (None, long.as_str(), 400, "invalid_message"),
        ] {
            let answer = post(client, channel.id, pane, text).await;
            assert_eq!(answer, refused(status, code));
        }
        assert!(history(client, channel.id).await.is_empty());
    }

    #[tokio::test]
    async fn should_refuse_posts_in_an_archived_workspace_until_it_is_back_409() {
        let daemon = TestDaemon::start().await;
        let client = &daemon.client;
        let place = Place::new(&daemon).await;
        let channel = make(client, place.workspace.id, "impl", &[]).await;
        post(client, channel.id, None, "before")
            .await
            .expect("post");
        let id = place.workspace.id;

        let archived = client.workspace_archive().id(id).send().await;
        archived.expect("archive");
        assert_eq!(
            post(client, channel.id, None, "during").await,
            refused(409, "archived")
        );
        let back = client.workspace_unarchive().id(id).send().await;
        back.expect("unarchive");
        post(client, channel.id, None, "after").await.expect("post");

        let texts: Vec<_> = (history(client, channel.id).await.into_iter())
            .map(|(_, text)| text)
            .collect();
        assert_eq!(texts, ["before", "after"]);
    }

    #[tokio::test]
    async fn should_page_back_from_the_newest() {
        let daemon = TestDaemon::start().await;
        let client = &daemon.client;
        let place = Place::new(&daemon).await;
        let channel = make(client, place.workspace.id, "impl", &[]).await;
        let other = make(client, place.workspace.id, "review", &[]).await;
        for n in 1..=5 {
            let text = format!("post {n}");
            post(client, channel.id, None, &text).await.expect("post");
            post(client, other.id, None, "elsewhere")
                .await
                .expect("post");
        }
        let texts = |page: &[Message]| -> Vec<String> {
            page.iter().map(|message| message.text.clone()).collect()
        };

        let newest = client.channel_messages().id(channel.id).limit(2u32);
        let newest = newest.send().await.expect("the newest page").into_inner();
        assert_eq!(texts(&newest), ["post 4", "post 5"]);

        let before = (client.channel_messages().id(channel.id))
            .before(newest[0].id)
            .limit(2u32);
        let before = before.send().await.expect("the page before").into_inner();
        assert_eq!(texts(&before), ["post 2", "post 3"]);
    }

    #[tokio::test]
    async fn should_survive_a_daemon_restart() {
        let daemon = TestDaemon::start().await;
        let place = Place::new(&daemon).await;
        let pane = place.launch(&daemon.client, Agent::Claude).await;
        let member = [(pane.id, ChannelRole::Member)];
        let channel = make(&daemon.client, place.workspace.id, "impl", &member).await;
        let posted = post(&daemon.client, channel.id, Some(pane.id), "done").await;
        posted.expect("post");
        let (_, dirs) = daemon.terminate();

        let daemon = TestDaemon::start_in(dirs).await;

        assert_eq!(
            members(&get(&daemon.client, channel.id).await),
            [("claude", ChannelRole::Member)]
        );
        assert_eq!(
            history(&daemon.client, channel.id).await,
            [("claude".into(), "done".into())]
        );
    }
}

/// An idle stub agent.
async fn idle(daemon: &TestDaemon, place: &Place, agent: Agent) -> PaneId {
    let pane = place.launch(&daemon.client, agent).await.id;
    ready(daemon, pane, agent).await;
    pane
}

/// Waits until stub `agent`, started in `pane`, is idle. A fresh stub codex only sets its title,
/// so this has it say so.
async fn ready(daemon: &TestDaemon, pane: PaneId, agent: Agent) {
    if agent == Agent::Codex {
        printed(&daemon.client, pane, "codex\x07").await;
        print(daemon, pane, "\x1b]7501;state=idle:app=codex\x07");
    }
    in_state(&daemon.client, pane, AgentState::Idle).await;
}

/// What was typed into `pane`, less the hint under each delivery.
fn typed_posts(daemon: &TestDaemon, pane: PaneId) -> String {
    (typed(daemon, pane).split_inclusive('\n'))
        .filter(|line| !line.starts_with("(agentdeck channel"))
        .collect()
}

/// Waits until the agents in `pane` have been sent exactly `prompts`, less the hints.
async fn sent(daemon: &TestDaemon, pane: PaneId, prompts: &str) {
    let mut last = String::new();
    let deadline = tokio::time::Instant::now() + Duration::from_secs(20);
    while tokio::time::Instant::now() < deadline {
        last = typed_posts(daemon, pane);
        if last == prompts {
            return;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    assert_eq!(last, prompts);
}

/// Checks that `pane` is sent nothing more for 1.5 s, past everything a delivery to a ready
/// agent waits for.
async fn nothing_sent(daemon: &TestDaemon, pane: PaneId) {
    let before = typed(daemon, pane);
    holds_for(
        "nothing more is sent",
        Duration::from_millis(1500),
        || async { typed(daemon, pane) == before },
    )
    .await;
}

/// Types `text` into `pane` as is, as `POST /v1/panes/{id}/input` does.
async fn input(client: &Client, pane: PaneId, text: &str, submit: bool) {
    let body = PaneInput {
        text: text.into(),
        when: InputWhen::Now,
        submit,
    };
    let sent = client.pane_input().id(pane).body(body).send().await;
    sent.expect("type into the pane");
}

mod delivery {
    use super::*;

    #[tokio::test]
    async fn should_type_a_post_into_every_other_members_pane() {
        let daemon = TestDaemon::start().await;
        let client = &daemon.client;
        let place = Place::new(&daemon).await;
        let poster = idle(&daemon, &place, Agent::Claude).await;
        let member = idle(&daemon, &place, Agent::Codex).await;
        let listener = idle(&daemon, &place, Agent::Claude).await;
        let outsider = idle(&daemon, &place, Agent::Codex).await;
        let members = [
            (poster, ChannelRole::Member),
            (member, ChannelRole::Member),
            (listener, ChannelRole::Listener),
        ];
        let channel = make(client, place.workspace.id, "impl", &members).await;

        let ready = post(client, channel.id, Some(poster), "Ready for review").await;

        ready.expect("post");
        let line = "#impl (claude): Ready for review\n";
        sent(&daemon, member, line).await;
        sent(&daemon, listener, line).await;
        assert_eq!(typed(&daemon, poster), "", "its own post");
        post(client, channel.id, None, "Thanks")
            .await
            .expect("post");
        sent(&daemon, poster, "#impl (user): Thanks\n").await;
        assert_eq!(typed(&daemon, outsider), "");
    }

    #[tokio::test]
    async fn should_say_under_the_posts_who_the_agent_is_and_how_to_answer() {
        let daemon = TestDaemon::start().await;
        let client = &daemon.client;
        let place = Place::new(&daemon).await;
        let other = idle(&daemon, &place, Agent::Claude).await;
        let pane = idle(&daemon, &place, Agent::Claude).await;
        let members = [(other, ChannelRole::Member), (pane, ChannelRole::Member)];
        let channel = make(client, place.workspace.id, "impl", &members).await;

        post(client, channel.id, None, "Ready?")
            .await
            .expect("post");

        sent(&daemon, pane, "#impl (user): Ready?\n").await;
        assert_eq!(
            typed(&daemon, pane),
            "#impl (user): Ready?\n\
             (agentdeck channel. You are claude-2; claude is another agent who got this too. If \
             it names claude, or asks nothing, run nothing and write nothing. If it asks \
             claude-2, or asks without naming anyone, answer by running: agentdeck send impl \
             \"<text>\")\n"
        );
    }

    #[tokio::test]
    async fn should_tell_an_agent_when_a_post_is_for_another_one() {
        let daemon = TestDaemon::start().await;
        let client = &daemon.client;
        let place = Place::new(&daemon).await;
        let codex = idle(&daemon, &place, Agent::Codex).await;
        let second = idle(&daemon, &place, Agent::Codex).await;
        let members = [(codex, ChannelRole::Member), (second, ChannelRole::Member)];
        let channel = make(client, place.workspace.id, "impl", &members).await;

        post(client, channel.id, None, "codex-2, ready?")
            .await
            .expect("post");

        sent(&daemon, codex, "#impl (user): codex-2, ready?\n").await;
        assert_eq!(
            typed(&daemon, codex),
            "#impl (user): codex-2, ready?\n\
             (agentdeck channel. You are codex. This post is for codex-2, so do nothing.)\n"
        );
        sent(&daemon, second, "#impl (user): codex-2, ready?\n").await;
        assert!(typed(&daemon, second).contains("You are codex-2; codex is another agent"));
    }

    #[tokio::test]
    async fn should_not_tell_a_listener_how_to_post() {
        let daemon = TestDaemon::start().await;
        let client = &daemon.client;
        let place = Place::new(&daemon).await;
        let pane = idle(&daemon, &place, Agent::Codex).await;
        let listener = [(pane, ChannelRole::Listener)];
        let channel = make(client, place.workspace.id, "impl", &listener).await;

        post(client, channel.id, None, "Ready?")
            .await
            .expect("post");

        sent(&daemon, pane, "#impl (user): Ready?\n").await;
        assert_eq!(
            typed(&daemon, pane),
            "#impl (user): Ready?\n\
             (agentdeck channel. You are codex. You only listen to #impl, so you can't post \
             there.)\n"
        );
    }

    #[tokio::test]
    async fn should_wait_for_a_clients_unsent_text_then_send_what_waited_as_one_message() {
        let daemon = TestDaemon::start().await;
        let client = &daemon.client;
        let place = Place::new(&daemon).await;
        let pane = idle(&daemon, &place, Agent::Claude).await;
        let member = [(pane, ChannelRole::Member)];
        let plan = make(client, place.workspace.id, "plan", &member).await;
        let review = make(client, place.workspace.id, "review", &member).await;
        let mut ws = Ws::connect(&daemon).await;
        ws.attach(pane, 1).await;
        ws.type_bytes(1, b"half a prompt").await;
        // Answered after the text was typed: both come over the same socket.
        ws.send(ClientMessage::Detach { channel: 9 }).await;
        ws.until(|frame| {
            matches!(frame, Frame::Message(ServerMessage::Error { .. })).then_some(())
        })
        .await;

        post(client, plan.id, None, "one").await.expect("post");
        post(client, review.id, None, "two\nlines")
            .await
            .expect("post");
        post(client, plan.id, None, "three").await.expect("post");
        nothing_sent(&daemon, pane).await;
        assert_eq!(typed(&daemon, pane), "");

        ws.type_bytes(1, b"\r").await;

        sent(
            &daemon,
            pane,
            "half a prompt\n#plan (user): one\n#review (user): two\nlines\n#plan (user): three\n",
        )
        .await;
    }

    #[tokio::test]
    async fn should_wait_while_the_agent_is_blocked_or_works() {
        let daemon = TestDaemon::start().await;
        let client = &daemon.client;
        let place = Place::new(&daemon).await;
        let pane = idle(&daemon, &place, Agent::Claude).await;
        let member = [(pane, ChannelRole::Member)];
        let channel = make(client, place.workspace.id, "impl", &member).await;

        for (status, state) in [
            ("blocked", AgentState::Blocked),
            ("working", AgentState::Working),
        ] {
            print(
                &daemon,
                pane,
                &format!("\x1b]7501;state={status}:app=claude\x07"),
            );
            in_state(client, pane, state).await;
            post(client, channel.id, None, status).await.expect("post");
            nothing_sent(&daemon, pane).await;
        }
        assert_eq!(typed(&daemon, pane), "");

        print(&daemon, pane, "\x1b]7501;state=idle:app=claude\x07");

        sent(
            &daemon,
            pane,
            "#impl (user): blocked\n#impl (user): working\n",
        )
        .await;
    }

    #[tokio::test]
    async fn should_send_what_waited_after_a_daemon_restart_and_nothing_twice() {
        let daemon = TestDaemon::start().await;
        let place = Place::new(&daemon).await;
        let pane = idle(&daemon, &place, Agent::Claude).await;
        let member = [(pane, ChannelRole::Member)];
        let channel = make(&daemon.client, place.workspace.id, "impl", &member).await;
        let first = post(&daemon.client, channel.id, None, "before").await;
        first.expect("post");
        sent(&daemon, pane, "#impl (user): before\n").await;
        input(&daemon.client, pane, "half a prompt", false).await;
        let held = post(&daemon.client, channel.id, None, "meanwhile").await;
        held.expect("post");
        let (_, dirs) = daemon.terminate();

        let daemon = TestDaemon::start_in(dirs).await;

        sent(
            &daemon,
            pane,
            "#impl (user): before\n#impl (user): meanwhile\n",
        )
        .await;
    }

    #[tokio::test]
    async fn should_keep_posts_for_an_exited_agent_until_it_is_restarted() {
        let daemon = TestDaemon::start().await;
        let client = &daemon.client;
        let place = Place::new(&daemon).await;
        let pane = idle(&daemon, &place, Agent::Claude).await;
        let member = [(pane, ChannelRole::Member)];
        let channel = make(client, place.workspace.id, "impl", &member).await;
        let stopped = client.pane_stop().id(pane).send().await;
        stopped.expect("stop");
        in_state(client, pane, AgentState::Exited).await;
        post(client, channel.id, None, "meanwhile")
            .await
            .expect("post");

        let run = PaneRun::Agent;
        let again = client.pane_respawn().id(pane).body(PaneRespawn { run });
        again.send().await.expect("restart the agent");

        sent(&daemon, pane, "#impl (user): meanwhile\n").await;
    }

    #[tokio::test]
    async fn should_type_nothing_into_a_shell_and_skip_it_for_the_next_agent() {
        let daemon = TestDaemon::start().await;
        let client = &daemon.client;
        let place = Place::new(&daemon).await;
        let pane = place.spawn(client, &["sh"]).await.id;
        let hosts = |agent: Option<Agent>| async move {
            eventually(&format!("the shell to host {agent:?}"), || async {
                let read = client.pane_get().id(pane).send().await;
                let hosted = read.expect("read the pane").into_inner().hosted_agent;
                (hosted == agent).then_some(())
            })
            .await;
        };
        printed(client, pane, "$ ").await;
        input(client, pane, "claude\r", false).await;
        hosts(Some(Agent::Claude)).await;
        let member = [(pane, ChannelRole::Member)];
        let channel = make(client, place.workspace.id, "impl", &member).await;
        post(client, channel.id, None, "for claude")
            .await
            .expect("post");
        sent(&daemon, pane, "#impl (user): for claude\n").await;

        input(client, pane, "/exit", true).await;
        hosts(None).await;
        post(client, channel.id, None, "for nobody")
            .await
            .expect("post");
        nothing_sent(&daemon, pane).await;
        let screen = printed(client, pane, "$ ").await;
        assert!(!screen.contains("for nobody"), "{screen}");
        input(client, pane, "codex\r", false).await;
        hosts(Some(Agent::Codex)).await;
        ready(&daemon, pane, Agent::Codex).await;
        post(client, channel.id, None, "for codex")
            .await
            .expect("post");

        sent(
            &daemon,
            pane,
            "#impl (user): for claude\n#impl (user): for codex\n",
        )
        .await;
    }
}

mod pause {
    use super::*;

    /// Sets `channels.pause_after`.
    async fn pause_after(daemon: &TestDaemon, posts: u32) {
        let patch = SettingsPatch {
            channels: Some(ChannelsPatch {
                pause_after: Some(posts),
            }),
            ..SettingsPatch::default()
        };
        let set = daemon.client.settings_update().body(patch).send().await;
        assert_eq!(set.expect("set it").channels.pause_after, posts);
    }

    /// A channel `impl` with two agents that posted to it by turns, `posts` times in all, each
    /// post `post <n>`; and the two. Those after the first `free` were held.
    async fn answering(
        daemon: &TestDaemon,
        place: &Place,
        posts: u32,
        free: u32,
    ) -> (ChannelId, [PaneId; 2]) {
        let client = &daemon.client;
        let agents = [
            idle(daemon, place, Agent::Claude).await,
            idle(daemon, place, Agent::Codex).await,
        ];
        let members = agents.map(|pane| (pane, ChannelRole::Member));
        let channel = make(client, place.workspace.id, "impl", &members).await.id;
        for n in 1..=posts {
            let by = agents[(n as usize + 1) % 2];
            let posted = posted(client, channel, Some(by), &format!("post {n}")).await;
            assert_eq!(posted.expect("post").held, n > free, "post {n}");
        }
        (channel, agents)
    }

    /// Every post `pane` was sent, less who posted it.
    fn received(daemon: &TestDaemon, pane: PaneId) -> Vec<String> {
        (typed(daemon, pane).lines())
            .filter_map(|line| Some(line.split_once("): ")?.1.to_owned()))
            .collect()
    }

    /// Waits until `pane` has been sent `posts`, in that order and once each.
    async fn has_received(daemon: &TestDaemon, pane: PaneId, posts: &[String]) {
        eventually(&format!("{posts:?} to arrive"), || async {
            (received(daemon, pane) == posts).then_some(())
        })
        .await;
    }

    fn named(numbers: impl Iterator<Item = u32>) -> Vec<String> {
        numbers.map(|n| format!("post {n}")).collect()
    }

    #[tokio::test]
    async fn should_pause_after_twenty_agent_posts_and_hold_the_rest_until_resumed() {
        let daemon = TestDaemon::start().await;
        let client = &daemon.client;
        let place = Place::new(&daemon).await;

        let (channel, [claude, codex]) = answering(&daemon, &place, 22, 20).await;

        let paused = get(client, channel).await;
        assert_eq!(
            (paused.agent_posts, paused.paused, paused.held),
            (22, true, 2)
        );
        has_received(&daemon, claude, &named((2..=20).step_by(2))).await;
        has_received(&daemon, codex, &named((1..=20).step_by(2))).await;
        nothing_sent(&daemon, codex).await;

        let mut ws = Ws::connect(&daemon).await;
        let resumed = answer(client.channel_resume().id(channel).send().await).expect("resume");

        assert_eq!(
            (resumed.agent_posts, resumed.paused, resumed.held),
            (0, false, 0)
        );
        channel_changed(&mut ws, channel).await;
        has_received(&daemon, claude, &named((2..=22).step_by(2))).await;
        has_received(&daemon, codex, &named((1..=22).step_by(2))).await;
    }

    #[tokio::test]
    async fn should_pause_after_as_many_agent_posts_as_the_setting_says() {
        let daemon = TestDaemon::start().await;
        let client = &daemon.client;
        let place = Place::new(&daemon).await;
        pause_after(&daemon, 3).await;

        let (channel, [claude, codex]) = answering(&daemon, &place, 4, 3).await;

        let paused = get(client, channel).await;
        assert_eq!(
            (paused.agent_posts, paused.paused, paused.held),
            (4, true, 1)
        );
        has_received(&daemon, codex, &named([1, 3].into_iter())).await;
        has_received(&daemon, claude, &named([2].into_iter())).await;
    }

    #[tokio::test]
    async fn should_never_pause_with_the_setting_off() {
        let daemon = TestDaemon::start().await;
        let client = &daemon.client;
        let place = Place::new(&daemon).await;
        pause_after(&daemon, 0).await;

        let (channel, _) = answering(&daemon, &place, 25, 25).await;

        let now = get(client, channel).await;
        assert_eq!((now.agent_posts, now.paused, now.held), (25, false, 0));
    }

    #[tokio::test]
    async fn should_pause_at_the_next_agent_post_once_the_setting_is_under_the_count() {
        let daemon = TestDaemon::start().await;
        let client = &daemon.client;
        let place = Place::new(&daemon).await;
        let (channel, [claude, _]) = answering(&daemon, &place, 5, 20).await;

        pause_after(&daemon, 2).await;

        assert!(!get(client, channel).await.paused, "not until a post");
        let next = posted(client, channel, Some(claude), "post 6").await;
        assert!(!next.expect("post").held, "the one that pauses it goes out");
        let now = get(client, channel).await;
        assert_eq!((now.agent_posts, now.paused, now.held), (6, true, 0));
    }

    #[tokio::test]
    async fn should_stay_paused_until_resumed_once_the_setting_is_off() {
        let daemon = TestDaemon::start().await;
        let client = &daemon.client;
        let place = Place::new(&daemon).await;
        pause_after(&daemon, 2).await;
        let (channel, [claude, _]) = answering(&daemon, &place, 3, 2).await;

        pause_after(&daemon, 0).await;

        let next = posted(client, channel, Some(claude), "post 4").await;
        assert!(next.expect("post").held);
        let resumed = answer(client.channel_resume().id(channel).send().await).expect("resume");
        assert_eq!((resumed.paused, resumed.held), (false, 0));
        let after = posted(client, channel, Some(claude), "post 5").await;
        assert!(!after.expect("post").held);
    }

    #[tokio::test]
    async fn should_start_the_count_again_at_a_post_from_the_user() {
        let daemon = TestDaemon::start().await;
        let client = &daemon.client;
        let place = Place::new(&daemon).await;
        let (channel, [claude, _]) = answering(&daemon, &place, 19, 20).await;

        post(client, channel, None, "go on").await.expect("post");
        let next = posted(client, channel, Some(claude), "going").await;

        assert!(!next.expect("post").held);
        let now = get(client, channel).await;
        assert_eq!((now.agent_posts, now.paused), (1, false));
    }

    #[tokio::test]
    async fn should_resume_at_a_post_from_the_user_after_the_held_ones() {
        let daemon = TestDaemon::start().await;
        let client = &daemon.client;
        let place = Place::new(&daemon).await;
        let (channel, [claude, _]) = answering(&daemon, &place, 22, 20).await;

        let go = posted(client, channel, None, "go on").await.expect("post");

        assert!(!go.held);
        assert!(!get(client, channel).await.paused);
        let mut all = named((2..=22).step_by(2));
        all.push("go on".into());
        has_received(&daemon, claude, &all).await;
    }

    #[tokio::test]
    async fn should_hold_what_agents_post_once_the_user_paused_it_until_resumed() {
        let daemon = TestDaemon::start().await;
        let client = &daemon.client;
        let place = Place::new(&daemon).await;
        let (channel, [claude, codex]) = answering(&daemon, &place, 3, 20).await;
        let mut ws = Ws::connect(&daemon).await;

        let paused = answer(client.channel_pause().id(channel).send().await).expect("pause");

        assert_eq!(
            (paused.paused, paused.paused_by_user, paused.held),
            (true, true, 0)
        );
        channel_changed(&mut ws, channel).await;
        let next = posted(client, channel, Some(claude), "post 4").await;
        assert!(next.expect("post").held);
        assert_eq!(get(client, channel).await.held, 1);
        has_received(&daemon, codex, &named([1, 3].into_iter())).await;
        nothing_sent(&daemon, codex).await;

        let resumed = answer(client.channel_resume().id(channel).send().await).expect("resume");

        assert_eq!(
            (resumed.paused, resumed.paused_by_user, resumed.held),
            (false, false, 0)
        );
        let mut all = named([1, 3].into_iter());
        all.push("post 4".into());
        has_received(&daemon, codex, &all).await;
    }

    #[tokio::test]
    async fn should_be_paused_by_the_user_before_anything_is_posted() {
        let daemon = TestDaemon::start().await;
        let client = &daemon.client;
        let place = Place::new(&daemon).await;
        let (channel, [claude, _]) = answering(&daemon, &place, 0, 20).await;

        answer(client.channel_pause().id(channel).send().await).expect("pause");

        let first = posted(client, channel, Some(claude), "post 1").await;
        assert!(first.expect("post").held);
        let now = get(client, channel).await;
        assert_eq!((now.paused, now.held), (true, 1));
    }

    #[tokio::test]
    async fn should_resume_what_the_user_paused_at_a_post_from_the_user() {
        let daemon = TestDaemon::start().await;
        let client = &daemon.client;
        let place = Place::new(&daemon).await;
        let (channel, _) = answering(&daemon, &place, 1, 20).await;
        answer(client.channel_pause().id(channel).send().await).expect("pause");

        let go = posted(client, channel, None, "do this instead").await;

        assert!(!go.expect("post").held);
        let now = get(client, channel).await;
        assert_eq!((now.paused, now.paused_by_user), (false, false));
    }

    #[tokio::test]
    async fn should_leave_a_channel_that_paused_itself_as_it_is_when_the_user_pauses_it_200() {
        let daemon = TestDaemon::start().await;
        let client = &daemon.client;
        let place = Place::new(&daemon).await;
        pause_after(&daemon, 2).await;
        let (channel, _) = answering(&daemon, &place, 3, 2).await;

        let paused = answer(client.channel_pause().id(channel).send().await).expect("pause");

        assert_eq!(
            (paused.paused, paused.paused_by_user, paused.held),
            (true, false, 1)
        );
    }

    #[tokio::test]
    async fn should_not_pause_in_an_archived_workspace_409() {
        let daemon = TestDaemon::start().await;
        let client = &daemon.client;
        let place = Place::new(&daemon).await;
        let channel = make(client, place.workspace.id, "impl", &[]).await;
        let archived = client
            .workspace_archive()
            .id(place.workspace.id)
            .send()
            .await;
        archived.expect("archive");

        let refused = answer(client.channel_pause().id(channel.id).send().await);

        assert_eq!(
            refused.map(|channel| channel.name),
            Err((409, Some("archived".to_owned())))
        );
    }

    #[tokio::test]
    async fn should_change_nothing_when_a_channel_that_is_not_paused_is_resumed_200() {
        let daemon = TestDaemon::start().await;
        let client = &daemon.client;
        let place = Place::new(&daemon).await;
        let (channel, _) = answering(&daemon, &place, 3, 20).await;

        let resumed = answer(client.channel_resume().id(channel).send().await).expect("resume");

        assert_eq!((resumed.agent_posts, resumed.paused), (3, false));
    }

    #[tokio::test]
    async fn should_not_resume_in_an_archived_workspace_409() {
        let daemon = TestDaemon::start().await;
        let client = &daemon.client;
        let place = Place::new(&daemon).await;
        let channel = make(client, place.workspace.id, "impl", &[]).await;
        let archived = client
            .workspace_archive()
            .id(place.workspace.id)
            .send()
            .await;
        archived.expect("archive");

        let refused = answer(client.channel_resume().id(channel.id).send().await);

        assert_eq!(
            refused.map(|channel| channel.name),
            Err((409, Some("archived".to_owned())))
        );
    }
}
