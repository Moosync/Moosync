use extensions_proto::moosync::types::{
    ExtensionManifest, ManifestPermissions, WebviewKeyPermission, WebviewKeySelector,
    WebviewLoginConfig, WebviewStorageKind,
};
use rstest::rstest;
use tracing_test::traced_test;

use crate::{
    errors::OauthError,
    webview::{
        models::{CapturedKeyRecord, WebviewStorageType, WebviewThemeColors},
        validation::{
            filter_captured_keys, normalize_origin, resolve_login_spec,
            validate_manifest_webview_keys,
        },
    },
};

#[tracing::instrument(level = "debug", skip_all)]
fn sample_permission(
    storage: WebviewStorageKind,
    origin: &str,
    key: &str,
    database: Option<&str>,
    store: Option<&str>,
    justification: &str,
) -> WebviewKeyPermission {
    WebviewKeyPermission {
        storage: storage as i32,
        origin: origin.to_string(),
        key: key.to_string(),
        database: database.map(str::to_string),
        store: store.map(str::to_string),
        justification: justification.to_string(),
    }
}

#[tracing::instrument(level = "debug", skip_all)]
fn sample_manifest(webview_keys: Vec<WebviewKeyPermission>) -> ExtensionManifest {
    ExtensionManifest {
        package_name: "app.moosync.sample".to_string(),
        display_name: "Sample".to_string(),
        permissions: Some(ManifestPermissions {
            webview_keys,
            ..Default::default()
        }),
        ..Default::default()
    }
}

#[rstest]
#[case("https://music.example.com/login?x=1", "https://music.example.com")]
#[case(
    "https://music.example.com:8443/path",
    "https://music.example.com:8443"
)]
#[case("http://localhost:3000/auth", "http://localhost:3000")]
#[case("http://127.0.0.1:9000/cb", "http://127.0.0.1:9000")]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
fn test_normalize_origin_valid(#[case] input: &str, #[case] expected: &str) {
    let result = normalize_origin(input);

    assert_eq!(result.unwrap(), expected);
}

#[rstest]
#[case("")]
#[case("http://example.com")]
#[case("https://*.example.com")]
#[case("javascript:alert(1)")]
#[case("not-a-url")]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
fn test_normalize_origin_invalid(#[case] input: &str) {
    let result = normalize_origin(input);

    assert!(matches!(result, Err(OauthError::InvalidOrigin(_))));
}

#[test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
fn test_validate_manifest_keys_rejects_blank_justification() {
    let perms = vec![sample_permission(
        WebviewStorageKind::WebviewStorageCookie,
        "https://music.example.com",
        "session",
        None,
        None,
        "   ",
    )];

    let result = validate_manifest_webview_keys(&perms);

    assert!(matches!(
        result,
        Err(OauthError::MissingJustification { .. })
    ));
}

#[test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
fn test_validate_manifest_keys_rejects_missing_indexed_db_target() {
    let perms = vec![sample_permission(
        WebviewStorageKind::WebviewStorageIndexedDb,
        "https://music.example.com",
        "token",
        Some("auth_db"),
        None,
        "Reads token",
    )];

    let result = validate_manifest_webview_keys(&perms);

    assert!(matches!(result, Err(OauthError::MissingIndexedDbTarget(_))));
}

#[test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
fn test_validate_manifest_keys_rejects_duplicate_entries() {
    let perm = sample_permission(
        WebviewStorageKind::WebviewStorageLocalStorage,
        "https://music.example.com",
        "token",
        None,
        None,
        "Reads token",
    );

    let result = validate_manifest_webview_keys(&[perm.clone(), perm]);

    assert!(matches!(result, Err(OauthError::DuplicateKey(_))));
}

