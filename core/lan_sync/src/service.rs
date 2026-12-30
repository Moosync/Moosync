//! Runs LAN sync: the listener for incoming connections, Bonjour / mDNS
//! discovery, the automatic sync scheduler, pairing, and the public API used by
//! the settings page.

use std::{
    collections::HashMap,
    mem,
    net::{IpAddr, Ipv4Addr, SocketAddr},
    path::{Path, PathBuf},
    sync::{Arc, Mutex, RwLock},
    time::{Duration, Instant},
};

use database::{Database, sync::SyncPeerRow};
use player::PlayerHandler;
use preferences::PreferenceConfig;
use rand::{Rng, rng};
use tokio::{
    net::{TcpListener, TcpStream},
    runtime::Handle,
    sync::{Mutex as AsyncMutex, mpsc, oneshot},
    task::JoinHandle,
    time::sleep,
};
use tracing::Instrument;
use types::subscription::{CancelHandle, SubscriberList};

use crate::{
    config::LanSyncConfig,
    crypto::{Secret, random_secret, secret_from_hex},
    discovery::{DiscoveryEvent, OnlinePeers},
    error::LanSyncError,
    events::{ConflictInfo, ConflictPrompt, LanSyncEvent, PeerInfo},
    mdns::DiscoveryHandle,
    merge::ConflictChoice,
    network::{is_local_ip, local_ipv4},
    pairing::{PairingLink, PairingOffer},
    protocol::{ClientHello, HandshakeMode, Message},
    qr::{QrImage, render},
    queue_transfer,
    session::{
        IO_TIMEOUT, LocalIdentity, PairResult, SyncContext, SyncNotifier, accept_handshake,
        answer_pairing, answer_session, open_session, read_client_hello, reject_handshake,
        request_pairing, run_initiator, run_responder,
    },
    store::{SyncStore, now_ms},
};

pub const DEFAULT_PORT: u16 = 47616;
const SCHEDULER_INTERVAL: Duration = Duration::from_secs(4);
const AUTO_SYNC_COOLDOWN: Duration = Duration::from_secs(30);
const PEER_KEY_PREFIX: &str = "lan_sync.peer_key.";
const QR_SCALE: usize = 8;

#[derive(Default)]
struct RuntimeState {
    port: Option<u16>,
    offer: Option<PairingOffer>,
    online: OnlinePeers,
    discovery: Option<DiscoveryHandle>,
    last_published_seq: i64,
    tasks: Vec<JoinHandle<()>>,
    last_attempt: HashMap<String, Instant>,
    remote_seq_seen: HashMap<String, i64>,
}

pub struct LanSyncService {
    store: SyncStore,
    db: Arc<Database>,
    prefs: Arc<PreferenceConfig>,
    player: Arc<PlayerHandler>,
    config_path: PathBuf,
    config: RwLock<LanSyncConfig>,
    state: Mutex<RuntimeState>,
    sync_gate: AsyncMutex<()>,
    events: SubscriberList<LanSyncEvent>,
    conflict_tx: Mutex<Option<mpsc::UnboundedSender<ConflictPrompt>>>,
    preference_tracking: Mutex<Option<CancelHandle>>,
}

#[tracing::instrument(level = "trace", skip_all)]
fn peer_key_name(peer_id: &str) -> String { format!("{PEER_KEY_PREFIX}{peer_id}") }

impl LanSyncService {
    #[tracing::instrument(level = "debug", skip_all)]
    pub fn new(
        db: Arc<Database>,
        prefs: Arc<PreferenceConfig>,
        player: Arc<PlayerHandler>,
        data_dir: &Path,
    ) -> Result<Arc<Self>, LanSyncError> {
        let config_path = LanSyncConfig::path(data_dir);
        let config = LanSyncConfig::load_or_create(&config_path)?;
        Ok(Arc::new(Self {
            store: SyncStore::new(Arc::clone(&db), Arc::clone(&prefs)),
            db,
            prefs,
            player,
            config_path,
            config: RwLock::new(config),
            state: Mutex::new(RuntimeState::default()),
            sync_gate: AsyncMutex::new(()),
            events: SubscriberList::new(),
            conflict_tx: Mutex::new(None),
            preference_tracking: Mutex::new(None),
        }))
    }

