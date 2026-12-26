//! Channels as the GUI reads and changes them (spec §14).

use agentdeck_core::{ChannelId, PaneId};

use crate::error::none_if_older;
use crate::types::{Channel, InputWhen, Message, NewMessage, PaneInput};
use crate::{ApiError, Client};

/// Every Workspace's channels, by Workspace, then name. A daemon older than the route has none
/// to give, and lists none rather than failing.
pub async fn list(client: &Client) -> Result<Vec<Channel>, ApiError> {
    none_if_older(client.channel_list().send().await)
}

/// The newest `limit` posts of `channel`, or those just before the post `before`; oldest first.
pub async fn posts(
    client: &Client,
    channel: ChannelId,
    before: Option<i64>,
    limit: u32,
) -> Result<Vec<Message>, ApiError> {
    let mut request = client.channel_messages().id(channel).limit(limit);
    if let Some(before) = before {
        request = request.before(before);
    }
    Ok(request.send().await?.into_inner())
}

/// Posts `text` to `channel` as the user, which resumes a paused one.
pub async fn post(client: &Client, channel: ChannelId, text: String) -> Result<(), ApiError> {
    let body = NewMessage { text, pane: None };
    client.channel_post().id(channel).body(body).send().await?;
    Ok(())
}

/// Takes `pane`'s agent out of `channel`.
pub async fn leave(client: &Client, channel: ChannelId, pane: PaneId) -> Result<(), ApiError> {
    let leaving = client.channel_member_delete().id(channel).pane(pane);
    leaving.send().await?;
    Ok(())
}

/// Submits `text` to the agent in `pane` once it is idle (spec §4 `when: "idle"`).
pub async fn send_to_agent(client: &Client, pane: PaneId, text: String) -> Result<(), ApiError> {
    let body = PaneInput {
        text,
        when: InputWhen::Idle,
        submit: true,
    };
    client.pane_input().id(pane).body(body).send().await?;
    Ok(())
}
