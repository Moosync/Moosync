use std::{sync::Arc, time::Duration};

use database::{Database, analytics::PlaybackSessionRecord};
use preferences::{
    PreferenceConfig,
    context::Keyring,
    keys::{PLAYLIST_CACHE_EXTENSION_PROVISIONED, RECOMMENDATION_EXTENSION_PROVISIONED},
};
use preferences_proto::moosync::types::PreferenceItem;
use rstest::rstest;
use songs_proto::moosync::types::{InnerSong, PlaybackSource, Playlist, Song, SongType};
use tempdir::TempDir;
use tokio::{runtime::Handle, time::sleep};
use tracing_test::traced_test;

use crate::{
    protocol::{EntityKey, EntityKind},
    store::{SyncStore, is_syncable_preference, song_key, source_from_peer},
};

struct FixedKeyring(u8);

impl Keyring for FixedKeyring {
    fn set_secret(&self, _secret: &[u8]) -> Result<(), keyring::Error> { Ok(()) }

    fn get_secret(&self) -> Result<Vec<u8>, keyring::Error> { Ok(vec![self.0; 32]) }
}

struct Device {
    _dir: TempDir,
    db: Arc<Database>,
    prefs: Arc<PreferenceConfig>,
    store: SyncStore,
}

async fn device(secret_byte: u8) -> Device {
    let dir = TempDir::new("lan_sync_store").unwrap();
    let db = Arc::new(Database::new(dir.path().join("db")).await);
    let prefs = Arc::new(
        PreferenceConfig::new_with_context(
            dir.path().join("prefs"),
            Box::new(FixedKeyring(secret_byte)),
        )
        .unwrap(),
    );
    let store = SyncStore::new(Arc::clone(&db), Arc::clone(&prefs));
    Device {
        _dir: dir,
        db,
        prefs,
        store,
    }
}

fn song(title: &str, song_type: SongType, hash: Option<&str>, path: Option<&str>) -> Song {
    Song {
        song: Some(InnerSong {
            id: (song_type != SongType::Local).then(|| format!("remote:{title}")),
            title: Some(title.to_string()),
            hash: hash.map(str::to_string),
            path: path.map(str::to_string),
            url: (song_type != SongType::Local).then(|| format!("https://example.com/{title}")),
            duration: Some(songs_proto::duration_proto::google::protobuf::Duration {
                seconds: 180,
                nanos: 0,
            }),
            r#type: song_type.into(),
            ..Default::default()
        }),
        ..Default::default()
    }
}

fn key(kind: EntityKind, id: &str) -> EntityKey {
    EntityKey {
        kind,
        id: id.to_string(),
    }
}

#[test]
fn device_specific_preferences_are_not_synced() {
    assert!(!is_syncable_preference("music_paths"));
    assert!(!is_syncable_preference("lan_sync.peer_key.abc"));
    assert!(!is_syncable_preference("log_level"));
    assert!(!is_syncable_preference("cache_max_size_audio_mb"));
    assert!(is_syncable_preference("app.moosync.spotify.token"));
    assert!(is_syncable_preference("gapless_playback"));
}

#[rstest]
#[case(&RECOMMENDATION_EXTENSION_PROVISIONED)]
#[case(&PLAYLIST_CACHE_EXTENSION_PROVISIONED)]
#[tracing::instrument(level = "debug", skip_all)]
fn default_extension_flags_stay_on_this_device(#[case] flag: &PreferenceItem) {
    let is_syncable = is_syncable_preference(flag.id.as_str());

    assert!(!is_syncable);
}

#[test]
fn song_key_uses_portable_identity() {
    let local_a = song("Same", SongType::Local, Some("h1"), Some("/a.mp3"));
    let local_b = song("Same", SongType::Local, Some("h1"), Some("/other/path.mp3"));
    let streamed = song("Stream", SongType::Url, None, None);

    assert_eq!(song_key(&local_a), song_key(&local_b));
    assert_eq!(song_key(&streamed), "id:remote:Stream");
    assert_eq!(song_key(&Song::default()), "");
}

