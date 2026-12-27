use std::{
    fs,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};

use reqwest::Client;
use sha2::{Digest, Sha256};
use tempdir::TempDir;
use tracing_test::traced_test;
use wiremock::{
    Mock, MockServer, ResponseTemplate,
    matchers::{method, path},
};

use crate::{downloader::download_verified_artifact, errors::UpdaterError, models::UpdateInfo};

#[tracing::instrument(level = "debug", skip_all)]
fn make_info(url: String, sha256: String, size: Option<u64>) -> UpdateInfo {
    UpdateInfo {
        version: "12.1.0".to_string(),
        current_version: "12.0.0".to_string(),
        notes: "notes".to_string(),
        pub_date: "2026-12-28T00:00:00Z".to_string(),
        release_url: "https://github.com/Moosync/Moosync/releases/tag/Moosync-v12.1.0".to_string(),
        is_prerelease: false,
        download_url: url,
        sha256,
        size,
    }
}

#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_download_verified_artifact_success() {
    let temp = TempDir::new("updater_dl_ok").unwrap();
    let payload = b"moosync-binary-payload-123456";
    let expected_hash = hex::encode(Sha256::digest(payload));
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/Moosync.AppImage"))
        .respond_with(ResponseTemplate::new(200).set_body_bytes(payload.as_slice()))
        .mount(&server)
        .await;
    let info = make_info(
        format!("{}/Moosync.AppImage", server.uri()),
        expected_hash,
        Some(payload.len() as u64),
    );
    let cancel = Arc::new(AtomicBool::new(false));
    let mut progress_events = Vec::new();

    let result = download_verified_artifact(
        &Client::new(),
        &info,
        temp.path(),
        &cancel,
        |done, total| {
            progress_events.push((done, total));
        },
    )
    .await;

    let path = result.unwrap();
    assert!(path.exists());
    assert_eq!(fs::read(&path).unwrap(), payload);
    assert!(!path.with_extension("AppImage.part").exists());
    assert!(!progress_events.is_empty());
    assert_eq!(
        progress_events.last().copied(),
        Some((payload.len() as u64, Some(payload.len() as u64)))
    );
}

#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_download_verified_artifact_hash_mismatch_removes_part() {
    let temp = TempDir::new("updater_dl_hash").unwrap();
    let payload = b"corrupted-payload";
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/Moosync.AppImage"))
        .respond_with(ResponseTemplate::new(200).set_body_bytes(payload.as_slice()))
        .mount(&server)
        .await;
    let info = make_info(
        format!("{}/Moosync.AppImage", server.uri()),
        "0".repeat(64),
        None,
    );
    let cancel = Arc::new(AtomicBool::new(false));

    let result =
        download_verified_artifact(&Client::new(), &info, temp.path(), &cancel, |_, _| {}).await;

    assert!(matches!(result, Err(UpdaterError::HashMismatch { .. })));
    assert!(!temp.path().join("12.1.0/Moosync.AppImage.part").exists());
}

#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_download_verified_artifact_size_mismatch_removes_part() {
    let temp = TempDir::new("updater_dl_size").unwrap();
    let payload = b"short";
    let expected_hash = hex::encode(Sha256::digest(payload));
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/Moosync.AppImage"))
        .respond_with(ResponseTemplate::new(200).set_body_bytes(payload.as_slice()))
        .mount(&server)
        .await;
    let info = make_info(
        format!("{}/Moosync.AppImage", server.uri()),
        expected_hash,
        Some(999),
    );
    let cancel = Arc::new(AtomicBool::new(false));

    let result =
        download_verified_artifact(&Client::new(), &info, temp.path(), &cancel, |_, _| {}).await;

    assert!(matches!(result, Err(UpdaterError::SizeMismatch { .. })));
    assert!(!temp.path().join("12.1.0/Moosync.AppImage.part").exists());
}

#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_download_verified_artifact_cancelled_removes_part() {
    let temp = TempDir::new("updater_dl_cancel").unwrap();
    let payload = vec![7u8; 4096];
    let expected_hash = hex::encode(Sha256::digest(&payload));
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/Moosync.AppImage"))
        .respond_with(ResponseTemplate::new(200).set_body_bytes(payload))
        .mount(&server)
        .await;
    let info = make_info(
        format!("{}/Moosync.AppImage", server.uri()),
        expected_hash,
        None,
    );
    let cancel = Arc::new(AtomicBool::new(false));
    let cancel_in_cb = cancel.clone();

    let result =
        download_verified_artifact(&Client::new(), &info, temp.path(), &cancel, move |_, _| {
            cancel_in_cb.store(true, Ordering::Relaxed);
        })
        .await;

    assert!(matches!(result, Err(UpdaterError::Cancelled)));
    assert!(!temp.path().join("12.1.0/Moosync.AppImage.part").exists());
}

#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_download_verified_artifact_http_error() {
    let temp = TempDir::new("updater_dl_500").unwrap();
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/Moosync.AppImage"))
        .respond_with(ResponseTemplate::new(500))
        .mount(&server)
        .await;
    let info = make_info(
        format!("{}/Moosync.AppImage", server.uri()),
        "0".repeat(64),
        None,
    );
    let cancel = Arc::new(AtomicBool::new(false));

    let result =
        download_verified_artifact(&Client::new(), &info, temp.path(), &cancel, |_, _| {}).await;

    assert!(matches!(result, Err(UpdaterError::Network(_))));
}
