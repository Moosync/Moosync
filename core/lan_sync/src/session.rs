//! Connection handshakes and the sync conversation between two devices.
//!
//! Sync flow (the device that starts it is the initiator):
//! 1. initiator -> `SyncStart` with its manifest (what changed since last time)
//! 2. responder -> `SyncManifest` with its own manifest
//! 3. initiator plans the merge, asks the user about simultaneous edits, and
//!    tells the responder to show the blocking popup if the sync is large
//! 4. initiator -> `Fetch` keys it needs; responder streams `Items` back
//! 5. initiator -> `Items` the responder needs
//! 6. initiator -> `Commit`; both sides advance their watermark so the next
//!    sync only carries newer changes.

use std::{collections::BTreeSet, future::Future, mem, net::SocketAddr, time::Duration};

use tokio::{
    io::{AsyncRead, AsyncWrite},
    net::TcpStream,
    sync::oneshot,
    time::timeout,
};

use crate::{
    crypto::{HandshakeParams, Secret, derive_ciphers, random_secret, secret_from_hex},
    error::LanSyncError,
    events::{ConflictInfo, LanSyncEvent},
    merge::{ConflictChoice, MergePlan, plan},
    pairing::PairingLink,
    protocol::{
        APP_TAG, ClientHello, EntityKey, HandshakeMode, ManifestEntry, Message, PROTOCOL_VERSION,
        Payload, ServerHello, SyncItem,
    },
    store::{SyncStore, now_ms},
    transport::{SecureChannel, read_json, write_json},
};

pub const CONNECT_TIMEOUT: Duration = Duration::from_secs(15);
pub const IO_TIMEOUT: Duration = Duration::from_secs(60);
pub const APPLY_TIMEOUT: Duration = Duration::from_secs(15 * 60);
pub const CONFLICT_TIMEOUT: Duration = Duration::from_secs(10 * 60);

/// Syncs with at least this many items or bytes block the UI with a popup.
pub const LARGE_SYNC_ITEMS: u64 = 300;
pub const LARGE_SYNC_BYTES: u64 = 2 * 1024 * 1024;

const BATCH_MAX_ITEMS: usize = 200;
const BATCH_MAX_BYTES: usize = 4 * 1024 * 1024;

pub type Channel = SecureChannel<TcpStream>;

#[derive(Debug, Clone)]
pub struct LocalIdentity {
    pub device_id: String,
    pub device_name: String,
}

/// Hooks the session needs from the service: UI events and conflict prompts.
pub trait SyncNotifier: Send + Sync {
    fn emit(&self, event: LanSyncEvent);

    /// Shows the conflict dialog. None when no UI is attached, in which case
    /// the newest change wins.
    fn ask_conflicts(
        &self,
        peer_name: &str,
        conflicts: Vec<ConflictInfo>,
    ) -> Option<oneshot::Receiver<Option<Vec<ConflictChoice>>>>;
}

pub struct SyncContext<'a> {
    pub store: &'a SyncStore,
    pub notifier: &'a dyn SyncNotifier,
    pub peer_id: &'a str,
    pub peer_name: &'a str,
    pub sent_seq: i64,
    pub conflict_window_ms: i64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SyncOutcome {
    pub received: u64,
    pub sent: u64,
    pub remote_seq_after: i64,
}

// Handshake ------------------------------------------------------------------

#[tracing::instrument(level = "debug", skip_all)]
pub async fn connect(addr: SocketAddr) -> Result<TcpStream, LanSyncError> {
    let stream = timeout(CONNECT_TIMEOUT, TcpStream::connect(addr)).await??;
    stream.set_nodelay(true)?;
    Ok(stream)
}