    /// Starts tracking preference changes (always, so changes made while sync
    /// is off are still sent later) and starts networking if enabled.
    #[tracing::instrument(level = "info", skip_all)]
    pub async fn initialize(self: &Arc<Self>) {
        if let Err(err) = self.store.backfill_preferences().await {
            tracing::error!("Failed to add existing settings to the sync log: {:?}", err);
        }
        let handle = self.store.track_preferences(Handle::current());
        *self.preference_tracking.lock().unwrap() = Some(handle);
        if self.config().enabled
            && let Err(err) = self.start().await
        {
            tracing::error!("Failed to start LAN sync: {:?}", err);
        }
    }

    #[tracing::instrument(level = "trace", skip_all)]
    pub fn events(&self) -> &SubscriberList<LanSyncEvent> { &self.events }

    /// The UI calls this once and answers every prompt it receives.
    #[tracing::instrument(level = "debug", skip_all)]
    pub fn subscribe_conflicts(&self) -> mpsc::UnboundedReceiver<ConflictPrompt> {
        let (tx, rx) = mpsc::unbounded_channel();
        *self.conflict_tx.lock().unwrap() = Some(tx);
        rx
    }

    #[tracing::instrument(level = "trace", skip_all)]
    pub fn config(&self) -> LanSyncConfig { self.config.read().unwrap().clone() }

    #[tracing::instrument(level = "trace", skip_all)]
    pub fn is_running(&self) -> bool { self.state.lock().unwrap().port.is_some() }

    #[tracing::instrument(level = "trace", skip_all)]
    fn identity(&self) -> LocalIdentity {
        let config = self.config.read().unwrap();
        LocalIdentity {
            device_id: config.device_id.clone(),
            device_name: config.device_name.clone(),
        }
    }

    #[tracing::instrument(level = "debug", skip_all)]
    fn update_config<F: FnOnce(&mut LanSyncConfig)>(&self, change: F) -> Result<(), LanSyncError> {
        let mut config = self.config.write().unwrap();
        change(&mut config);
        config.save(&self.config_path)
    }

    #[tracing::instrument(level = "info", skip_all)]
    pub async fn set_enabled(self: &Arc<Self>, enabled: bool) -> Result<(), LanSyncError> {
        self.update_config(|config| config.enabled = enabled)?;
        if enabled {
            self.start().await
        } else {
            self.stop();
            Ok(())
        }
    }

    #[tracing::instrument(level = "debug", skip_all)]
    pub fn set_auto_sync(&self, auto_sync: bool) -> Result<(), LanSyncError> {
        self.update_config(|config| config.auto_sync = auto_sync)?;
        self.events.emit(LanSyncEvent::PeersChanged);
        Ok(())
    }

    #[tracing::instrument(level = "debug", skip_all)]
    pub fn set_device_name(&self, name: &str) -> Result<(), LanSyncError> {
        let trimmed = name.trim();
        if trimmed.is_empty() {
            return Ok(());
        }
        self.update_config(|config| config.device_name = trimmed.chars().take(64).collect())
    }

    #[tracing::instrument(level = "debug", skip_all)]
    pub fn set_conflict_window_secs(&self, secs: u64) -> Result<(), LanSyncError> {
        self.update_config(|config| config.conflict_window_secs = secs.min(24 * 60 * 60))
    }

    // Lifecycle --------------------------------------------------------------

