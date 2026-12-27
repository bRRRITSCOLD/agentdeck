//! Channels, their members and their messages: `/v1/channels` (spec §14).

use agentdeck_core::channel::{POST_MAX, check_channel_name};
use agentdeck_core::ws::Entity;
use agentdeck_core::{ChannelId, PaneId, WorkspaceId};
use dropshot::{
    ClientErrorStatusCode, HttpError, HttpResponseCreated, HttpResponseDeleted, HttpResponseOk,
    Path, Query, RequestContext, TypedBody, endpoint,
};
use schemars::JsonSchema;
use serde::Deserialize;

use super::{ApiContext, Authorized, IdPath, client_error, invalid_name};
use crate::db;
use crate::model::{
    Channel, ChannelFilter, ChannelPatch, MemberRole, Message, MessagePage, NewChannel, NewMessage,
    PostedMessage,
};

/// How many messages a page holds when it isn't said, and at most.
const PAGE: u32 = 50;
const PAGE_MAX: u32 = 200;

/// `/v1/channels/{id}/members/{pane}`.
#[derive(Deserialize, JsonSchema)]
pub(crate) struct MemberPath {
    /// The channel's id.
    pub id: ChannelId,
    /// The member's pane.
    pub pane: PaneId,
}

/// Every channel, or those of the Workspace `workspace` names, by Workspace (oldest first),
/// then name. A Workspace that doesn't exist is 400 `unknown_workspace`.
#[endpoint { method = GET, path = "/v1/channels" }]
pub(crate) async fn channel_list(
    rqctx: RequestContext<ApiContext>,
    _auth: Authorized,
    query: Query<ChannelFilter>,
) -> Result<HttpResponseOk<Vec<Channel>>, HttpError> {
    let workspace = query.into_inner().workspace;
    let db = &rqctx.context().db;
    let channels = db.call(move |c| db::channels::list(c, workspace)).await?;
    Ok(HttpResponseOk(channels))
}

/// Makes a channel in a Workspace, with its first members if any: all or nothing. Refusals:
/// 400 `invalid_name`, 409 `name_taken` (a channel's name is unique in its Workspace), and
/// for a member those of `PUT /v1/channels/{id}/members/{pane}`.
#[endpoint { method = POST, path = "/v1/workspaces/{id}/channels" }]
pub(crate) async fn channel_create(
    rqctx: RequestContext<ApiContext>,
    _auth: Authorized,
    path: Path<IdPath<WorkspaceId>>,
    body: TypedBody<NewChannel>,
) -> Result<HttpResponseCreated<Channel>, HttpError> {
    let context = rqctx.context();
    let workspace = path.into_inner().id;
    let new = body.into_inner();
    check_channel_name(&new.name).map_err(invalid_name)?;
    let channel = context
        .db
        .call(move |c| db::channels::create(c, workspace, &new.name, &new.members))
        .await?;
    context.events.changed(Entity::Channel, channel.id);
    Ok(HttpResponseCreated(channel))
}

/// One channel, with its members.
#[endpoint { method = GET, path = "/v1/channels/{id}" }]
pub(crate) async fn channel_get(
    rqctx: RequestContext<ApiContext>,
    _auth: Authorized,
    path: Path<IdPath<ChannelId>>,
) -> Result<HttpResponseOk<Channel>, HttpError> {
    let id = path.into_inner().id;
    let db = &rqctx.context().db;
    let channel = db.call(move |c| db::channels::get(c, id)).await?;
    Ok(HttpResponseOk(channel))
}

/// Renames a channel. 400 `invalid_name`, 409 `name_taken`.
#[endpoint { method = PATCH, path = "/v1/channels/{id}" }]
pub(crate) async fn channel_update(
    rqctx: RequestContext<ApiContext>,
    _auth: Authorized,
    path: Path<IdPath<ChannelId>>,
    body: TypedBody<ChannelPatch>,
) -> Result<HttpResponseOk<Channel>, HttpError> {
    let context = rqctx.context();
    let id = path.into_inner().id;
    let name = body.into_inner().name;
    check_channel_name(&name).map_err(invalid_name)?;
    let channel = context
        .db
        .call(move |c| db::channels::rename(c, id, &name))
        .await?;
    context.events.changed(Entity::Channel, id);
    Ok(HttpResponseOk(channel))
}

/// Deletes a channel with its members and its history.
#[endpoint { method = DELETE, path = "/v1/channels/{id}" }]
pub(crate) async fn channel_delete(
    rqctx: RequestContext<ApiContext>,
    _auth: Authorized,
    path: Path<IdPath<ChannelId>>,
) -> Result<HttpResponseDeleted, HttpError> {
    let context = rqctx.context();
    let id = path.into_inner().id;
    context
        .db
        .call(move |c| db::channels::delete(c, id))
        .await?;
    context.events.changed(Entity::Channel, id);
    Ok(HttpResponseDeleted())
}

/// Joins a pane's agent to a channel, or changes its role in it. The pane is one of the
/// channel's Workspace (400 `unknown_pane`) that has an agent, running or exited, or hosts
/// one (409 `no_agent`). An agent that joins isn't sent what was posted before.
#[endpoint { method = PUT, path = "/v1/channels/{id}/members/{pane}" }]
pub(crate) async fn channel_member_put(
    rqctx: RequestContext<ApiContext>,
    _auth: Authorized,
    path: Path<MemberPath>,
    body: TypedBody<MemberRole>,
) -> Result<HttpResponseOk<Channel>, HttpError> {
    let context = rqctx.context();
    let MemberPath { id, pane } = path.into_inner();
    let role = body.into_inner().role;
    let channel = context
        .db
        .call(move |c| db::channels::join(c, id, pane, role))
        .await?;
    context.events.changed(Entity::Channel, id);
    Ok(HttpResponseOk(channel))
}

