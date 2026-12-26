-- Where the user, or the GUI for them, put a card or a hub on a Workspace's canvas (spec §15).

CREATE TABLE canvas_nodes (
  workspace_id TEXT NOT NULL REFERENCES workspaces ON DELETE CASCADE,
  pane_id TEXT UNIQUE REFERENCES panes ON DELETE CASCADE,
  channel_id TEXT UNIQUE REFERENCES channels ON DELETE CASCADE,
  x REAL NOT NULL, y REAL NOT NULL,
  CHECK ((pane_id IS NULL) <> (channel_id IS NULL))
);
