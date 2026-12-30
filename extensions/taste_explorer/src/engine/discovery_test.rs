use crate::discovery::{
    build_acousticbrainz_highlevel_url, build_lb_artist_top_recordings_url, build_lb_lookup_url,
    build_lb_similar_artists_url, build_lb_similar_recordings_url, build_musicbrainz_recording_url,
    build_musicbrainz_tag_search_url, encode_url_component, parse_acousticbrainz_highlevel,
    parse_lb_artist_top_recordings, parse_lb_lookup, parse_lb_similar_artists,
    parse_lb_similar_recordings, parse_musicbrainz_recording, parse_musicbrainz_tag_search,
};

#[test]
fn test_encode_url_component_escapes_spaces_and_symbols() {
    let encoded = encode_url_component("Daft Punk & Friends");

    assert_eq!(encoded, "Daft%20Punk%20%26%20Friends");
}

#[test]
fn test_url_builders_contain_expected_endpoints() {
    let lookup = build_lb_lookup_url("Arijit Singh", "Tum Hi Ho");
    let sim_artists = build_lb_similar_artists_url(&["mbid-1".to_string(), "mbid-2".to_string()]);
    let sim_recordings = build_lb_similar_recordings_url(&["rec-1".to_string()]);
    let top = build_lb_artist_top_recordings_url("art-1");
    let acoustic = build_acousticbrainz_highlevel_url("rec-1");
    let mb = build_musicbrainz_recording_url("rec-1");

    assert!(lookup.starts_with("https://api.listenbrainz.org/1/metadata/lookup/"));
    assert!(sim_artists.starts_with("https://labs.api.listenbrainz.org/similar-artists/json"));
    assert!(
        sim_recordings.starts_with("https://labs.api.listenbrainz.org/similar-recordings/json")
    );
    assert!(top.ends_with("/top-recordings-for-artist/art-1"));
    assert!(acoustic.ends_with("/api/v1/rec-1/high-level"));
    assert!(mb.contains("/ws/2/recording/rec-1"));
}

#[test]
fn test_parse_lb_lookup_extracts_mbids_tags_and_release() {
    let payload = br#"{
        "recording_mbid": "rec-123",
        "artist_mbids": ["art-456"],
        "release_name": "Discovery",
        "metadata": {
            "language": "fra",
            "tag": {
                "recording": [{"tag": "french house"}, {"tag": "electronic"}]
            }
        }
    }"#;

    let parsed = parse_lb_lookup(payload).unwrap();

    assert_eq!(parsed.recording_mbid.as_deref(), Some("rec-123"));
    assert_eq!(parsed.artist_mbids, vec!["art-456"]);
    assert_eq!(parsed.release_name.as_deref(), Some("Discovery"));
    assert_eq!(parsed.language.as_deref(), Some("fra"));
    assert_eq!(parsed.tags, vec!["french house", "electronic"]);
}

#[test]
fn test_parse_lb_similar_artists_and_recordings() {
    let artists_json = br#"[{"artist_mbid":"a1","name":"Justice","score":88}]"#;
    let recordings_json = br#"[{"recording_mbid":"r1","recording_name":"Genesis","artist_credit_name":"Justice","score":92}]"#;

    let artists = parse_lb_similar_artists(artists_json);
    let recordings = parse_lb_similar_recordings(recordings_json);

    assert_eq!(artists.len(), 1);
    assert_eq!(artists[0].artist_name, "Justice");
    assert!((artists[0].score - 0.88).abs() < 0.001);
    assert_eq!(recordings.len(), 1);
    assert_eq!(recordings[0].recording_name, "Genesis");
    assert!((recordings[0].score - 0.92).abs() < 0.001);
}

#[test]
fn test_parse_lb_artist_top_recordings_builds_candidates() {
    let payload = br#"[
        {"recording_mbid":"r9","recording_name":"Nightcall","release_name":"Drive","length":258000}
    ]"#;

    let candidates = parse_lb_artist_top_recordings(payload, "Kavinsky", "art-9", 0.85);

    assert_eq!(candidates.len(), 1);
    assert_eq!(candidates[0].metadata.title, "Nightcall");
    assert_eq!(candidates[0].metadata.album.as_deref(), Some("Drive"));
    assert_eq!(candidates[0].metadata.duration_secs, Some(258.0));
}

#[test]
fn test_parse_acousticbrainz_highlevel_extracts_essentia_probabilities() {
    let payload = br#"{
        "highlevel": {
            "danceability": {"all": {"danceable": 0.91}},
            "mood_happy": {"all": {"happy": 0.82}},
            "mood_party": {"all": {"party": 0.87}},
            "mood_relaxed": {"all": {"relaxed": 0.14}},
            "mood_acoustic": {"all": {"acoustic": 0.08}},
            "mood_electronic": {"all": {"electronic": 0.93}},
            "voice_instrumental": {"all": {"instrumental": 0.22}},
            "timbre": {"all": {"bright": 0.76}}
        }
    }"#;

    let features = parse_acousticbrainz_highlevel(payload).unwrap();

    assert!((features.danceability - 0.91).abs() < 0.001);
    assert!((features.electronicness - 0.93).abs() < 0.001);
    assert!((features.valence_happy - 0.82).abs() < 0.001);
    assert!(features.energy > 0.65);
}

#[test]
fn test_parse_musicbrainz_recording_extracts_enrichment() {
    let payload = br#"{
        "first-release-date": "2021-05-14",
        "tags": [{"name": "synthwave"}],
        "releases": [{"title": "Outrun"}],
        "relations": [{"work": {"languages": ["eng"]}}]
    }"#;

    let enrichment = parse_musicbrainz_recording(payload).unwrap();

    assert_eq!(enrichment.year, Some(2021));
    assert_eq!(enrichment.tags, vec!["synthwave"]);
    assert_eq!(enrichment.album.as_deref(), Some("Outrun"));
    assert_eq!(enrichment.language.as_deref(), Some("eng"));
}

#[test]
fn test_build_and_parse_musicbrainz_tag_search() {
    let tags = vec!["synthwave".to_string(), "lo-fi".to_string()];
    let url = build_musicbrainz_tag_search_url(&tags, 15);
    let payload = br#"{
        "recordings": [
            {
                "id": "mb-rec-1",
                "title": "Midnight City",
                "score": 95,
                "length": 243000,
                "first-release-date": "2011-08-16",
                "artist-credit": [{"name": "M83", "artist": {"id": "mb-art-1"}}],
                "releases": [{"title": "Hurry Up, We're Dreaming"}],
                "tags": [{"name": "electronic"}]
            }
        ]
    }"#;

    let candidates = parse_musicbrainz_tag_search(payload, &tags);

    assert!(url.starts_with("https://musicbrainz.org/ws/2/recording?query="));
    assert!(url.contains("limit=15"));
    assert_eq!(candidates.len(), 1);
    assert_eq!(candidates[0].metadata.title, "Midnight City");
    assert_eq!(candidates[0].metadata.artists, vec!["M83"]);
    assert_eq!(candidates[0].metadata.year, Some(2011));
    assert_eq!(candidates[0].metadata.duration_secs, Some(243.0));
    assert!(
        candidates[0]
            .metadata
            .tags
            .contains(&"synthwave".to_string())
    );
    assert!(
        candidates[0]
            .metadata
            .tags
            .contains(&"electronic".to_string())
    );
}