/// Takes a pane's agent out of a channel; 404 `not_found` when it isn't in it. What it posted
/// stays.
#[endpoint { method = DELETE, path = "/v1/channels/{id}/members/{pane}" }]
pub(crate) async fn channel_member_delete(
    rqctx: RequestContext<ApiContext>,
    _auth: Authorized,
    path: Path<MemberPath>,
) -> Result<HttpResponseDeleted, HttpError> {
    let context = rqctx.context();
    let MemberPath { id, pane } = path.into_inner();
    context
        .db
        .call(move |c| db::channels::leave(c, id, pane))
        .await?;
    context.events.changed(Entity::Channel, id);
    Ok(HttpResponseDeleted())
}

/// Posts to a channel, as the agent in `pane`, or as the user without one. The post is stored
/// before this answers, then typed into each other member's pane once its agent is idle or done.
/// As many agent posts in a row as the setting `channels.pause_after` says pause the channel,
/// which holds the agents' posts after them; the user's resumes it. Refusals: 400 `invalid_message` (blank, or over 16 KiB) and
/// `unknown_pane`; 409 `not_member`, `listen_only`, `no_agent` (a shell that hosts no agent
/// now) and `archived` (the channel's Workspace is).
#[endpoint { method = POST, path = "/v1/channels/{id}/messages" }]
pub(crate) async fn channel_post(
    rqctx: RequestContext<ApiContext>,
    _auth: Authorized,
    path: Path<IdPath<ChannelId>>,
    body: TypedBody<NewMessage>,
) -> Result<HttpResponseCreated<PostedMessage>, HttpError> {
    let context = rqctx.context();
    let id = path.into_inner().id;
    let NewMessage { text, pane } = body.into_inner();
    check_text(&text)?;
    let pause_after = context.settings.pause_after();
    let posted = context
        .db
        .call(move |c| db::channels::post(c, id, pane, &text, pause_after))
        .await?;
    context.events.changed(Entity::Channel, id);
    Ok(HttpResponseCreated(posted))
}

/// Pauses a channel for the user: agents can still post, and it holds those posts until the user
/// resumes it or posts. What was posted before still goes out. Changes nothing when it is paused
/// already. 409 `archived` when its Workspace is.
#[endpoint { method = POST, path = "/v1/channels/{id}/pause" }]
pub(crate) async fn channel_pause(
    rqctx: RequestContext<ApiContext>,
    _auth: Authorized,
    path: Path<IdPath<ChannelId>>,
) -> Result<HttpResponseOk<Channel>, HttpError> {
    let context = rqctx.context();
    let id = path.into_inner().id;
    let (channel, paused) = context.db.call(move |c| db::channels::pause(c, id)).await?;
    if paused {
        context.events.changed(Entity::Channel, id);
    }
    Ok(HttpResponseOk(channel))
}

/// Resumes a paused channel: the posts it holds go to its members, and its count of agent posts
/// starts again. Changes nothing when it isn't paused. 409 `archived` when its Workspace is.
#[endpoint { method = POST, path = "/v1/channels/{id}/resume" }]
pub(crate) async fn channel_resume(
    rqctx: RequestContext<ApiContext>,
    _auth: Authorized,
    path: Path<IdPath<ChannelId>>,
) -> Result<HttpResponseOk<Channel>, HttpError> {
    let context = rqctx.context();
    let id = path.into_inner().id;
    let (channel, resumed) = context
        .db
        .call(move |c| db::channels::resume(c, id))
        .await?;
    if resumed {
        context.events.changed(Entity::Channel, id);
    }
    Ok(HttpResponseOk(channel))
}

/// A post says something, in at most [`POST_MAX`] bytes.
fn check_text(text: &str) -> Result<(), HttpError> {
    let why = if text.trim().is_empty() {
        "a post can't be blank".to_owned()
    } else if text.len() > POST_MAX {
        format!(
            "a post can't be over {POST_MAX} bytes; this one is {}",
            text.len()
        )
    } else {
        return Ok(());
    };
    Err(client_error(
        ClientErrorStatusCode::BAD_REQUEST,
        "invalid_message",
        why,
    ))
}

/// A channel's newest messages, oldest first: `limit` of them (50 when absent, 200 at most),
/// only those older than the message `before` when given, so a page's first id gets the page
/// before it.
#[endpoint { method = GET, path = "/v1/channels/{id}/messages" }]
pub(crate) async fn channel_messages(
    rqctx: RequestContext<ApiContext>,
    _auth: Authorized,
    path: Path<IdPath<ChannelId>>,
    query: Query<MessagePage>,
) -> Result<HttpResponseOk<Vec<Message>>, HttpError> {
    let id = path.into_inner().id;
    let MessagePage { before, limit } = query.into_inner();
    let limit = limit.unwrap_or(PAGE).min(PAGE_MAX);
    let messages = rqctx
        .context()
        .db
        .call(move |c| db::channels::messages(c, id, before, limit))
        .await?;
    Ok(HttpResponseOk(messages))
}

#[cfg(test)]
mod tests {
    use super::*;

    mod check_text {
        use super::*;

        fn code(text: &str) -> Option<String> {
            check_text(text).err().and_then(|err| err.error_code)
        }

        #[test]
        fn should_take_a_post_up_to_its_limit() {
            assert_eq!(code(&"a".repeat(POST_MAX)), None);
        }

        #[test]
        fn should_refuse_a_blank_or_longer_one() {
            for text in ["", " \n\t", &"a".repeat(POST_MAX + 1)] {
                assert_eq!(code(text).as_deref(), Some("invalid_message"));
            }
        }
    }
}
