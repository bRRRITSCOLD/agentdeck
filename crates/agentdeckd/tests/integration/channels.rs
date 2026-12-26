//! Channels, their members and messages, and the names agents go by (spec §14), with the stub
//! agents. Nothing is typed into a pane here: these are the rows and the events.

use agentdeck_client::types::{
    Channel, ChannelPatch, MemberRole, Message, NewChannel, NewMember, NewMessage, Pane, PanePatch,
};
use agentdeck_client::{Client, Error, ResponseValue};
use agentdeck_core::ws::{Entity, ServerMessage};
use agentdeck_core::{Agent, ChannelId, ChannelRole, PaneId, WorkspaceId};

use crate::support::terminal::{Place, eventually, printed, sh};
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
    let posted = client
        .channel_post()
        .id(id)
        .body(NewMessage {
            text: text.into(),
            pane,
        })
        .send()
        .await;
    answer(posted).map(|posted| posted.message)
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
    let body = PanePatch { name: name.into() };
    answer(client.pane_update().id(pane).body(body).send().await)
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
