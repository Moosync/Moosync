use crate::{
    config::TasteConfig,
    features::TrackMetadata,
    profiles::{ListeningEvent, PlaybackOrigin, TasteProfileStore, compute_feedback_weight},
};

fn make_track(id: &str, artist: &str, tags: &[&str], language: &str) -> TrackMetadata {
    TrackMetadata {
        id: id.to_string(),
        title: format!("Song {id}"),
        artists: vec![artist.to_string()],
        album: None,
        genres: Vec::new(),
        tags: tags.iter().map(|tag| (*tag).to_string()).collect(),
        year: Some(2023),
        duration_secs: Some(200.0),
        language: Some(language.to_string()),
        recording_mbid: None,
        artist_mbid: None,
        acoustic: None,
        collaborative_score: 0.5,
        is_local: true,
        local_path: None,
        cover_url: None,
    }
}

#[test]
fn test_compute_feedback_weight_rewards_completed_and_penalizes_skipped() {
    let now = 1_704_535_200_i64;
    let completed = ListeningEvent {
        track: make_track("1", "Artist", &["pop"], "en"),
        started_at_secs: now - 3_600,
        listened_secs: 195.0,
        completed: true,
        skipped: false,
        replayed: false,
        origin: PlaybackOrigin::Unknown,
    };
    let skipped = ListeningEvent {
        track: make_track("2", "Artist", &["metal"], "en"),
        started_at_secs: now - 3_600,
        listened_secs: 8.0,
        completed: false,
        skipped: true,
        replayed: false,
        origin: PlaybackOrigin::Unknown,
    };

    let positive_weight = compute_feedback_weight(&completed, now);
    let negative_weight = compute_feedback_weight(&skipped, now);

    assert!(positive_weight > 0.9);
    assert!(negative_weight < -0.5);
}

#[test]
fn test_compute_feedback_weight_decays_older_events() {
    let now = 1_704_535_200_i64;
    let recent = ListeningEvent {
        track: make_track("1", "Artist", &["pop"], "en"),
        started_at_secs: now - 86_400,
        listened_secs: 200.0,
        completed: true,
        skipped: false,
        replayed: false,
        origin: PlaybackOrigin::Unknown,
    };
    let old = ListeningEvent {
        track: make_track("1", "Artist", &["pop"], "en"),
        started_at_secs: now - 60 * 86_400,
        listened_secs: 200.0,
        completed: true,
        skipped: false,
        replayed: false,
        origin: PlaybackOrigin::Unknown,
    };

    let recent_weight = compute_feedback_weight(&recent, now);
    let old_weight = compute_feedback_weight(&old, now);

    assert!(recent_weight > old_weight);
}

#[test]
fn test_build_from_history_creates_time_day_vibe_and_language_profiles() {
    let saturday_morning_utc = 1_704_535_200_i64;
    let friday_night_utc = 1_704_495_600_i64;
    let events = vec![
        ListeningEvent {
            track: make_track("1", "Upbeat Artist", &["edm", "party"], "en"),
            started_at_secs: saturday_morning_utc,
            listened_secs: 200.0,
            completed: true,
            skipped: false,
            replayed: false,
            origin: PlaybackOrigin::Unknown,
        },
        ListeningEvent {
            track: make_track("2", "Hindi Artist", &["bollywood", "lo-fi"], "hi"),
            started_at_secs: friday_night_utc,
            listened_secs: 200.0,
            completed: true,
            skipped: false,
            replayed: false,
            origin: PlaybackOrigin::Unknown,
        },
        ListeningEvent {
            track: make_track("3", "Skipped Artist", &["metal"], "en"),
            started_at_secs: saturday_morning_utc,
            listened_secs: 5.0,
            completed: false,
            skipped: true,
            replayed: false,
            origin: PlaybackOrigin::Unknown,
        },
    ];
    let config = TasteConfig::default();

    let store = TasteProfileStore::build_from_history(&events, &[], &config, saturday_morning_utc);

    assert!(store.profile("global").is_some());
    assert!(store.profile("time:morning").is_some());
    assert!(store.profile("day:weekend").is_some());
    assert!(store.profile("day_name:saturday").is_some());
    assert!(store.profile("vibe:upbeat").is_some());
    assert!(store.profile("lang:en").is_some());
    assert!(store.profile("lang:hi").is_some());
    assert!(store.profile("lang_mix:auto").is_some());
    assert!(
        !store
            .profile("global")
            .unwrap()
            .negative_centroid
            .is_empty()
    );
    assert!(store.heard_track_ids().contains("2"));
    assert!(store.heard_artists().contains("hindi artist"));
}

#[test]
fn test_compute_feedback_weight_boosts_replay_and_origin() {
    let now = 1_704_535_200_i64;
    let base_manual = ListeningEvent {
        track: make_track("1", "Artist", &["pop"], "en"),
        started_at_secs: now - 3_600,
        listened_secs: 200.0,
        completed: true,
        skipped: false,
        replayed: false,
        origin: PlaybackOrigin::Manual,
    };
    let replayed_manual = ListeningEvent {
        replayed: true,
        ..base_manual.clone()
    };
    let autoplay_completed = ListeningEvent {
        origin: PlaybackOrigin::Autoplay,
        ..base_manual.clone()
    };
    let manual_skip = ListeningEvent {
        completed: false,
        skipped: true,
        listened_secs: 5.0,
        ..base_manual.clone()
    };
    let autoplay_skip = ListeningEvent {
        origin: PlaybackOrigin::Autoplay,
        ..manual_skip.clone()
    };

    assert!(
        compute_feedback_weight(&replayed_manual, now) > compute_feedback_weight(&base_manual, now)
    );
    assert!(
        compute_feedback_weight(&base_manual, now)
            > compute_feedback_weight(&autoplay_completed, now)
    );
    assert!(
        compute_feedback_weight(&autoplay_skip, now) < compute_feedback_weight(&manual_skip, now)
    );
}

#[test]
fn test_build_from_history_uses_library_fallback_when_empty() {
    let fallback = vec![
        make_track("lib1", "Local One", &["indie", "acoustic"], "en"),
        make_track("lib2", "Local Two", &["j-pop", "dance"], "ja"),
    ];
    let config = TasteConfig::default();

    let store = TasteProfileStore::build_from_history(&[], &fallback, &config, 1_704_535_200);

    assert!(store.profile("global").is_some());
    assert!(store.profile("lang:ja").is_some());
    assert!(store.profile("lang_mix:auto").is_some());
    assert_eq!(store.heard_track_ids().len(), 0);
}
