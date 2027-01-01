use songs_proto::moosync::types::{InnerSong, PlaybackSource, Playlist, Song, SongType};
use tempdir::TempDir;
use tracing_test::traced_test;

use crate::{
    analytics::PlaybackSessionRecord,
    database::Database,
    sync::{HistoryRow, KIND_HISTORY, KIND_PLAYLIST, KIND_PREFERENCE, LocalSongQuery},
};

struct TestDbContext {
    pub _temp_dir: TempDir,
    pub db: Database,
}

#[tracing::instrument(level = "debug", skip_all)]
async fn db_context() -> TestDbContext {
    let temp_dir = TempDir::new("moosync_sync_test_db").expect("failed to create temp dir");
    let db = Database::new(temp_dir.path().join("test.db")).await;
    TestDbContext {
        _temp_dir: temp_dir,
        db,
    }
}

#[tracing::instrument(level = "debug", skip_all)]
fn local_song(title: &str, path: &str, hash: &str) -> Song {
    Song {
        song: Some(InnerSong {
            title: Some(title.to_string()),
            path: Some(path.to_string()),
            hash: Some(hash.to_string()),
            duration: Some(songs_proto::duration_proto::google::protobuf::Duration {
                seconds: 200,
                nanos: 0,
            }),
            r#type: SongType::Local.into(),
            ..Default::default()
        }),
        ..Default::default()
    }
}

#[tracing::instrument(level = "debug", skip_all)]
fn history(uid: &str, song_id: &str, listened: f64, skipped: bool) -> HistoryRow {
    HistoryRow {
        sync_uid: uid.to_string(),
        song_id: song_id.to_string(),
        started_at: 1_700_000_000_000,
        listened_seconds: listened,
        song_duration: Some(200.0),
        completed: !skipped,
        skipped,
        replayed: false,
        source: PlaybackSource::Playlist,
        song_data: None,
    }
}

#[tokio::test]
#[traced_test]
async fn playlist_changes_are_logged_by_triggers() {
    let TestDbContext { _temp_dir, db } = db_context().await;
    let before = db.sync.max_seq().await.unwrap();

    let id = db
        .create_playlist(Playlist {
            playlist_name: "Road trip".to_string(),
            ..Default::default()
        })
        .await
        .unwrap();

    let entry = db
        .sync
        .get_entry(KIND_PLAYLIST, &id)
        .await
        .unwrap()
        .unwrap();
    assert!(entry.seq > before);
    assert!(entry.updated_at > 0);
    assert!(!entry.deleted);
    assert_eq!(entry.source, None);

    db.remove_playlist(&id).await.unwrap();
    let deleted = db
        .sync
        .get_entry(KIND_PLAYLIST, &id)
        .await
        .unwrap()
        .unwrap();
    assert!(deleted.deleted);
    assert!(deleted.seq > entry.seq);
}

#[tokio::test]
#[traced_test]
async fn pending_for_peer_excludes_changes_from_that_peer() {
    let TestDbContext { _temp_dir, db } = db_context().await;
    db.sync
        .record_local_change(KIND_PREFERENCE, "theme", false)
        .await
        .unwrap();
    db.sync
        .record_applied(KIND_PREFERENCE, "volume_mode", 42, false, "peer-a")
        .await
        .unwrap();

    let for_a = db.sync.pending_for_peer("peer-a", 0).await.unwrap();
    let for_b = db.sync.pending_for_peer("peer-b", 0).await.unwrap();

    assert_eq!(for_a.len(), 1);
    assert_eq!(for_a[0].entity_id, "theme");
    assert_eq!(for_b.len(), 2);
    assert_eq!(
        db.sync.count_pending_for_peer("peer-b", 0).await.unwrap(),
        2
    );
    let watermark = for_b.iter().map(|entry| entry.seq).max().unwrap();
    assert!(
        db.sync
            .pending_for_peer("peer-b", watermark)
            .await
            .unwrap()
            .is_empty()
    );
}

#[tokio::test]
#[traced_test]
async fn local_edit_after_apply_clears_source() {
    let TestDbContext { _temp_dir, db } = db_context().await;
    db.sync
        .record_applied(KIND_PREFERENCE, "k", 10, false, "peer-a")
        .await
        .unwrap();
    db.sync
        .record_local_change(KIND_PREFERENCE, "k", false)
        .await
        .unwrap();

    let entry = db
        .sync
        .get_entry(KIND_PREFERENCE, "k")
        .await
        .unwrap()
        .unwrap();
    assert_eq!(entry.source, None);
    assert!(entry.updated_at > 10);
}

#[tokio::test]
#[traced_test]
async fn peers_round_trip_and_watermark_never_moves_back() {
    let TestDbContext { _temp_dir, db } = db_context().await;
    db.sync
        .upsert_peer("p1", "Phone", Some("192.168.1.4"), Some(47616), 5)
        .await
        .unwrap();
    db.sync.mark_synced("p1", 30, 100).await.unwrap();
    db.sync.mark_synced("p1", 10, 200).await.unwrap();
    db.sync
        .update_peer_address("p1", "192.168.1.9", 5000)
        .await
        .unwrap();
    db.sync.update_peer_name("p1", "Pixel").await.unwrap();

    let peer = db.sync.get_peer("p1").await.unwrap().unwrap();
    assert_eq!(peer.sent_seq, 30);
    assert_eq!(peer.last_sync_at, Some(200));
    assert_eq!(peer.last_address.as_deref(), Some("192.168.1.9"));
    assert_eq!(peer.peer_name, "Pixel");
    assert_eq!(db.sync.list_peers().await.unwrap().len(), 1);

    db.sync.remove_peer("p1").await.unwrap();
    assert!(db.sync.get_peer("p1").await.unwrap().is_none());
}

