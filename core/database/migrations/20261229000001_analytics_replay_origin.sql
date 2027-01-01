ALTER TABLE analytics ADD COLUMN replay_count INTEGER NOT NULL DEFAULT 0;
ALTER TABLE listening_history ADD COLUMN replayed INTEGER NOT NULL DEFAULT 0;
ALTER TABLE listening_history ADD COLUMN playback_origin TEXT;
