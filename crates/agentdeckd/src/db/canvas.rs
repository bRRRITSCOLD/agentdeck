//! `canvas_nodes` queries (spec §15).

use agentdeck_core::WorkspaceId;
use rusqlite::{Connection, params};

use super::{DbError, channels, opt_text, panes, workspaces};
use crate::model::{Canvas, CanvasNode};

/// How far from the origin a node can be put, either way on each axis: far past what anyone
/// lays out, and well inside what the GUI's `f32` pixels hold exactly.
const FARTHEST: f64 = 1_000_000.0;

/// Where Workspace `workspace`'s nodes are, in the order they were first placed.
pub fn get(conn: &Connection, workspace: WorkspaceId) -> Result<Canvas, DbError> {
    workspaces::get(conn, workspace)?;
    let mut stmt = conn.prepare(
        "SELECT pane_id, channel_id, x, y FROM canvas_nodes WHERE workspace_id = ?1 ORDER BY rowid",
    )?;
    let rows = stmt.query_map([workspace.to_string()], |row| {
        Ok(CanvasNode {
            pane: opt_text(row, "pane_id")?,
            channel: opt_text(row, "channel_id")?,
            x: row.get("x")?,
            y: row.get("y")?,
        })
    })?;
    Ok(Canvas {
        nodes: rows.collect::<rusqlite::Result<_>>()?,
    })
}

/// Places `nodes` on `workspace`'s canvas, all or none, and leaves the rest where they are.
/// `unknown_pane` or `unknown_channel` for one of another Workspace, `invalid_node` for one that
/// doesn't name exactly one of them or is too far out.
pub fn place(
    conn: &mut Connection,
    workspace: WorkspaceId,
    nodes: &[CanvasNode],
) -> Result<Canvas, DbError> {
    let tx = conn.transaction()?;
    workspaces::get(&tx, workspace)?;
    for node in nodes {
        put(&tx, workspace, node)?;
    }
    let canvas = get(&tx, workspace)?;
    tx.commit()?;
    Ok(canvas)
}

fn put(conn: &Connection, workspace: WorkspaceId, node: &CanvasNode) -> Result<(), DbError> {
    let invalid = |message: &str| DbError::Invalid {
        code: "invalid_node",
        message: message.to_owned(),
    };
    let (column, id) = match (node.pane, node.channel) {
        (Some(pane), None) => {
            in_workspace(panes::workspace_of(conn, pane), workspace, "pane")?;
            ("pane_id", pane.to_string())
        }
        (None, Some(channel)) => {
            let home = channels::get(conn, channel).map(|channel| channel.workspace_id);
            in_workspace(home, workspace, "channel")?;
            ("channel_id", channel.to_string())
        }
        _ => return Err(invalid("a node is a pane or a channel")),
    };
    if node.x.abs().max(node.y.abs()) > FARTHEST {
        return Err(invalid("a node can't be more than 1000000 units out"));
    }
    conn.execute(
        &format!(
            "INSERT INTO canvas_nodes (workspace_id, {column}, x, y) VALUES (?1, ?2, ?3, ?4)
             ON CONFLICT ({column}) DO UPDATE SET x = excluded.x, y = excluded.y"
        ),
        params![workspace.to_string(), id, node.x, node.y],
    )?;
    Ok(())
}

/// Checks that an `entity` whose Workspace was looked up as `home` is one of `workspace`'s.
fn in_workspace(
    home: Result<WorkspaceId, DbError>,
    workspace: WorkspaceId,
    entity: &'static str,
) -> Result<(), DbError> {
    match home {
        Ok(home) if home == workspace => Ok(()),
        Ok(_) | Err(DbError::NotFound(_)) => Err(DbError::UnknownReference(entity)),
        Err(err) => Err(err),
    }
}
