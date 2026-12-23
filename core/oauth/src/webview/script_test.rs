use std::collections::HashSet;

use tracing_test::traced_test;

use crate::webview::{
    models::{WebviewKeyRule, WebviewStorageType},
    script::{build_storage_capture_script, parse_cookie_header},
};

#[test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
fn test_build_storage_capture_script_returns_none_for_unmatched_origin() {
    let rules = vec![WebviewKeyRule {
        storage: WebviewStorageType::LocalStorage,
        origin: "https://music.example.com".to_string(),
        key: "auth_token".to_string(),
        database: None,
        store: None,
        justification: "Auth".to_string(),
    }];

    let script = build_storage_capture_script(
        "https://other.example.com",
        &rules,
        "req-1",
        "window.ipc.postMessage(payload)",
    );

    assert!(script.is_none());
}

#[test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
fn test_build_storage_capture_script_targets_only_declared_keys() {
    let rules = vec![
        WebviewKeyRule {
            storage: WebviewStorageType::Cookie,
            origin: "https://music.example.com".to_string(),
            key: "cookie_secret".to_string(),
            database: None,
            store: None,
            justification: "Cookie auth".to_string(),
        },
        WebviewKeyRule {
            storage: WebviewStorageType::LocalStorage,
            origin: "https://music.example.com".to_string(),
            key: "ls_token".to_string(),
            database: None,
            store: None,
            justification: "Local token".to_string(),
        },
        WebviewKeyRule {
            storage: WebviewStorageType::IndexedDb,
            origin: "https://music.example.com".to_string(),
            key: "idb_key".to_string(),
            database: Some("auth_db".to_string()),
            store: Some("sessions".to_string()),
            justification: "IDB token".to_string(),
        },
    ];

    let script = build_storage_capture_script(
        "https://music.example.com",
        &rules,
        "req-2",
        "window.ipc.postMessage(payload)",
    )
    .unwrap();

    assert!(script.contains("ls_token"));
    assert!(script.contains("auth_db"));
    assert!(script.contains("sessions"));
    assert!(script.contains("idb_key"));
    assert!(!script.contains("cookie_secret"));
    assert!(!script.contains("getAll"));
    assert!(script.contains("window.location.origin !== expectedOrigin"));
    assert!(script.contains("req.transaction.abort()"));
}

#[test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
fn test_parse_cookie_header_keeps_exact_allowed_names_and_preserves_equals() {
    let allowed: HashSet<&str> = ["session", "jwt"].into_iter().collect();
    let header = "session=abc=def==; session_extra=nope; jwt=tok123; tracking=ignored; empty=";

    let parsed = parse_cookie_header(header, &allowed);

    assert_eq!(parsed.len(), 2);
    assert_eq!(parsed.get("session").map(String::as_str), Some("abc=def=="));
    assert_eq!(parsed.get("jwt").map(String::as_str), Some("tok123"));
    assert!(!parsed.contains_key("session_extra"));
    assert!(!parsed.contains_key("tracking"));
}
