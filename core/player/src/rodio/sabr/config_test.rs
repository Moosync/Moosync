use base64::{
    Engine,
    engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD},
};
use rstest::rstest;
use tracing_test::traced_test;

use super::{
    SabrError,
    config::{SabrConfig, is_sabr_url},
};

#[rstest]
#[case("sabr://stream?url=https%3A%2F%2Fexample.com", true)]
#[case("sabr://", true)]
#[case("https://example.com/audio.m4a", false)]
#[case("http://example.com/audio.mp3", false)]
#[case("/local/song.mp3", false)]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
fn test_is_sabr_url(#[case] input: &str, #[case] expected: bool) {
    let result = is_sabr_url(input);

    assert_eq!(result, expected);
}

#[test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
fn test_sabr_config_parse_full() {
    let ustreamer = STANDARD.encode(b"ustreamer-cfg");
    let po_token = URL_SAFE_NO_PAD.encode(b"secret-po-token");
    let raw = format!(
        "sabr://stream?url=https%3A%2F%2Frr1.googlevideo.com%2Fvideoplayback&ustreamer_config={ustreamer}&itag=251&lmt=1700000000000000&xtags=drc%3D1&mime=audio%2Fwebm&po_token={po_token}&client_name=3&client_version=20.10.38&duration_ms=213000"
    );

    let config = SabrConfig::parse(&raw).unwrap();
    let client_info = config.client_info().unwrap();

    assert_eq!(
        config.streaming_url.as_str(),
        "https://rr1.googlevideo.com/videoplayback"
    );
    assert_eq!(config.ustreamer_config, b"ustreamer-cfg");
    assert_eq!(config.format_id.itag, Some(251));
    assert_eq!(config.format_id.last_modified, Some(1_700_000_000_000_000));
    assert_eq!(config.format_id.xtags.as_deref(), Some("drc=1"));
    assert_eq!(config.mime_type.as_deref(), Some("audio/webm"));
    assert_eq!(
        config.po_token.as_deref(),
        Some(b"secret-po-token".as_slice())
    );
    assert_eq!(client_info.client_name, Some(3));
    assert_eq!(client_info.client_version.as_deref(), Some("20.10.38"));
    assert_eq!(config.duration_ms, Some(213_000));
}

#[test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
fn test_sabr_config_parse_minimal_without_client_info() {
    let ustreamer = URL_SAFE_NO_PAD.encode([1u8, 2, 3, 4]);
    let raw = format!(
        "sabr://stream?url=http%3A%2F%2Flocalhost%3A8080%2Fsabr&ustreamer_config={ustreamer}&itag=140&lmt=42"
    );

    let config = SabrConfig::parse(&raw).unwrap();

    assert_eq!(config.format_id.itag, Some(140));
    assert_eq!(config.format_id.last_modified, Some(42));
    assert!(config.client_info().is_none());
    assert!(config.po_token.is_none());
}

#[rstest]
#[case("https://example.com/audio.m4a")]
#[case("sabr://stream?ustreamer_config=AQID&itag=140&lmt=1")]
#[case("sabr://stream?url=ftp%3A%2F%2Fexample.com&ustreamer_config=AQID&itag=140&lmt=1")]
#[case("sabr://stream?url=https%3A%2F%2Fexample.com&itag=140&lmt=1")]
#[case("sabr://stream?url=https%3A%2F%2Fexample.com&ustreamer_config=!!!&itag=140&lmt=1")]
#[case("sabr://stream?url=https%3A%2F%2Fexample.com&ustreamer_config=AQID&lmt=1")]
#[case("sabr://stream?url=https%3A%2F%2Fexample.com&ustreamer_config=AQID&itag=abc&lmt=1")]
#[case("sabr://stream?url=https%3A%2F%2Fexample.com&ustreamer_config=AQID&itag=140")]
#[case("sabr://stream?url=https%3A%2F%2Fexample.com&ustreamer_config=AQID&itag=140&lmt=-5")]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
fn test_sabr_config_parse_errors(#[case] raw: &str) {
    let result = SabrConfig::parse(raw);

    assert!(result.is_err());
    assert!(matches!(
        result.unwrap_err(),
        SabrError::InvalidUrl(_)
            | SabrError::MissingParameter(_)
            | SabrError::InvalidParameter { .. }
    ));
}

#[test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
fn test_sabr_config_debug_redacts_secrets() {
    let ustreamer = STANDARD.encode(b"ustreamer-secret-value");
    let po_token = STANDARD.encode(b"po-token-secret-value");
    let raw = format!(
        "sabr://stream?url=https%3A%2F%2Fexample.com%2Fsabr&ustreamer_config={ustreamer}&itag=140&lmt=1&po_token={po_token}"
    );
    let config = SabrConfig::parse(&raw).unwrap();

    let formatted = format!("{config:?}");

    assert!(!formatted.contains("ustreamer-secret-value"));
    assert!(!formatted.contains("po-token-secret-value"));
    assert!(formatted.contains("<redacted>"));
}