#[tokio::test]
#[traced_test]
async fn replace_playlist_writes_order_and_unresolved() {
    let TestDbContext { _temp_dir, db } = db_context().await;
    let songs = db
        .insert_songs(vec![
            local_song("A", "/a.mp3", "ha"),
            local_song("B", "/b.mp3", "hb"),
        ])
        .await
        .unwrap();
    let id_a = songs[0].song.as_ref().unwrap().id.clone().unwrap();
    let id_b = songs[1].song.as_ref().unwrap().id.clone().unwrap();
    let playlist = Playlist {
        playlist_id: Some("pl-1".to_string()),
        playlist_name: "Synced".to_string(),
        ..Default::default()
    };

    db.sync
        .replace_playlist(
            &playlist,
            &[(0, id_b.clone()), (2, id_a.clone())],
            &[(1, vec![1, 2, 3])],
        )
        .await
        .unwrap();

    assert_eq!(
        db.sync.playlist_song_ids("pl-1").await.unwrap(),
        vec![id_b, id_a]
    );
    assert_eq!(
        db.sync.unresolved_entries("pl-1").await.unwrap(),
        vec![(1, vec![1, 2, 3])]
    );
    assert_eq!(
        db.sync
            .get_playlist("pl-1")
            .await
            .unwrap()
            .unwrap()
            .playlist_name,
        "Synced"
    );
    assert!(
        db.sync
            .estimate_size(&[db
                .sync
                .get_entry(KIND_PLAYLIST, "pl-1")
                .await
                .unwrap()
                .unwrap()])
            .await
            .unwrap()
            > 256
    );

    db.sync.delete_playlist("pl-1").await.unwrap();
    assert!(db.sync.get_playlist("pl-1").await.unwrap().is_none());
}

#[tokio::test]
#[traced_test]
async fn find_local_song_matches_by_hash_then_title() {
    let TestDbContext { _temp_dir, db } = db_context().await;
    let songs = db
        .insert_songs(vec![local_song("Song", "/s.mp3", "hash-1")])
        .await
        .unwrap();
    let id = songs[0].song.as_ref().unwrap().id.clone().unwrap();

    let by_hash = LocalSongQuery {
        id: Some("other-device-id".to_string()),
        hash: Some("hash-1".to_string()),
        title: None,
        duration_ms: None,
    };
    let by_title = LocalSongQuery {
        id: None,
        hash: None,
        title: Some("song".to_string()),
        duration_ms: Some(201_000),
    };
    let missing = LocalSongQuery {
        id: None,
        hash: Some("nope".to_string()),
        title: Some("Song".to_string()),
        duration_ms: Some(260_000),
    };

    assert_eq!(
        db.sync.find_local_song(&by_hash).await.unwrap(),
        Some(id.clone())
    );
    assert_eq!(
        db.sync.find_local_song(&by_title).await.unwrap(),
        Some(id.clone())
    );
    assert_eq!(db.sync.find_local_song(&missing).await.unwrap(), None);
    assert!(db.sync.song_exists(&id).await.unwrap());
}

#[tokio::test]
#[traced_test]
async fn apply_history_is_idempotent_and_updates_analytics() {
    let TestDbContext { _temp_dir, db } = db_context().await;
    let event = history("uid-1", "song-x", 120.0, false);

    assert!(db.sync.apply_history(&event).await.unwrap());
    assert!(!db.sync.apply_history(&event).await.unwrap());
    assert!(
        db.sync
            .apply_history(&history("uid-2", "song-x", 2.0, true))
            .await
            .unwrap()
    );

    let stored = db.sync.get_history("uid-1").await.unwrap().unwrap();
    assert_eq!(stored.song_id, "song-x");
    assert_eq!(stored.source, PlaybackSource::Playlist);
    assert!(stored.completed);

    let analytics = db.get_song_analytics(Default::default()).await.unwrap();
    let song = analytics
        .songs
        .iter()
        .find(|song| song.song_id == "song-x")
        .unwrap();
    assert_eq!(song.play_count, 1);
    assert_eq!(song.skip_count, 1);
    assert_eq!(song.complete_count, 1);

    let logged = db.sync.get_entry(KIND_HISTORY, "uid-1").await.unwrap();
    assert!(logged.is_some());
}

#[tokio::test]
#[traced_test]
async fn local_playback_session_gets_sync_uid() {
    let TestDbContext { _temp_dir, db } = db_context().await;
    let mut song = local_song("Played", "/p.mp3", "hp");
    song.song.as_mut().unwrap().id = Some("played-id".to_string());

    db.record_playback_session(PlaybackSessionRecord {
        song: &song,
        started_at: 1_700_000_000_000,
        listened_seconds: 60.0,
        completed: true,
        skipped: false,
        source: PlaybackSource::Search,
        session_id: None,
        replayed: false,
    })
    .await
    .unwrap();

    let pending = db.sync.pending_for_peer("peer", 0).await.unwrap();
    let history_entry = pending
        .iter()
        .find(|entry| entry.kind == KIND_HISTORY)
        .unwrap();
    let stored = db
        .sync
        .get_history(&history_entry.entity_id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(stored.song_id, "played-id");
    assert_eq!(stored.source, PlaybackSource::Search);
    assert!(stored.song_data.is_some());
}
