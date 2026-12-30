//! Shared DNS-SD / Bonjour discovery types, TXT record encoding, and online
//! peer tracking.

use std::{collections::HashMap, net::IpAddr};

use crate::protocol::PROTOCOL_VERSION;

pub const SERVICE_TYPE: &str = "_moosync._tcp";
pub const SERVICE_TYPE_LOCAL: &str = "_moosync._tcp.local.";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TxtInfo {
    pub version: u32,
    pub device_id: String,
    pub seq: i64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DiscoveryEvent {
    Seen {
        peer_id: String,
        ip: IpAddr,
        port: u16,
        seq: i64,
    },
    Removed {
        peer_id: String,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OnlinePeer {
    pub address: IpAddr,
    pub port: u16,
    pub seq: i64,
}

/// Encodes `v=1`, `id=<device_id>`, and `seq=<seq>` as an RFC 6763 DNS-SD TXT
/// record (length-prefixed key=value strings).
#[tracing::instrument(level = "trace", skip_all)]
pub fn encode_txt(device_id: &str, seq: i64) -> Vec<u8> {
    let entries = [
        format!("v={PROTOCOL_VERSION}"),
        format!("id={device_id}"),
        format!("seq={seq}"),
    ];
    let mut out = Vec::with_capacity(entries.iter().map(|entry| entry.len() + 1).sum());
    for entry in entries {
        let bytes = entry.as_bytes();
        let len = bytes.len().min(255);
        out.push(len as u8);
        out.extend_from_slice(&bytes[..len]);
    }
    out
}

/// Parses an RFC 6763 DNS-SD TXT record. Returns `None` if malformed, wrong
/// protocol version, or missing a non-empty `id`.
#[tracing::instrument(level = "trace", skip_all)]
pub fn decode_txt(bytes: &[u8]) -> Option<TxtInfo> {
    let mut pos = 0usize;
    let mut version: Option<u32> = None;
    let mut device_id: Option<String> = None;
    let mut seq: i64 = 0;

    while pos < bytes.len() {
        let len = bytes[pos] as usize;
        pos += 1;
        if pos + len > bytes.len() {
            return None;
        }
        let item = std::str::from_utf8(&bytes[pos..pos + len]).ok()?;
        pos += len;
        if let Some((key, value)) = item.split_once('=') {
            match key {
                "v" => version = value.parse::<u32>().ok(),
                "id" => device_id = Some(value.to_string()),
                "seq" => {
                    if let Ok(parsed) = value.parse::<i64>() {
                        seq = parsed;
                    }
                }
                _ => {}
            }
        }
    }

    if version != Some(PROTOCOL_VERSION) {
        return None;
    }
    let device_id = device_id.filter(|id| !id.is_empty())?;
    Some(TxtInfo {
        version: PROTOCOL_VERSION,
        device_id,
        seq,
    })
}

/// Tracks currently advertised paired peers reported by DNS-SD / mDNS.
#[derive(Debug, Default)]
pub struct OnlinePeers {
    peers: HashMap<String, OnlinePeer>,
}

impl OnlinePeers {
    /// Records a sighting. Returns `true` when the peer just came online or
    /// moved to a different address or port.
    #[tracing::instrument(level = "trace", skip_all)]
    pub fn seen(&mut self, peer_id: &str, address: IpAddr, port: u16, seq: i64) -> bool {
        let previous = self.peers.insert(
            peer_id.to_string(),
            OnlinePeer {
                address,
                port,
                seq,
            },
        );
        match previous {
            Some(old) => old.address != address || old.port != port,
            None => true,
        }
    }

    #[tracing::instrument(level = "trace", skip_all)]
    pub fn get(&self, peer_id: &str) -> Option<&OnlinePeer> { self.peers.get(peer_id) }

    /// Removes a peer. Returns `true` if it was previously online.
    #[tracing::instrument(level = "trace", skip_all)]
    pub fn remove(&mut self, peer_id: &str) -> bool { self.peers.remove(peer_id).is_some() }
}
