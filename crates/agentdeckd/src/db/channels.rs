//! `channels`, `channel_members` and `messages` queries (spec §14).

use agentdeck_core::channel::USER;
use agentdeck_core::{ChannelId, ChannelRole, PaneId, TabId, WorkspaceId};
use rusqlite::{Connection, OptionalExtension, Row, params};

use super::{DbError, exists, new_id, now, opt_text, panes, text, workspaces};
use crate::agents::brief::{for_another, hint, not_for_you};
use crate::model::{Channel, ChannelMember, Message, NewMember, PostedMessage};

/// A channel's columns, but for its members, which [`with_members`] reads.
const COLUMNS: &str = "c.id, c.workspace_id, c.name, c.created_at,
     (SELECT m.created_at FROM messages m WHERE m.channel_id = c.id
      ORDER BY m.id DESC LIMIT 1) AS last_post_at,
     c.agent_posts, c.paused_after IS NOT NULL AS paused, c.paused_by_user,
     (SELECT COUNT(*) FROM messages m WHERE m.channel_id = c.id AND m.id > c.paused_after) AS held";

/// What waits for each member: the messages after its place, less its own, and less those a
/// paused channel holds. `cm`, `c` and `m` are the member, its channel and the message.
const WAITING: &str = "channel_members cm JOIN channels c ON c.id = cm.channel_id
     JOIN messages m ON m.channel_id = cm.channel_id AND m.id > cm.delivered
       AND m.pane_id IS NOT cm.pane_id AND (c.paused_after IS NULL OR m.id <= c.paused_after)";

/// The most one message typed into a pane holds: this many posts, and this many bytes unless
/// its first post alone is longer.
const BATCH_POSTS: usize = 20;
const BATCH_BYTES: usize = 32 * 1024;

