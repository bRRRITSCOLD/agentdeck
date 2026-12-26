//! `panes` queries.

use std::collections::HashSet;

use agentdeck_core::channel::default_agent_name;
use agentdeck_core::{Agent, AgentState, PaneId, TabId, WorkspaceId};
use rusqlite::{Connection, OptionalExtension, Row, params};

use super::{DbError, channels, new_id, now, opt_text, text};
use crate::model::{NewPane, Pane, PanePatch};

const COLUMNS: &str = "id, tab_id, kind, agent, hosted_agent, argv, cwd, folder, session_id, \
                       state, title, exit_code, created_at, name, orchestrator";

fn from_row(row: &Row<'_>) -> rusqlite::Result<Pane> {
    let argv: String = row.get("argv")?;
    let argv = serde_json::from_str(&argv).map_err(|err| {
        rusqlite::Error::FromSqlConversionFailure(0, rusqlite::types::Type::Text, err.into())
    })?;
    let cwd: String = row.get("cwd")?;
    // NULL until a read differs from where it started: `cwd` then (spec §3).
    let folder: Option<String> = row.get("folder")?;
    Ok(Pane {
        id: text(row, "id")?,
        name: row.get("name")?,
        orchestrator: row.get("orchestrator")?,
        tab_id: text(row, "tab_id")?,
        kind: text(row, "kind")?,
        agent: opt_text(row, "agent")?,
        hosted_agent: opt_text(row, "hosted_agent")?,
        last_hosted: None,
        argv,
        folder: folder.unwrap_or_else(|| cwd.clone()),
        cwd,
        session_id: row.get("session_id")?,
        state: text(row, "state")?,
        title: row.get("title")?,
        exit_code: row.get("exit_code")?,
        last_line: None,
        active_at: None,
        state_at: None,
        branch: None,
        repository: None,
        created_at: row.get("created_at")?,
    })
}

/// The workspace a new pane in `new`'s tab belongs to; `unknown_tab` when the tab doesn't
/// exist.
fn workspace_for(conn: &Connection, new: &NewPane) -> Result<WorkspaceId, DbError> {
    let workspace: Option<WorkspaceId> = conn
        .query_row(
            "SELECT workspace_id FROM tabs WHERE id = ?1",
            [new.tab_id.to_string()],
            |row| text(row, "workspace_id"),
        )
        .optional()?;
    workspace.ok_or(DbError::UnknownReference("tab"))
}

/// The workspace pane `id`'s tab is in.
pub fn workspace_of(conn: &Connection, id: PaneId) -> Result<WorkspaceId, DbError> {
    conn.query_row(
        "SELECT t.workspace_id FROM panes p JOIN tabs t ON t.id = p.tab_id WHERE p.id = ?1",
        [id.to_string()],
        |row| text(row, "workspace_id"),
    )
    .optional()?
    .ok_or(DbError::NotFound("pane"))
}

/// The current folder of every pane in Workspace `workspace`'s tabs, exited ones included:
/// its last known `folder`, else the `cwd` it launched in (spec §3), each once.
pub fn folders_in(conn: &Connection, workspace: WorkspaceId) -> Result<Vec<String>, DbError> {
    let mut stmt = conn.prepare(
        "SELECT DISTINCT COALESCE(p.folder, p.cwd) FROM panes p JOIN tabs t ON t.id = p.tab_id
         WHERE t.workspace_id = ?1 ORDER BY 1",
    )?;
    let rows = stmt.query_map([workspace.to_string()], |row| row.get(0))?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

/// The Workspace tab `id` is in; `None` once the tab is gone.
pub fn workspace_of_tab(conn: &Connection, id: TabId) -> Result<Option<WorkspaceId>, DbError> {
    Ok(conn
        .query_row(
            "SELECT workspace_id FROM tabs WHERE id = ?1",
            [id.to_string()],
            |row| text(row, "workspace_id"),
        )
        .optional()?)
}

/// The `no_agent` refusal for shell pane `id`, which hosts no agent.
pub fn no_agent(id: PaneId) -> DbError {
    DbError::Conflict {
        code: "no_agent",
        message: format!("pane {id} is a shell hosting no agent"),
    }
}

/// Whether an agent of `workspace` is called `name` (spec §14).
fn name_taken(conn: &Connection, workspace: WorkspaceId, name: &str) -> rusqlite::Result<bool> {
    conn.query_row(
        "SELECT EXISTS (SELECT 1 FROM panes p JOIN tabs t ON t.id = p.tab_id
                        WHERE t.workspace_id = ?1 AND p.name = ?2)",
        [workspace.to_string(), name.to_owned()],
        |row| row.get(0),
    )
}

