use reqwest::Client;
use rstest::rstest;
use tracing_test::traced_test;
use wiremock::{
    Mock, MockServer, ResponseTemplate,
    matchers::{method, path},
};

use crate::{
    errors::UpdaterError,
    manifest::{check_for_release, parse_semver, validate_asset_url},
    models::UpdaterConfig,
    verify_test::{generate_gpg_keypair, sign_bytes_with_gpg},
};

const SAMPLE_SHA256: &str = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";

#[tracing::instrument(level = "debug", skip_all)]
fn build_test_config(base_url: &str, public_key: Vec<u8>) -> UpdaterConfig {
    UpdaterConfig {
        stable_manifest_url: format!("{base_url}/latest.json"),
        stable_signature_url: format!("{base_url}/latest.json.asc"),
        releases_api_url: format!("{base_url}/releases"),
        allowed_hosts: vec![],
        require_https: false,
        trusted_public_keys: vec![public_key],
    }
}

#[tracing::instrument(level = "debug", skip_all)]
fn manifest_json(version: &str, prerelease: bool, download_url: &str) -> Vec<u8> {
    serde_json::json!({
        "version": version,
        "notes": format!("Release notes for {version}"),
        "pub_date": "2026-12-28T00:00:00Z",
        "prerelease": prerelease,
        "platforms": {
            "linux-x86_64-appimage": {
                "url": download_url,
                "sha256": SAMPLE_SHA256,
                "size": 1024
            }
        }
    })
    .to_string()
    .into_bytes()
}

#[rstest]
#[case("12.0.0", true)]
#[case("v12.1.0-beta.1", true)]
#[case("not-a-version", false)]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
fn test_parse_semver(#[case] raw: &str, #[case] expected_ok: bool) {
    let result = parse_semver(raw);

    assert_eq!(result.is_ok(), expected_ok);
}

#[rstest]
#[case("https://github.com/Moosync/Moosync/releases/download/v1/a.exe", true)]
#[case(
    "https://objects.githubusercontent.com/github-production-release-asset/a.exe",
    true
)]
#[case("http://github.com/Moosync/Moosync/releases/download/v1/a.exe", false)]
#[case("https://evil.example.com/a.exe", false)]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
fn test_validate_asset_url_production(#[case] url: &str, #[case] expected_ok: bool) {
    let config = UpdaterConfig::production();

    let result = validate_asset_url(url, &config);

    assert_eq!(result.is_ok(), expected_ok);
}

#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_check_for_release_finds_newer_stable() {
    let Some((key_dir, public_key)) = generate_gpg_keypair("manifest1@moosync.app") else {
        return;
    };
    let server = MockServer::start().await;
    let payload = manifest_json("12.1.0", false, &format!("{}/app.AppImage", server.uri()));
    let signature = sign_bytes_with_gpg(&key_dir, &payload);
    Mock::given(method("GET"))
        .and(path("/latest.json"))
        .respond_with(ResponseTemplate::new(200).set_body_bytes(payload))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/latest.json.asc"))
        .respond_with(ResponseTemplate::new(200).set_body_bytes(signature))
        .mount(&server)
        .await;
    let config = build_test_config(&server.uri(), public_key);

    let result = check_for_release(
        &Client::new(),
        "12.0.0",
        "linux-x86_64-appimage",
        false,
        &config,
    )
    .await;

    let info = result.unwrap().unwrap();
    assert_eq!(info.version, "12.1.0");
    assert!(!info.is_prerelease);
    assert_eq!(info.size, Some(1024));
}

#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_check_for_release_up_to_date() {
    let Some((key_dir, public_key)) = generate_gpg_keypair("manifest2@moosync.app") else {
        return;
    };
    let server = MockServer::start().await;
    let payload = manifest_json("12.0.0", false, &format!("{}/app.AppImage", server.uri()));
    let signature = sign_bytes_with_gpg(&key_dir, &payload);
    Mock::given(method("GET"))
        .and(path("/latest.json"))
        .respond_with(ResponseTemplate::new(200).set_body_bytes(payload))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/latest.json.asc"))
        .respond_with(ResponseTemplate::new(200).set_body_bytes(signature))
        .mount(&server)
        .await;
    let config = build_test_config(&server.uri(), public_key);

    let result = check_for_release(
        &Client::new(),
        "12.0.0",
        "linux-x86_64-appimage",
        false,
        &config,
    )
    .await;

    assert!(result.unwrap().is_none());
}

#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_check_for_release_ignores_prerelease_when_disabled() {
    let Some((key_dir, public_key)) = generate_gpg_keypair("manifest3@moosync.app") else {
        return;
    };
    let server = MockServer::start().await;
    let payload = manifest_json(
        "12.1.0-beta.1",
        true,
        &format!("{}/app.AppImage", server.uri()),
    );
    let signature = sign_bytes_with_gpg(&key_dir, &payload);
    Mock::given(method("GET"))
        .and(path("/latest.json"))
        .respond_with(ResponseTemplate::new(200).set_body_bytes(payload))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/latest.json.asc"))
        .respond_with(ResponseTemplate::new(200).set_body_bytes(signature))
        .mount(&server)
        .await;
    let config = build_test_config(&server.uri(), public_key);

    let result = check_for_release(
        &Client::new(),
        "12.0.0",
        "linux-x86_64-appimage",
        false,
        &config,
    )
    .await;

    assert!(result.unwrap().is_none());
}

