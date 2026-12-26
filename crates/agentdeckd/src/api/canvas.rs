//! Where things are on a Workspace's canvas: `/v1/workspaces/{id}/canvas` (spec §15).

use agentdeck_core::WorkspaceId;
use agentdeck_core::ws::Entity;
use dropshot::{HttpError, HttpResponseOk, Path, RequestContext, TypedBody, endpoint};

use super::{ApiContext, Authorized, IdPath};
use crate::db;
use crate::model::Canvas;

/// Where each card and hub of a Workspace's canvas is. One that was never placed isn't in it.
#[endpoint { method = GET, path = "/v1/workspaces/{id}/canvas" }]
pub(crate) async fn canvas_get(
    rqctx: RequestContext<ApiContext>,
    _auth: Authorized,
    path: Path<IdPath<WorkspaceId>>,
) -> Result<HttpResponseOk<Canvas>, HttpError> {
    let id = path.into_inner().id;
    let db = &rqctx.context().db;
    let canvas = db.call(move |c| db::canvas::get(c, id)).await?;
    Ok(HttpResponseOk(canvas))
}

/// Places the nodes it names, all or nothing, and leaves the rest where they are. Answers the
/// whole canvas and sends `changed canvas`, but for a request that names none. Refusals: 400
/// `unknown_pane` and `unknown_channel` for one that isn't the Workspace's, `invalid_node` for
/// one that names both or neither, or is more than 1000000 units out.
#[endpoint { method = PATCH, path = "/v1/workspaces/{id}/canvas" }]
pub(crate) async fn canvas_update(
    rqctx: RequestContext<ApiContext>,
    _auth: Authorized,
    path: Path<IdPath<WorkspaceId>>,
    body: TypedBody<Canvas>,
) -> Result<HttpResponseOk<Canvas>, HttpError> {
    let context = rqctx.context();
    let id = path.into_inner().id;
    let nodes = body.into_inner().nodes;
    let placed = !nodes.is_empty();
    let canvas = context
        .db
        .call(move |c| db::canvas::place(c, id, &nodes))
        .await?;
    if placed {
        context.events.changed(Entity::Canvas, id);
    }
    Ok(HttpResponseOk(canvas))
}
