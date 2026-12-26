//! `channels`, `channel_members` and `messages` queries (spec §14).

use agentdeck_core::channel::USER;
use agentdeck_core::{ChannelId, ChannelRole, PaneId, TabId, WorkspaceId};
use rusqlite::{Connection, OptionalExtension, Row, params};

use super::{DbError, exists, new_id, now, opt_text, panes, text, workspaces};
use crate::model::{Channel, ChannelMember, Message, NewMember};

/// A channel's columns, but for its members, which [`with_members`] reads.
const COLUMNS: &str = "c.id, c.workspace_id, c.name, c.created_at,
     (SELECT m.created_at FROM messages m WHERE m.channel_id = c.id
      ORDER BY m.id DESC LIMIT 1) AS last_post_at";

fn from_row(row: &Row<'_>) -> rusqlite::Result<Channel> {
    Ok(Channel {
        id: text(row, "id")?,
        workspace_id: text(row, "workspace_id")?,
        name: row.get("name")?,
        members: Vec::new(),
        last_post_at: row.get("last_post_at")?,
        created_at: row.get("created_at")?,
    })
}

fn message(row: &Row<'_>) -> rusqlite::Result<Message> {
    Ok(Message {
        id: row.get("id")?,
        channel_id: text(row, "channel_id")?,
        pane: opt_text(row, "pane_id")?,
        author: row.get("author")?,
        text: row.get("text")?,
        created_at: row.get("created_at")?,
    })
}

/// `channel` with its members, in the order they joined.
fn with_members(conn: &Connection, mut channel: Channel) -> Result<Channel, DbError> {
    let mut stmt = conn.prepare_cached(
        "SELECT m.pane_id, m.role, p.name FROM channel_members m JOIN panes p ON p.id = m.pane_id
         WHERE m.channel_id = ?1 ORDER BY m.joined_at, m.rowid",
    )?;
    let rows = stmt.query_map([channel.id.to_string()], |row| {
        Ok(ChannelMember {
            pane: text(row, "pane_id")?,
            name: row.get("name")?,
            role: text(row, "role")?,
        })
    })?;
    channel.members = rows.collect::<rusqlite::Result<_>>()?;
    Ok(channel)
}

/// Every channel, or those of `workspace`, which must exist ([`DbError::UnknownReference`]):
/// by Workspace, oldest first, then by name.
pub fn list(conn: &Connection, workspace: Option<WorkspaceId>) -> Result<Vec<Channel>, DbError> {
    if let Some(workspace) = workspace
        && !exists(conn, "workspaces", workspace)?
    {
        return Err(DbError::UnknownReference("workspace"));
    }
    let mut stmt = conn.prepare(&format!(
        "SELECT {COLUMNS} FROM channels c JOIN workspaces w ON w.id = c.workspace_id
         WHERE ?1 IS NULL OR c.workspace_id = ?1 ORDER BY w.created_at, w.id, c.name"
    ))?;
    let channels = stmt
        .query_map([workspace.map(|id| id.to_string())], from_row)?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    channels
        .into_iter()
        .map(|channel| with_members(conn, channel))
        .collect()
}

/// One channel.
pub fn get(conn: &Connection, id: ChannelId) -> Result<Channel, DbError> {
    let channel = conn
        .query_row(
            &format!("SELECT {COLUMNS} FROM channels c WHERE c.id = ?1"),
            [id.to_string()],
            from_row,
        )
        .optional()?
        .ok_or(DbError::NotFound("channel"))?;
    with_members(conn, channel)
}

/// Makes a channel in `workspace` with `members`, all or nothing.
pub fn create(
    conn: &mut Connection,
    workspace: WorkspaceId,
    name: &str,
    members: &[NewMember],
) -> Result<Channel, DbError> {
    let tx = conn.transaction()?;
    workspaces::get(&tx, workspace)?;
    check_free(&tx, workspace, name)?;
    let id: ChannelId = new_id();
    tx.execute(
        "INSERT INTO channels (id, workspace_id, name, created_at) VALUES (?1, ?2, ?3, ?4)",
        params![id.to_string(), workspace.to_string(), name, now()],
    )?;
    for member in members {
        put_member(&tx, id, workspace, member.pane, member.role)?;
    }
    let channel = get(&tx, id)?;
    tx.commit()?;
    Ok(channel)
}

