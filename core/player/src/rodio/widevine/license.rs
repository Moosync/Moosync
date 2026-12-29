use std::collections::HashMap;

use base64::{Engine, engine::general_purpose::STANDARD};
use extensions_proto::moosync::types::{
    WidevineConfig, WidevineJsonLicense, widevine_config::ServerCertificate,
};
use reqwest::{
    Client, Response,
    header::{CONTENT_TYPE, HeaderMap, HeaderName, HeaderValue},
};
use serde_json::{Map, Value};
use tracing::warn;
use url::Url;

use super::WidevineError;

const DEFAULT_CHALLENGE_FIELD: &str = "challenge";
const DEFAULT_LICENSE_PATH: &str = "license";

/// Extracts the lowercase host name from a URL for streaming-only memoization.
#[tracing::instrument(level = "trace", skip_all)]
pub(crate) fn license_host(license_url: &str) -> Option<String> {
    Url::parse(license_url)
        .ok()?
        .host_str()
        .map(|h| h.to_ascii_lowercase())
}

#[tracing::instrument(level = "trace", skip_all)]
fn build_headers(raw_headers: &HashMap<String, String>) -> HeaderMap {
    let mut map = HeaderMap::new();
    for (name, value) in raw_headers {
        match (
            HeaderName::from_bytes(name.as_bytes()),
            HeaderValue::from_str(value),
        ) {
            (Ok(k), Ok(v)) => {
                map.insert(k, v);
            }
            (Err(err), _) => warn!("Ignoring invalid Widevine header name '{name}': {err}"),
            (_, Err(err)) => warn!("Ignoring invalid Widevine header value for '{name}': {err}"),
        }
    }
    map
}

/// Fetches the optional Widevine server certificate referenced by `config`.
#[tracing::instrument(level = "debug", skip_all)]
pub(crate) async fn resolve_server_certificate(
    client: &Client,
    config: &WidevineConfig,
) -> Result<Option<Vec<u8>>, WidevineError> {
    let Some(ref cert) = config.server_certificate else {
        return Ok(None);
    };
    match cert {
        ServerCertificate::ServerCertificateBytes(bytes) => {
            if bytes.is_empty() {
                Ok(None)
            } else {
                Ok(Some(bytes.clone()))
            }
        }
        ServerCertificate::ServerCertificateUrl(url) => {
            let headers = build_headers(&config.license_headers);
            let resp = client
                .get(url)
                .headers(headers)
                .send()
                .await
                .map_err(|err| {
                    WidevineError::LicenseRequestFailed(format!(
                        "Server certificate fetch failed: {err}"
                    ))
                })?;
            if !resp.status().is_success() {
                return Err(WidevineError::LicenseRequestFailed(format!(
                    "Server certificate HTTP {}",
                    resp.status()
                )));
            }
            let bytes = resp.bytes().await.map_err(|err| {
                WidevineError::LicenseRequestFailed(format!(
                    "Server certificate read failed: {err}"
                ))
            })?;
            Ok(Some(bytes.to_vec()))
        }
    }
}

#[tracing::instrument(level = "trace", skip_all)]
fn extract_json_path<'a>(root: &'a Value, path: &str) -> Option<&'a str> {
    let mut current = root;
    for segment in path.split('.') {
        current = current.get(segment)?;
    }
    current.as_str()
}

#[tracing::instrument(level = "debug", skip_all)]
fn build_json_license_body(
    json_cfg: &WidevineJsonLicense,
    challenge: &[u8],
) -> Result<Vec<u8>, WidevineError> {
    let mut body_map = match json_cfg
        .extra_body
        .as_deref()
        .filter(|s| !s.trim().is_empty())
    {
        Some(extra_raw) => match serde_json::from_str::<Value>(extra_raw) {
            Ok(Value::Object(map)) => map,
            Ok(_) => {
                return Err(WidevineError::LicenseRequestFailed(
                    "json_license.extra_body must be a JSON object".to_string(),
                ));
            }
            Err(err) => {
                return Err(WidevineError::LicenseRequestFailed(format!(
                    "Invalid json_license.extra_body JSON: {err}"
                )));
            }
        },
        None => Map::new(),
    };
    let field = json_cfg
        .challenge_field
        .as_deref()
        .filter(|s| !s.is_empty())
        .unwrap_or(DEFAULT_CHALLENGE_FIELD);
    body_map.insert(field.to_string(), Value::String(STANDARD.encode(challenge)));
    serde_json::to_vec(&Value::Object(body_map)).map_err(|err| {
        WidevineError::LicenseRequestFailed(format!("Failed to serialize license JSON: {err}"))
    })
}

