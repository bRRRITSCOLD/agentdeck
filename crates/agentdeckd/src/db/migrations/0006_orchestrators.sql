-- Whether a pane's agent leads others (spec §16): marked by hand, so none is until then.

ALTER TABLE panes ADD COLUMN orchestrator INTEGER NOT NULL DEFAULT 0;
