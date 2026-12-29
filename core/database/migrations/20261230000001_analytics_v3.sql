DROP TRIGGER IF EXISTS delete_analytics_on_song_delete;

ALTER TABLE analytics ADD COLUMN playlist_add_count INTEGER NOT NULL DEFAULT 0;
ALTER TABLE analytics ADD COLUMN replay_count INTEGER NOT NULL DEFAULT 0;
ALTER TABLE analytics ADD COLUMN feedback INTEGER NOT NULL DEFAULT 0;
ALTER TABLE analytics ADD COLUMN dismissed_at INTEGER;

CREATE INDEX idx_analytics_play_time ON analytics(play_time DESC);
CREATE INDEX idx_analytics_last_played ON analytics(last_played_at DESC);
CREATE INDEX idx_analytics_feedback ON analytics(feedback);

ALTER TABLE analytics_songs ADD COLUMN extension TEXT;
ALTER TABLE analytics_songs ADD COLUMN primary_artist_norm TEXT;

CREATE INDEX idx_analytics_songs_extension ON analytics_songs(extension);

ALTER TABLE listening_history ADD COLUMN source TEXT NOT NULL DEFAULT 'unknown';
ALTER TABLE listening_history ADD COLUMN session_id INTEGER;
ALTER TABLE listening_history ADD COLUMN replayed INTEGER NOT NULL DEFAULT 0;

CREATE INDEX idx_listening_history_session ON listening_history(session_id, started_at DESC);
CREATE INDEX idx_listening_history_source ON listening_history(source, started_at DESC);
