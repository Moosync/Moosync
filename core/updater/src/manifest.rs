use std::collections::HashMap;

use reqwest::{Client, StatusCode};
use semver::Version;
use serde::{Deserialize, Serialize};
use url::Url;

use crate::{
    errors::UpdaterError,
    models::{UpdateInfo, UpdaterConfig},
    verify::verify_manifest_signature,
};

pub const MANIFEST_ASSET_NAME: &str = "latest.json";
pub const SIGNATURE_ASSET_NAME: &str = "latest.json.asc";
const RELEASE_TAG_BASE_URL: &str = "https://github.com/Moosync/Moosync/releases/tag/Moosync-v";

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ReleaseManifest {
    pub version: String,
    #[serde(default)]
    pub notes: String,
    #[serde(default)]
    pub pub_date: String,
    #[serde(default)]
    pub prerelease: bool,
    pub platforms: HashMap<String, PlatformRelease>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct PlatformRelease {
    pub url: String,
    pub sha256: String,
    #[serde(default)]
    pub size: Option<u64>,
}

#[derive(Debug, Deserialize)]
struct GithubRelease {
    draft: bool,
    #[serde(default)]
    prerelease: bool,
    #[serde(default)]
    body: Option<String>,
    #[serde(default)]
    html_url: Option<String>,
    #[serde(default)]
    assets: Vec<GithubReleaseAsset>,
}

#[derive(Debug, Deserialize)]
struct GithubReleaseAsset {
    name: String,
    browser_download_url: String,
}

#[tracing::instrument(level = "debug", skip_all)]
pub fn parse_semver(raw: &str) -> Result<Version, UpdaterError> {
    let trimmed = raw.trim();
    let normalized = trimmed.strip_prefix('v').unwrap_or(trimmed);
    Version::parse(normalized).map_err(|err| UpdaterError::InvalidVersion(format!("{raw}: {err}")))
}

#[tracing::instrument(level = "debug", skip_all)]
pub fn validate_asset_url(raw_url: &str, config: &UpdaterConfig) -> Result<Url, UpdaterError> {
    let parsed = Url::parse(raw_url)
        .map_err(|err| UpdaterError::InvalidAssetUrl(format!("{raw_url}: {err}")))?;

    if config.require_https && parsed.scheme() != "https" {
        return Err(UpdaterError::InvalidAssetUrl(format!(
            "HTTPS is required for update URL: {raw_url}"
        )));
    }
    if !config.require_https && parsed.scheme() != "https" && parsed.scheme() != "http" {
        return Err(UpdaterError::InvalidAssetUrl(format!(
            "Unsupported scheme for update URL: {raw_url}"
        )));
    }

    if !config.allowed_hosts.is_empty() {
        let host = parsed.host_str().unwrap_or_default().to_ascii_lowercase();
        let allowed = config
            .allowed_hosts
            .iter()
            .any(|candidate| candidate.to_ascii_lowercase() == host);
        if !allowed {
            return Err(UpdaterError::InvalidAssetUrl(format!(
                "Host '{host}' is not in the trusted download allowlist"
            )));
        }
    }

    Ok(parsed)
}

#[tracing::instrument(level = "debug", skip_all)]
async fn fetch_bytes(
    client: &Client,
    url: &str,
    user_agent: &str,
    is_signature: bool,
) -> Result<Vec<u8>, UpdaterError> {
    let response = client
        .get(url)
        .header("User-Agent", user_agent)
        .send()
        .await
        .map_err(|err| {
            tracing::error!("HTTP request failed for {}: {:?}", url, err);
            UpdaterError::Network(err.to_string())
        })?;

    let status = response.status();
    if status == StatusCode::TOO_MANY_REQUESTS || status == StatusCode::FORBIDDEN {
        return Err(UpdaterError::RateLimited);
    }
    if is_signature && status == StatusCode::NOT_FOUND {
        return Err(UpdaterError::MissingSignature);
    }
    if !status.is_success() {
        return Err(UpdaterError::Network(format!(
            "Unexpected HTTP status {status} fetching {url}"
        )));
    }

    response
        .bytes()
        .await
        .map(|bytes| bytes.to_vec())
        .map_err(|err| {
            tracing::error!("Failed reading response body from {}: {:?}", url, err);
            UpdaterError::Network(err.to_string())
        })
}

#[tracing::instrument(level = "debug", skip_all)]
pub async fn fetch_verified_manifest(
    client: &Client,
    manifest_url: &str,
    signature_url: &str,
    current_version: &str,
    config: &UpdaterConfig,
) -> Result<ReleaseManifest, UpdaterError> {
    let user_agent = format!("Moosync/{current_version}");
    let manifest_bytes = fetch_bytes(client, manifest_url, &user_agent, false).await?;
    let signature_bytes = fetch_bytes(client, signature_url, &user_agent, true).await?;

    let fingerprint = verify_manifest_signature(
        &manifest_bytes,
        &signature_bytes,
        &config.trusted_public_keys,
    )?;
    tracing::debug!("Verified release manifest signature with key {fingerprint}");

    serde_json::from_slice::<ReleaseManifest>(&manifest_bytes).map_err(|err| {
        tracing::error!("Failed to parse verified release manifest: {:?}", err);
        UpdaterError::ManifestParse(err.to_string())
    })
}

#[tracing::instrument(level = "debug", skip_all)]
fn find_release_manifest_assets(release: &GithubRelease) -> Option<(&str, &str)> {
    let manifest_asset = release
        .assets
        .iter()
        .find(|asset| asset.name == MANIFEST_ASSET_NAME)?;
    let signature_asset = release
        .assets
        .iter()
        .find(|asset| asset.name == SIGNATURE_ASSET_NAME)?;
    Some((
        manifest_asset.browser_download_url.as_str(),
        signature_asset.browser_download_url.as_str(),
    ))
}

#[tracing::instrument(level = "debug", skip_all)]
async fn fetch_latest_prerelease_candidate(
    client: &Client,
    current_version: &str,
    config: &UpdaterConfig,
) -> Result<Option<(ReleaseManifest, Option<String>)>, UpdaterError> {
    let user_agent = format!("Moosync/{current_version}");
    let response = client
        .get(&config.releases_api_url)
        .header("User-Agent", &user_agent)
        .header("Accept", "application/vnd.github+json")
        .send()
        .await
        .map_err(|err| {
            tracing::error!("GitHub releases API request failed: {:?}", err);
            UpdaterError::Network(err.to_string())
        })?;

    let status = response.status();
    if status == StatusCode::TOO_MANY_REQUESTS || status == StatusCode::FORBIDDEN {
        return Err(UpdaterError::RateLimited);
    }
    if !status.is_success() {
        return Err(UpdaterError::Network(format!(
            "Unexpected HTTP status {status} from releases API"
        )));
    }

    let releases = response.json::<Vec<GithubRelease>>().await.map_err(|err| {
        tracing::error!("Failed to parse GitHub releases API JSON: {:?}", err);
        UpdaterError::ManifestParse(err.to_string())
    })?;

    for release in releases {
        if !release.draft
            && let Some((manifest_url, signature_url)) = find_release_manifest_assets(&release)
        {
            let mut manifest = fetch_verified_manifest(
                client,
                manifest_url,
                signature_url,
                current_version,
                config,
            )
            .await?;
            if release.prerelease {
                manifest.prerelease = true;
            }
            if manifest.notes.trim().is_empty()
                && let Some(body) = release.body
            {
                manifest.notes = body;
            }
            return Ok(Some((manifest, release.html_url)));
        }
    }

    Ok(None)
}

#[tracing::instrument(level = "debug", skip_all)]
fn pick_newer_candidate(
    current: Option<(Version, ReleaseManifest, Option<String>)>,
    candidate: (ReleaseManifest, Option<String>),
    include_prereleases: bool,
) -> Result<Option<(Version, ReleaseManifest, Option<String>)>, UpdaterError> {
    let (manifest, release_url) = candidate;
    let version = parse_semver(&manifest.version)?;
    let is_prerelease = manifest.prerelease || !version.pre.is_empty();
    if !include_prereleases && is_prerelease {
        return Ok(current);
    }

    let should_replace = current
        .as_ref()
        .is_none_or(|(best_version, _, _)| version > *best_version);
    if should_replace {
        return Ok(Some((version, manifest, release_url)));
    }
    Ok(current)
}

#[tracing::instrument(level = "debug", skip_all)]
fn validate_sha256_format(raw: &str) -> Result<String, UpdaterError> {
    let normalized = raw.trim().to_ascii_lowercase();
    if normalized.len() != 64 || !normalized.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return Err(UpdaterError::ManifestParse(format!(
            "Invalid SHA-256 digest format in manifest: {raw}"
        )));
    }
    Ok(normalized)
}