#[tracing::instrument(level = "debug", skip_all)]
pub async fn client_handshake<S: AsyncRead + AsyncWrite + Unpin>(
    mut stream: S,
    mode: HandshakeMode,
    local_id: &str,
    target_id: &str,
    secret: &Secret,
) -> Result<SecureChannel<S>, LanSyncError> {
    let client_nonce = random_secret();
    write_json(
        &mut stream,
        &ClientHello {
            app: APP_TAG.to_string(),
            version: PROTOCOL_VERSION,
            mode,
            device_id: local_id.to_string(),
            target_id: target_id.to_string(),
            nonce: hex::encode(client_nonce),
        },
    )
    .await?;

    let server: ServerHello = read_json(&mut stream).await?;
    if !server.accepted {
        return Err(LanSyncError::Rejected(
            server.reason.unwrap_or_else(|| "refused".to_string()),
        ));
    }
    if server.device_id != target_id || server.version != PROTOCOL_VERSION {
        return Err(LanSyncError::Protocol(
            "Unexpected device answered".to_string(),
        ));
    }
    let server_nonce = secret_from_hex(&server.nonce)?;
    let (sealer, opener) = derive_ciphers(
        &HandshakeParams {
            mode,
            secret,
            client_nonce: &client_nonce,
            server_nonce: &server_nonce,
            client_id: local_id,
            server_id: target_id,
        },
        true,
    )?;
    Ok(SecureChannel::new(stream, sealer, opener))
}

#[tracing::instrument(level = "debug", skip_all)]
pub async fn read_client_hello<S: AsyncRead + Unpin>(
    stream: &mut S,
    local_id: &str,
) -> Result<ClientHello, LanSyncError> {
    let hello: ClientHello = read_json(stream).await?;
    if hello.app != APP_TAG || hello.version != PROTOCOL_VERSION {
        return Err(LanSyncError::Protocol("Unsupported client".to_string()));
    }
    if hello.target_id != local_id {
        return Err(LanSyncError::Protocol(
            "Hello addressed to another device".to_string(),
        ));
    }
    Ok(hello)
}

#[tracing::instrument(level = "debug", skip_all)]
pub async fn accept_handshake<S: AsyncRead + AsyncWrite + Unpin>(
    mut stream: S,
    hello: &ClientHello,
    local_id: &str,
    secret: &Secret,
) -> Result<SecureChannel<S>, LanSyncError> {
    let client_nonce = secret_from_hex(&hello.nonce)?;
    let server_nonce = random_secret();
    write_json(
        &mut stream,
        &ServerHello {
            version: PROTOCOL_VERSION,
            accepted: true,
            device_id: local_id.to_string(),
            nonce: hex::encode(server_nonce),
            reason: None,
        },
    )
    .await?;
    let (sealer, opener) = derive_ciphers(
        &HandshakeParams {
            mode: hello.mode,
            secret,
            client_nonce: &client_nonce,
            server_nonce: &server_nonce,
            client_id: &hello.device_id,
            server_id: local_id,
        },
        false,
    )?;
    Ok(SecureChannel::new(stream, sealer, opener))
}

#[tracing::instrument(level = "debug", skip_all)]
pub async fn reject_handshake<S: AsyncWrite + Unpin>(
    stream: &mut S,
    local_id: &str,
    reason: &str,
) -> Result<(), LanSyncError> {
    write_json(
        stream,
        &ServerHello {
            version: PROTOCOL_VERSION,
            accepted: false,
            device_id: local_id.to_string(),
            nonce: String::new(),
            reason: Some(reason.to_string()),
        },
    )
    .await
}

/// Opens an authenticated session to a paired device and exchanges names.
/// Returns the channel and the peer's current display name.
#[tracing::instrument(level = "debug", skip_all)]
pub async fn open_session(
    addr: SocketAddr,
    local: &LocalIdentity,
    peer_id: &str,
    key: &Secret,
) -> Result<(Channel, String), LanSyncError> {
    let stream = connect(addr).await?;
    let mut channel = client_handshake(
        stream,
        HandshakeMode::Session,
        &local.device_id,
        peer_id,
        key,
    )
    .await?;
    channel
        .send(&Message::Hello {
            device_id: local.device_id.clone(),
            device_name: local.device_name.clone(),
        })
        .await?;
    match channel.recv(IO_TIMEOUT).await? {
        Message::Hello {
            device_id,
            device_name,
        } if device_id == peer_id => Ok((channel, device_name)),
        _ => Err(LanSyncError::Protocol("Expected hello".to_string())),
    }
}

