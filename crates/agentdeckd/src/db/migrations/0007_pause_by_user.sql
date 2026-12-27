-- Whether the user paused a channel, rather than its count of agent posts (spec §14).

ALTER TABLE channels ADD COLUMN paused_by_user INTEGER NOT NULL DEFAULT 0;
