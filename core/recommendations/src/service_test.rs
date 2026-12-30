use assertables::assert_ok;
use database::Database;
use preferences::{
    keys::RECOMMENDATION_ONLINE_DISCOVERY,
    preferences::PreferenceConfig,
};
use rstest::rstest;
use songs_proto::moosync::types::{Artist, Genre, InnerSong, Playlist, Song, SongType};
use taste_explorer_engine::features::TrackMetadata;
use tempdir::TempDir;
use tracing_test::traced_test;

use crate::{
    RecommendationService, TASTE_MIX_PREFIX, is_taste_mix_playlist_id,
    service::{parse_seed_songs, song_to_metadata},
};

#[rstest]
#[case(Some("moosync_taste:taste_afternoon_focus"), true)]
#[case(Some("favorites"), false)]
#[case(None, false)]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
fn test_is_taste_mix_playlist_id(#[case] id: Option<&str>, #[case] expected: bool) {
    let result = is_taste_mix_playlist_id(id);

    assert_eq!(result, expected);
}

#[rstest]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
fn test_parse_seed_songs_matches_library_and_synthesizes() {
    let library = vec![TrackMetadata {
        id: "lib-1".to_string(),
        title: "Blinding Lights".to_string(),
        artists: vec!["The Weeknd".to_string()],
        album: None,
        genres: Vec::new(),
        tags: Vec::new(),
        year: None,
        duration_secs: None,
        language: None,
        recording_mbid: None,
        artist_mbid: None,
        acoustic: None,
        collaborative_score: 0.5,
        is_local: true,
        local_path: Some("/music/blinding.mp3".to_string()),
        cover_url: None,
    }];

    let seeds = parse_seed_songs("blinding, Morni - Chani Nattan", &library);

    assert_eq!(seeds.len(), 2);
    assert_eq!(seeds[0].id, "lib-1");
    assert_eq!(seeds[1].title, "Morni");
    assert_eq!(seeds[1].artists, vec!["Chani Nattan".to_string()]);
}

#[rstest]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
fn test_song_to_metadata_requires_path_for_local() {
    let remote = Song {
        song: Some(InnerSong {
            id: Some("remote-1".to_string()),
            title: Some("Remote".to_string()),
            r#type: SongType::Local as i32,
            path: None,
            ..Default::default()
        }),
        artists: vec![Artist {
            artist_name: Some("Artist".to_string()),
            ..Default::default()
        }],
        ..Default::default()
    };

    let metadata = song_to_metadata(&remote);

    assert!(!metadata.is_local);
}

#[rstest]
#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_get_taste_mix_playlists_returns_three_mixes() {
    let tmp = TempDir::new("recs_test").unwrap();
    let prefs = PreferenceConfig::new(tmp.path().to_path_buf()).unwrap();
    let service = RecommendationService::new();

    let playlists = service.get_taste_mix_playlists(&prefs);

    assert_eq!(playlists.len(), 3);
    assert!(playlists.iter().all(|playlist| {
        playlist
            .playlist_id
            .as_deref()
            .is_some_and(|id| id.starts_with(TASTE_MIX_PREFIX))
    }));
}

#[rstest]
#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_generate_recommendations_uses_local_library() {
    let tmp = TempDir::new("recs_lib_test").unwrap();
    let db = Database::new(tmp.path().to_path_buf()).await;
    let prefs = PreferenceConfig::new(tmp.path().to_path_buf()).unwrap();
    let mut online_pref = RECOMMENDATION_ONLINE_DISCOVERY.clone();
    online_pref.value = Some(preferences_proto::moosync::types::PreferenceValue {
        value: Some(preferences_proto::moosync::types::preference_value::Value::BoolValue(false)),
    });
    assert_ok!(prefs.save(online_pref));
    let song = Song {
        song: Some(InnerSong {
            id: Some("song-1".to_string()),
            title: Some("Focus Track".to_string()),
            path: Some("/music/focus.mp3".to_string()),
            r#type: SongType::Local as i32,
            ..Default::default()
        }),
        artists: vec![Artist {
            artist_name: Some("Artist One".to_string()),
            ..Default::default()
        }],
        ..Default::default()
    };
    assert_ok!(db.insert_songs(vec![song]).await);
    let service = RecommendationService::new();

    let results = service
        .generate_recommendations(&db, &prefs, None, &[])
        .await;

    assert!(!results.is_empty());
    assert_eq!(
        results[0]
            .song
            .as_ref()
            .and_then(|inner| inner.title.as_deref()),
        Some("Focus Track")
    );
}

