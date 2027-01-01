-- `replay_count` and `replayed` already exist from
-- 20261229000001_analytics_replay_origin.sql, and `playback_origin` from the
-- same migration is folded into the typed `source` column below.
DROP TRIGGER IF EXISTS delete_analytics_on_song_delete;

ALTER TABLE analytics ADD COLUMN playlist_add_count INTEGER NOT NULL DEFAULT 0;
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

CREATE INDEX idx_listening_history_session ON listening_history(session_id, started_at DESC);
CREATE INDEX idx_listening_history_source ON listening_history(source, started_at DESC);

UPDATE listening_history SET source = CASE
    WHEN playback_origin IN ('playlist', 'album', 'artist', 'search', 'explore', 'autoplay', 'queue')
        THEN playback_origin
    WHEN playback_origin IN ('genre', 'all_songs', 'song_radio') THEN 'manual'
    ELSE 'unknown'
END;

ALTER TABLE listening_history DROP COLUMN playback_origin;