#[tracing::instrument(level = "debug", skip_all)]
async fn parse_json_license_response(
    resp: Response,
    json_cfg: &WidevineJsonLicense,
) -> Result<Vec<u8>, WidevineError> {
    let payload: Value = resp.json().await.map_err(|err| {
        WidevineError::LicenseRequestFailed(format!("Invalid license JSON response: {err}"))
    })?;
    let license_path = json_cfg
        .license_path
        .as_deref()
        .filter(|s| !s.is_empty())
        .unwrap_or(DEFAULT_LICENSE_PATH);
    let b64 = extract_json_path(&payload, license_path).ok_or_else(|| {
        WidevineError::LicenseRejected(format!(
            "License response missing string at '{license_path}'"
        ))
    })?;
    let cleaned: String = b64.chars().filter(|c| !c.is_ascii_whitespace()).collect();
    STANDARD.decode(cleaned).map_err(|err| {
        WidevineError::LicenseRejected(format!("Invalid base64 license payload: {err}"))
    })
}

#[tracing::instrument(level = "debug", skip_all)]
async fn post_license_request(
    client: &Client,
    url: &str,
    mut headers: HeaderMap,
    default_content_type: &'static str,
    body: Vec<u8>,
) -> Result<Response, WidevineError> {
    if !headers.contains_key(CONTENT_TYPE) {
        headers.insert(CONTENT_TYPE, HeaderValue::from_static(default_content_type));
    }
    let resp = client
        .post(url)
        .headers(headers)
        .body(body)
        .send()
        .await
        .map_err(|err| WidevineError::LicenseRequestFailed(format!("License HTTP error: {err}")))?;
    let status = resp.status();
    if !status.is_success() {
        return Err(WidevineError::LicenseRejected(format!(
            "License server returned HTTP {status}"
        )));
    }
    Ok(resp)
}

/// Exchanges a CDM license challenge with `config.license_url` using raw or
/// JSON framing.
#[tracing::instrument(level = "debug", skip_all)]
pub(crate) async fn request_license(
    client: &Client,
    config: &WidevineConfig,
    challenge: &[u8],
) -> Result<Vec<u8>, WidevineError> {
    let headers = build_headers(&config.license_headers);
    if let Some(ref json_cfg) = config.json_license {
        let body = build_json_license_body(json_cfg, challenge)?;
        let resp = post_license_request(
            client,
            &config.license_url,
            headers,
            "application/json",
            body,
        )
        .await?;
        return parse_json_license_response(resp, json_cfg).await;
    }

    let resp = post_license_request(
        client,
        &config.license_url,
        headers,
        "application/octet-stream",
        challenge.to_vec(),
    )
    .await?;
    resp.bytes()
        .await
        .map(|b| b.to_vec())
        .map_err(|err| WidevineError::LicenseRequestFailed(format!("License read error: {err}")))
}

/// Posts a signed Android `MediaDrm` provisioning request and returns the
/// provisioning response.
#[cfg(target_os = "android")]
#[tracing::instrument(level = "debug", skip_all)]
pub(crate) async fn post_provision_request(
    client: &Client,
    default_url: &str,
    signed_request: &[u8],
) -> Result<Vec<u8>, WidevineError> {
    let url = Url::parse_with_params(
        default_url,
        &[(
            "signedRequest",
            String::from_utf8_lossy(signed_request).as_ref(),
        )],
    )
    .map_err(|err| WidevineError::LicenseRequestFailed(format!("Invalid provision URL: {err}")))?;
    let resp = client.post(url).send().await.map_err(|err| {
        WidevineError::LicenseRequestFailed(format!("Provision POST failed: {err}"))
    })?;
    if !resp.status().is_success() {
        return Err(WidevineError::LicenseRejected(format!(
            "Provisioning server returned HTTP {}",
            resp.status()
        )));
    }
    resp.bytes().await.map(|b| b.to_vec()).map_err(|err| {
        WidevineError::LicenseRequestFailed(format!("Provision response read failed: {err}"))
    })
}
