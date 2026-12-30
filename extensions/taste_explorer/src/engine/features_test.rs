use crate::{
    config::EngineMode,
    features::{
        AUDIO_EMBEDDING_DIM, AcousticFeatures, METADATA_EMBEDDING_DIM, TrackMetadata,
        cosine_similarity, embed_track, euclidean_distance_sq, l2_norm, weighted_average,
    },
};

fn sample_track(
    id: &str,
    title: &str,
    artist: &str,
    tags: &[&str],
    language: Option<&str>,
) -> TrackMetadata {
    TrackMetadata {
        id: id.to_string(),
        title: title.to_string(),
        artists: vec![artist.to_string()],
        album: None,
        genres: Vec::new(),
        tags: tags.iter().map(|tag| (*tag).to_string()).collect(),
        year: Some(2022),
        duration_secs: Some(210.0),
        language: language.map(str::to_string),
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
fn test_audio_ml_embedding_is_normalized_and_fixed_size() {
    let track = sample_track(
        "1",
        "Neon Lights",
        "DJ Pulse",
        &["edm", "dance"],
        Some("en"),
    );

    let embedding = embed_track(&track, EngineMode::AudioMl);

    assert_eq!(embedding.len(), AUDIO_EMBEDDING_DIM);
    assert!((l2_norm(&embedding) - 1.0).abs() < 0.001);
}

#[test]
fn test_metadata_lite_embedding_is_normalized_and_fixed_size() {
    let track = sample_track(
        "2",
        "Rainy Lo-Fi",
        "Study Beat",
        &["lo-fi", "chill"],
        Some("en"),
    );

    let embedding = embed_track(&track, EngineMode::MetadataLite);

    assert_eq!(embedding.len(), METADATA_EMBEDDING_DIM);
    assert!((l2_norm(&embedding) - 1.0).abs() < 0.001);
}

#[test]
fn test_similar_tracks_score_higher_than_dissimilar_tracks_in_audio_ml() {
    let edm_one = sample_track(
        "1",
        "Club Wave",
        "Artist A",
        &["edm", "dance", "party"],
        Some("en"),
    );
    let edm_two = sample_track(
        "2",
        "Bass Drop",
        "Artist B",
        &["edm", "dance", "house"],
        Some("en"),
    );
    let ambient = sample_track(
        "3",
        "Quiet Fog",
        "Artist C",
        &["ambient", "sleep", "lo-fi"],
        Some("en"),
    );

    let vec_one = embed_track(&edm_one, EngineMode::AudioMl);
    let vec_two = embed_track(&edm_two, EngineMode::AudioMl);
    let vec_ambient = embed_track(&ambient, EngineMode::AudioMl);
    let sim_close = cosine_similarity(&vec_one, &vec_two);
    let sim_far = cosine_similarity(&vec_one, &vec_ambient);

    assert!(sim_close > sim_far);
}

#[test]
fn test_similar_tracks_score_higher_in_metadata_lite_mode() {
    let hindi_one = sample_track(
        "1",
        "Dil Se",
        "Arijit",
        &["bollywood", "romantic"],
        Some("hi"),
    );
    let hindi_two = sample_track(
        "2",
        "Pyar",
        "Shreya",
        &["bollywood", "romantic"],
        Some("hi"),
    );
    let metal = sample_track("3", "Iron", "Steel Band", &["metal", "thrash"], Some("en"));

    let vec_one = embed_track(&hindi_one, EngineMode::MetadataLite);
    let vec_two = embed_track(&hindi_two, EngineMode::MetadataLite);
    let vec_metal = embed_track(&metal, EngineMode::MetadataLite);

    assert!(cosine_similarity(&vec_one, &vec_two) > cosine_similarity(&vec_one, &vec_metal));
}

#[test]
fn test_vector_math_helpers() {
    let first = [1.0_f32, 0.0_f32];
    let second = [0.0_f32, 1.0_f32];

    let dist = euclidean_distance_sq(&first, &second);
    let blended = weighted_average(&[(&first, 3.0), (&second, 1.0)]);

    assert!((dist - 2.0).abs() < 0.001);
    assert!(blended[0] > blended[1]);
    assert!((l2_norm(&blended) - 1.0).abs() < 0.001);
}

#[test]
fn test_estimate_acoustic_features_distinguishes_party_from_ambient() {
    let party = sample_track("1", "Jump", "DJ", &["edm", "party"], Some("en"));
    let ambient = sample_track("2", "Drift", "Calm", &["ambient", "sleep"], Some("en"));

    let party_features = AcousticFeatures::estimate_from_metadata(&party);
    let ambient_features = AcousticFeatures::estimate_from_metadata(&ambient);

    assert!(party_features.energy > ambient_features.energy);
    assert!(ambient_features.mood_relaxed > party_features.mood_relaxed);
}
