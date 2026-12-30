use std::{
    net::IpAddr,
    time::{Duration, Instant},
};

use url::{Url, form_urlencoded};

use crate::{
    crypto::{Secret, secret_from_hex},
    error::LanSyncError,
    network::is_local_ip,
};

pub const PAIRING_TTL: Duration = Duration::from_secs(10 * 60);
pub const LINK_PREFIX: &str = "moosync://lan-sync/";

/// What the pairing QR code encodes. Scanning it with a phone camera opens
/// Moosync through the `moosync://` deep link; on desktop the same text can
/// be pasted into the "Pair with code" box.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PairingLink {
    pub host: IpAddr,
    pub port: u16,
    pub device_id: String,
    pub device_name: String,
    pub secret: Secret,
}

impl PairingLink {
    #[tracing::instrument(level = "debug", skip_all)]
    pub fn to_uri(&self) -> String {
        let query = form_urlencoded::Serializer::new(String::new())
            .append_pair("h", &self.host.to_string())
            .append_pair("p", &self.port.to_string())
            .append_pair("id", &self.device_id)
            .append_pair("n", &self.device_name)
            .append_pair("s", &hex::encode(self.secret))
            .finish();
        format!("{LINK_PREFIX}pair?{query}")
    }

    #[tracing::instrument(level = "debug", skip_all)]
    pub fn parse(uri: &str) -> Result<Self, LanSyncError> {
        let url =
            Url::parse(uri.trim()).map_err(|err| LanSyncError::InvalidLink(err.to_string()))?;
        if url.scheme() != "moosync" || url.host_str() != Some("lan-sync") || url.path() != "/pair"
        {
            return Err(LanSyncError::InvalidLink(
                "Not a Moosync pairing link".to_string(),
            ));
        }

        let mut host = None;
        let mut port = None;
        let mut device_id = None;
        let mut device_name = None;
        let mut secret = None;
        for (key, value) in url.query_pairs() {
            match key.as_ref() {
                "h" => host = value.parse::<IpAddr>().ok(),
                "p" => port = value.parse::<u16>().ok(),
                "id" => device_id = Some(value.into_owned()),
                "n" => device_name = Some(value.into_owned()),
                "s" => secret = secret_from_hex(&value).ok(),
                _ => {}
            }
        }

        let host = host.ok_or_else(|| LanSyncError::InvalidLink("Missing address".to_string()))?;
        if !is_local_ip(&host) {
            return Err(LanSyncError::NotLocal(host.to_string()));
        }
        Ok(Self {
            host,
            port: port.ok_or_else(|| LanSyncError::InvalidLink("Missing port".to_string()))?,
            device_id: device_id
                .filter(|id| !id.is_empty())
                .ok_or_else(|| LanSyncError::InvalidLink("Missing device id".to_string()))?,
            device_name: device_name.unwrap_or_else(|| "Moosync".to_string()),
            secret: secret
                .ok_or_else(|| LanSyncError::InvalidLink("Missing pairing secret".to_string()))?,
        })
    }

    #[tracing::instrument(level = "trace", skip_all)]
    pub fn is_pairing_link(uri: &str) -> bool { uri.trim().starts_with(LINK_PREFIX) }
}

/// An open invitation shown as a QR code. Any number of devices can pair with
/// it until it expires or the pairing screen is closed.
#[derive(Debug, Clone)]
pub struct PairingOffer {
    pub secret: Secret,
    pub expires_at: Instant,
}

impl PairingOffer {
    #[tracing::instrument(level = "trace", skip_all)]
    pub fn new(secret: Secret) -> Self {
        Self {
            secret,
            expires_at: Instant::now() + PAIRING_TTL,
        }
    }

    #[tracing::instrument(level = "trace", skip_all)]
    pub fn is_valid(&self) -> bool { Instant::now() < self.expires_at }
}
