use std::collections::HashMap;

use base64::{Engine, engine::general_purpose::STANDARD};
use extensions_proto::moosync::types::{
    WidevineConfig, WidevineJsonLicense, widevine_config::ServerCertificate,
};
use reqwest::Client;
use wiremock::{
    Mock, MockServer, ResponseTemplate,
    matchers::{body_bytes, header, method, path},
};

use super::license::{license_host, request_license, resolve_server_certificate};

#[test]
#[tracing::instrument(level = "debug", skip_all)]
fn test_license_host_lowercases_domain() {
    let host = license_host("https://Play.iTunes.Apple.COM/WebObjects/MZPlay.woa");

    assert_eq!(host.as_deref(), Some("play.itunes.apple.com"));
}

#[tokio::test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_request_license_raw_binary_roundtrip() {
    let server = MockServer::start().await;
    let challenge = vec![1u8, 2, 3, 4];
    let license_bytes = vec![9u8, 8, 7, 6];
    Mock::given(method("POST"))
        .and(path("/license"))
        .and(header("x-test", "ok"))
        .and(body_bytes(challenge.clone()))
        .respond_with(ResponseTemplate::new(200).set_body_bytes(license_bytes.clone()))
        .mount(&server)
        .await;
    let mut headers = HashMap::new();
    headers.insert("x-test".to_string(), "ok".to_string());
    let config = WidevineConfig {
        license_url: format!("{}/license", server.uri()),
        license_headers: headers,
        pssh: None,
        server_certificate: None,
        json_license: None,
    };

    let result = request_license(&Client::new(), &config, &challenge).await;

    assert_eq!(result.unwrap(), license_bytes);
}

#[tokio::test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_request_license_json_wraps_and_extracts_nested_path() {
    let server = MockServer::start().await;
    let challenge = b"raw-challenge";
    let expected_license = b"raw-license-bytes";
    Mock::given(method("POST"))
        .and(path("/wv"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "data": { "lic": STANDARD.encode(expected_license) }
        })))
        .mount(&server)
        .await;
    let config = WidevineConfig {
        license_url: format!("{}/wv", server.uri()),
        license_headers: HashMap::new(),
        pssh: None,
        server_certificate: None,
        json_license: Some(WidevineJsonLicense {
            challenge_field: Some("payload".to_string()),
            extra_body: Some(r#"{"adamId":"123"}"#.to_string()),
            license_path: Some("data.lic".to_string()),
        }),
    };

    let result = request_license(&Client::new(), &config, challenge).await;

    assert_eq!(result.unwrap(), expected_license);
}

#[tokio::test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_request_license_http_error_returns_rejected() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/wv"))
        .respond_with(ResponseTemplate::new(403))
        .mount(&server)
        .await;
    let config = WidevineConfig {
        license_url: format!("{}/wv", server.uri()),
        license_headers: HashMap::new(),
        pssh: None,
        server_certificate: None,
        json_license: None,
    };

    let result = request_license(&Client::new(), &config, b"challenge").await;

    assert!(result.is_err());
}

#[tokio::test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_resolve_server_certificate_from_url() {
    let server = MockServer::start().await;
    let cert_bytes = vec![0x30u8, 0x82, 0x01, 0x02];
    Mock::given(method("GET"))
        .and(path("/cert"))
        .respond_with(ResponseTemplate::new(200).set_body_bytes(cert_bytes.clone()))
        .mount(&server)
        .await;
    let config = WidevineConfig {
        license_url: "https://example.com".to_string(),
        license_headers: HashMap::new(),
        pssh: None,
        server_certificate: Some(ServerCertificate::ServerCertificateUrl(format!(
            "{}/cert",
            server.uri()
        ))),
        json_license: None,
    };

    let cert = resolve_server_certificate(&Client::new(), &config)
        .await
        .unwrap();

    assert_eq!(cert, Some(cert_bytes));
}
