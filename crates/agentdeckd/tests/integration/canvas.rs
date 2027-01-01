//! Where things are on a Workspace's canvas (spec §15): `GET` and `PATCH
//! /v1/workspaces/{id}/canvas`, and `changed canvas`.

use std::time::Duration;

use agentdeck_client::Client;
use agentdeck_client::types::{Canvas, CanvasNode, Channel, NewChannel};
use agentdeck_core::ws::{Entity, ServerMessage};
use agentdeck_core::{Agent, ChannelId, PaneId, WorkspaceId};

use crate::support::terminal::Place;
use crate::support::ws::{Frame, Ws};
use crate::support::{TestDaemon, error_response};

fn card(pane: PaneId, x: f64, y: f64) -> CanvasNode {
    CanvasNode {
        pane: Some(pane),
        channel: None,
        x,
        y,
    }
}

fn hub(channel: ChannelId, x: f64, y: f64) -> CanvasNode {
    CanvasNode {
        pane: None,
        channel: Some(channel),
        x,
        y,
    }
}

async fn read(client: &Client, workspace: WorkspaceId) -> Vec<CanvasNode> {
    let canvas = client.canvas_get().id(workspace).send().await;
    canvas.expect("read the canvas").into_inner().nodes
}

/// The whole canvas once `nodes` are placed, or the refusal's status and `error_code`.
async fn place(
    client: &Client,
    workspace: WorkspaceId,
    nodes: Vec<CanvasNode>,
) -> Result<Vec<CanvasNode>, (u16, Option<String>)> {
    let request = client.canvas_update().id(workspace).body(Canvas { nodes });
    match request.send().await {
        Ok(canvas) => Ok(canvas.into_inner().nodes),
        refusal => {
            let (status, body) = error_response(refusal);
            Err((status, body.error_code))
        }
    }
}

async fn channel(client: &Client, workspace: WorkspaceId) -> Channel {
    client
        .channel_create()
        .id(workspace)
        .body(NewChannel {
            name: "impl".into(),
            members: Vec::new(),
        })
        .send()
        .await
        .expect("make a channel")
        .into_inner()
}

fn refused(code: &str) -> Result<Vec<CanvasNode>, (u16, Option<String>)> {
    Err((400, Some(code.to_owned())))
}

mod places {
    use super::*;

    #[tokio::test]
    async fn should_keep_the_place_of_each_node_it_is_given_and_leave_the_rest() {
        let daemon = TestDaemon::start().await;
        let ws = Place::new(&daemon).await;
        let id = ws.workspace.id;
        let one = ws.launch(&daemon.client, Agent::Claude).await.id;
        let two = ws.launch(&daemon.client, Agent::Claude).await.id;
        let channel = channel(&daemon.client, id).await.id;
        assert_eq!(read(&daemon.client, id).await, []);

        let first = vec![card(one, 10.5, -20.0), hub(channel, 640.0, 0.0)];
        let placed = place(&daemon.client, id, first.clone()).await;
        assert_eq!(placed.expect("place them"), first);
        let moved = vec![card(one, 0.0, 0.0), card(two, 700.0, 400.0)];
        place(&daemon.client, id, moved).await.expect("place them");

        assert_eq!(
            read(&daemon.client, id).await,
            [
                card(one, 0.0, 0.0),
                hub(channel, 640.0, 0.0),
                card(two, 700.0, 400.0)
            ]
        );
    }

    #[tokio::test]
    async fn should_send_changed_canvas_with_the_workspaces_id() {
        let daemon = TestDaemon::start().await;
        let ws = Place::new(&daemon).await;
        let id = ws.workspace.id;
        let channel = channel(&daemon.client, id).await.id;
        let mut socket = Ws::connect(&daemon).await;

        let none = place(&daemon.client, id, Vec::new()).await;
        none.expect("placing nothing is allowed");
        let sent = socket
            .quiet_but_for_pr_sync(Duration::from_millis(300))
            .await;
        assert!(sent.is_none(), "placing nothing changes nothing");
        let placed = place(&daemon.client, id, vec![hub(channel, 1.0, 2.0)]).await;
        placed.expect("place it");

        let changed = ServerMessage::Changed {
            entity: Entity::Canvas,
            id: id.to_string(),
        };
        let first = socket.next().await;
        assert!(matches!(first, Frame::Message(message) if message == changed));
    }

    #[tokio::test]
    async fn should_forget_a_place_with_its_pane_or_channel() {
        let daemon = TestDaemon::start().await;
        let ws = Place::new(&daemon).await;
        let id = ws.workspace.id;
        let pane = ws.launch(&daemon.client, Agent::Claude).await.id;
        let kept = ws.launch(&daemon.client, Agent::Claude).await.id;
        let channel = channel(&daemon.client, id).await.id;
        let nodes = vec![
            card(pane, 1.0, 1.0),
            hub(channel, 2.0, 2.0),
            card(kept, 3.0, 3.0),
        ];
        place(&daemon.client, id, nodes).await.expect("place them");

        let closed = daemon.client.pane_delete().id(pane).send().await;
        closed.expect("close the pane");
        let deleted = daemon.client.channel_delete().id(channel).send().await;
        deleted.expect("delete the channel");

        assert_eq!(read(&daemon.client, id).await, [card(kept, 3.0, 3.0)]);
    }

    mod refusals {
        use super::*;

        #[tokio::test]
        async fn should_place_nothing_when_one_node_isnt_the_workspaces() {
            let daemon = TestDaemon::start().await;
            let ws = Place::new(&daemon).await;
            let other = Place::new(&daemon).await;
            let id = ws.workspace.id;
            let mine = ws.launch(&daemon.client, Agent::Claude).await.id;
            let theirs = other.launch(&daemon.client, Agent::Claude).await.id;
            let hub_of_theirs = channel(&daemon.client, other.workspace.id).await.id;

            for (theirs, code) in [
                (card(theirs, 1.0, 1.0), "unknown_pane"),
                (hub(hub_of_theirs, 1.0, 1.0), "unknown_channel"),
            ] {
                let nodes = vec![card(mine, 5.0, 5.0), theirs];
                let placed = place(&daemon.client, id, nodes).await;
                assert_eq!(placed, refused(code));
            }
            assert_eq!(read(&daemon.client, id).await, []);
        }

        #[tokio::test]
        async fn should_refuse_a_node_that_isnt_one_thing_or_is_too_far_out() {
            let daemon = TestDaemon::start().await;
            let ws = Place::new(&daemon).await;
            let id = ws.workspace.id;
            let pane = ws.launch(&daemon.client, Agent::Claude).await.id;
            let channel = channel(&daemon.client, id).await.id;
            let both = CanvasNode {
                channel: Some(channel),
                ..card(pane, 0.0, 0.0)
            };
            let neither = CanvasNode {
                pane: None,
                ..card(pane, 0.0, 0.0)
            };

            for node in [both, neither, card(pane, 0.0, -1_000_000.5)] {
                let placed = place(&daemon.client, id, vec![node]).await;
                assert_eq!(placed, refused("invalid_node"));
            }
        }

        #[tokio::test]
        async fn should_answer_404_for_a_workspace_that_doesnt_exist() {
            let daemon = TestDaemon::start().await;
            let gone: WorkspaceId = uuid::Uuid::now_v7().into();

            let read = daemon.client.canvas_get().id(gone).send().await;
            let (status, _) = error_response(read);
            assert_eq!(status, 404);
            let placed = place(&daemon.client, gone, Vec::new()).await;
            assert_eq!(placed, Err((404, Some("not_found".into()))));
        }
    }
}