#[test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
fn test_resolve_login_spec_selects_declared_subset() {
    let manifest = sample_manifest(vec![
        sample_permission(
            WebviewStorageKind::WebviewStorageCookie,
            "https://music.example.com",
            "session",
            None,
            None,
            "Session cookie",
        ),
        sample_permission(
            WebviewStorageKind::WebviewStorageLocalStorage,
            "https://music.example.com",
            "user_id",
            None,
            None,
            "User identifier",
        ),
    ]);
    let config = WebviewLoginConfig {
        keys: vec![WebviewKeySelector {
            storage: WebviewStorageKind::WebviewStorageCookie as i32,
            origin: "https://music.example.com/login".to_string(),
            key: "session".to_string(),
            database: None,
            store: None,
        }],
        ..Default::default()
    };

    let spec = resolve_login_spec(
        &manifest,
        "https://music.example.com/login",
        &config,
        WebviewThemeColors::default(),
    )
    .unwrap();

    assert_eq!(spec.allowed_keys.len(), 1);
    assert_eq!(spec.allowed_keys[0].key, "session");
    assert_eq!(spec.allowed_keys[0].justification, "Session cookie");
    assert!(spec.auto_complete_on_keys);
}

#[test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
fn test_resolve_login_spec_rejects_undeclared_key() {
    let manifest = sample_manifest(vec![sample_permission(
        WebviewStorageKind::WebviewStorageCookie,
        "https://music.example.com",
        "session",
        None,
        None,
        "Session cookie",
    )]);
    let config = WebviewLoginConfig {
        keys: vec![WebviewKeySelector {
            storage: WebviewStorageKind::WebviewStorageCookie as i32,
            origin: "https://music.example.com".to_string(),
            key: "secret_other".to_string(),
            database: None,
            store: None,
        }],
        ..Default::default()
    };

    let result = resolve_login_spec(
        &manifest,
        "https://music.example.com/login",
        &config,
        WebviewThemeColors::default(),
    );

    assert!(matches!(
        result,
        Err(OauthError::UndeclaredWebviewKey { .. })
    ));
}

#[test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
fn test_filter_captured_keys_drops_undeclared_and_wrong_origin() {
    let rules = validate_manifest_webview_keys(&[
        sample_permission(
            WebviewStorageKind::WebviewStorageCookie,
            "https://music.example.com",
            "session",
            None,
            None,
            "Auth",
        ),
        sample_permission(
            WebviewStorageKind::WebviewStorageIndexedDb,
            "https://music.example.com",
            "oauth",
            Some("auth_db"),
            Some("tokens"),
            "OAuth token",
        ),
    ])
    .unwrap();
    let captured = vec![
        CapturedKeyRecord {
            storage: WebviewStorageType::Cookie,
            origin: "https://music.example.com/home".to_string(),
            key: "session".to_string(),
            database: None,
            store: None,
            value: "old".to_string(),
        },
        CapturedKeyRecord {
            storage: WebviewStorageType::Cookie,
            origin: "https://music.example.com".to_string(),
            key: "session".to_string(),
            database: None,
            store: None,
            value: "new".to_string(),
        },
        CapturedKeyRecord {
            storage: WebviewStorageType::Cookie,
            origin: "https://music.example.com".to_string(),
            key: "undeclared".to_string(),
            database: None,
            store: None,
            value: "secret".to_string(),
        },
        CapturedKeyRecord {
            storage: WebviewStorageType::Cookie,
            origin: "https://evil.example.com".to_string(),
            key: "session".to_string(),
            database: None,
            store: None,
            value: "spoofed".to_string(),
        },
        CapturedKeyRecord {
            storage: WebviewStorageType::IndexedDb,
            origin: "https://music.example.com".to_string(),
            key: "oauth".to_string(),
            database: Some("auth_db".to_string()),
            store: Some("tokens".to_string()),
            value: "{\"access\":\"ok\"}".to_string(),
        },
    ];

    let filtered = filter_captured_keys(&rules, captured);

    assert_eq!(filtered.len(), 2);
    assert_eq!(filtered[0].key, "session");
    assert_eq!(filtered[0].value, "new");
    assert_eq!(filtered[0].origin, "https://music.example.com");
    assert_eq!(filtered[1].key, "oauth");
    assert_eq!(filtered[1].database.as_deref(), Some("auth_db"));
}