/// Server side of `open_session` after the handshake: reads the client's
/// hello and answers with ours. Returns the peer's display name.
#[tracing::instrument(level = "debug", skip_all)]
pub async fn answer_session<S: AsyncRead + AsyncWrite + Unpin>(
    channel: &mut SecureChannel<S>,
    local: &LocalIdentity,
    peer_id: &str,
) -> Result<String, LanSyncError> {
    let peer_name = match channel.recv(IO_TIMEOUT).await? {
        Message::Hello {
            device_id,
            device_name,
        } if device_id == peer_id => device_name,
        _ => return Err(LanSyncError::Protocol("Expected hello".to_string())),
    };
    channel
        .send(&Message::Hello {
            device_id: local.device_id.clone(),
            device_name: local.device_name.clone(),
        })
        .await?;
    Ok(peer_name)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PairResult {
    pub peer_id: String,
    pub peer_name: String,
    pub peer_port: Option<u16>,
    pub key: Secret,
}

/// Scanning side of pairing: proves knowledge of the QR secret and receives
/// the long-term key for this device pair.
#[tracing::instrument(level = "debug", skip_all)]
pub async fn request_pairing(
    link: &PairingLink,
    local: &LocalIdentity,
    local_port: Option<u16>,
) -> Result<PairResult, LanSyncError> {
    let stream = connect(SocketAddr::new(link.host, link.port)).await?;
    let mut channel = client_handshake(
        stream,
        HandshakeMode::Pair,
        &local.device_id,
        &link.device_id,
        &link.secret,
    )
    .await?;
    channel
        .send(&Message::PairRequest {
            device_id: local.device_id.clone(),
            device_name: local.device_name.clone(),
            port: local_port,
        })
        .await?;
    match channel.recv(IO_TIMEOUT).await? {
        Message::PairAccept {
            device_id,
            device_name,
            key,
        } if device_id == link.device_id => Ok(PairResult {
            peer_id: device_id,
            peer_name: device_name,
            peer_port: Some(link.port),
            key: secret_from_hex(&key)?,
        }),
        Message::Abort { reason } => Err(LanSyncError::Rejected(reason)),
        _ => Err(LanSyncError::Protocol("Expected pairing reply".to_string())),
    }
}

/// QR side of pairing, after the handshake succeeded with the offer secret.
/// `store_peer` persists the new peer before the key is handed over.
#[tracing::instrument(level = "debug", skip_all)]
pub async fn answer_pairing<S, F, Fut>(
    channel: &mut SecureChannel<S>,
    local: &LocalIdentity,
    expected_peer_id: &str,
    store_peer: F,
) -> Result<PairResult, LanSyncError>
where
    S: AsyncRead + AsyncWrite + Unpin,
    F: FnOnce(PairResult) -> Fut,
    Fut: Future<Output = Result<(), LanSyncError>>,
{
    let (peer_id, peer_name, peer_port) = match channel.recv(IO_TIMEOUT).await? {
        Message::PairRequest {
            device_id,
            device_name,
            port,
        } if device_id == expected_peer_id => (device_id, device_name, port),
        _ => {
            return Err(LanSyncError::Protocol(
                "Expected pairing request".to_string(),
            ));
        }
    };
    let result = PairResult {
        peer_id,
        peer_name,
        peer_port,
        key: random_secret(),
    };
    store_peer(result.clone()).await?;
    channel
        .send(&Message::PairAccept {
            device_id: local.device_id.clone(),
            device_name: local.device_name.clone(),
            key: hex::encode(result.key),
        })
        .await?;
    Ok(result)
}

// Sync -----------------------------------------------------------------------

struct Progress<'a> {
    notifier: &'a dyn SyncNotifier,
    peer_name: String,
    done: u64,
    total: u64,
    blocking: bool,
}

impl<'a> Progress<'a> {
    #[tracing::instrument(level = "trace", skip_all)]
    fn new(notifier: &'a dyn SyncNotifier, peer_name: &str) -> Self {
        Self {
            notifier,
            peer_name: peer_name.to_string(),
            done: 0,
            total: 0,
            blocking: false,
        }
    }

