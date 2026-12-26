-- Agents get names, and channels to post to (spec §14).

ALTER TABLE panes ADD COLUMN name TEXT;  -- its agent's name, unique in its Workspace; NULL until it runs an agent

-- The agent panes there are, named as a new one is: `claude`, `claude-2`, … oldest first.
UPDATE panes SET name = named.base || CASE named.n WHEN 1 THEN '' ELSE '-' || named.n END
FROM (
  SELECT id, base,
         ROW_NUMBER() OVER (PARTITION BY workspace_id, base ORDER BY created_at, id) AS n
  FROM (
    SELECT p.id, p.created_at, t.workspace_id,
           CASE WHEN p.agent IN ('claude', 'codex') THEN p.agent ELSE 'agent' END AS base
    FROM panes p JOIN tabs t ON t.id = p.tab_id
    WHERE p.kind = 'agent'
  )
) AS named
WHERE panes.id = named.id;

CREATE TABLE channels (
  id TEXT PRIMARY KEY, workspace_id TEXT NOT NULL REFERENCES workspaces ON DELETE CASCADE,
  name TEXT NOT NULL,                -- the same characters as an agent's name, without the '#'
  agent_posts INTEGER NOT NULL DEFAULT 0, -- agent posts since the user last posted or resumed it
  paused_after INTEGER,              -- the last message delivered before it paused; NULL while it isn't paused
  created_at TEXT NOT NULL,
  UNIQUE (workspace_id, name)
);
CREATE TABLE channel_members (
  channel_id TEXT NOT NULL REFERENCES channels ON DELETE CASCADE,
  pane_id TEXT NOT NULL REFERENCES panes ON DELETE CASCADE,
  role TEXT NOT NULL,                -- 'member' posts and receives | 'listener' only receives
  delivered INTEGER NOT NULL,        -- the last message this member is done with: typed, or never meant for it
  joined_at TEXT NOT NULL,
  PRIMARY KEY (channel_id, pane_id)
);
CREATE INDEX channel_members_by_pane ON channel_members (pane_id);
CREATE TABLE messages (
  id INTEGER PRIMARY KEY AUTOINCREMENT, -- a number, so the order is exact
  channel_id TEXT NOT NULL REFERENCES channels ON DELETE CASCADE,
  pane_id TEXT REFERENCES panes ON DELETE SET NULL, -- the pane that posted it; NULL for the user, and once the pane is gone
  author TEXT NOT NULL,              -- the agent's name when it posted, or 'user'
  text TEXT NOT NULL,
  created_at TEXT NOT NULL
);
CREATE INDEX messages_by_channel ON messages (channel_id, id);
CREATE INDEX messages_by_pane ON messages (pane_id);