    #[tracing::instrument(level = "info", skip_all)]
    pub async fn start(self: &Arc<Self>) -> Result<(), LanSyncError> {
        if !self.config().enabled {
            return Err(LanSyncError::Disabled);
        }
        if self.is_running() {
            return Ok(());
        }

        let listener = match TcpListener::bind((Ipv4Addr::UNSPECIFIED, DEFAULT_PORT)).await {
            Ok(listener) => listener,
            Err(err) => {
                tracing::warn!(
                    "Port {} busy ({:?}), using a random port",
                    DEFAULT_PORT,
                    err
                );
                TcpListener::bind((Ipv4Addr::UNSPECIFIED, 0)).await?
            }
        };
        let port = listener.local_addr()?.port();

        let initial_seq = match self.db.sync.max_seq().await {
            Ok(seq) => seq,
            Err(err) => {
                tracing::error!("Failed to read initial sync sequence: {:?}", err);
                0
            }
        };
        let (discovery_tx, discovery_rx) = mpsc::unbounded_channel();
        let discovery = match DiscoveryHandle::start(
            self.identity().device_id,
            port,
            initial_seq,
            discovery_tx,
        ) {
            Ok(handle) => Some(handle),
            Err(err) => {
                tracing::error!("Failed to start Bonjour / mDNS discovery: {:?}", err);
                None
            }
        };

        let tasks = vec![
            self.spawn_task(Arc::clone(self).accept_loop(listener)),
            self.spawn_task(Arc::clone(self).discovery_events_loop(discovery_rx)),
            self.spawn_task(Arc::clone(self).scheduler_loop()),
        ];

        {
            let mut state = self.state.lock().unwrap();
            state.port = Some(port);
            state.discovery = discovery;
            state.last_published_seq = initial_seq;
            state.tasks = tasks;
        }
        tracing::info!("LAN sync listening on port {}", port);
        self.events.emit(LanSyncEvent::PeersChanged);
        Ok(())
    }

