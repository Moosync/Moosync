CREATE TABLE analytics_v2 (
    song_id TEXT PRIMARY KEY,
    play_count INTEGER NOT NULL DEFAULT 0,
    play_time REAL NOT NULL DEFAULT 0.0,
    skip_count INTEGER NOT NULL DEFAULT 0,
    complete_count INTEGER NOT NULL DEFAULT 0,
    last_played_at INTEGER,
    last_skipped_at INTEGER
) STRICT;

INSERT INTO analytics_v2 (song_id, play_count, play_time)
SELECT song_id, play_count, play_time FROM analytics;

DROP TABLE analytics;
ALTER TABLE analytics_v2 RENAME TO analytics;

CREATE TABLE analytics_songs (
    song_id TEXT PRIMARY KEY,
    song_data BLOB NOT NULL,
    updated_at INTEGER NOT NULL
) STRICT;

CREATE TABLE listening_history (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    song_id TEXT NOT NULL,
    started_at INTEGER NOT NULL,
    listened_seconds REAL NOT NULL DEFAULT 0.0,
    song_duration REAL,
    completed INTEGER NOT NULL DEFAULT 0,
    skipped INTEGER NOT NULL DEFAULT 0
) STRICT;

CREATE INDEX idx_listening_history_started_at ON listening_history(started_at DESC);
CREATE INDEX idx_listening_history_song_id ON listening_history(song_id, started_at DESC);

CREATE TRIGGER delete_analytics_on_song_delete
AFTER DELETE ON allsongs
BEGIN
    DELETE FROM analytics WHERE song_id = OLD._id;
    DELETE FROM analytics_songs WHERE song_id = OLD._id;
    DELETE FROM listening_history WHERE song_id = OLD._id;
END;