/// `name_taken` when a channel of `workspace` is called `name`.
fn check_free(conn: &Connection, workspace: WorkspaceId, name: &str) -> Result<(), DbError> {
    let taken: bool = conn.query_row(
        "SELECT EXISTS (SELECT 1 FROM channels WHERE workspace_id = ?1 AND name = ?2)",
        [workspace.to_string(), name.to_owned()],
        |row| row.get(0),
    )?;
    if taken {
        return Err(DbError::Conflict {
            code: "name_taken",
            message: format!("this workspace already has a channel called #{name}"),
        });
    }
    Ok(())
}

/// Renames channel `id`. Its own name changes nothing.
pub fn rename(conn: &Connection, id: ChannelId, name: &str) -> Result<Channel, DbError> {
    let channel = get(conn, id)?;
    if channel.name == name {
        return Ok(channel);
    }
    check_free(conn, channel.workspace_id, name)?;
    conn.execute(
        "UPDATE channels SET name = ?2 WHERE id = ?1",
        [id.to_string(), name.to_owned()],
    )?;
    get(conn, id)
}

/// Deletes channel `id` with its members and its history.
pub fn delete(conn: &Connection, id: ChannelId) -> Result<(), DbError> {
    match conn.execute("DELETE FROM channels WHERE id = ?1", [id.to_string()])? {
        0 => Err(DbError::NotFound("channel")),
        _ => Ok(()),
    }
}

/// Joins `pane` to channel `id` as `role`, or gives it that role when it is in it already.
pub fn join(
    conn: &Connection,
    id: ChannelId,
    pane: PaneId,
    role: ChannelRole,
) -> Result<Channel, DbError> {
    let channel = get(conn, id)?;
    put_member(conn, id, channel.workspace_id, pane, role)?;
    get(conn, id)
}

/// Makes `pane`, of `workspace` and running or having run an agent, a `role` of channel `id`.
/// One that joins starts at the newest message; one already in the channel keeps its place.
fn put_member(
    conn: &Connection,
    id: ChannelId,
    workspace: WorkspaceId,
    pane: PaneId,
    role: ChannelRole,
) -> Result<(), DbError> {
    let changed = conn.execute(
        "UPDATE channel_members SET role = ?3 WHERE channel_id = ?1 AND pane_id = ?2",
        [id.to_string(), pane.to_string(), role.to_string()],
    )?;
    if changed > 0 {
        return Ok(());
    }
    agent_in(conn, workspace, pane)?;
    conn.execute(
        "INSERT INTO channel_members (channel_id, pane_id, role, delivered, joined_at)
         VALUES (?1, ?2, ?3, (SELECT COALESCE(MAX(id), 0) FROM messages), ?4)",
        params![id.to_string(), pane.to_string(), role.as_str(), now()],
    )?;
    Ok(())
}

/// The name of the agent in `pane`: `unknown_pane` unless the pane is in `workspace`,
/// `no_agent` for a shell that hosts none.
fn agent_in(conn: &Connection, workspace: WorkspaceId, pane: PaneId) -> Result<String, DbError> {
    let found: Option<Option<String>> = conn
        .query_row(
            "SELECT CASE WHEN p.kind = 'agent' OR p.hosted_agent IS NOT NULL THEN p.name END
             FROM panes p JOIN tabs t ON t.id = p.tab_id
             WHERE p.id = ?1 AND t.workspace_id = ?2",
            [pane.to_string(), workspace.to_string()],
            |row| row.get(0),
        )
        .optional()?;
    found
        .ok_or(DbError::UnknownReference("pane"))?
        .ok_or_else(|| panes::no_agent(pane))
}

