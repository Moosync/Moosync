-- LAN sync: change tracking, paired peers and unresolved playlist entries.
--
-- sync_log holds one row per syncable entity (playlist, listening history
-- event, preference). Every local change bumps `seq` (a local, monotonic
-- counter used to compute deltas per peer) and `updated_at` (wall clock in
-- milliseconds, used for "newest wins" conflict resolution). `source` is NULL
-- for local edits and holds the peer device id when the row was written by a
-- sync from that peer, so that change is never echoed back to it.

CREATE TABLE sync_log (
    kind TEXT NOT NULL,
    entity_id TEXT NOT NULL,
    updated_at INTEGER NOT NULL,
    seq INTEGER NOT NULL,
    deleted INTEGER NOT NULL DEFAULT 0,
    source TEXT,
    PRIMARY KEY (kind, entity_id)
) STRICT;

CREATE INDEX idx_sync_log_seq ON sync_log(seq);

CREATE TABLE sync_peers (
    peer_id TEXT PRIMARY KEY,
    peer_name TEXT NOT NULL,
    last_address TEXT,
    last_port INTEGER,
    sent_seq INTEGER NOT NULL DEFAULT 0,
    paired_at INTEGER NOT NULL,
    last_sync_at INTEGER
) STRICT;

-- Playlist entries whose local file does not exist on this device. They are
-- kept so that re-exporting the playlist to other devices does not drop them.
CREATE TABLE sync_unresolved (
    playlist_id TEXT NOT NULL REFERENCES playlists(playlist_id) ON DELETE CASCADE,
    position INTEGER NOT NULL,
    song_data BLOB NOT NULL,
    PRIMARY KEY (playlist_id, position)
) STRICT;

ALTER TABLE listening_history ADD COLUMN sync_uid TEXT;

UPDATE listening_history SET sync_uid = lower(hex(randomblob(16))) WHERE sync_uid IS NULL;

CREATE UNIQUE INDEX idx_listening_history_sync_uid ON listening_history(sync_uid);

-- Backfill: existing data gets updated_at = 0 ("unknown age"). When both
-- devices only have unknown-age versions of the same playlist they are merged
-- instead of overwritten.
INSERT INTO sync_log (kind, entity_id, updated_at, seq, deleted, source)
SELECT 'playlist', playlist_id, 0, ROW_NUMBER() OVER (ORDER BY playlist_id), 0, NULL
FROM playlists;

INSERT INTO sync_log (kind, entity_id, updated_at, seq, deleted, source)
SELECT 'history', sync_uid, started_at,
       (SELECT COALESCE(MAX(seq), 0) FROM sync_log) + ROW_NUMBER() OVER (ORDER BY id), 0, NULL
FROM listening_history;

-- Playlist change tracking -------------------------------------------------

CREATE TRIGGER sync_playlist_insert AFTER INSERT ON playlists BEGIN
    INSERT INTO sync_log (kind, entity_id, updated_at, seq, deleted, source)
    VALUES ('playlist', NEW.playlist_id,
            CAST((julianday('now') - 2440587.5) * 86400000 AS INTEGER),
            (SELECT COALESCE(MAX(seq), 0) + 1 FROM sync_log), 0, NULL)
    ON CONFLICT(kind, entity_id) DO UPDATE SET
        updated_at = excluded.updated_at, seq = excluded.seq, deleted = 0, source = NULL;
END;

CREATE TRIGGER sync_playlist_update AFTER UPDATE ON playlists BEGIN
    INSERT INTO sync_log (kind, entity_id, updated_at, seq, deleted, source)
    VALUES ('playlist', NEW.playlist_id,
            CAST((julianday('now') - 2440587.5) * 86400000 AS INTEGER),
            (SELECT COALESCE(MAX(seq), 0) + 1 FROM sync_log), 0, NULL)
    ON CONFLICT(kind, entity_id) DO UPDATE SET
        updated_at = excluded.updated_at, seq = excluded.seq, deleted = 0, source = NULL;
END;

CREATE TRIGGER sync_playlist_delete AFTER DELETE ON playlists BEGIN
    INSERT INTO sync_log (kind, entity_id, updated_at, seq, deleted, source)
    VALUES ('playlist', OLD.playlist_id,
            CAST((julianday('now') - 2440587.5) * 86400000 AS INTEGER),
            (SELECT COALESCE(MAX(seq), 0) + 1 FROM sync_log), 1, NULL)
    ON CONFLICT(kind, entity_id) DO UPDATE SET
        updated_at = excluded.updated_at, seq = excluded.seq, deleted = 1, source = NULL;
END;

CREATE TRIGGER sync_playlist_bridge_insert AFTER INSERT ON playlist_bridge
WHEN EXISTS (SELECT 1 FROM playlists WHERE playlist_id = NEW.playlist)
BEGIN
    INSERT INTO sync_log (kind, entity_id, updated_at, seq, deleted, source)
    VALUES ('playlist', NEW.playlist,
            CAST((julianday('now') - 2440587.5) * 86400000 AS INTEGER),
            (SELECT COALESCE(MAX(seq), 0) + 1 FROM sync_log), 0, NULL)
    ON CONFLICT(kind, entity_id) DO UPDATE SET
        updated_at = excluded.updated_at, seq = excluded.seq, deleted = 0, source = NULL;
END;

CREATE TRIGGER sync_playlist_bridge_update AFTER UPDATE ON playlist_bridge
WHEN EXISTS (SELECT 1 FROM playlists WHERE playlist_id = NEW.playlist)
BEGIN
    INSERT INTO sync_log (kind, entity_id, updated_at, seq, deleted, source)
    VALUES ('playlist', NEW.playlist,
            CAST((julianday('now') - 2440587.5) * 86400000 AS INTEGER),
            (SELECT COALESCE(MAX(seq), 0) + 1 FROM sync_log), 0, NULL)
    ON CONFLICT(kind, entity_id) DO UPDATE SET
        updated_at = excluded.updated_at, seq = excluded.seq, deleted = 0, source = NULL;
END;

CREATE TRIGGER sync_playlist_bridge_delete AFTER DELETE ON playlist_bridge
WHEN EXISTS (SELECT 1 FROM playlists WHERE playlist_id = OLD.playlist)
BEGIN
    INSERT INTO sync_log (kind, entity_id, updated_at, seq, deleted, source)
    VALUES ('playlist', OLD.playlist,
            CAST((julianday('now') - 2440587.5) * 86400000 AS INTEGER),
            (SELECT COALESCE(MAX(seq), 0) + 1 FROM sync_log), 0, NULL)
    ON CONFLICT(kind, entity_id) DO UPDATE SET
        updated_at = excluded.updated_at, seq = excluded.seq, deleted = 0, source = NULL;
END;

-- Listening history (recommendation analytics) change tracking -------------
-- History is append-only: each playback session gets a globally unique id.

CREATE TRIGGER sync_history_insert AFTER INSERT ON listening_history BEGIN
    UPDATE listening_history SET sync_uid = lower(hex(randomblob(16)))
    WHERE id = NEW.id AND sync_uid IS NULL;
    INSERT INTO sync_log (kind, entity_id, updated_at, seq, deleted, source)
    SELECT 'history', sync_uid, NEW.started_at,
           (SELECT COALESCE(MAX(seq), 0) + 1 FROM sync_log), 0, NULL
    FROM listening_history WHERE id = NEW.id
    ON CONFLICT(kind, entity_id) DO NOTHING;
END;