#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_check_for_release_picks_newer_prerelease_when_enabled() {
    let Some((key_dir, public_key)) = generate_gpg_keypair("manifest4@moosync.app") else {
        return;
    };
    let server = MockServer::start().await;
    let stable_payload = manifest_json(
        "12.0.1",
        false,
        &format!("{}/stable.AppImage", server.uri()),
    );
    let stable_sig = sign_bytes_with_gpg(&key_dir, &stable_payload);
    let beta_payload = manifest_json(
        "12.1.0-beta.2",
        true,
        &format!("{}/beta.AppImage", server.uri()),
    );
    let beta_sig = sign_bytes_with_gpg(&key_dir, &beta_payload);
    let releases_json = serde_json::json!([
        {
            "draft": false,
            "prerelease": true,
            "body": "Beta body",
            "html_url": "https://github.com/Moosync/Moosync/releases/tag/Moosync-v12.1.0-beta.2",
            "assets": [
                {
                    "name": "latest.json",
                    "browser_download_url": format!("{}/beta/latest.json", server.uri())
                },
                {
                    "name": "latest.json.asc",
                    "browser_download_url": format!("{}/beta/latest.json.asc", server.uri())
                }
            ]
        }
    ]);
    Mock::given(method("GET"))
        .and(path("/latest.json"))
        .respond_with(ResponseTemplate::new(200).set_body_bytes(stable_payload))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/latest.json.asc"))
        .respond_with(ResponseTemplate::new(200).set_body_bytes(stable_sig))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/releases"))
        .respond_with(ResponseTemplate::new(200).set_body_json(releases_json))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/beta/latest.json"))
        .respond_with(ResponseTemplate::new(200).set_body_bytes(beta_payload))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/beta/latest.json.asc"))
        .respond_with(ResponseTemplate::new(200).set_body_bytes(beta_sig))
        .mount(&server)
        .await;
    let config = build_test_config(&server.uri(), public_key);

    let result = check_for_release(
        &Client::new(),
        "12.0.0",
        "linux-x86_64-appimage",
        true,
        &config,
    )
    .await;

    let info = result.unwrap().unwrap();
    assert_eq!(info.version, "12.1.0-beta.2");
    assert!(info.is_prerelease);
}

#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_check_for_release_rate_limit_falls_back_to_stable() {
    let Some((key_dir, public_key)) = generate_gpg_keypair("manifest5@moosync.app") else {
        return;
    };
    let server = MockServer::start().await;
    let stable_payload = manifest_json(
        "12.0.2",
        false,
        &format!("{}/stable.AppImage", server.uri()),
    );
    let stable_sig = sign_bytes_with_gpg(&key_dir, &stable_payload);
    Mock::given(method("GET"))
        .and(path("/latest.json"))
        .respond_with(ResponseTemplate::new(200).set_body_bytes(stable_payload))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/latest.json.asc"))
        .respond_with(ResponseTemplate::new(200).set_body_bytes(stable_sig))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/releases"))
        .respond_with(ResponseTemplate::new(403))
        .mount(&server)
        .await;
    let config = build_test_config(&server.uri(), public_key);

    let result = check_for_release(
        &Client::new(),
        "12.0.0",
        "linux-x86_64-appimage",
        true,
        &config,
    )
    .await;

    let info = result.unwrap().unwrap();
    assert_eq!(info.version, "12.0.2");
}

#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_check_for_release_missing_signature_fails() {
    let Some((_key_dir, public_key)) = generate_gpg_keypair("manifest6@moosync.app") else {
        return;
    };
    let server = MockServer::start().await;
    let payload = manifest_json("12.1.0", false, &format!("{}/app.AppImage", server.uri()));
    Mock::given(method("GET"))
        .and(path("/latest.json"))
        .respond_with(ResponseTemplate::new(200).set_body_bytes(payload))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/latest.json.asc"))
        .respond_with(ResponseTemplate::new(404))
        .mount(&server)
        .await;
    let config = build_test_config(&server.uri(), public_key);

    let result = check_for_release(
        &Client::new(),
        "12.0.0",
        "linux-x86_64-appimage",
        false,
        &config,
    )
    .await;

    assert!(matches!(result, Err(UpdaterError::MissingSignature)));
}

#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_check_for_release_missing_platform_asset_fails() {
    let Some((key_dir, public_key)) = generate_gpg_keypair("manifest7@moosync.app") else {
        return;
    };
    let server = MockServer::start().await;
    let payload = manifest_json("12.1.0", false, &format!("{}/app.AppImage", server.uri()));
    let signature = sign_bytes_with_gpg(&key_dir, &payload);
    Mock::given(method("GET"))
        .and(path("/latest.json"))
        .respond_with(ResponseTemplate::new(200).set_body_bytes(payload))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/latest.json.asc"))
        .respond_with(ResponseTemplate::new(200).set_body_bytes(signature))
        .mount(&server)
        .await;
    let config = build_test_config(&server.uri(), public_key);

    let result =
        check_for_release(&Client::new(), "12.0.0", "darwin-aarch64", false, &config).await;

    assert!(matches!(result, Err(UpdaterError::PlatformAssetMissing(_))));
}
