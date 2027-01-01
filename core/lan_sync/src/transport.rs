use std::time::Duration;

use serde::{Serialize, de::DeserializeOwned};
use tokio::{
    io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt},
    time::timeout,
};

use crate::{crypto::FrameCipher, error::LanSyncError, protocol::Message};

/// Largest frame accepted from a peer. Batches are kept far smaller; this only
/// protects against a misbehaving peer making us allocate unbounded memory.
pub const MAX_FRAME_LEN: usize = 32 * 1024 * 1024;
pub const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(10);

#[tracing::instrument(level = "trace", skip_all)]
pub async fn write_frame<W: AsyncWrite + Unpin>(
    writer: &mut W,
    bytes: &[u8],
) -> Result<(), LanSyncError> {
    if bytes.len() > MAX_FRAME_LEN {
        return Err(LanSyncError::Protocol("Frame too large".to_string()));
    }
    writer
        .write_all(&(bytes.len() as u32).to_be_bytes())
        .await?;
    writer.write_all(bytes).await?;
    writer.flush().await?;
    Ok(())
}

#[tracing::instrument(level = "trace", skip_all)]
pub async fn read_frame<R: AsyncRead + Unpin>(reader: &mut R) -> Result<Vec<u8>, LanSyncError> {
    let mut len_bytes = [0u8; 4];
    reader.read_exact(&mut len_bytes).await?;
    let len = u32::from_be_bytes(len_bytes) as usize;
    if len > MAX_FRAME_LEN {
        return Err(LanSyncError::Protocol("Frame too large".to_string()));
    }
    let mut buffer = vec![0u8; len];
    reader.read_exact(&mut buffer).await?;
    Ok(buffer)
}

#[tracing::instrument(level = "trace", skip_all)]
pub async fn write_json<W: AsyncWrite + Unpin, T: Serialize>(
    writer: &mut W,
    value: &T,
) -> Result<(), LanSyncError> {
    write_frame(writer, &serde_json::to_vec(value)?).await
}

#[tracing::instrument(level = "trace", skip_all)]
pub async fn read_json<R: AsyncRead + Unpin, T: DeserializeOwned>(
    reader: &mut R,
) -> Result<T, LanSyncError> {
    let bytes = timeout(HANDSHAKE_TIMEOUT, read_frame(reader)).await??;
    Ok(serde_json::from_slice(&bytes)?)
}

/// An authenticated, encrypted message stream between two paired devices.
pub struct SecureChannel<S> {
    stream: S,
    sealer: FrameCipher,
    opener: FrameCipher,
}

impl<S: AsyncRead + AsyncWrite + Unpin> SecureChannel<S> {
    #[tracing::instrument(level = "trace", skip_all)]
    pub fn new(stream: S, sealer: FrameCipher, opener: FrameCipher) -> Self {
        Self {
            stream,
            sealer,
            opener,
        }
    }

    #[tracing::instrument(level = "trace", skip_all)]
    pub async fn send(&mut self, message: &Message) -> Result<(), LanSyncError> {
        let plain = serde_json::to_vec(message)?;
        let sealed = self.sealer.seal(&plain)?;
        write_frame(&mut self.stream, &sealed).await
    }

    #[tracing::instrument(level = "trace", skip_all)]
    pub async fn recv(&mut self, wait: Duration) -> Result<Message, LanSyncError> {
        let sealed = timeout(wait, read_frame(&mut self.stream)).await??;
        let plain = self.opener.open(&sealed)?;
        Ok(serde_json::from_slice(&plain)?)
    }
}