fn from_row(row: &Row<'_>) -> rusqlite::Result<Channel> {
    Ok(Channel {
        id: text(row, "id")?,
        workspace_id: text(row, "workspace_id")?,
        name: row.get("name")?,
        members: Vec::new(),
        agent_posts: row.get("agent_posts")?,
        paused: row.get("paused")?,
        paused_by_user: row.get("paused_by_user")?,
        held: row.get("held")?,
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

/// `archived` when the Workspace `channel` is in is.
fn check_not_archived(conn: &Connection, channel: &Channel) -> Result<(), DbError> {
    let workspace = workspaces::get(conn, channel.workspace_id)?;
    if workspace.archived_at.is_none() {
        return Ok(());
    }
    Err(DbError::Conflict {
        code: "archived",
        message: format!(
            "#{} is in an archived workspace: unarchive it first",
            channel.name
        ),
    })
}

/// Stores a post to channel `id`, by the agent in `pane`, or by the user without one, and
/// whether the channel holds it. The agent post that brings the count in a row to `pause_after`
/// or more pauses the channel after it, unless that is 0; one from the user starts the count
/// again and resumes it.
pub fn post(
    conn: &mut Connection,
    id: ChannelId,
    pane: Option<PaneId>,
    body: &str,
    pause_after: u32,
) -> Result<PostedMessage, DbError> {
    let tx = conn.transaction()?;
    let channel = get(&tx, id)?;
    check_not_archived(&tx, &channel)?;
    let message = insert(&tx, &channel, pane, body)?;
    if pane.is_none() {
        restart_count(&tx, id)?;
    } else {
        tx.execute(
            "UPDATE channels SET agent_posts = agent_posts + 1,
               paused_after = COALESCE(paused_after, IIF(?2 > 0 AND agent_posts + 1 >= ?2, ?3, NULL))
             WHERE id = ?1",
            params![id.to_string(), pause_after, message.id],
        )?;
    }
    tx.commit()?;
    Ok(PostedMessage {
        message,
        held: channel.paused && pane.is_some(),
    })
}

/// Starts channel `id`'s count of agent posts again, which resumes it if it was paused.
fn restart_count(conn: &Connection, id: ChannelId) -> Result<(), DbError> {
    conn.execute(
        "UPDATE channels SET agent_posts = 0, paused_after = NULL, paused_by_user = 0
         WHERE id = ?1",
        [id.to_string()],
    )?;
    Ok(())
}

/// Pauses channel `id` for the user after its newest post, so what was posted still goes out; and
/// whether it did. One that is paused already stays as it is.
pub fn pause(conn: &Connection, id: ChannelId) -> Result<(Channel, bool), DbError> {
    let channel = get(conn, id)?;
    check_not_archived(conn, &channel)?;
    if channel.paused {
        return Ok((channel, false));
    }
    conn.execute(
        "UPDATE channels SET paused_by_user = 1,
           paused_after = (SELECT COALESCE(MAX(id), 0) FROM messages WHERE channel_id = ?1)
         WHERE id = ?1",
        [id.to_string()],
    )?;
    Ok((get(conn, id)?, true))
}

/// Resumes channel `id`, releasing what it holds; and whether it was paused.
pub fn resume(conn: &Connection, id: ChannelId) -> Result<(Channel, bool), DbError> {
    let channel = get(conn, id)?;
    check_not_archived(conn, &channel)?;
    if !channel.paused {
        return Ok((channel, false));
    }
    restart_count(conn, id)?;
    Ok((get(conn, id)?, true))
}

/// Adds a post to `channel`.
fn insert(
    conn: &Connection,
    channel: &Channel,
    pane: Option<PaneId>,
    body: &str,
) -> Result<Message, DbError> {
    let author = match pane {
        None => USER.to_owned(),
        Some(pane) => {
            let agent = agent_in(conn, channel.workspace_id, pane)?;
            check_can_post(channel, pane, &agent)?;
            agent
        }
    };
    conn.execute(
        "INSERT INTO messages (channel_id, pane_id, author, text, created_at)
         VALUES (?1, ?2, ?3, ?4, ?5)",
        params![
            channel.id.to_string(),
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

/// Every pane something waits for, whether or not its agent is ready for it.
pub fn waiting_panes(conn: &Connection) -> Result<Vec<PaneId>, DbError> {
    let mut stmt = conn.prepare_cached(&format!("SELECT DISTINCT cm.pane_id FROM {WAITING}"))?;
    let rows = stmt.query_map([], |row| text(row, "pane_id"))?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

/// Posts taken for a member, as the one message they are typed as.
#[derive(Debug, PartialEq, Eq)]
pub struct Waiting {
    /// The message: each post starting a line, `#impl (lead): …`, oldest first, then the
    /// [`hint`] about them.
    pub text: String,
    /// How many posts it holds.
    pub posts: usize,
    /// How far the member's place moved in each channel.
    pub moved: Vec<Moved>,
}

/// A member's place in a channel, before and after posts were taken for it.
#[derive(Debug, PartialEq, Eq)]
pub struct Moved {
    channel: ChannelId,
    from: i64,
    to: i64,
}

/// A post that waits for a member.
struct Post {
    id: i64,
    channel: ChannelId,
    /// That channel's name.
    name: String,
    /// The member's role in it.
    role: ChannelRole,
    /// The member's place in it.
    delivered: i64,
    /// How it is typed.
    line: String,
    /// What it says.
    body: String,
}

/// Takes what waits for `pane`, across its channels, and moves its places past it; `None` when
/// nothing does. What doesn't fit in one message keeps waiting.
pub fn take_waiting(conn: &mut Connection, pane: PaneId) -> Result<Option<Waiting>, DbError> {
    let tx = conn.transaction()?;
    let posts = {
        let mut stmt = tx.prepare_cached(&format!(
            "SELECT m.id, m.channel_id, cm.delivered, cm.role, c.name, m.author, m.text
             FROM {WAITING}
             WHERE cm.pane_id = ?1 ORDER BY m.id LIMIT ?2"
        ))?;
        let limit = i64::try_from(BATCH_POSTS).expect("a small number");
        let rows = stmt.query_map(params![pane.to_string(), limit], |row| {
            let (name, author, body): (String, String, String) =
                (row.get("name")?, row.get("author")?, row.get("text")?);
            Ok(Post {
                id: row.get("id")?,
                channel: text(row, "channel_id")?,
                role: text(row, "role")?,
                delivered: row.get("delivered")?,
                line: format!("#{name} ({author}): {body}"),
                body,
                name,
            })
        })?;
        rows.collect::<rusqlite::Result<Vec<_>>>()?
    };
    if posts.is_empty() {
        return Ok(None);
    }
    let agent: String = tx.query_row(
        "SELECT name FROM panes WHERE id = ?1",
        [pane.to_string()],
        |row| row.get(0),
    )?;
    let others = others(&tx, pane)?;
    let waiting = batch(&agent, &others, posts);
    for moved in &waiting.moved {
        set_delivered(&tx, pane, moved.channel, moved.from, moved.to)?;
    }
    tx.commit()?;
    Ok(Some(waiting))
}

/// The other members of each channel `pane` is in, by name, in the order they joined.
fn others(conn: &Connection, pane: PaneId) -> Result<Vec<(ChannelId, String)>, DbError> {
    let mut stmt = conn.prepare_cached(
        "SELECT o.channel_id, p.name FROM channel_members cm
         JOIN channel_members o ON o.channel_id = cm.channel_id AND o.pane_id <> cm.pane_id
         JOIN panes p ON p.id = o.pane_id
         WHERE cm.pane_id = ?1 ORDER BY o.joined_at, o.rowid",
    )?;
    let rows = stmt.query_map([pane.to_string()], |row| {
        Ok((text(row, "channel_id")?, row.get("name")?))
    })?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

/// `posts`, oldest first and at least one, as one message to the agent called `agent`, less
/// those past [`BATCH_BYTES`]. `others` are the other members of its channels.
fn batch(agent: &str, others: &[(ChannelId, String)], posts: Vec<Post>) -> Waiting {
    let mut lines: Vec<String> = Vec::new();
    let mut bytes = 0;
    let mut moved: Vec<Moved> = Vec::new();
    let mut channels: Vec<(String, ChannelRole)> = Vec::new();
    // Whom each post that isn't for this agent is for.
    let mut for_others: Vec<&str> = Vec::new();
    for post in posts {
        bytes += post.line.len() + 1;
        if !lines.is_empty() && bytes > BATCH_BYTES {
            break;
        }
        let there: Vec<&str> = (others.iter())
            .filter(|(channel, _)| *channel == post.channel)
            .map(|(_, name)| name.as_str())
            .collect();
        for_others.extend(for_another(agent, &there, &post.body));
        lines.push(post.line);
        match moved.iter_mut().find(|moved| moved.channel == post.channel) {
            Some(moved) => moved.to = post.id,
            None => {
                moved.push(Moved {
                    channel: post.channel,
                    from: post.delivered,
                    to: post.id,
                });
                channels.push((post.name, post.role));
            }
        }
    }
    let posts = lines.len();
    let channels: Vec<_> = (channels.iter())
        .map(|(name, role)| (name.as_str(), *role))
        .collect();
    lines.push(if for_others.len() == posts {
        not_for_you(agent, channels.len() > 1, posts, &once(for_others))
    } else {
        let there = (others.iter())
            .filter(|(channel, _)| moved.iter().any(|moved| moved.channel == *channel))
            .map(|(_, name)| name.as_str());
        hint(agent, &channels, posts, &once(there))
    });
    Waiting {
        text: lines.join("\n"),
        posts,
        moved,
    }
}

/// Each of `names` once, in order.
fn once<'a>(names: impl IntoIterator<Item = &'a str>) -> Vec<&'a str> {
    let mut once: Vec<&str> = Vec::new();
    for name in names {
        if !once.contains(&name) {
            once.push(name);
        }
    }
    once
}

/// Moves `pane`'s place in `channel`, unless it isn't at `from` any more.
fn set_delivered(
    conn: &Connection,
    pane: PaneId,
    channel: ChannelId,
    from: i64,
    to: i64,
) -> Result<(), DbError> {
    conn.execute(
        "UPDATE channel_members SET delivered = ?4
         WHERE pane_id = ?1 AND channel_id = ?2 AND delivered = ?3",
        params![pane.to_string(), channel.to_string(), from, to],
    )?;
    Ok(())
}

/// Puts `pane`'s places back: what [`take_waiting`] took wasn't typed.
pub fn put_back(conn: &Connection, pane: PaneId, moved: &[Moved]) -> Result<(), DbError> {
    for moved in moved {
        set_delivered(conn, pane, moved.channel, moved.to, moved.from)?;
    }
    Ok(())
}

/// Moves `pane`'s places to the newest message: nothing posted before now is meant for the
/// agent that starts in it.
pub fn skip_waiting(conn: &Connection, pane: PaneId) -> Result<(), DbError> {
    conn.execute(
        "UPDATE channel_members SET delivered = (SELECT COALESCE(MAX(id), 0) FROM messages)
         WHERE pane_id = ?1",
        [pane.to_string()],
    )?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    mod batch {
        use super::*;

        fn channel(n: u128) -> ChannelId {
            uuid::Uuid::from_u128(n).into()
        }

        fn post(id: i64, in_channel: u128, line: &str) -> Post {
            Post {
                id,
                channel: channel(in_channel),
                name: format!("c{in_channel}"),
                role: ChannelRole::Member,
                delivered: 3,
                line: line.to_owned(),
                body: line.to_owned(),
            }
        }

        #[test]
        fn should_put_each_post_on_its_line_and_move_each_channel_to_its_last() {
            let posts = vec![
                post(4, 1, "#impl (lead): one\ntwo"),
                post(5, 2, "#review (user): three"),
                post(9, 1, "#impl (codex): four"),
            ];

            let waiting = batch("claude", &[], posts);

            let both = [("c1", ChannelRole::Member), ("c2", ChannelRole::Member)];
            assert_eq!(
                waiting.text,
                format!(
                    "#impl (lead): one\ntwo\n#review (user): three\n#impl (codex): four\n{}",
                    hint("claude", &both, 3, &[])
                )
            );
            assert_eq!(waiting.posts, 3);
            let moved = |in_channel, to| Moved {
                channel: channel(in_channel),
                from: 3,
                to,
            };
            assert_eq!(waiting.moved, [moved(1, 9), moved(2, 5)]);
        }

        #[test]
        fn should_leave_what_does_not_fit_for_the_next() {
            let half = "a".repeat(BATCH_BYTES / 2 - 1);
            let posts = vec![post(4, 1, &half), post(5, 1, &half), post(6, 1, "b")];

            let waiting = batch("claude", &[], posts);

            assert_eq!((waiting.posts, waiting.moved[0].to), (2, 5));
        }

        #[test]
        fn should_hint_only_at_the_channels_of_the_posts_it_holds() {
            let half = "a".repeat(BATCH_BYTES / 2 - 1);
            let posts = vec![post(4, 1, &half), post(5, 1, &half), post(6, 2, "b")];

            let waiting = batch("claude", &[], posts);

            let only = hint("claude", &[("c1", ChannelRole::Member)], 2, &[]);
            assert!(waiting.text.ends_with(&format!("a\n{only}")));
        }

        #[test]
        fn should_name_once_each_other_member_of_the_posts_channels() {
            let member = |in_channel, name: &str| (channel(in_channel), name.to_owned());
            let others = [
                member(1, "lead"),
                member(3, "docs"),
                member(2, "lead"),
                member(2, "review"),
            ];

            let waiting = batch("claude", &others, vec![post(4, 1, "a"), post(5, 2, "b")]);

            let both = [("c1", ChannelRole::Member), ("c2", ChannelRole::Member)];
            let hint = hint("claude", &both, 2, &["lead", "review"]);
            assert_eq!(waiting.text, format!("a\nb\n{hint}"));
        }

        #[test]
        fn should_say_so_when_every_post_is_for_another_agent() {
            let others = [
                (channel(1), "lead".to_owned()),
                (channel(2), "review".to_owned()),
            ];
            let typed = |posts| batch("claude", &others, posts).text;

            let all = vec![
                post(4, 1, "lead, a?"),
                post(5, 1, "lead: b"),
                post(6, 2, "@review c"),
            ];
            let not_mine = not_for_you("claude", true, 3, &["lead", "review"]);
            assert_eq!(
                typed(all),
                format!("lead, a?\nlead: b\n@review c\n{not_mine}")
            );

            // Who isn't in a post's channel can't be whom it is for.
            for second in ["b?", "review, b?"] {
                let some = vec![post(4, 1, "lead, a?"), post(5, 1, second)];
                let hint = hint("claude", &[("c1", ChannelRole::Member)], 2, &["lead"]);
                assert_eq!(typed(some), format!("lead, a?\n{second}\n{hint}"));
            }
        }

        #[test]
        fn should_take_a_first_post_however_long() {
            let long = "a".repeat(BATCH_BYTES + 1);

            let waiting = batch("claude", &[], vec![post(4, 1, &long), post(5, 1, "b")]);

            assert_eq!(waiting.posts, 1);
        }
    }
}