#[rstest]
#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_generate_recommendations_uses_saved_local_playlists_without_history() {
    let tmp = TempDir::new("recs_playlist_test").unwrap();
    let db = Database::new(tmp.path().to_path_buf()).await;
    let prefs = PreferenceConfig::new(tmp.path().to_path_buf()).unwrap();
    let saved_playlist = Playlist {
        playlist_name: "Imported Spotify Playlist".to_string(),
        extension: None,
        ..Default::default()
    };
    let synthwave_tracks = vec![
        Song {
            song: Some(InnerSong {
                id: Some("spotify_free:track:1".to_string()),
                title: Some("Night Drive".to_string()),
                r#type: SongType::Url as i32,
                ..Default::default()
            }),
            artists: vec![Artist {
                artist_name: Some("Synth Artist".to_string()),
                ..Default::default()
            }],
            genre: vec![Genre {
                genre_name: Some("Synthwave".to_string()),
                ..Default::default()
            }],
            ..Default::default()
        },
        Song {
            song: Some(InnerSong {
                id: Some("spotify_free:track:2".to_string()),
                title: Some("Neon Horizon".to_string()),
                r#type: SongType::Url as i32,
                ..Default::default()
            }),
            artists: vec![Artist {
                artist_name: Some("Synth Artist".to_string()),
                ..Default::default()
            }],
            genre: vec![Genre {
                genre_name: Some("Synthwave".to_string()),
                ..Default::default()
            }],
            ..Default::default()
        },
    ];
    let other_track = Song {
        song: Some(InnerSong {
            id: Some("local:other:1".to_string()),
            title: Some("Classical Piece".to_string()),
            path: Some("/music/classical.mp3".to_string()),
            r#type: SongType::Local as i32,
            ..Default::default()
        }),
        artists: vec![Artist {
            artist_name: Some("Composer".to_string()),
            ..Default::default()
        }],
        genre: vec![Genre {
            genre_name: Some("Classical".to_string()),
            ..Default::default()
        }],
        ..Default::default()
    };
    assert_ok!(
        db.create_playlist_with_songs(saved_playlist, &synthwave_tracks)
            .await
    );
    assert_ok!(db.insert_songs(vec![other_track]).await);
    let service = RecommendationService::new();

    let results = service
        .generate_recommendations(&db, &prefs, None, &[])
        .await;

    assert!(!results.is_empty());
    let titles: Vec<&str> = results
        .iter()
        .filter_map(|song| song.song.as_ref()?.title.as_deref())
        .collect();
    assert!(titles.contains(&"Night Drive") || titles.contains(&"Neon Horizon"));
}