#[tokio::test]
#[traced_test]
async fn playlist_transfers_and_local_files_are_matched() {
    let a = device(1).await;
    let b = device(2).await;
    a.db.insert_songs(vec![song(
        "Local",
        SongType::Local,
        Some("lh"),
        Some("/a/local.mp3"),
    )])
    .await
    .unwrap();
    let b_local =
        b.db.insert_songs(vec![song(
            "Local",
            SongType::Local,
            Some("lh"),
            Some("/b/local.mp3"),
        )])
        .await
        .unwrap();
    let b_local_id = b_local[0].song.as_ref().unwrap().id.clone().unwrap();
    a.db.create_playlist_with_songs(
        Playlist {
            playlist_id: Some("pl".to_string()),
            playlist_name: "Mix".to_string(),
            ..Default::default()
        },
        &[
            song("Local", SongType::Local, Some("lh"), Some("/a/local.mp3")),
            song("Stream", SongType::Url, None, None),
            song(
                "Missing",
                SongType::Local,
                Some("nowhere"),
                Some("/a/missing.mp3"),
            ),
        ],
    )
    .await
    .unwrap();

    let (manifest, max_seq) = a.store.manifest_for("b", 0).await.unwrap();
    assert!(
        manifest
            .iter()
            .any(|entry| entry.key == key(EntityKind::Playlist, "pl"))
    );
    assert!(max_seq > 0);

    let item = a
        .store
        .export(&key(EntityKind::Playlist, "pl"))
        .await
        .unwrap()
        .unwrap();
    b.store.apply(item, "a").await.unwrap();

    let ids = b.db.sync.playlist_song_ids("pl").await.unwrap();
    assert_eq!(ids.len(), 2);
    assert!(ids.contains(&b_local_id));
    assert_eq!(b.db.sync.unresolved_entries("pl").await.unwrap().len(), 1);
    let applied =
        b.db.sync
            .get_entry("playlist", "pl")
            .await
            .unwrap()
            .unwrap();
    assert_eq!(applied.source.as_deref(), Some("a"));
    assert!(
        b.db.sync
            .pending_for_peer("a", 0)
            .await
            .unwrap()
            .iter()
            .all(|entry| entry.entity_id != "pl")
    );

    let (a_manifest, _) = a.store.manifest_for("b", 0).await.unwrap();
    let (b_manifest, _) = b.store.manifest_for("c", 0).await.unwrap();
    let a_hash = &a_manifest
        .iter()
        .find(|entry| entry.key.id == "pl")
        .unwrap()
        .hash;
    let b_hash = &b_manifest
        .iter()
        .find(|entry| entry.key.id == "pl")
        .unwrap()
        .hash;
    assert_eq!(a_hash, b_hash);
}

#[tokio::test]
#[traced_test]
async fn deleted_playlist_propagates() {
    let a = device(1).await;
    let b = device(2).await;
    for device in [&a, &b] {
        device
            .db
            .create_playlist(Playlist {
                playlist_id: Some("gone".to_string()),
                playlist_name: "Gone".to_string(),
                ..Default::default()
            })
            .await
            .unwrap();
    }
    a.db.remove_playlist("gone").await.unwrap();

    let item = a
        .store
        .export(&key(EntityKind::Playlist, "gone"))
        .await
        .unwrap()
        .unwrap();
    assert!(item.deleted);
    b.store.apply(item, "a").await.unwrap();
    assert!(b.db.sync.get_playlist("gone").await.unwrap().is_none());
}

#[tokio::test]
#[traced_test]
async fn secure_preference_is_reencrypted_on_receiver() {
    let a = device(1).await;
    let b = device(2).await;
    a.prefs
        .set_secure("ext.token".to_string(), Some("hunter2".to_string()))
        .unwrap();
    a.db.sync
        .record_local_change("pref", "ext.token", false)
        .await
        .unwrap();

    let item = a
        .store
        .export(&key(EntityKind::Preference, "ext.token"))
        .await
        .unwrap()
        .unwrap();
    b.store.apply(item, "a").await.unwrap();

    assert_eq!(
        b.prefs
            .get_secure::<String>("ext.token".to_string())
            .unwrap(),
        "hunter2"
    );
    assert_ne!(
        a.prefs.get("ext.token").unwrap().value,
        b.prefs.get("ext.token").unwrap().value
    );
}

#[tokio::test]
#[traced_test]
async fn preference_tracking_logs_local_changes_only() {
    let a = device(1).await;
    let _handle = a.store.track_preferences(Handle::current());
    a.prefs
        .set_secure("ext.secret".to_string(), Some("x".to_string()))
        .unwrap();
    a.prefs
        .set_secure("lan_sync.peer_key.p".to_string(), Some("k".to_string()))
        .unwrap();
    sleep(Duration::from_millis(200)).await;

    let pending = a.db.sync.pending_for_peer("b", 0).await.unwrap();
    assert!(pending.iter().any(|entry| entry.entity_id == "ext.secret"));
    assert!(
        pending
            .iter()
            .all(|entry| !entry.entity_id.starts_with("lan_sync."))
    );
}

