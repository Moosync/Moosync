//! LAN sync: keeps playlists, listening analytics and settings (including
//! extension credentials) in sync between Moosync installs on the same local
//! network, and can hand the now playing queue over to another device.
//!
//! Devices pair by scanning a QR code, after which they find each other with
//! Bonjour / mDNS (`_moosync._tcp`) and talk over an encrypted TCP connection.
//! Only changes made since the last sync between two devices are transferred.

#![recursion_limit = "256"]

pub mod config;
mod crypto;
mod discovery;
pub mod error;
pub mod events;
#[cfg(any(target_os = "macos", target_os = "ios"))]
#[path = "mdns_apple.rs"]
mod mdns;
#[cfg(not(any(target_os = "macos", target_os = "ios")))]
#[path = "mdns_fallback.rs"]
mod mdns;
mod mdns_wire;
pub mod merge;
mod network;
pub mod pairing;
mod protocol;
pub mod qr;
mod queue_transfer;
mod service;
mod session;
mod store;
mod transport;

pub use config::LanSyncConfig;
pub use error::LanSyncError;
pub use events::{ConflictInfo, ConflictPrompt, LanSyncEvent, PeerInfo};
pub use merge::ConflictChoice;
pub use pairing::PairingLink;
pub use qr::QrImage;
pub use service::LanSyncService;

#[cfg(test)]
mod config_test;
#[cfg(test)]
mod crypto_test;
#[cfg(test)]
mod discovery_test;
#[cfg(test)]
mod mdns_wire_test;
#[cfg(test)]
mod merge_test;
#[cfg(test)]
mod network_test;
#[cfg(test)]
mod pairing_test;
#[cfg(test)]
mod protocol_test;
#[cfg(test)]
mod qr_test;
#[cfg(test)]
mod queue_transfer_test;
#[cfg(test)]
mod store_test;
#[cfg(test)]
mod transport_test;
