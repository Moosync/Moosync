use extensions_proto::moosync::types::WebviewStorageKind;
use rstest::rstest;
use tracing_test::traced_test;

use crate::webview::models::{
    CapturedKeyRecord, WebviewLoginResult, WebviewStorageType, WebviewThemeColors,
};

#[rstest]
#[case(WebviewStorageKind::WebviewStorageCookie as i32, WebviewStorageType::Cookie)]
#[case(WebviewStorageKind::WebviewStorageLocalStorage as i32, WebviewStorageType::LocalStorage)]
#[case(WebviewStorageKind::WebviewStorageIndexedDb as i32, WebviewStorageType::IndexedDb)]
#[case(999, WebviewStorageType::Cookie)]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
fn test_storage_type_proto_roundtrip(#[case] raw: i32, #[case] expected: WebviewStorageType) {
    let storage = WebviewStorageType::from_proto(raw);

    assert_eq!(storage, expected);
    if raw != 999 {
        assert_eq!(storage.to_proto(), raw);
    }
}

#[test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
fn test_login_result_serde_roundtrip() {
    let original = WebviewLoginResult::Completed {
        final_url: "https://music.example.com/home".to_string(),
        captured_keys: vec![CapturedKeyRecord {
            storage: WebviewStorageType::Cookie,
            origin: "https://music.example.com".to_string(),
            key: "session".to_string(),
            database: None,
            store: None,
            value: "token_123".to_string(),
        }],
    };

    let json = serde_json::to_string(&original).unwrap();
    let decoded: WebviewLoginResult = serde_json::from_str(&json).unwrap();

    assert_eq!(decoded, original);
}

#[test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
fn test_theme_colors_default_hex_format() {
    let theme = WebviewThemeColors::default();

    assert!(theme.primary.starts_with('#'));
    assert!(theme.accent.starts_with('#'));
    assert!(theme.danger.starts_with('#'));
}