#[tokio::test]
#[traced_test]
async fn existing_preferences_are_backfilled_with_unknown_age() {
    let a = device(1).await;
    a.prefs
        .set_secure("ext.old_token".to_string(), Some("t".to_string()))
        .unwrap();
    a.prefs
        .set_secure("lan_sync.peer_key.p".to_string(), Some("k".to_string()))
        .unwrap();

    a.store.backfill_preferences().await.unwrap();
    a.store.backfill_preferences().await.unwrap();

    let entry =
        a.db.sync
            .get_entry("pref", "ext.old_token")
            .await
            .unwrap()
            .unwrap();
    assert_eq!(entry.updated_at, 0);
    assert!(
        a.db.sync
            .get_entry("pref", "lan_sync.peer_key.p")
            .await
            .unwrap()
            .is_none()
    );

    // A real change later replaces the unknown age.
    a.db.sync
        .record_local_change("pref", "ext.old_token", false)
        .await
        .unwrap();
    let entry =
        a.db.sync
            .get_entry("pref", "ext.old_token")
            .await
            .unwrap()
            .unwrap();
    assert!(entry.updated_at > 0);
}

#[tokio::test]
#[traced_test]
async fn history_moves_into_receiver_analytics() {
    let a = device(1).await;
    let b = device(2).await;
    let played = song("Stream", SongType::Url, None, None);
    a.db.record_playback_session(PlaybackSessionRecord {
        song: &played,
        started_at: 1_700_000_000_000,
        listened_seconds: 90.0,
        completed: true,
        skipped: false,
        source: PlaybackSource::Search,
        session_id: None,
        replayed: false,
    })
    .await
    .unwrap();
    let (manifest, _) = a.store.manifest_for("b", 0).await.unwrap();
    let history_key = manifest
        .iter()
        .find(|entry| entry.key.kind == EntityKind::History)
        .unwrap()
        .key
        .clone();

    let item = a.store.export(&history_key).await.unwrap().unwrap();
    b.store.apply(item.clone(), "a").await.unwrap();
    b.store.apply(item, "a").await.unwrap();

    let analytics = b.db.get_song_analytics(Default::default()).await.unwrap();
    let entry = analytics
        .songs
        .iter()
        .find(|entry| entry.song_id == "remote:Stream")
        .unwrap();
    assert_eq!(entry.play_count, 1);
    assert!(entry.song.is_some());
}

#[tokio::test]
#[traced_test]
async fn union_merge_keeps_songs_from_both_devices() {
    let a = device(1).await;
    let b = device(2).await;
    let playlist = Playlist {
        playlist_id: Some("fav".to_string()),
        playlist_name: "Favorites".to_string(),
        ..Default::default()
    };
    a.db.create_playlist_with_songs(playlist.clone(), &[song("One", SongType::Url, None, None)])
        .await
        .unwrap();
    b.db.create_playlist_with_songs(playlist, &[song("Two", SongType::Url, None, None)])
        .await
        .unwrap();

    let from_b = b
        .store
        .export(&key(EntityKind::Playlist, "fav"))
        .await
        .unwrap()
        .unwrap();
    a.store.apply_union(from_b, "b").await.unwrap();

    let ids = a.db.sync.playlist_song_ids("fav").await.unwrap();
    assert_eq!(ids.len(), 2);
}

#[tokio::test]
#[traced_test]
async fn queue_song_resolution() {
    let a = device(1).await;
    a.db.insert_songs(vec![song(
        "Here",
        SongType::Local,
        Some("here"),
        Some("/here.mp3"),
    )])
    .await
    .unwrap();

    let found = a
        .store
        .resolve_queue_song(song("Here", SongType::Local, Some("here"), Some("/x.mp3")))
        .await
        .unwrap();
    let missing = a
        .store
        .resolve_queue_song(song("Nope", SongType::Local, Some("nope"), Some("/n.mp3")))
        .await
        .unwrap();
    let streamed = a
        .store
        .resolve_queue_song(song("S", SongType::Url, None, None))
        .await
        .unwrap();

    assert_eq!(
        found.unwrap().song.unwrap().path.as_deref(),
        Some("/here.mp3")
    );
    assert!(missing.is_none());
    assert!(streamed.is_some());
}

#[test]
fn source_from_peer_maps_legacy_labels() {
    assert_eq!(source_from_peer(Some("genre")), PlaybackSource::Manual);
    assert_eq!(source_from_peer(Some("song_radio")), PlaybackSource::Manual);
    assert_eq!(source_from_peer(Some("autoplay")), PlaybackSource::Autoplay);
    assert_eq!(source_from_peer(Some("mystery")), PlaybackSource::Unknown);
    assert_eq!(source_from_peer(None), PlaybackSource::Unknown);
}