/// `name_taken` when an agent of `workspace` is called `name`.
fn check_free(conn: &Connection, workspace: WorkspaceId, name: &str) -> Result<(), DbError> {
    if name_taken(conn, workspace, name)? {
        return Err(DbError::Conflict {
            code: "name_taken",
            message: format!("this workspace already has an agent called {name}"),
        });
    }
    Ok(())
}

/// The name a pane of `workspace` gets when `agent` first runs in it.
fn free_name(conn: &Connection, workspace: WorkspaceId, agent: Agent) -> Result<String, DbError> {
    let mut stmt = conn.prepare(
        "SELECT p.name FROM panes p JOIN tabs t ON t.id = p.tab_id
         WHERE t.workspace_id = ?1 AND p.name IS NOT NULL",
    )?;
    let taken = stmt
        .query_map([workspace.to_string()], |row| row.get(0))?
        .collect::<rusqlite::Result<HashSet<String>>>()?;
    Ok(default_agent_name(agent, |name| taken.contains(name)))
}

/// Renames pane `id`'s agent and marks it as an orchestrator or not, as `patch` says; `no_agent`
/// for a shell that never ran one. Its own name is free to it.
pub fn update(conn: &Connection, id: PaneId, patch: &PanePatch) -> Result<Pane, DbError> {
    let Some(current) = get(conn, id)?.name else {
        return Err(no_agent(id));
    };
    if let Some(name) = patch.name.as_ref().filter(|name| **name != current) {
        check_free(conn, workspace_of(conn, id)?, name)?;
    }
    conn.execute(
        "UPDATE panes SET name = COALESCE(?2, name), orchestrator = COALESCE(?3, orchestrator)
         WHERE id = ?1",
        params![id.to_string(), patch.name, patch.orchestrator],
    )?;
    get(conn, id)
}

/// Adds a pane to its tab, before its process starts: `argv` is what will be launched and
/// `session_id` the agent session it starts on. An agent pane gets the name asked for, else
/// one after its agent. Returns it with the workspace its tab is in.
pub fn create(
    conn: &Connection,
    new: &NewPane,
    argv: &[String],
    session_id: Option<&str>,
) -> Result<(Pane, WorkspaceId), DbError> {
    let workspace = workspace_for(conn, new)?;
    let name = match (&new.name, new.agent) {
        (Some(name), _) => {
            check_free(conn, workspace, name)?;
            Some(name.clone())
        }
        (None, Some(agent)) => Some(free_name(conn, workspace, agent)?),
        (None, None) => None,
    };
    let id: PaneId = new_id();
    conn.execute(
        "INSERT INTO panes (id, tab_id, kind, agent, argv, cwd, session_id, created_at, name)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
        params![
            id.to_string(),
            new.tab_id.to_string(),
            new.kind.as_str(),
            new.agent.map(|agent| agent.as_str()),
            serde_json::to_string(argv).expect("a string list always serializes"),
            new.cwd,
            session_id,
            now(),
            name,
        ],
    )?;
    Ok((get(conn, id)?, workspace))
}

/// One pane.
pub fn get(conn: &Connection, id: PaneId) -> Result<Pane, DbError> {
    conn.query_row(
        &format!("SELECT {COLUMNS} FROM panes WHERE id = ?1"),
        [id.to_string()],
        from_row,
    )
    .optional()?
    .ok_or(DbError::NotFound("pane"))
}

