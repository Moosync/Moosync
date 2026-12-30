use rstest::rstest;
use serde_json::json;

use super::{
    decode_totp_secret, extract_app_server_config, extract_query_hashes, extract_totp_secret,
    generate_totp, normalize_sp_dc_cookie, parse_library_tracks, parse_library_v3_playlists,
    parse_playlist_contents, parse_public_playlist_ids,
};

#[rstest]
#[case(59, "94287082", 8)]
#[case(1111111109, "07081804", 8)]
#[case(1234567890, "89005924", 8)]
fn test_generate_totp_matches_rfc6238(
    #[case] timestamp: u64,
    #[case] expected: &str,
    #[case] digits: u32,
) {
    let secret = b"12345678901234567890";

    let code = generate_totp(secret, timestamp, 30, digits);

    assert_eq!(code, expected);
}

#[rstest]
fn test_decode_totp_secret_matches_spotapi_xor() {
    let decoded = decode_totp_secret("AB");

    assert_eq!(decoded, b"7272");
}

#[rstest]
#[case("AQD_raw_token_123", Some("AQD_raw_token_123"))]
#[case("sp_t=abc; sp_dc=AQD_cookie_456; sp_key=xyz", Some("AQD_cookie_456"))]
#[case("   ", None)]
#[case("sp_t=only_other", None)]
fn test_normalize_sp_dc_cookie(#[case] raw: &str, #[case] expected: Option<&str>) {
    let result = normalize_sp_dc_cookie(raw);

    assert_eq!(result.as_deref(), expected);
}

#[rstest]
fn test_parse_public_playlist_ids_handles_urls_uris_and_ids() {
    let raw = "https://open.spotify.com/playlist/37i9dQZF1DXcBWIGoYBM5M?si=xyz\nspotify:playlist:1234567890abcdefghij, 37i9dQZF1DXcBWIGoYBM5M";

    let ids = parse_public_playlist_ids(raw);

    assert_eq!(
        ids,
        vec![
            "37i9dQZF1DXcBWIGoYBM5M".to_string(),
            "1234567890abcdefghij".to_string(),
        ]
    );
}

#[rstest]
fn test_extract_totp_secret_and_query_hashes() {
    let js = r#"
        var a = {secret:"old",version:5};
        var b = {secret:"new",version:61};
        ("libraryV3","query","0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef");
    "#;

    let secret = extract_totp_secret(js);
    let hashes = extract_query_hashes(js);

    assert_eq!(secret, Some(("new".to_string(), 61)));
    assert_eq!(
        hashes.get("libraryV3").map(String::as_str),
        Some("0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef")
    );
}

#[rstest]
fn test_extract_app_server_config() {
    let html = r#"<html><script id="appServerConfig" type="text/plain">eyJjbGllbnRWZXJzaW9uIjoiMS4yLjMiLCJidWlsZFZlcnNpb24iOiI0LjUuNiJ9</script></html>"#;

    let config = extract_app_server_config(html);

    assert_eq!(config, Some(("1.2.3".to_string(), "4.5.6".to_string())));
}

#[rstest]
fn test_parse_library_v3_playlists_and_tracks() {
    let library_json = json!({
        "data": {
            "me": {
                "libraryV3": {
                    "items": [
                        {
                            "item": {
                                "_uri": "spotify:playlist:abc123456789",
                                "data": {
                                    "__typename": "Playlist",
                                    "uri": "spotify:playlist:abc123456789",
                                    "name": "Road Trip",
                                    "description": "Free account playlist",
                                    "images": {
                                        "items": [
                                            { "sources": [{ "url": "https://img/big.jpg", "width": 640 }] }
                                        ]
                                    },
                                    "content": { "totalCount": 12 }
                                }
                            }
                        }
                    ]
                }
            }
        }
    });
    let contents_json = json!({
        "data": {
            "playlistV2": {
                "content": {
                    "totalCount": 2,
                    "pagingInfo": { "nextOffset": 1 },
                    "items": [
                        {
                            "itemV2": {
                                "data": {
                                    "uri": "spotify:track:trk1",
                                    "name": "Midnight City",
                                    "artists": { "items": [{ "profile": { "name": "M83" } }] },
                                    "albumOfTrack": {
                                        "name": "Hurry Up",
                                        "coverArt": { "sources": [{ "url": "https://img/alb.jpg", "width": 640 }] }
                                    },
                                    "trackDuration": { "totalMilliseconds": 243000 }
                                }
                            }
                        }
                    ]
                }
            }
        }
    });
    let liked_json = json!({
        "data": {
            "me": {
                "library": {
                    "tracks": {
                        "totalCount": 1,
                        "pagingInfo": { "offset": 0, "limit": 50 },
                        "items": [
                            {
                                "track": {
                                    "data": {
                                        "uri": "spotify:track:trk2",
                                        "name": "Blinding Lights",
                                        "artists": { "items": [{ "profile": { "name": "The Weeknd" } }] },
                                        "duration": { "totalMilliseconds": 200000 }
                                    }
                                }
                            }
                        ]
                    }
                }
            }
        }
    });

    let playlists = parse_library_v3_playlists(&library_json);
    let (tracks, next_offset) = parse_playlist_contents(&contents_json);
    let (liked, liked_next) = parse_library_tracks(&liked_json);

    assert_eq!(playlists.len(), 1);
    assert_eq!(playlists[0].name, "Road Trip");
    assert_eq!(playlists[0].song_count, 12);
    assert_eq!(tracks.len(), 1);
    assert_eq!(tracks[0].title, "Midnight City");
    assert_eq!(tracks[0].artists, vec!["M83".to_string()]);
    assert_eq!(next_offset, Some(1));
    assert_eq!(liked.len(), 1);
    assert_eq!(liked[0].title, "Blinding Lights");
    assert_eq!(liked_next, None);
}

#[rstest]
fn test_parse_library_tracks_uses_outer_track_uri_and_total_length_paging() {
    let liked_json = json!({
        "data": {
            "me": {
                "library": {
                    "tracks": {
                        "totalLength": 120,
                        "offset": 0,
                        "limit": 50,
                        "items": [
                            {
                                "track": {
                                    "_uri": "spotify:track:outer123",
                                    "data": {
                                        "name": "Starboy",
                                        "artists": { "items": [{ "profile": { "name": "The Weeknd" } }] },
                                        "albumOfTrack": {
                                            "name": "Starboy",
                                            "coverArt": { "sources": [{ "url": "https://img/starboy.jpg", "width": 640 }] }
                                        },
                                        "trackDuration": { "totalMilliseconds": 230000 }
                                    }
                                }
                            }
                        ]
                    }
                }
            }
        }
    });

    let (liked, next_offset) = parse_library_tracks(&liked_json);

    assert_eq!(liked.len(), 1);
    assert_eq!(liked[0].id, "outer123");
    assert_eq!(liked[0].title, "Starboy");
    assert_eq!(liked[0].artists, vec!["The Weeknd".to_string()]);
    assert_eq!(liked[0].album.as_deref(), Some("Starboy"));
    assert_eq!(
        liked[0].cover_url.as_deref(),
        Some("https://img/starboy.jpg")
    );
    assert_eq!(next_offset, Some(50));
}