#[rstest]
#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_create_smart_playlist_uses_selected_library_seed_song_ids() {
    let tmp = TempDir::new("recs_seed_ids_test").unwrap();
    let db = Database::new(tmp.path().to_path_buf()).await;
    let prefs = PreferenceConfig::new(tmp.path().to_path_buf()).unwrap();
    let seed_song = Song {
        song: Some(InnerSong {
            id: Some("seed-id-1".to_string()),
            title: Some("Midnight Drive".to_string()),
            path: Some("/music/midnight.mp3".to_string()),
            r#type: SongType::Local as i32,
            ..Default::default()
        }),
        artists: vec![Artist {
            artist_name: Some("Kavinsky".to_string()),
            ..Default::default()
        }],
        genre: vec![Genre {
            genre_name: Some("Synthwave".to_string()),
            ..Default::default()
        }],
        ..Default::default()
    };
    assert_ok!(db.insert_songs(vec![seed_song]).await);
    let service = RecommendationService::new();
    let input = crate::SmartPlaylistInput {
        name: String::new(),
        mood: "auto".to_string(),
        languages: String::new(),
        genres: String::new(),
        seed_songs: String::new(),
        seed_song_ids: vec!["seed-id-1".to_string()],
    };

    let created = service.create_smart_playlist(&db, &prefs, input).await;

    assert_ok!(&created);
    let result = created.unwrap();
    assert_eq!(result.playlist_name, "Smart Mix · Midnight Drive");
    assert!(result.track_count >= 1);
}

#[rstest]
#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_generate_song_radio_and_queue_autoplay_filter_seeds() {
    let tmp = TempDir::new("recs_radio_test").unwrap();
    let db = Database::new(tmp.path().to_path_buf()).await;
    let prefs = PreferenceConfig::new(tmp.path().to_path_buf()).unwrap();
    let seed = Song {
        song: Some(InnerSong {
            id: Some("seed-pa-1".to_string()),
            title: Some("Brown Munde".to_string()),
            path: Some("/music/brown.mp3".to_string()),
            r#type: SongType::Local as i32,
            ..Default::default()
        }),
        artists: vec![Artist {
            artist_name: Some("AP Dhillon".to_string()),
            ..Default::default()
        }],
        genre: vec![Genre {
            genre_name: Some("Punjabi".to_string()),
            ..Default::default()
        }],
        ..Default::default()
    };
    let match_song = Song {
        song: Some(InnerSong {
            id: Some("match-pa-1".to_string()),
            title: Some("Excuses".to_string()),
            path: Some("/music/excuses.mp3".to_string()),
            r#type: SongType::Local as i32,
            ..Default::default()
        }),
        artists: vec![Artist {
            artist_name: Some("AP Dhillon".to_string()),
            ..Default::default()
        }],
        genre: vec![Genre {
            genre_name: Some("Punjabi".to_string()),
            ..Default::default()
        }],
        ..Default::default()
    };
    let unrelated = Song {
        song: Some(InnerSong {
            id: Some("other-cl-1".to_string()),
            title: Some("Symphony No 5".to_string()),
            path: Some("/music/symph.mp3".to_string()),
            r#type: SongType::Local as i32,
            ..Default::default()
        }),
        artists: vec![Artist {
            artist_name: Some("Beethoven".to_string()),
            ..Default::default()
        }],
        genre: vec![Genre {
            genre_name: Some("Classical".to_string()),
            ..Default::default()
        }],
        ..Default::default()
    };
    assert_ok!(
        db.insert_songs(vec![seed.clone(), match_song, unrelated])
            .await
    );
    let service = RecommendationService::new();

    let radio = service.generate_song_radio(&db, &prefs, &seed).await;
    let autoplay_single = service
        .generate_queue_autoplay(&db, &prefs, std::slice::from_ref(&seed))
        .await;
    let autoplay_empty = service.generate_queue_autoplay(&db, &prefs, &[]).await;

    assert!(radio.iter().all(|song| {
        song.song.as_ref().and_then(|inner| inner.id.as_deref()) != Some("seed-pa-1")
    }));
    assert_eq!(
        radio
            .first()
            .and_then(|song| song.song.as_ref())
            .and_then(|inner| inner.title.as_deref()),
        Some("Excuses")
    );
    assert_eq!(
        autoplay_single
            .first()
            .and_then(|song| song.song.as_ref())
            .and_then(|inner| inner.title.as_deref()),
        Some("Excuses")
    );
    assert!(!autoplay_empty.is_empty());
}