/// Takes `pane` out of channel `id`.
pub fn leave(conn: &Connection, id: ChannelId, pane: PaneId) -> Result<(), DbError> {
    if !exists(conn, "channels", id)? {
        return Err(DbError::NotFound("channel"));
    }
    let left = conn.execute(
        "DELETE FROM channel_members WHERE channel_id = ?1 AND pane_id = ?2",
        [id.to_string(), pane.to_string()],
    )?;
    match left {
        0 => Err(DbError::NotFound("member")),
        _ => Ok(()),
    }
}

/// Stores a post to channel `id`, by the agent in `pane`, or by the user without one.
pub fn post(
    conn: &Connection,
    id: ChannelId,
    pane: Option<PaneId>,
    body: &str,
) -> Result<Message, DbError> {
    let channel = get(conn, id)?;
    if workspaces::get(conn, channel.workspace_id)?
        .archived_at
        .is_some()
    {
        return Err(DbError::Conflict {
            code: "archived",
            message: format!(
                "#{} is in an archived workspace: unarchive it to post",
                channel.name
            ),
        });
    }
    let author = match pane {
        None => USER.to_owned(),
        Some(pane) => {
            let agent = agent_in(conn, channel.workspace_id, pane)?;
            check_can_post(&channel, pane, &agent)?;
            agent
        }
    };
    conn.execute(
        "INSERT INTO messages (channel_id, pane_id, author, text, created_at)
         VALUES (?1, ?2, ?3, ?4, ?5)",
        params![
            id.to_string(),
            pane.map(|pane| pane.to_string()),
            author,
            body,
            now()
        ],
    )?;
    Ok(conn.query_row(
        "SELECT * FROM messages WHERE id = ?1",
        [conn.last_insert_rowid()],
        message,
    )?)
}

/// Only a member posts: `not_member` for an agent outside the channel, `listen_only` for a
/// listener.
fn check_can_post(channel: &Channel, pane: PaneId, agent: &str) -> Result<(), DbError> {
    let name = &channel.name;
    match channel.members.iter().find(|member| member.pane == pane) {
        Some(member) if member.role == ChannelRole::Member => Ok(()),
        Some(_) => Err(DbError::Conflict {
            code: "listen_only",
            message: format!("{agent} only listens to #{name}: join it as a member to post"),
        }),
        None => Err(DbError::Conflict {
            code: "not_member",
            message: format!("{agent} isn't in #{name}: join it to post"),
        }),
    }
}

/// The newest `limit` messages of channel `id`, only those older than `before` when given,
/// oldest first.
pub fn messages(
    conn: &Connection,
    id: ChannelId,
    before: Option<i64>,
    limit: u32,
) -> Result<Vec<Message>, DbError> {
    if !exists(conn, "channels", id)? {
        return Err(DbError::NotFound("channel"));
    }
    let mut stmt = conn.prepare(
        "SELECT * FROM (SELECT * FROM messages WHERE channel_id = ?1 AND (?2 IS NULL OR id < ?2)
                        ORDER BY id DESC LIMIT ?3)
         ORDER BY id",
    )?;
    let rows = stmt.query_map(params![id.to_string(), before, limit], message)?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

/// The channels `pane` is in.
pub fn of_pane(conn: &Connection, pane: PaneId) -> Result<Vec<ChannelId>, DbError> {
    let mut stmt =
        conn.prepare("SELECT channel_id FROM channel_members WHERE pane_id = ?1 ORDER BY 1")?;
    let rows = stmt.query_map([pane.to_string()], |row| text(row, "channel_id"))?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

/// The channels any pane of tab `tab` is in, each once.
pub fn of_tab(conn: &Connection, tab: TabId) -> Result<Vec<ChannelId>, DbError> {
    let mut stmt = conn.prepare(
        "SELECT DISTINCT m.channel_id FROM channel_members m JOIN panes p ON p.id = m.pane_id
         WHERE p.tab_id = ?1 ORDER BY 1",
    )?;
    let rows = stmt.query_map([tab.to_string()], |row| text(row, "channel_id"))?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}