    #[tracing::instrument(level = "trace", skip_all)]
    fn spawn_task<F: Future<Output = ()> + Send + 'static>(&self, task: F) -> JoinHandle<()> {
        tokio::spawn(task.in_current_span())
    }

    #[tracing::instrument(level = "info", skip_all)]
    pub fn stop(&self) {
        let (discovery, tasks) = {
            let mut state = self.state.lock().unwrap();
            state.port = None;
            state.offer = None;
            state.online = OnlinePeers::default();
            state.last_published_seq = 0;
            (state.discovery.take(), mem::take(&mut state.tasks))
        };
        for task in tasks {
            task.abort();
        }
        drop(discovery);
        self.events.emit(LanSyncEvent::PeersChanged);
    }

    // Peers ------------------------------------------------------------------

    #[tracing::instrument(level = "debug", skip_all)]
    pub async fn peers(&self) -> Result<Vec<PeerInfo>, LanSyncError> {
        let rows = self.db.sync.list_peers().await?;
        let mut peers = Vec::with_capacity(rows.len());
        for row in rows {
            let pending_changes = self
                .db
                .sync
                .count_pending_for_peer(&row.peer_id, row.sent_seq)
                .await?;
            let (online, address) = {
                let state = self.state.lock().unwrap();
                match state.online.get(&row.peer_id) {
                    Some(peer) => (true, Some(peer.address.to_string())),
                    None => (false, row.last_address.clone()),
                }
            };
            peers.push(PeerInfo {
                peer_id: row.peer_id,
                name: row.peer_name,
                online,
                address,
                last_sync_at: row.last_sync_at,
                pending_changes,
            });
        }
        Ok(peers)
    }

    #[tracing::instrument(level = "info", skip_all)]
    pub async fn forget_peer(&self, peer_id: &str) -> Result<(), LanSyncError> {
        self.db.sync.remove_peer(peer_id).await?;
        self.prefs
            .set_secure::<String>(peer_key_name(peer_id), None)?;
        self.state.lock().unwrap().online.remove(peer_id);
        self.events.emit(LanSyncEvent::PeersChanged);
        Ok(())
    }

    #[tracing::instrument(level = "trace", skip_all)]
    fn load_key(&self, peer_id: &str) -> Option<Secret> {
        let stored = self
            .prefs
            .get_secure::<String>(peer_key_name(peer_id))
            .ok()?;
        match secret_from_hex(&stored) {
            Ok(secret) => Some(secret),
            Err(err) => {
                tracing::error!("Stored sync key is corrupt: {:?}", err);
                None
            }
        }
    }

    #[tracing::instrument(level = "debug", skip_all)]
    async fn store_peer(
        &self,
        result: &PairResult,
        address: Option<IpAddr>,
        port: Option<u16>,
    ) -> Result<(), LanSyncError> {
        self.prefs.set_secure(
            peer_key_name(&result.peer_id),
            Some(hex::encode(result.key)),
        )?;
        let address = address.map(|ip| ip.to_string());
        self.db
            .sync
            .upsert_peer(
                &result.peer_id,
                &result.peer_name,
                address.as_deref(),
                port.map(i64::from),
                now_ms(),
            )
            .await?;
        Ok(())
    }

    #[tracing::instrument(level = "trace", skip_all)]
    fn peer_address(&self, peer: &SyncPeerRow) -> Option<SocketAddr> {
        if let Some(online) = self.state.lock().unwrap().online.get(&peer.peer_id) {
            return Some(SocketAddr::new(online.address, online.port));
        }
        let ip: IpAddr = peer.last_address.as_deref()?.parse().ok()?;
        let port = u16::try_from(peer.last_port?).ok()?;
        is_local_ip(&ip).then_some(SocketAddr::new(ip, port))
    }

    // Pairing ----------------------------------------------------------------

    /// Creates (or refreshes) the pairing invitation shown as a QR code.
    #[tracing::instrument(level = "info", skip_all)]
    pub fn create_pairing(&self) -> Result<(String, QrImage), LanSyncError> {
        let port = self
            .state
            .lock()
            .unwrap()
            .port
            .ok_or(LanSyncError::Disabled)?;
        let host = local_ipv4()
            .ok_or_else(|| LanSyncError::NotLocal("no local network connection".to_string()))?;
        let identity = self.identity();
        let offer = PairingOffer::new(random_secret());
        let link = PairingLink {
            host: IpAddr::V4(host),
            port,
            device_id: identity.device_id,
            device_name: identity.device_name,
            secret: offer.secret,
        };
        self.state.lock().unwrap().offer = Some(offer);
        let uri = link.to_uri();
        let image = render(&uri, QR_SCALE)?;
        Ok((uri, image))
    }

    #[tracing::instrument(level = "debug", skip_all)]
    pub fn cancel_pairing(&self) { self.state.lock().unwrap().offer = None; }

    /// Pairs with the device that showed `uri` (scanned or pasted), then runs
    /// the first full sync with it.
    #[tracing::instrument(level = "info", skip_all)]
    pub async fn pair_with_link(self: &Arc<Self>, uri: &str) -> Result<String, LanSyncError> {
        let link = PairingLink::parse(uri)?;
        let identity = self.identity();
        if link.device_id == identity.device_id {
            return Err(LanSyncError::InvalidLink(
                "This is this device's own code".to_string(),
            ));
        }
        if !self.config().enabled {
            self.set_enabled(true).await?;
        }

        let local_port = self.state.lock().unwrap().port;
        let result = request_pairing(&link, &identity, local_port).await?;
        self.store_peer(&result, Some(link.host), Some(link.port))
            .await?;
        self.state
            .lock()
            .unwrap()
            .online
            .seen(&result.peer_id, link.host, link.port, 0);
        self.events.emit(LanSyncEvent::Paired {
            peer_name: result.peer_name.clone(),
        });
        self.events.emit(LanSyncEvent::PeersChanged);

        let service = Arc::clone(self);
        let peer_id = result.peer_id.clone();
        tokio::spawn(
            async move {
                if let Err(err) = service.sync_now(&peer_id).await {
                    tracing::error!("First sync after pairing failed: {:?}", err);
                }
            }
            .in_current_span(),
        );
        Ok(result.peer_name)
    }

    // Outgoing sessions
    // --------------------------------------------------------

    /// Syncs with one paired device right now.
    #[tracing::instrument(level = "info", skip_all)]
    pub async fn sync_now(self: &Arc<Self>, peer_id: &str) -> Result<(), LanSyncError> {
        if !self.is_running() {
            return Err(LanSyncError::Disabled);
        }
        let _guard = self.sync_gate.try_lock().map_err(|_| LanSyncError::Busy)?;
        let peer = self
            .db
            .sync
            .get_peer(peer_id)
            .await?
            .ok_or(LanSyncError::NotPaired)?;
        let key = self.load_key(peer_id).ok_or(LanSyncError::NotPaired)?;
        let addr = self.peer_address(&peer).ok_or(LanSyncError::Offline)?;
        self.state
            .lock()
            .unwrap()
            .last_attempt
            .insert(peer_id.to_string(), Instant::now());

        let result = self.initiate(addr, &peer, &key).await;
        self.report_outcome(
            &peer.peer_name,
            result.as_ref().map(|outcome| (outcome.0, outcome.1)),
        );
        if let Ok((_, _, remote_seq)) = &result {
            self.state
                .lock()
                .unwrap()
                .remote_seq_seen
                .insert(peer_id.to_string(), *remote_seq);
        }
        result.map(|_| ())
    }

    #[tracing::instrument(level = "debug", skip_all)]
    async fn initiate(
        &self,
        addr: SocketAddr,
        peer: &SyncPeerRow,
        key: &Secret,
    ) -> Result<(u64, u64, i64), LanSyncError> {
        let (mut channel, peer_name) =
            open_session(addr, &self.identity(), &peer.peer_id, key).await?;
        self.refresh_peer_name(peer, &peer_name).await;
        let ctx = SyncContext {
            store: &self.store,
            notifier: self,
            peer_id: &peer.peer_id,
            peer_name: &peer_name,
            sent_seq: peer.sent_seq,
            conflict_window_ms: self.config().conflict_window_ms(),
        };
        let outcome = run_initiator(&mut channel, &ctx).await?;
        Ok((outcome.received, outcome.sent, outcome.remote_seq_after))
    }

    #[tracing::instrument(level = "debug", skip_all)]
    async fn refresh_peer_name(&self, peer: &SyncPeerRow, name: &str) {
        if peer.peer_name == name || name.trim().is_empty() {
            return;
        }
        if let Err(err) = self.db.sync.update_peer_name(&peer.peer_id, name).await {
            tracing::error!("Failed to update peer name: {:?}", err);
        }
    }

    #[tracing::instrument(level = "debug", skip_all)]
    fn report_outcome(&self, peer_name: &str, result: Result<(u64, u64), &LanSyncError>) {
        match result {
            Ok((received, sent)) => {
                tracing::info!("Synced with peer: received {}, sent {}", received, sent);
                self.events.emit(LanSyncEvent::SyncFinished {
                    peer_name: peer_name.to_string(),
                    received,
                    sent,
                });
            }
            Err(err) => {
                tracing::error!("Sync with peer failed: {:?}", err);
                self.events.emit(LanSyncEvent::SyncFailed {
                    peer_name: peer_name.to_string(),
                    reason: err.to_string(),
                });
            }
        }
        self.events.emit(LanSyncEvent::PeersChanged);
    }

    /// Sends this device's now playing song and queue to a paired device,
    /// which continues playback from the same position. Optionally pauses here.
    #[tracing::instrument(level = "info", skip_all)]
    pub async fn send_queue(&self, peer_id: &str, pause_here: bool) -> Result<(), LanSyncError> {
        if !self.is_running() {
            return Err(LanSyncError::Disabled);
        }
        let peer = self
            .db
            .sync
            .get_peer(peer_id)
            .await?
            .ok_or(LanSyncError::NotPaired)?;
        let key = self.load_key(peer_id).ok_or(LanSyncError::NotPaired)?;
        let addr = self.peer_address(&peer).ok_or(LanSyncError::Offline)?;
        let queue = queue_transfer::snapshot(&self.player);
        if queue.songs.is_empty() {
            return Err(LanSyncError::Protocol("Nothing is queued".to_string()));
        }

        let (mut channel, peer_name) = open_session(addr, &self.identity(), peer_id, &key).await?;
        channel.send(&Message::QueueTransfer { queue }).await?;
        let applied = match channel.recv(IO_TIMEOUT).await? {
            Message::QueueAck { applied } => applied,
            Message::Abort { reason } => return Err(LanSyncError::Rejected(reason)),
            _ => return Err(LanSyncError::Protocol("Expected queue ack".to_string())),
        };
        if !applied {
            return Err(LanSyncError::Rejected(
                "None of the queued songs are available on that device".to_string(),
            ));
        }
        if pause_here && let Err(err) = self.player.pause().await {
            tracing::error!("Failed to pause after sending queue: {:?}", err);
        }
        self.events.emit(LanSyncEvent::QueueSent { peer_name });
        Ok(())
    }

    // Background tasks
    // ---------------------------------------------------------

    #[tracing::instrument(level = "debug", skip_all)]
    async fn accept_loop(self: Arc<Self>, listener: TcpListener) {
        loop {
            match listener.accept().await {
                Ok((stream, addr)) if is_local_ip(&addr.ip()) => {
                    let service = Arc::clone(&self);
                    tokio::spawn(
                        async move {
                            if let Err(err) = service.handle_incoming(stream, addr).await {
                                tracing::warn!("Incoming sync connection failed: {:?}", err);
                            }
                        }
                        .in_current_span(),
                    );
                }
                Ok((_, addr)) => {
                    tracing::warn!(
                        "Refused sync connection from non-local address {}",
                        addr.ip()
                    );
                }
                Err(err) => {
                    tracing::error!("Accepting sync connection failed: {:?}", err);
                    sleep(Duration::from_secs(1)).await;
                }
            }
        }
    }

    #[tracing::instrument(level = "debug", skip_all)]
    async fn handle_incoming(
        self: Arc<Self>,
        mut stream: TcpStream,
        addr: SocketAddr,
    ) -> Result<(), LanSyncError> {
        stream.set_nodelay(true)?;
        let identity = self.identity();
        let hello = read_client_hello(&mut stream, &identity.device_id).await?;
        match hello.mode {
            HandshakeMode::Pair => self.handle_pair(stream, addr, &hello, &identity).await,
            HandshakeMode::Session => self.handle_session(stream, addr, &hello, &identity).await,
        }
    }

    #[tracing::instrument(level = "info", skip_all)]
    async fn handle_pair(
        &self,
        mut stream: TcpStream,
        addr: SocketAddr,
        hello: &ClientHello,
        identity: &LocalIdentity,
    ) -> Result<(), LanSyncError> {
        let offer = self.state.lock().unwrap().offer.clone();
        let Some(offer) = offer.filter(PairingOffer::is_valid) else {
            reject_handshake(&mut stream, &identity.device_id, "No pairing code is open").await?;
            return Err(LanSyncError::Rejected(
                "no active pairing offer".to_string(),
            ));
        };
        let mut channel =
            accept_handshake(stream, hello, &identity.device_id, &offer.secret).await?;
        let result = answer_pairing(
            &mut channel,
            identity,
            &hello.device_id,
            |result| async move {
                self.store_peer(&result, Some(addr.ip()), result.peer_port)
                    .await
            },
        )
        .await?;
        tracing::info!("Paired with a new device");
        self.events.emit(LanSyncEvent::Paired {
            peer_name: result.peer_name,
        });
        self.events.emit(LanSyncEvent::PeersChanged);
        Ok(())
    }

    #[tracing::instrument(level = "debug", skip_all)]
    async fn handle_session(
        self: &Arc<Self>,
        mut stream: TcpStream,
        addr: SocketAddr,
        hello: &ClientHello,
        identity: &LocalIdentity,
    ) -> Result<(), LanSyncError> {
        let peer = self.db.sync.get_peer(&hello.device_id).await?;
        let key = self.load_key(&hello.device_id);
        let (Some(peer), Some(key)) = (peer, key) else {
            reject_handshake(&mut stream, &identity.device_id, "Not paired").await?;
            return Err(LanSyncError::NotPaired);
        };
        let mut channel = accept_handshake(stream, hello, &identity.device_id, &key).await?;
        let peer_name = answer_session(&mut channel, identity, &peer.peer_id).await?;
        self.refresh_peer_name(&peer, &peer_name).await;
        self.note_peer_address(&peer, addr.ip()).await;

        match channel.recv(IO_TIMEOUT).await? {
            Message::SyncStart { .. } => {
                let Ok(_guard) = self.sync_gate.try_lock() else {
                    channel
                        .send(&Message::Abort {
                            reason: "busy".to_string(),
                        })
                        .await?;
                    return Err(LanSyncError::Busy);
                };
                let ctx = SyncContext {
                    store: &self.store,
                    notifier: self.as_ref(),
                    peer_id: &peer.peer_id,
                    peer_name: &peer_name,
                    sent_seq: peer.sent_seq,
                    conflict_window_ms: self.config().conflict_window_ms(),
                };
                let result = run_responder(&mut channel, &ctx).await;
                self.report_outcome(
                    &peer_name,
                    result
                        .as_ref()
                        .map(|outcome| (outcome.received, outcome.sent)),
                );
                if let Ok(outcome) = &result {
                    let mut state = self.state.lock().unwrap();
                    state
                        .last_attempt
                        .insert(peer.peer_id.clone(), Instant::now());
                    state
                        .remote_seq_seen
                        .insert(peer.peer_id.clone(), outcome.remote_seq_after);
                }
                result.map(|_| ())
            }
            Message::QueueTransfer { queue } => {
                let count = queue_transfer::apply(&self.player, &self.store, queue).await?;
                channel
                    .send(&Message::QueueAck { applied: count > 0 })
                    .await?;
                if count > 0 {
                    self.events.emit(LanSyncEvent::QueueReceived {
                        peer_name,
                        songs: count,
                    });
                }
                Ok(())
            }
            _ => Err(LanSyncError::Protocol(
                "Unexpected first message".to_string(),
            )),
        }
    }

    #[tracing::instrument(level = "trace", skip_all)]
    async fn note_peer_address(&self, peer: &SyncPeerRow, ip: IpAddr) {
        let address = ip.to_string();
        if peer.last_address.as_deref() == Some(address.as_str()) {
            return;
        }
        let port = peer.last_port.unwrap_or(i64::from(DEFAULT_PORT));
        if let Err(err) = self
            .db
            .sync
            .update_peer_address(&peer.peer_id, &address, port)
            .await
        {
            tracing::error!("Failed to store peer address: {:?}", err);
        }
    }

    /// Processes Bonjour / mDNS peer sightings and departures.
    #[tracing::instrument(level = "debug", skip_all)]
    async fn discovery_events_loop(
        self: Arc<Self>,
        mut rx: mpsc::UnboundedReceiver<DiscoveryEvent>,
    ) {
        while let Some(event) = rx.recv().await {
            match event {
                DiscoveryEvent::Seen {
                    peer_id,
                    ip,
                    port,
                    seq,
                } => self.on_peer_seen(&peer_id, ip, port, seq).await,
                DiscoveryEvent::Removed { peer_id } => {
                    let removed = self.state.lock().unwrap().online.remove(&peer_id);
                    if removed {
                        self.events.emit(LanSyncEvent::PeersChanged);
                    }
                }
            }
        }
    }

    #[tracing::instrument(level = "trace", skip_all)]
    async fn on_peer_seen(self: &Arc<Self>, peer_id: &str, ip: IpAddr, port: u16, seq: i64) {
        let peer = match self.db.sync.get_peer(peer_id).await {
            Ok(Some(peer)) => peer,
            Ok(None) => return,
            Err(err) => {
                tracing::error!("Failed to look up sync peer: {:?}", err);
                return;
            }
        };
        let changed = self
            .state
            .lock()
            .unwrap()
            .online
            .seen(peer_id, ip, port, seq);
        if changed {
            if let Err(err) = self
                .db
                .sync
                .update_peer_address(&peer.peer_id, &ip.to_string(), i64::from(port))
                .await
            {
                tracing::error!("Failed to store peer address: {:?}", err);
            }
            self.events.emit(LanSyncEvent::PeersChanged);
        }
        if self.config().auto_sync {
            let service = Arc::clone(self);
            tokio::spawn(
                async move {
                    service.run_auto_sync().await;
                }
                .in_current_span(),
            );
        }
    }

    #[tracing::instrument(level = "trace", skip_all)]
    fn publish_seq_if_changed(&self, seq: i64) {
        let mut state = self.state.lock().unwrap();
        if seq == state.last_published_seq {
            return;
        }
        state.last_published_seq = seq;
        if let Some(discovery) = state.discovery.as_ref() {
            discovery.update_seq(seq);
        }
    }

    #[tracing::instrument(level = "debug", skip_all)]
    async fn scheduler_loop(self: Arc<Self>) {
        loop {
            let jitter = rng().random_range(0..1000);
            sleep(SCHEDULER_INTERVAL + Duration::from_millis(jitter)).await;
            match self.db.sync.max_seq().await {
                Ok(seq) => self.publish_seq_if_changed(seq),
                Err(err) => tracing::error!("Failed to read sync sequence: {:?}", err),
            }
            if self.config().auto_sync {
                self.run_auto_sync().await;
            }
        }
    }

    #[tracing::instrument(level = "debug", skip_all)]
    async fn run_auto_sync(self: &Arc<Self>) {
        let peers = match self.db.sync.list_peers().await {
            Ok(peers) => peers,
            Err(err) => {
                tracing::error!("Failed to list sync peers: {:?}", err);
                return;
            }
        };
        for peer in peers {
            if self.should_auto_sync(&peer).await {
                match self.sync_now(&peer.peer_id).await {
                    Ok(()) | Err(LanSyncError::Busy) => {}
                    Err(err) => tracing::warn!("Automatic sync failed: {:?}", err),
                }
            }
        }
    }

    /// Syncs automatically when this device has unsent changes, or when the
    /// peer announced new changes (only one side of a pair starts those, to
    /// avoid both dialing each other at once).
    #[tracing::instrument(level = "trace", skip_all)]
    async fn should_auto_sync(&self, peer: &SyncPeerRow) -> bool {
        let (online_seq, recently_tried, seen_seq) = {
            let state = self.state.lock().unwrap();
            let Some(online) = state.online.get(&peer.peer_id) else {
                return false;
            };
            let recently_tried = state
                .last_attempt
                .get(&peer.peer_id)
                .is_some_and(|at| at.elapsed() < AUTO_SYNC_COOLDOWN);
            (
                online.seq,
                recently_tried,
                state.remote_seq_seen.get(&peer.peer_id).copied(),
            )
        };
        if recently_tried {
            return false;
        }
        let pending = match self
            .db
            .sync
            .count_pending_for_peer(&peer.peer_id, peer.sent_seq)
            .await
        {
            Ok(count) => count > 0,
            Err(err) => {
                tracing::error!("Failed to count pending changes: {:?}", err);
                false
            }
        };
        let remote_has_new = seen_seq.is_none_or(|seen| online_seq > seen);
        pending || (remote_has_new && self.identity().device_id < peer.peer_id)
    }
}

impl SyncNotifier for LanSyncService {
    #[tracing::instrument(level = "trace", skip_all)]
    fn emit(&self, event: LanSyncEvent) { self.events.emit(event); }

    #[tracing::instrument(level = "debug", skip_all)]
    fn ask_conflicts(
        &self,
        peer_name: &str,
        conflicts: Vec<ConflictInfo>,
    ) -> Option<oneshot::Receiver<Option<Vec<ConflictChoice>>>> {
        let sender = self.conflict_tx.lock().unwrap().clone()?;
        let (reply, receiver) = oneshot::channel();
        let prompt = ConflictPrompt {
            peer_name: peer_name.to_string(),
            conflicts,
            reply,
        };
        match sender.send(prompt) {
            Ok(()) => Some(receiver),
            Err(err) => {
                tracing::warn!("Conflict prompt UI is gone: {:?}", err.0.peer_name);
                None
            }
        }
    }
}