    #[tracing::instrument(level = "trace", skip_all)]
    fn start_blocking(&mut self, total: u64) {
        self.total = total.max(1);
        if !self.blocking {
            self.blocking = true;
            self.notifier.emit(LanSyncEvent::BlockingStarted {
                peer_name: self.peer_name.clone(),
                total_items: self.total,
            });
        }
    }

    #[tracing::instrument(level = "trace", skip_all)]
    fn advance(&mut self, count: u64) {
        self.done += count;
        if self.blocking {
            self.notifier.emit(LanSyncEvent::Progress {
                done: self.done,
                total: self.total,
            });
        }
    }

    #[tracing::instrument(level = "trace", skip_all)]
    fn finish(&mut self) {
        if self.blocking {
            self.blocking = false;
            self.notifier.emit(LanSyncEvent::BlockingFinished);
        }
    }
}

#[tracing::instrument(level = "trace", skip_all)]
pub fn is_large(total_items: u64, total_bytes: u64) -> bool {
    total_items >= LARGE_SYNC_ITEMS || total_bytes >= LARGE_SYNC_BYTES
}

#[tracing::instrument(level = "trace", skip_all)]
fn plan_bytes(plan: &MergePlan, local: &[ManifestEntry], remote: &[ManifestEntry]) -> u64 {
    let size_in = |entries: &[ManifestEntry], keys: &BTreeSet<EntityKey>| -> u64 {
        entries
            .iter()
            .filter(|entry| keys.contains(&entry.key))
            .map(|entry| entry.size)
            .sum()
    };
    size_in(remote, &plan.pull)
        + size_in(local, &plan.push)
        + size_in(remote, &plan.union)
        + size_in(local, &plan.union)
}

#[tracing::instrument(level = "trace", skip_all)]
fn conflict_infos(plan: &MergePlan) -> Vec<ConflictInfo> {
    plan.conflicts
        .iter()
        .map(|conflict| ConflictInfo {
            label: conflict.local.label.clone(),
            local_updated_at: conflict.local.updated_at,
            remote_updated_at: conflict.remote.updated_at,
            local_deleted: conflict.local.deleted,
            remote_deleted: conflict.remote.deleted,
        })
        .collect()
}

/// Asks the user about simultaneous edits. Returns false if they cancelled.
#[tracing::instrument(level = "debug", skip_all)]
async fn resolve_conflicts(plan: &mut MergePlan, ctx: &SyncContext<'_>) -> bool {
    if plan.conflicts.is_empty() {
        return true;
    }
    let Some(reply) = ctx
        .notifier
        .ask_conflicts(ctx.peer_name, conflict_infos(plan))
    else {
        tracing::info!("No UI to ask about conflicts; keeping the newest changes");
        plan.resolve_newest();
        return true;
    };
    match timeout(CONFLICT_TIMEOUT, reply).await {
        Ok(Ok(Some(choices))) if choices.len() == plan.conflicts.len() => {
            plan.resolve(&choices);
            true
        }
        Ok(Ok(_)) => false,
        Ok(Err(_)) => false,
        Err(_) => {
            tracing::warn!("Conflict prompt timed out");
            false
        }
    }
}

#[tracing::instrument(level = "trace", skip_all)]
fn approx_size(item: &SyncItem) -> usize {
    const OVERHEAD: usize = 256;
    let payload = match &item.payload {
        Some(Payload::Playlist(playlist)) => {
            playlist.playlist.len()
                + playlist
                    .entries
                    .iter()
                    .map(|entry| entry.song.len() + 32)
                    .sum::<usize>()
        }
        Some(Payload::History(history)) => {
            history.song_data.as_ref().map(Vec::len).unwrap_or_default()
        }
        Some(Payload::Preference(preference)) => preference.value.len(),
        None => 0,
    };
    OVERHEAD + payload * 4 / 3
}

