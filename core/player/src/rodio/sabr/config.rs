use std::fmt::{Debug, Formatter, Result as FmtResult};

use base64::{
    Engine,
    engine::general_purpose::{STANDARD, URL_SAFE, URL_SAFE_NO_PAD},
};
use sabr::proto::{ClientInfo, FormatId};
use url::Url;

use super::SabrError;

pub const SABR_SCHEME: &str = "sabr://";

/// Returns `true` when `url` uses the internal `sabr://` scheme.
///
/// # Example
/// ```ignore
/// assert!(is_sabr_url("sabr://stream?url=https%3A%2F%2Fexample.com&itag=140&lmt=1&ustreamer_config=AQID"));
/// assert!(!is_sabr_url("https://example.com/audio.m4a"));
/// ```
#[tracing::instrument(level = "debug", skip_all)]
pub fn is_sabr_url(url: &str) -> bool { url.starts_with(SABR_SCHEME) }

/// Parsed parameters for a YouTube SABR audio stream.
///
/// # Example
/// ```text
/// sabr://stream?url=<encoded_url>&ustreamer_config=<base64>&itag=140&lmt=1700000000000000
/// ```
#[derive(Clone, PartialEq, Eq)]
pub struct SabrConfig {
    pub streaming_url: Url,
    pub ustreamer_config: Vec<u8>,
    pub format_id: FormatId,
    pub mime_type: Option<String>,
    pub po_token: Option<Vec<u8>>,
    pub client_name: Option<i32>,
    pub client_version: Option<String>,
    pub duration_ms: Option<i64>,
}

impl Debug for SabrConfig {
    fn fmt(&self, formatter: &mut Formatter<'_>) -> FmtResult {
        formatter
            .debug_struct("SabrConfig")
            .field("streaming_url", &self.streaming_url.as_str())
            .field("ustreamer_config", &"<redacted>")
            .field("format_id", &self.format_id)
            .field("mime_type", &self.mime_type)
            .field("po_token", &self.po_token.as_ref().map(|_| "<redacted>"))
            .field("client_name", &self.client_name)
            .field("client_version", &self.client_version)
            .field("duration_ms", &self.duration_ms)
            .finish()
    }
}

impl SabrConfig {
    /// Parses a `sabr://stream?...` URL into a validated [`SabrConfig`].
    ///
    /// # Example
    /// ```ignore
    /// let config = SabrConfig::parse(
    ///     "sabr://stream?url=https%3A%2F%2Fexample.com%2Fsabr&ustreamer_config=AQID&itag=140&lmt=100",
    /// )?;
    /// assert_eq!(config.format_id.itag, Some(140));
    /// ```
    #[tracing::instrument(level = "debug", skip_all)]
    pub fn parse(raw_url: &str) -> Result<Self, SabrError> {
        if !is_sabr_url(raw_url) {
            return Err(SabrError::InvalidUrl(
                "Expected sabr:// URL scheme".to_string(),
            ));
        }

        let parsed = Url::parse(raw_url).map_err(|err| SabrError::InvalidUrl(err.to_string()))?;
        let streaming_url = parse_streaming_url(&parsed)?;
        let ustreamer_config = decode_required_base64(&parsed, "ustreamer_config")?;
        let itag = parse_required_int::<i32>(&parsed, "itag")?;
        let last_modified = parse_required_int::<u64>(&parsed, "lmt")?;

        let xtags = query_param(&parsed, "xtags");
        let mime_type = query_param(&parsed, "mime");
        let po_token = decode_optional_base64(&parsed, "po_token")?;
        let client_name = parse_optional_int::<i32>(&parsed, "client_name")?;
        let client_version = query_param(&parsed, "client_version");
        let duration_ms = parse_optional_int::<i64>(&parsed, "duration_ms")?;

        Ok(Self {
            streaming_url,
            ustreamer_config,
            format_id: FormatId {
                itag: Some(itag),
                last_modified: Some(last_modified),
                xtags,
            },
            mime_type,
            po_token,
            client_name,
            client_version,
            duration_ms,
        })
    }

    /// Builds Innertube `ClientInfo` metadata when `client_name` or
    /// `client_version` is present.
    #[tracing::instrument(level = "debug", skip_all)]
    pub fn client_info(&self) -> Option<ClientInfo> {
        if self.client_name.is_none() && self.client_version.is_none() {
            return None;
        }
        Some(ClientInfo {
            client_name: self.client_name,
            client_version: self.client_version.clone(),
            ..Default::default()
        })
    }
}

#[tracing::instrument(level = "debug", skip_all)]
fn query_param(url: &Url, name: &str) -> Option<String> {
    url.query_pairs()
        .find(|(key, _)| key == name)
        .map(|(_, value)| value.into_owned())
        .filter(|value| !value.is_empty())
}

#[tracing::instrument(level = "debug", skip_all)]
fn parse_streaming_url(url: &Url) -> Result<Url, SabrError> {
    let raw_target = query_param(url, "url").ok_or(SabrError::MissingParameter("url"))?;
    let target = Url::parse(&raw_target).map_err(|err| SabrError::InvalidParameter {
        name: "url",
        reason: err.to_string(),
    })?;
    if target.scheme() != "http" && target.scheme() != "https" {
        return Err(SabrError::InvalidParameter {
            name: "url",
            reason: "Expected http:// or https://".to_string(),
        });
    }
    Ok(target)
}

#[tracing::instrument(level = "debug", skip_all)]
fn decode_base64_bytes(name: &'static str, raw: &str) -> Result<Vec<u8>, SabrError> {
    STANDARD
        .decode(raw)
        .or_else(|_| URL_SAFE.decode(raw))
        .or_else(|_| URL_SAFE_NO_PAD.decode(raw))
        .map_err(|err| SabrError::InvalidParameter {
            name,
            reason: err.to_string(),
        })
}

#[tracing::instrument(level = "debug", skip_all)]
fn decode_required_base64(url: &Url, name: &'static str) -> Result<Vec<u8>, SabrError> {
    let raw = query_param(url, name).ok_or(SabrError::MissingParameter(name))?;
    let decoded = decode_base64_bytes(name, &raw)?;
    if decoded.is_empty() {
        return Err(SabrError::InvalidParameter {
            name,
            reason: "Decoded value must not be empty".to_string(),
        });
    }
    Ok(decoded)
}

#[tracing::instrument(level = "debug", skip_all)]
fn decode_optional_base64(url: &Url, name: &'static str) -> Result<Option<Vec<u8>>, SabrError> {
    let Some(raw) = query_param(url, name) else {
        return Ok(None);
    };
    let decoded = decode_base64_bytes(name, &raw)?;
    Ok((!decoded.is_empty()).then_some(decoded))
}

#[tracing::instrument(level = "debug", skip_all)]
fn parse_required_int<T>(url: &Url, name: &'static str) -> Result<T, SabrError>
where
    T: std::str::FromStr,
    T::Err: std::fmt::Display,
{
    let raw = query_param(url, name).ok_or(SabrError::MissingParameter(name))?;
    raw.parse::<T>().map_err(|err| SabrError::InvalidParameter {
        name,
        reason: err.to_string(),
    })
}

#[tracing::instrument(level = "debug", skip_all)]
fn parse_optional_int<T>(url: &Url, name: &'static str) -> Result<Option<T>, SabrError>
where
    T: std::str::FromStr,
    T::Err: std::fmt::Display,
{
    let Some(raw) = query_param(url, name) else {
        return Ok(None);
    };
    raw.parse::<T>()
        .map(Some)
        .map_err(|err| SabrError::InvalidParameter {
            name,
            reason: err.to_string(),
        })
}
