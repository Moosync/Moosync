use std::path::PathBuf;

use extensions_proto::moosync::types::WidevineConfig;

use crate::player::*;

#[test]
#[tracing::instrument(level = "debug", skip_all)]
fn test_valid_src_url() {
    let src = ValidSrc::new_url("https://example.com/audio.mp3");
    assert_eq!(src.inner(), "https://example.com/audio.mp3");
    assert_eq!(src.decryption_key(), None);
    assert_eq!(src.widevine(), None);
    assert_eq!(src.to_string(), "https://example.com/audio.mp3");

    let owned = src.into_owned();
    assert_eq!(owned.inner(), "https://example.com/audio.mp3");
}

#[test]
#[tracing::instrument(level = "debug", skip_all)]
fn test_valid_src_url_with_key() {
    let src = ValidSrc::new_url_with_key("https://example.com/stream", Some("secret_key"));
    assert_eq!(src.inner(), "https://example.com/stream");
    assert_eq!(src.decryption_key().as_deref(), Some("secret_key"));

    let owned = src.into_owned();
    assert_eq!(owned.inner(), "https://example.com/stream");
    assert_eq!(owned.decryption_key().as_deref(), Some("secret_key"));
}

#[test]
#[tracing::instrument(level = "debug", skip_all)]
fn test_valid_src_url_with_widevine_redacts_secrets() {
    let mut headers = std::collections::HashMap::new();
    headers.insert(
        "Authorization".to_string(),
        "Bearer super-secret".to_string(),
    );
    let config = WidevineConfig {
        license_url: "https://lic.example.com/widevine".to_string(),
        license_headers: headers,
        pssh: None,
        server_certificate: None,
        json_license: None,
    };

    let src = ValidSrc::new_url_with_cache_key(
        "https://cdn.example.com/track.m3u8",
        None::<String>,
        Some("ext:track:1"),
    )
    .with_widevine(Some(config.clone()));

    let display = src.to_string();
    let debug = format!("{src:?}");
    let owned = src.into_owned();

    assert_eq!(owned.widevine(), Some(&config));
    assert_eq!(
        display,
        "https://cdn.example.com/track.m3u8 [widevine redacted]"
    );
    assert!(debug.contains("[REDACTED]"));
    assert!(!debug.contains("super-secret"));
}

#[test]
#[tracing::instrument(level = "debug", skip_all)]
fn test_valid_src_path() {
    let path = PathBuf::from("/music/song.flac");
    let src = ValidSrc::Path(path.clone());
    assert_eq!(src.inner(), "/music/song.flac");
    assert_eq!(src.decryption_key(), None);
    assert_eq!(src.widevine(), None);

    let owned = src.into_owned();
    assert_eq!(owned, ValidSrc::Path(path));
}

#[test]
#[tracing::instrument(level = "debug", skip_all)]
fn test_player_error_display() {
    let err = PlayerError::PlaybackUrlResolutionFailed("not found".to_string());
    assert!(err.to_string().contains("not found"));

    let custom_err = PlayerError::Custom("something went wrong".to_string());
    assert!(custom_err.to_string().contains("something went wrong"));
}