/// Every pane's id.
pub fn ids(conn: &Connection) -> Result<Vec<PaneId>, DbError> {
    let mut stmt = conn.prepare("SELECT id FROM panes")?;
    let rows = stmt.query_map([], |row| text(row, "id"))?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

/// Every pane whose process hadn't exited when the daemon last stopped, with its
/// workspace, oldest first: the panes to resume (spec §6).
pub fn resumable(conn: &Connection) -> Result<Vec<(Pane, WorkspaceId)>, DbError> {
    let mut stmt = conn.prepare(
        "SELECT p.*, t.workspace_id FROM panes p JOIN tabs t ON t.id = p.tab_id
         WHERE p.state <> 'exited' ORDER BY p.created_at, p.id",
    )?;
    let rows = stmt.query_map([], |row| Ok((from_row(row)?, text(row, "workspace_id")?)))?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

/// Every session id a pane has.
pub fn session_ids(conn: &Connection) -> Result<HashSet<String>, DbError> {
    let mut stmt = conn.prepare("SELECT session_id FROM panes WHERE session_id IS NOT NULL")?;
    let rows = stmt.query_map([], |row| row.get(0))?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

/// Records the agent session a pane runs.
pub fn set_session_id(conn: &Connection, id: PaneId, session_id: &str) -> Result<(), DbError> {
    conn.execute(
        "UPDATE panes SET session_id = ?2 WHERE id = ?1",
        params![id.to_string(), session_id],
    )?;
    Ok(())
}

/// Records a published state and the title it was seen under. An exited pane stays exited.
pub fn set_state(
    conn: &Connection,
    id: PaneId,
    state: AgentState,
    title: &str,
) -> Result<(), DbError> {
    conn.execute(
        "UPDATE panes SET state = ?2, title = ?3 WHERE id = ?1 AND state <> 'exited'",
        params![id.to_string(), state.as_str(), title],
    )?;
    Ok(())
}

/// Records pane `id`'s last known folder (spec §6): where it is now, or `None` for the folder
/// it launched in, `cwd`.
pub fn set_folder(conn: &Connection, id: PaneId, folder: Option<&str>) -> Result<(), DbError> {
    conn.execute(
        "UPDATE panes SET folder = ?2 WHERE id = ?1",
        params![id.to_string(), folder],
    )?;
    Ok(())
}

/// Records the agent a shell pane hosts now, or `None` once it hosts none (spec §7). The first
/// it hosts names the pane, and each it hosts is sent only what its channels get from now on,
/// never what waited for the one before it (spec §14).
pub fn set_hosted_agent(
    conn: &Connection,
    id: PaneId,
    agent: Option<Agent>,
) -> Result<(), DbError> {
    let name = match agent {
        Some(agent) => Some(free_name(conn, workspace_of(conn, id)?, agent)?),
        None => None,
    };
    conn.execute(
        "UPDATE panes SET hosted_agent = ?2, name = COALESCE(name, ?3) WHERE id = ?1",
        params![id.to_string(), agent.map(Agent::as_str), name],
    )?;
    if agent.is_some() {
        channels::skip_waiting(conn, id)?;
    }
    Ok(())
}

/// Forgets every hosted agent, as the daemon starts: a shell pane comes back as its shell
/// alone (spec §6).
pub fn forget_hosted_agents(conn: &Connection) -> Result<(), DbError> {
    conn.execute(
        "UPDATE panes SET hosted_agent = NULL WHERE hosted_agent IS NOT NULL",
        [],
    )?;
    Ok(())
}

/// Records that the pane's process exited; it hosts no agent any more.
pub fn set_exited(
    conn: &Connection,
    id: PaneId,
    code: Option<i64>,
    title: &str,
) -> Result<(), DbError> {
    conn.execute(
        "UPDATE panes SET state = 'exited', exit_code = ?2, title = ?3, hosted_agent = NULL
         WHERE id = ?1",
        params![id.to_string(), code, title],
    )?;
    Ok(())
}

/// Records stopped pane `id` as exited, with `title`, as the daemon stops before its process
/// has (spec §6); an exit already saved, with its code, stays as it is.
pub fn set_stopped(conn: &Connection, id: PaneId, title: &str) -> Result<(), DbError> {
    conn.execute(
        "UPDATE panes SET state = 'exited', title = ?2, hosted_agent = NULL
         WHERE id = ?1 AND state != 'exited'",
        params![id.to_string(), title],
    )?;
    Ok(())
}

/// Turns pane `id` into a shell pane running `argv` (spec §3): no agent, no session.
pub fn become_shell(conn: &Connection, id: PaneId, argv: &[String]) -> Result<Pane, DbError> {
    conn.execute(
        "UPDATE panes SET kind = 'shell', agent = NULL, session_id = NULL, hosted_agent = NULL,
                          argv = ?2
         WHERE id = ?1",
        params![
            id.to_string(),
            serde_json::to_string(argv).expect("a string list always serializes")
        ],
    )?;
    get(conn, id)
}

/// Starts pane `id`'s state over as it is spawned again in `folder` (spec §4): `unknown`, no
/// exit code, no hosted agent, and `folder` both its launch folder (`cwd`), where a resume of
/// the session it starts there runs, and its last known folder. A fresh launch passes the
/// `argv` and `session_id` it starts with.
pub fn respawned(
    conn: &Connection,
    id: PaneId,
    folder: &str,
    fresh: Option<(&[String], Option<&str>)>,
) -> Result<(), DbError> {
    conn.execute(
        "UPDATE panes SET state = 'unknown', exit_code = NULL, hosted_agent = NULL, cwd = ?2,
                          folder = ?2
         WHERE id = ?1",
        params![id.to_string(), folder],
    )?;
    if let Some((argv, session_id)) = fresh {
        conn.execute(
            "UPDATE panes SET argv = ?2, session_id = ?3 WHERE id = ?1",
            params![
                id.to_string(),
                serde_json::to_string(argv).expect("a string list always serializes"),
                session_id
            ],
        )?;
    }
    Ok(())
}

/// Deletes a pane.
pub fn delete(conn: &Connection, id: PaneId) -> Result<(), DbError> {
    match conn.execute("DELETE FROM panes WHERE id = ?1", [id.to_string()])? {
        0 => Err(DbError::NotFound("pane")),
        _ => Ok(()),
    }
}
