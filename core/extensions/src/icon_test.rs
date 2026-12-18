use std::{
    fs,
    sync::{
        Arc, Mutex,
        atomic::{AtomicUsize, Ordering},
    },
    time::Duration,
};

use extensions_proto::moosync::types::ExtensionManifest;
use rstest::rstest;
use tempdir::TempDir;
use tracing_test::traced_test;
use types::subscription::SubscriberList;
use wiremock::{Mock, MockServer, ResponseTemplate, matchers::method};

use super::icon::{
    ExtensionIconResolver, is_remote_url, normalize_manifest_icon, persist_inspected_icon,
    resolve_local_icon_in_dir, resolve_remote_icon_url,
};

const PNG_1X1: &[u8] = &[
    0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a, 0x00, 0x00, 0x00, 0x0d, 0x49, 0x48, 0x44, 0x52,
    0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x06, 0x00, 0x00, 0x00, 0x1f, 0x15, 0xc4,
    0x89, 0x00, 0x00, 0x00, 0x0a, 0x49, 0x44, 0x41, 0x54, 0x78, 0x9c, 0x63, 0x00, 0x01, 0x00, 0x00,
    0x05, 0x00, 0x01, 0x0d, 0x0a, 0x2d, 0xb4, 0x00, 0x00, 0x00, 0x00, 0x49, 0x45, 0x4e, 0x44, 0xae,
    0x42, 0x60, 0x82,
];

#[rstest]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
fn test_is_remote_url_and_resolve_remote_icon_url() {
    assert!(is_remote_url("http://example.com/icon.png"));
    assert!(is_remote_url("https://example.com/icon.png"));
    assert!(!is_remote_url("assets/icon.png"));

    let registry_url = "https://example.com/releases/latest/download/manifest.pb";
    let base_url = "https://example.com/releases/latest/download/";

    assert_eq!(
        resolve_remote_icon_url(registry_url, base_url, "icons/demo.png"),
        "https://example.com/releases/latest/download/icons/demo.png"
    );
    assert_eq!(
        resolve_remote_icon_url(registry_url, base_url, "../../secret.png"),
        ""
    );
    assert_eq!(
        resolve_remote_icon_url(
            registry_url,
            base_url,
            "https://example.com/releases/v1/demo.png"
        ),
        "https://example.com/releases/v1/demo.png"
    );
    assert_eq!(
        resolve_remote_icon_url(registry_url, base_url, "https://evil.example/demo.png"),
        ""
    );
}

#[rstest]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
fn test_resolve_local_icon_and_normalize_manifest_icon() {
    let temp = TempDir::new("icon_local_test").unwrap();
    let ext_dir = temp.path().join("ext");
    let assets_dir = ext_dir.join("assets");
    fs::create_dir_all(&assets_dir).unwrap();
    let icon_path = assets_dir.join("icon.png");
    fs::write(&icon_path, PNG_1X1).unwrap();
    let outside_icon = temp.path().join("outside.png");
    fs::write(&outside_icon, PNG_1X1).unwrap();

    let resolved_rel = resolve_local_icon_in_dir(&ext_dir, "assets/icon.png");
    let resolved_traversal = resolve_local_icon_in_dir(&ext_dir, "../outside.png");
    let mut remote_manifest = ExtensionManifest {
        icon: "https://example.com/icon.png".to_string(),
        ..Default::default()
    };
    let mut local_manifest = ExtensionManifest {
        icon: "assets/icon.png".to_string(),
        ..Default::default()
    };
    normalize_manifest_icon(&mut remote_manifest, &ext_dir);
    normalize_manifest_icon(&mut local_manifest, &ext_dir);

    assert_eq!(resolved_rel.unwrap(), fs::canonicalize(&icon_path).unwrap());
    assert!(resolved_traversal.is_none());
    assert_eq!(remote_manifest.icon, "https://example.com/icon.png");
    assert_eq!(
        local_manifest.icon,
        fs::canonicalize(&icon_path).unwrap().to_string_lossy()
    );
}

#[rstest]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
fn test_persist_inspected_icon_copies_file_and_blocks_traversal() {
    let temp = TempDir::new("icon_persist_test").unwrap();
    let inspect_dir = temp.path().join("inspect");
    let tmp_dir = temp.path().join("tmp");
    fs::create_dir_all(&inspect_dir).unwrap();
    fs::create_dir_all(&tmp_dir).unwrap();
    fs::write(inspect_dir.join("icon.png"), PNG_1X1).unwrap();
    fs::write(temp.path().join("outside.png"), PNG_1X1).unwrap();

    let persisted = persist_inspected_icon(&inspect_dir, &tmp_dir, "app.test.demo", "icon.png");
    let rejected =
        persist_inspected_icon(&inspect_dir, &tmp_dir, "app.test.evil", "../outside.png");

    let persisted_path = persisted.expect("expected persisted icon path");
    assert!(persisted_path.starts_with(tmp_dir.to_string_lossy().as_ref()));
    assert_eq!(fs::read(&persisted_path).unwrap(), PNG_1X1);
    assert!(rejected.is_none());
}