/// Streams the given entities to the peer in size-limited batches.
#[tracing::instrument(level = "debug", skip_all)]
async fn send_items<S: AsyncRead + AsyncWrite + Unpin>(
    channel: &mut SecureChannel<S>,
    store: &SyncStore,
    keys: &[EntityKey],
    progress: &mut Progress<'_>,
) -> Result<u64, LanSyncError> {
    let mut batch: Vec<SyncItem> = Vec::new();
    let mut batch_bytes = 0usize;
    let mut sent = 0u64;

    for key in keys {
        if let Some(item) = store.export(key).await? {
            batch_bytes += approx_size(&item);
            batch.push(item);
        }
        if batch.len() >= BATCH_MAX_ITEMS || batch_bytes >= BATCH_MAX_BYTES {
            let count = batch.len() as u64;
            channel
                .send(&Message::Items {
                    items: mem::take(&mut batch),
                    last: false,
                })
                .await?;
            sent += count;
            batch_bytes = 0;
            progress.advance(count);
        }
    }

    let count = batch.len() as u64;
    channel
        .send(&Message::Items {
            items: batch,
            last: true,
        })
        .await?;
    progress.advance(count);
    Ok(sent + count)
}

/// Receives `Items` batches until the last one, applying each item.
#[tracing::instrument(level = "debug", skip_all)]
async fn receive_items<S: AsyncRead + AsyncWrite + Unpin>(
    channel: &mut SecureChannel<S>,
    ctx: &SyncContext<'_>,
    union: &BTreeSet<EntityKey>,
    progress: &mut Progress<'_>,
) -> Result<u64, LanSyncError> {
    let mut received = 0u64;
    loop {
        let (items, last) = match channel.recv(APPLY_TIMEOUT).await? {
            Message::Items { items, last } => (items, last),
            Message::Abort { reason } => return Err(LanSyncError::Rejected(reason)),
            _ => return Err(LanSyncError::Protocol("Expected items".to_string())),
        };
        let count = items.len() as u64;
        for item in items {
            if union.contains(&item.key) {
                ctx.store.apply_union(item, ctx.peer_id).await?;
            } else {
                ctx.store.apply(item, ctx.peer_id).await?;
            }
        }
        received += count;
        progress.advance(count);
        if last {
            return Ok(received);
        }
    }
}

/// Runs a sync as the device that started it.
#[tracing::instrument(level = "debug", skip_all)]
pub async fn run_initiator<S: AsyncRead + AsyncWrite + Unpin>(
    channel: &mut SecureChannel<S>,
    ctx: &SyncContext<'_>,
) -> Result<SyncOutcome, LanSyncError> {
    let mut progress = Progress::new(ctx.notifier, ctx.peer_name);
    let result = initiator_steps(channel, ctx, &mut progress).await;
    progress.finish();
    result
}

#[tracing::instrument(level = "debug", skip_all)]
async fn initiator_steps<S: AsyncRead + AsyncWrite + Unpin>(
    channel: &mut SecureChannel<S>,
    ctx: &SyncContext<'_>,
    progress: &mut Progress<'_>,
) -> Result<SyncOutcome, LanSyncError> {
    let (local_manifest, local_seq) = ctx.store.manifest_for(ctx.peer_id, ctx.sent_seq).await?;
    channel
        .send(&Message::SyncStart {
            manifest: local_manifest.clone(),
            max_seq: local_seq,
        })
        .await?;
    let (remote_manifest, remote_seq) = match channel.recv(IO_TIMEOUT).await? {
        Message::SyncManifest { manifest, max_seq } => (manifest, max_seq),
        Message::Abort { reason } => return Err(LanSyncError::Rejected(reason)),
        _ => return Err(LanSyncError::Protocol("Expected manifest".to_string())),
    };

    let mut merge = plan(&local_manifest, &remote_manifest, ctx.conflict_window_ms);
    tracing::info!(
        "Sync plan: {} to receive, {} to send, {} to merge, {} conflicts",
        merge.pull.len(),
        merge.push.len(),
        merge.union.len(),
        merge.conflicts.len()
    );

    // Ask first, so the conflict prompt never sits behind the blocking popup.
    if !resolve_conflicts(&mut merge, ctx).await {
        channel
            .send(&Message::Abort {
                reason: "Sync cancelled on the other device".to_string(),
            })
            .await?;
        return Err(LanSyncError::Cancelled);
    }

    let total_items = merge.total_items();
    if is_large(
        total_items,
        plan_bytes(&merge, &local_manifest, &remote_manifest),
    ) {
        progress.start_blocking(total_items);
        channel
            .send(&Message::Blocking {
                active: true,
                total_items,
            })
            .await?;
    }

    let fetch: Vec<EntityKey> = merge
        .pull
        .iter()
        .chain(merge.union.iter())
        .cloned()
        .collect();
    channel.send(&Message::Fetch { keys: fetch }).await?;
    let received = receive_items(channel, ctx, &merge.union, progress).await?;

    let push: Vec<EntityKey> = merge
        .push
        .iter()
        .chain(merge.union.iter())
        .cloned()
        .collect();
    let sent = send_items(channel, ctx.store, &push, progress).await?;

    // The current sequence includes the items just received, so the peer
    // doesn't mistake them for new changes to pull back.
    let initiator_seq = ctx.store.db().sync.max_seq().await?;
    channel
        .send(&Message::Commit {
            initiator_seq,
            responder_seq: remote_seq,
        })
        .await?;
    let remote_seq_after = match channel.recv(APPLY_TIMEOUT).await? {
        Message::CommitAck { max_seq } => max_seq,
        Message::Abort { reason } => return Err(LanSyncError::Rejected(reason)),
        _ => return Err(LanSyncError::Protocol("Expected commit ack".to_string())),
    };
    ctx.store
        .db()
        .sync
        .mark_synced(ctx.peer_id, local_seq, now_ms())
        .await?;

    Ok(SyncOutcome {
        received,
        sent,
        remote_seq_after,
    })
}

