use crate::{
    clustering::{BlendOverride, ProfileBlender, cluster_embeddings},
    config::{EngineMode, LanguageMode, TasteConfig, VibePreference},
    context::{EnergyVibe, TimeOfDay},
    features::{TrackMetadata, embed_track},
    profiles::{ListeningEvent, PlaybackOrigin, TasteProfileStore},
};

fn make_track(id: &str, artist: &str, tags: &[&str], language: &str) -> TrackMetadata {
    TrackMetadata {
        id: id.to_string(),
        title: format!("Track {id}"),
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
fn test_cluster_embeddings_separates_distinct_vibes() {
    let edm_one = make_track("edm1", "DJ A", &["edm", "dance", "party"], "en");
    let edm_two = make_track("edm2", "DJ B", &["edm", "house", "party"], "en");
    let lofi_one = make_track("lf1", "Chill A", &["lo-fi", "ambient", "sleep"], "ja");
    let lofi_two = make_track("lf2", "Chill B", &["lo-fi", "chill", "sleep"], "ja");
    let items = vec![
        (
            edm_one.clone(),
            embed_track(&edm_one, EngineMode::AudioMl),
            1.0,
        ),
        (
            edm_two.clone(),
            embed_track(&edm_two, EngineMode::AudioMl),
            1.0,
        ),
        (
            lofi_one.clone(),
            embed_track(&lofi_one, EngineMode::AudioMl),
            1.0,
        ),
        (
            lofi_two.clone(),
            embed_track(&lofi_two, EngineMode::AudioMl),
            1.0,
        ),
    ];

    let clusters = cluster_embeddings(&items, 2);

    assert_eq!(clusters.len(), 2);
    assert_ne!(clusters[0].dominant_vibe, clusters[1].dominant_vibe);
}

#[test]
fn test_cluster_embeddings_handles_empty_input() {
    let clusters = cluster_embeddings(&[], 3);

    assert!(clusters.is_empty());
}

#[test]
fn test_profile_blender_creates_equal_ratios_for_language_mix() {
    let now = 1_704_535_200_i64;
    let events = vec![
        ListeningEvent {
            track: make_track("1", "Artist En", &["pop", "dance"], "en"),
            started_at_secs: now - 3_600,
            listened_secs: 200.0,
            completed: true,
            skipped: false,
            replayed: false,
            origin: PlaybackOrigin::Unknown,
        },
        ListeningEvent {
            track: make_track("2", "Artist Hi", &["bollywood", "dance"], "hi"),
            started_at_secs: now - 7_200,
            listened_secs: 200.0,
            completed: true,
            skipped: false,
            replayed: false,
            origin: PlaybackOrigin::Unknown,
        },
    ];
    let config = TasteConfig {
        language_mode: LanguageMode::LanguageMix,
        preferred_languages: vec!["en".to_string(), "hi".to_string()],
        vibe_preference: VibePreference::Upbeat,
        cluster_count: 2,
        ..TasteConfig::default()
    };
    let store = TasteProfileStore::build_from_history(&events, &[], &config, now);

    let blended = ProfileBlender::blend_and_cluster(&store, &config, now, None);

    assert!(!blended.target_centroid.is_empty());
    assert_eq!(blended.target_vibe, EnergyVibe::Upbeat);
    assert!((blended.target_language_ratios["en"] - 0.5).abs() < 0.01);
    assert!((blended.target_language_ratios["hi"] - 0.5).abs() < 0.01);
    assert!(blended.active_profile_ids.contains(&"lang:en".to_string()));
    assert!(blended.active_profile_ids.contains(&"lang:hi".to_string()));
}

#[test]
fn test_profile_blender_applies_explicit_override_and_seed_tracks() {
    let now = 1_704_535_200_i64;
    let events = vec![ListeningEvent {
        track: make_track("1", "Artist One", &["rock"], "en"),
        started_at_secs: now - 3_600,
        listened_secs: 200.0,
        completed: true,
        skipped: false,
        replayed: false,
        origin: PlaybackOrigin::Unknown,
    }];
    let config = TasteConfig::default();
    let store = TasteProfileStore::build_from_history(&events, &[], &config, now);
    let override_cfg = BlendOverride {
        time_of_day: Some(TimeOfDay::LateNight),
        vibe: Some(EnergyVibe::Lowkey),
        exploration_ratio: Some(0.85),
        seed_tracks: vec![make_track(
            "seed1",
            "Calm Seed",
            &["ambient", "lo-fi"],
            "ja",
        )],
        ..BlendOverride::default()
    };

    let blended = ProfileBlender::blend_and_cluster(&store, &config, now, Some(override_cfg));

    assert_eq!(blended.target_vibe, EnergyVibe::Lowkey);
    assert!((blended.effective_exploration_ratio - 0.85).abs() < 0.001);
    assert!(!blended.clusters.is_empty());
}

#[test]
fn test_profile_blender_seed_dominance_prioritizes_seed_and_keeps_avoid_centroid() {
    let now = 1_704_535_200_i64;
    let events = vec![
        ListeningEvent {
            track: make_track("hist1", "Rock Band", &["rock"], "en"),
            started_at_secs: now - 3_600,
            listened_secs: 200.0,
            completed: true,
            skipped: false,
            replayed: false,
            origin: PlaybackOrigin::Unknown,
        },
        ListeningEvent {
            track: make_track("skip1", "Skip Artist", &["metal"], "en"),
            started_at_secs: now - 1_800,
            listened_secs: 5.0,
            completed: false,
            skipped: true,
            replayed: false,
            origin: PlaybackOrigin::Unknown,
        },
    ];
    let config = TasteConfig::default();
    let store = TasteProfileStore::build_from_history(&events, &[], &config, now);
    let seed = make_track(
        "seed_pa",
        "Punjabi Singer",
        &["punjabi", "pop", "party"],
        "pa",
    );
    let override_cfg = BlendOverride {
        seed_tracks: vec![seed],
        seed_dominance: Some(0.80),
        ..BlendOverride::default()
    };

    let blended = ProfileBlender::blend_and_cluster(&store, &config, now, Some(override_cfg));

    assert!(
        blended
            .active_profile_ids
            .contains(&"seed_radio".to_string())
    );
    assert!(
        !blended
            .active_profile_ids
            .iter()
            .any(|id| id.starts_with("time:"))
    );
    assert!(!blended.avoid_centroid.is_empty());
    assert!(blended.target_language_ratios["pa"] > 0.99);
    assert!(!blended.target_language_ratios.contains_key("en"));
}