#[rstest]
#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_icon_resolver_local_and_traversal_guards() {
    let temp = TempDir::new("icon_resolver_local").unwrap();
    let ext_dir = temp.path().join("ext");
    let cache_dir = temp.path().join("cache");
    fs::create_dir_all(&ext_dir).unwrap();
    fs::create_dir_all(&cache_dir).unwrap();
    let manifest_icon = ext_dir.join("manifest_icon.png");
    let outside_icon = temp.path().join("outside.png");
    fs::write(&manifest_icon, PNG_1X1).unwrap();
    fs::write(&outside_icon, PNG_1X1).unwrap();
    let resolver = ExtensionIconResolver::new(cache_dir, SubscriberList::new());

    let from_abs = resolver.resolve(
        "app.test.local",
        Some(&ext_dir),
        Some(manifest_icon.to_str().unwrap()),
    );
    let from_rel = resolver.resolve("app.test.local", Some(&ext_dir), Some("manifest_icon.png"));
    let from_traversal = resolver.resolve("app.test.local", Some(&ext_dir), Some("../outside.png"));
    let from_missing = resolver.resolve("app.test.local", Some(&ext_dir), Some("missing.png"));
    let empty_icon = resolver.resolve("app.test.empty", Some(&ext_dir), None);

    assert_eq!(from_abs.unwrap(), fs::canonicalize(&manifest_icon).unwrap());
    assert_eq!(from_rel.unwrap(), fs::canonicalize(&manifest_icon).unwrap());
    assert!(from_traversal.is_none());
    assert!(from_missing.is_none());
    assert!(empty_icon.is_none());
}

#[rstest]
#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_icon_resolver_deduplicates_remote_fetch_and_emits_loaded() {
    let temp = TempDir::new("icon_resolver_remote").unwrap();
    let cache_dir = temp.path().join("cache");
    fs::create_dir_all(&cache_dir).unwrap();
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .respond_with(
            ResponseTemplate::new(200)
                .insert_header("content-type", "image/png")
                .set_delay(Duration::from_millis(50))
                .set_body_bytes(PNG_1X1.to_vec()),
        )
        .expect(1)
        .mount(&server)
        .await;
    let url = format!("{}/shared.png", server.uri());
    let loaded_packages = Arc::new(Mutex::new(Vec::new()));
    let loaded_packages_clone = Arc::clone(&loaded_packages);
    let on_loaded = SubscriberList::new();
    let _handle = on_loaded.listen(move |pkg| {
        loaded_packages_clone.lock().unwrap().push(pkg);
    });
    let resolver = ExtensionIconResolver::new(cache_dir, on_loaded);

    let first = resolver.resolve("app.test.one", None, Some(&url));
    let second = resolver.resolve("app.test.two", None, Some(&url));
    for _ in 0..50 {
        if loaded_packages.lock().unwrap().len() == 2 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    let cached = resolver.resolve("app.test.one", None, Some(&url));

    assert!(first.is_none());
    assert!(second.is_none());
    let mut pkgs = loaded_packages.lock().unwrap().clone();
    pkgs.sort();
    assert_eq!(pkgs, vec!["app.test.one", "app.test.two"]);
    let cached_path = cached.expect("expected cached remote icon path");
    assert!(cached_path.exists());
    assert_eq!(
        cached_path.extension().and_then(|e| e.to_str()),
        Some("webp")
    );
}

#[rstest]
#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_icon_resolver_caches_failed_url_until_cleared() {
    let temp = TempDir::new("icon_resolver_404").unwrap();
    let cache_dir = temp.path().join("cache");
    fs::create_dir_all(&cache_dir).unwrap();
    let server = MockServer::start().await;
    let request_count = Arc::new(AtomicUsize::new(0));
    let count_clone = Arc::clone(&request_count);
    Mock::given(method("GET"))
        .respond_with(move |_: &wiremock::Request| {
            count_clone.fetch_add(1, Ordering::SeqCst);
            ResponseTemplate::new(404)
        })
        .mount(&server)
        .await;
    let url = format!("{}/missing.png", server.uri());
    let resolver = ExtensionIconResolver::new(cache_dir, SubscriberList::new());

    assert!(
        resolver
            .resolve("app.test.missing", None, Some(&url))
            .is_none()
    );
    for _ in 0..50 {
        if request_count.load(Ordering::SeqCst) >= 1 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    tokio::time::sleep(Duration::from_millis(30)).await;
    assert!(
        resolver
            .resolve("app.test.missing", None, Some(&url))
            .is_none()
    );
    tokio::time::sleep(Duration::from_millis(30)).await;
    assert_eq!(request_count.load(Ordering::SeqCst), 1);

    resolver.clear_failed_urls();
    assert!(
        resolver
            .resolve("app.test.missing", None, Some(&url))
            .is_none()
    );
    for _ in 0..50 {
        if request_count.load(Ordering::SeqCst) >= 2 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert_eq!(request_count.load(Ordering::SeqCst), 2);
}