/// Runs a sync started by the peer, after its `SyncStart` was received.
#[tracing::instrument(level = "debug", skip_all)]
pub async fn run_responder<S: AsyncRead + AsyncWrite + Unpin>(
    channel: &mut SecureChannel<S>,
    ctx: &SyncContext<'_>,
) -> Result<SyncOutcome, LanSyncError> {
    let mut progress = Progress::new(ctx.notifier, ctx.peer_name);
    let result = responder_steps(channel, ctx, &mut progress).await;
    progress.finish();
    result
}

#[tracing::instrument(level = "debug", skip_all)]
async fn responder_steps<S: AsyncRead + AsyncWrite + Unpin>(
    channel: &mut SecureChannel<S>,
    ctx: &SyncContext<'_>,
    progress: &mut Progress<'_>,
) -> Result<SyncOutcome, LanSyncError> {
    let (manifest, local_seq) = ctx.store.manifest_for(ctx.peer_id, ctx.sent_seq).await?;
    channel
        .send(&Message::SyncManifest {
            manifest,
            max_seq: local_seq,
        })
        .await?;

    let no_union = BTreeSet::new();
    let mut outcome = SyncOutcome {
        received: 0,
        sent: 0,
        remote_seq_after: 0,
    };
    loop {
        match channel.recv(APPLY_TIMEOUT).await? {
            Message::Blocking {
                active,
                total_items,
            } => {
                if active {
                    progress.start_blocking(total_items);
                } else {
                    progress.finish();
                }
            }
            Message::Fetch { keys } => {
                outcome.sent += send_items(channel, ctx.store, &keys, progress).await?;
            }
            Message::Items { items, last } => {
                let count = apply_batch(ctx, items).await?;
                outcome.received += count;
                progress.advance(count);
                if !last {
                    outcome.received += receive_items(channel, ctx, &no_union, progress).await?;
                }
            }
            Message::Commit { initiator_seq, .. } => {
                ctx.store
                    .db()
                    .sync
                    .mark_synced(ctx.peer_id, local_seq, now_ms())
                    .await?;
                let max_seq = ctx.store.db().sync.max_seq().await?;
                channel.send(&Message::CommitAck { max_seq }).await?;
                outcome.remote_seq_after = initiator_seq;
                return Ok(outcome);
            }
            Message::Abort { reason } => return Err(LanSyncError::Rejected(reason)),
            _ => return Err(LanSyncError::Protocol("Unexpected message".to_string())),
        }
    }
}

#[tracing::instrument(level = "debug", skip_all)]
async fn apply_batch(ctx: &SyncContext<'_>, items: Vec<SyncItem>) -> Result<u64, LanSyncError> {
    let count = items.len() as u64;
    for item in items {
        ctx.store.apply(item, ctx.peer_id).await?;
    }
    Ok(count)
}
