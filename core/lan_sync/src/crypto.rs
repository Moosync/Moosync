//! Session encryption for LAN sync.
//!
//! Both devices share a 32 byte secret: the one-time pairing secret from the
//! QR code while pairing, and afterwards the long-term key exchanged during
//! pairing. Each connection derives fresh per-direction keys from that secret
//! and two random nonces (one from each side) with BLAKE3's key derivation,
//! then every frame is sealed with ChaCha20-Poly1305 using a counter nonce.
//! Only a device holding the shared secret can produce frames the other side
//! accepts, which authenticates both ends.

use chacha20poly1305::{ChaCha20Poly1305, Key, KeyInit, Nonce, aead::Aead};
use rand::{RngCore, rng};

use crate::{error::LanSyncError, protocol::HandshakeMode};

pub const SECRET_LEN: usize = 32;
pub type Secret = [u8; SECRET_LEN];

#[tracing::instrument(level = "trace", skip_all)]
pub fn random_secret() -> Secret {
    let mut bytes = [0u8; SECRET_LEN];
    rng().fill_bytes(&mut bytes);
    bytes
}

#[tracing::instrument(level = "trace", skip_all)]
pub fn secret_from_hex(value: &str) -> Result<Secret, LanSyncError> {
    let bytes = hex::decode(value).map_err(|_| LanSyncError::Crypto)?;
    bytes.try_into().map_err(|_| LanSyncError::Crypto)
}

pub struct HandshakeParams<'a> {
    pub mode: HandshakeMode,
    pub secret: &'a Secret,
    pub client_nonce: &'a Secret,
    pub server_nonce: &'a Secret,
    pub client_id: &'a str,
    pub server_id: &'a str,
}

#[tracing::instrument(level = "trace", skip_all)]
fn key_material(params: &HandshakeParams<'_>) -> Vec<u8> {
    let mut material = Vec::with_capacity(SECRET_LEN * 3 + 64);
    material.extend_from_slice(params.secret);
    material.extend_from_slice(params.client_nonce);
    material.extend_from_slice(params.server_nonce);
    for id in [params.client_id, params.server_id] {
        material.extend_from_slice(&(id.len() as u32).to_be_bytes());
        material.extend_from_slice(id.as_bytes());
    }
    material
}

#[tracing::instrument(level = "trace", skip_all)]
fn context(mode: HandshakeMode, direction: &str) -> &'static str {
    match (mode, direction) {
        (HandshakeMode::Pair, "c2s") => "moosync lan-sync v1 pair client-to-server",
        (HandshakeMode::Pair, _) => "moosync lan-sync v1 pair server-to-client",
        (HandshakeMode::Session, "c2s") => "moosync lan-sync v1 session client-to-server",
        (HandshakeMode::Session, _) => "moosync lan-sync v1 session server-to-client",
    }
}

/// Derives the sealing/opening ciphers for one side of a connection.
#[tracing::instrument(level = "debug", skip_all)]
pub fn derive_ciphers(
    params: &HandshakeParams<'_>,
    is_client: bool,
) -> Result<(FrameCipher, FrameCipher), LanSyncError> {
    let material = key_material(params);
    let client_to_server = blake3::derive_key(context(params.mode, "c2s"), &material);
    let server_to_client = blake3::derive_key(context(params.mode, "s2c"), &material);
    let (send, recv) = if is_client {
        (client_to_server, server_to_client)
    } else {
        (server_to_client, client_to_server)
    };
    Ok((FrameCipher::new(&send)?, FrameCipher::new(&recv)?))
}

pub struct FrameCipher {
    cipher: ChaCha20Poly1305,
    counter: u64,
}

impl FrameCipher {
    #[tracing::instrument(level = "trace", skip_all)]
    pub fn new(key: &Secret) -> Result<Self, LanSyncError> {
        let key = Key::try_from(&key[..]).map_err(|_| LanSyncError::Crypto)?;
        Ok(Self {
            cipher: ChaCha20Poly1305::new(&key),
            counter: 0,
        })
    }

    #[tracing::instrument(level = "trace", skip_all)]
    fn next_nonce(&mut self) -> Result<Nonce, LanSyncError> {
        let mut bytes = [0u8; 12];
        bytes[4..].copy_from_slice(&self.counter.to_be_bytes());
        self.counter = self.counter.checked_add(1).ok_or(LanSyncError::Crypto)?;
        Nonce::try_from(&bytes[..]).map_err(|_| LanSyncError::Crypto)
    }

    #[tracing::instrument(level = "trace", skip_all)]
    pub fn seal(&mut self, plaintext: &[u8]) -> Result<Vec<u8>, LanSyncError> {
        let nonce = self.next_nonce()?;
        self.cipher
            .encrypt(&nonce, plaintext)
            .map_err(|_| LanSyncError::Crypto)
    }

    #[tracing::instrument(level = "trace", skip_all)]
    pub fn open(&mut self, ciphertext: &[u8]) -> Result<Vec<u8>, LanSyncError> {
        let nonce = self.next_nonce()?;
        self.cipher
            .decrypt(&nonce, ciphertext)
            .map_err(|_| LanSyncError::Crypto)
    }
}

/// Content fingerprint used to tell whether two versions of an entity are
/// identical without transferring them.
#[tracing::instrument(level = "trace", skip_all)]
pub fn fingerprint(parts: &[&[u8]]) -> String {
    let mut hasher = blake3::Hasher::new();
    for part in parts {
        hasher.update(&(part.len() as u64).to_be_bytes());
        hasher.update(part);
    }
    hasher.finalize().to_hex().to_string()
}