#[tracing::instrument(level = "debug", skip_all)]
fn build_update_info(
    current_version: &str,
    platform_key: &str,
    remote_version: &Version,
    manifest: ReleaseManifest,
    html_url: Option<String>,
    config: &UpdaterConfig,
) -> Result<UpdateInfo, UpdaterError> {
    let asset = manifest
        .platforms
        .get(platform_key)
        .ok_or_else(|| UpdaterError::PlatformAssetMissing(platform_key.to_string()))?;

    validate_asset_url(&asset.url, config)?;
    let sha256 = validate_sha256_format(&asset.sha256)?;
    let release_url =
        html_url.unwrap_or_else(|| format!("{RELEASE_TAG_BASE_URL}{}", manifest.version));
    let is_prerelease = manifest.prerelease || !remote_version.pre.is_empty();

    Ok(UpdateInfo {
        version: manifest.version,
        current_version: current_version.to_string(),
        notes: manifest.notes,
        pub_date: manifest.pub_date,
        release_url,
        is_prerelease,
        download_url: asset.url.clone(),
        sha256,
        size: asset.size,
    })
}

#[tracing::instrument(level = "debug", skip_all)]
pub async fn check_for_release(
    client: &Client,
    current_version: &str,
    platform_key: &str,
    include_prereleases: bool,
    config: &UpdaterConfig,
) -> Result<Option<UpdateInfo>, UpdaterError> {
    let current_semver = parse_semver(current_version)?;
    let mut best_candidate = None;

    let stable_result = fetch_verified_manifest(
        client,
        &config.stable_manifest_url,
        &config.stable_signature_url,
        current_version,
        config,
    )
    .await;

    let stable_error = match stable_result {
        Ok(manifest) => {
            best_candidate =
                pick_newer_candidate(best_candidate, (manifest, None), include_prereleases)?;
            None
        }
        Err(err) => {
            tracing::error!("Failed to fetch stable release manifest: {:?}", err);
            Some(err)
        }
    };

    if include_prereleases {
        match fetch_latest_prerelease_candidate(client, current_version, config).await {
            Ok(Some(candidate)) => {
                best_candidate = pick_newer_candidate(best_candidate, candidate, true)?;
            }
            Ok(None) => {
                tracing::debug!("No pre-release manifest candidate found in releases API");
            }
            Err(UpdaterError::RateLimited) if best_candidate.is_some() => {
                tracing::warn!(
                    "GitHub API rate limit hit checking pre-releases; falling back to stable manifest"
                );
            }
            Err(err) if best_candidate.is_none() => return Err(err),
            Err(err) => {
                tracing::error!(
                    "Pre-release check failed; keeping verified stable candidate: {:?}",
                    err
                );
            }
        }
    }

    let Some((remote_semver, manifest, html_url)) = best_candidate else {
        if let Some(err) = stable_error {
            return Err(err);
        }
        return Ok(None);
    };

    if remote_semver <= current_semver {
        return Ok(None);
    }

    let info = build_update_info(
        current_version,
        platform_key,
        &remote_semver,
        manifest,
        html_url,
        config,
    )?;
    Ok(Some(info))
}
