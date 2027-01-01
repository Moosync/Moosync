use std::{
    collections::HashSet,
    sync::{
        Arc, Mutex, RwLock,
        atomic::{AtomicU64, AtomicUsize, Ordering},
    },
    time::Duration,
};

use extensions_proto::moosync::types::{
    PlaybackDetailsRequestedResponse, PlayerEvent as ProtoPlayerEvent, PlayerState,
    player_event::Event::{self as PlayerEvent, Ended},
};
use songs_proto::moosync::types::{PlaybackUrl, Song};
use tokio::{
    sync::{
        Mutex as AsyncMutex,
        mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel},
    },
    task::AbortHandle,
};
use tracing::Instrument;
use types::{
    player::{AudioCacheContext, AudioCacheStatus, PlaybackAudioConfig},
    subscription::{CancelHandle, SubscriberList},
};

use crate::{
    cache::NoopAudioCacheContext,
    context::AudioPlayerContext,
    error::PlayerError,
    source::{
        SourceResolver, SourceResolverHolder, ValidSrc, get_cached_expired_src, get_valid_src,
    },
};

struct ActivePlayer {
    idx: usize,
    listener_handle: AbortHandle,
}

/// Active cross-player volume ramp tasks (e.g. Rodio <-> Spotify) aborted on
/// stop/seek/skip.
struct CrossPlayerFade {
    outgoing: Arc<dyn AudioPlayerContext>,
    outgoing_volume: u8,
    fade_out_task: Option<AbortHandle>,
    fade_in_task: Option<AbortHandle>,
}

impl CrossPlayerFade {
    /// Aborts any active cross-player volume ramps, stops the outgoing player,
    /// and restores its volume.
    #[tracing::instrument(level = "debug", skip_all)]
    async fn stop(mut self) {
        if let Some(handle) = self.fade_out_task.take() {
            handle.abort();
        }
        if let Some(handle) = self.fade_in_task.take() {
            handle.abort();
        }
        if let Err(err) = self.outgoing.stop().await {
            tracing::error!("Failed to stop fading-out player: {:?}", err);
        }
        let _ = self.outgoing.set_volume(self.outgoing_volume).await;
    }
}

struct TransitionState {
    active: ActivePlayer,
    cross_fade: Option<CrossPlayerFade>,
}

/// Spawns an abortable volume ramp on `player` from `from_vol` to `to_vol`,
/// optionally stopping after.
#[tracing::instrument(level = "debug", skip_all)]
fn spawn_volume_ramp(
    player: Arc<dyn AudioPlayerContext>,
    from_vol: u8,
    to_vol: u8,
    duration: Duration,
    stop_and_restore: Option<u8>,
) -> AbortHandle {
    tokio::spawn(
        async move {
            let steps = (duration.as_millis() / 50).clamp(4, 60) as u32;
            let step_dur = duration / steps;
            for step in 1..=steps {
                let frac = step as f32 / steps as f32;
                let vol = (from_vol as f32 + (to_vol as f32 - from_vol as f32) * frac)
                    .round()
                    .clamp(0.0, 100.0) as u8;
                let _ = player.set_volume(vol).await;
                tokio::time::sleep(step_dur).await;
            }
            if let Some(restore_vol) = stop_and_restore {
                let _ = player.stop().await;
                let _ = player.set_volume(restore_vol).await;
            }
        }
        .in_current_span(),
    )
    .abort_handle()
}

#[derive(Debug, Default)]
pub struct ResolvedSongDetails {
    pub duration: Option<Duration>,
    pub playback_url: Option<PlaybackUrl>,
}

pub struct FallbackLoadResult {
    pub extension: Option<String>,
    pub details: ResolvedSongDetails,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CacheSongOutcome {
    Cached,
    AlreadyCached,
    SkippedLocal,
}

/// How a song's source should be resolved.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ResolveMode {
    /// Immediate playback, reusing valid URLs and cached audio.
    Play,
    /// Background prefetch, reusing valid URLs and cached audio.
    Prefetch,
    /// Immediate playback that discards resolved URLs and cached audio.
    Fresh,
}

impl ResolveMode {
    #[tracing::instrument(level = "trace", skip_all)]
    fn is_prefetch(self) -> bool { self == ResolveMode::Prefetch }
}

/// Returns the song's local file source, ignoring any remote playback URL.
#[tracing::instrument(level = "debug", skip_all)]
fn get_local_src(song: &Song) -> Option<(ValidSrc<'static>, ResolvedSongDetails)> {
    match get_valid_src(song) {
        Ok(src @ ValidSrc::Path(_)) => Some((src.into_owned(), ResolvedSongDetails::default())),
        _ => None,
    }
}

/// Drops cached audio stored for `src`.
#[tracing::instrument(level = "debug", skip_all)]
fn invalidate_cached_src(audio_cache: &dyn AudioCacheContext, src: &ValidSrc<'_>) {
    let ValidSrc::Url { url, cache_key, .. } = src else {
        return;
    };
    let key = cache_key
        .as_deref()
        .filter(|key| !key.is_empty())
        .unwrap_or(url.as_ref());
    audio_cache.invalidate_key(key);
}

enum ResolutionAction<'a> {
    SelectOnly,
    Load(&'a mut TransitionState),
}

enum PlayerCandidateFilter<'a> {
    Any,
    OnlyId(&'a str),
    OtherExtensions(&'a HashSet<String>),
}

struct ResolvedTarget {
    idx: usize,
    player: Arc<dyn AudioPlayerContext>,
    src: ValidSrc<'static>,
    url_extension: Option<String>,
    fallback_extension: Option<String>,
    details: ResolvedSongDetails,
}

#[tracing::instrument(level = "debug", skip_all)]
pub(crate) fn playback_url_from_response(resp: &PlaybackDetailsRequestedResponse) -> PlaybackUrl {
    PlaybackUrl {
        url: resp.url.clone(),
        expires_at: resp.expires_at,
        decryption_key: resp.decryption_key.clone(),
        cache_key: resp.cache_key.clone(),
    }
}

#[tracing::instrument(level = "debug", skip_all)]
fn details_from_response(
    resp: PlaybackDetailsRequestedResponse,
) -> (ResolvedSongDetails, ValidSrc<'static>) {
    let duration = resp
        .duration
        .map(|d| Duration::new(d.seconds.max(0) as u64, d.nanos.max(0) as u32));
    let is_widevine = resp.widevine.is_some();
    let playback_url = if is_widevine {
        None
    } else {
        Some(playback_url_from_response(&resp))
    };
    let src = ValidSrc::new_url_with_cache_key(resp.url, resp.decryption_key, resp.cache_key)
        .with_widevine(resp.widevine);
    (
        ResolvedSongDetails {
            duration,
            playback_url,
        },
        src,
    )
}

pub struct MuxPlayer {
    players: RwLock<Vec<Arc<dyn AudioPlayerContext>>>,
    active_idx: AtomicUsize,
    transition: AsyncMutex<TransitionState>,
    audio_config: RwLock<PlaybackAudioConfig>,
    events_tx: RwLock<UnboundedSender<PlayerEvent>>,
    playback_epoch: Arc<AtomicU64>,
    /// Fires when the active backend track reaches EOF (e.g., rodio sink
    /// empties).
    pub on_ended_callback: SubscriberList<()>,
    /// Fires when a pre-queued gapless/crossfade track takes over on the audio
    /// thread (e.g., rodio advances to next sink).
    pub on_transition: SubscriberList<()>,
    /// Emits raw events from active audio backends (e.g., extension players
    /// firing `Ended("track_id")` or `Error(...)`).
    pub on_player_event: SubscriberList<ProtoPlayerEvent>,
    source_resolver: Arc<SourceResolverHolder>,
    audio_cache: RwLock<Arc<dyn AudioCacheContext>>,
    playback_source: RwLock<String>,
    pub on_playback_source_changed: SubscriberList<String>,
    active_cache_key: Arc<RwLock<Option<String>>>,
    prequeued_src: RwLock<Option<ValidSrc<'static>>>,
    cache_status: Arc<RwLock<String>>,
    pub on_cache_status_changed: SubscriberList<String>,
    cache_status_cancel_handle: Mutex<Option<CancelHandle>>,
}

impl MuxPlayer {
    #[tracing::instrument(level = "debug", skip_all)]
    fn spawn_events_listener(
        mut events_rx: UnboundedReceiver<PlayerEvent>,
        epoch: u64,
        playback_epoch: Arc<AtomicU64>,
        on_ended_callback: SubscriberList<()>,
        on_player_event: SubscriberList<ProtoPlayerEvent>,
    ) -> AbortHandle {
        tokio::spawn(
            async move {
                while let Some(event) = events_rx.recv().await {
                    if let Ended(_) = event {
                        if playback_epoch.load(Ordering::SeqCst) != epoch {
                            continue;
                        }
                        on_ended_callback.emit(());
                    }
                    on_player_event.emit(ProtoPlayerEvent { event: Some(event) });
                }
            }
            .in_current_span(),
        )
        .abort_handle()
    }

    #[tracing::instrument(level = "debug", skip_all)]
    fn replace_events_listener(
        &self,
        transition: &mut TransitionState,
        new_events_tx: UnboundedSender<PlayerEvent>,
        new_events_rx: UnboundedReceiver<PlayerEvent>,
    ) {
        let epoch = self.playback_epoch.load(Ordering::SeqCst);
        let new_handle = Self::spawn_events_listener(
            new_events_rx,
            epoch,
            Arc::clone(&self.playback_epoch),
            self.on_ended_callback.clone(),
            self.on_player_event.clone(),
        );
        *self.events_tx.write().unwrap() = new_events_tx;
        transition.active.listener_handle.abort();
        transition.active.listener_handle = new_handle;
    }

    #[tracing::instrument(level = "debug", skip_all)]
    pub fn new_with_contexts(
        on_ended_callback: SubscriberList<()>,
        players: Vec<Arc<dyn AudioPlayerContext>>,
    ) -> Self {
        assert!(
            !players.is_empty(),
            "MuxPlayer requires at least one player"
        );
        let (events_tx, events_rx) = unbounded_channel();
        let on_player_event = SubscriberList::new();
        let playback_epoch = Arc::new(AtomicU64::new(0));
        let listener_handle = Self::spawn_events_listener(
            events_rx,
            0,
            Arc::clone(&playback_epoch),
            on_ended_callback.clone(),
            on_player_event.clone(),
        );

        let on_transition = SubscriberList::new();
        for player in &players {
            if let Some(sub) = player.on_transition_subscriber() {
                let tx = on_transition.clone();
                sub.listen(move |()| tx.emit(()));
            }
        }

        Self {
            players: RwLock::new(players),
            active_idx: AtomicUsize::new(0),
            transition: AsyncMutex::new(TransitionState {
                active: ActivePlayer {
                    idx: 0,
                    listener_handle,
                },
                cross_fade: None,
            }),
            audio_config: RwLock::new(PlaybackAudioConfig::default()),
            events_tx: RwLock::new(events_tx),
            playback_epoch,
            on_ended_callback,
            on_transition,
            on_player_event,
            source_resolver: Arc::new(SourceResolverHolder::new()),
            audio_cache: RwLock::new(Arc::new(NoopAudioCacheContext)),
            playback_source: RwLock::new(String::new()),
            on_playback_source_changed: SubscriberList::new(),
            active_cache_key: Arc::new(RwLock::new(None)),
            prequeued_src: RwLock::new(None),
            cache_status: Arc::new(RwLock::new(String::new())),
            on_cache_status_changed: SubscriberList::new(),
            cache_status_cancel_handle: Mutex::new(None),
        }
    }

    #[tracing::instrument(level = "debug", skip_all)]
    pub fn get_cache_status(&self) -> String { self.cache_status.read().unwrap().clone() }

    #[tracing::instrument(level = "debug", skip_all)]
    fn format_cache_status(status: AudioCacheStatus) -> String {
        match status {
            AudioCacheStatus::None => String::new(),
            AudioCacheStatus::Downloading => "Cache: Downloading".to_string(),
            AudioCacheStatus::Cached => "Cache: Cached".to_string(),
        }
    }

    #[tracing::instrument(level = "debug", skip_all)]
    fn update_cache_status_if_changed(
        cache_status: &RwLock<String>,
        on_cache_status_changed: &SubscriberList<String>,
        status: String,
    ) {
        let changed = {
            let mut guard = cache_status.write().unwrap();
            if *guard == status {
                false
            } else {
                *guard = status.clone();
                true
            }
        };
        if changed {
            on_cache_status_changed.emit(status);
        }
    }

    #[tracing::instrument(level = "debug", skip_all)]
    pub(crate) fn set_cache_status(&self, status: String) {
        Self::update_cache_status_if_changed(
            &self.cache_status,
            &self.on_cache_status_changed,
            status,
        );
    }

    #[tracing::instrument(level = "debug", skip_all)]
    pub(crate) fn clear_cache_status(&self) {
        *self.active_cache_key.write().unwrap() = None;
        self.set_cache_status(String::new());
    }

    #[tracing::instrument(level = "debug", skip_all)]
    fn record_cache_status_for_src(&self, src: &ValidSrc<'_>) {
        match src {
            ValidSrc::Path(_) => {
                self.clear_cache_status();
            }
            ValidSrc::Url {
                url,
                decryption_key,
                cache_key,
                widevine,
            } => {
                let resolved_key = cache_key
                    .as_deref()
                    .filter(|k| !k.is_empty())
                    .unwrap_or(url.as_ref())
                    .to_string();
                *self.active_cache_key.write().unwrap() = Some(resolved_key);
                let audio_cache = Arc::clone(&self.audio_cache.read().unwrap());
                let status = if widevine.is_some() {
                    audio_cache.cache_status_widevine(url.as_ref(), cache_key.as_deref())
                } else {
                    audio_cache.cache_status(
                        url.as_ref(),
                        cache_key.as_deref(),
                        decryption_key.as_deref(),
                    )
                };
                self.set_cache_status(Self::format_cache_status(status));
            }
        }
    }

    #[tracing::instrument(level = "debug", skip_all)]
    pub(crate) fn promote_prequeued_cache_status(&self) {
        if let Some(src) = self.prequeued_src.write().unwrap().take() {
            self.record_cache_status_for_src(&src);
        }
    }

    #[tracing::instrument(level = "debug", skip_all)]
    pub fn get_playback_source(&self) -> String { self.playback_source.read().unwrap().clone() }

    #[tracing::instrument(level = "debug", skip_all)]
    pub(crate) fn set_playback_source(&self, source: String) {
        let changed = {
            let mut guard = self.playback_source.write().unwrap();
            if *guard == source {
                false
            } else {
                *guard = source.clone();
                true
            }
        };
        if changed {
            self.on_playback_source_changed.emit(source);
        }
    }

    #[tracing::instrument(level = "debug", skip_all)]
    fn record_playback_source(&self, url_extension: Option<&str>) {
        let player_id = self.get_active_player_id();
        let player_label = player_id
            .as_deref()
            .map(|id| id.strip_prefix("extension:").unwrap_or(id));
        let source = match (url_extension, player_label) {
            (Some(extension), Some(player)) => {
                format!("Resolved by: {extension} • Player: {player}")
            }
            (Some(extension), None) => format!("Resolved by: {extension}"),
            (None, Some(player)) => format!("Player: {player}"),
            (None, None) => String::new(),
        };
        self.set_playback_source(source);
    }

    #[tracing::instrument(level = "debug", skip_all)]
    pub(crate) fn get_resolver(&self) -> Arc<SourceResolverHolder> { self.source_resolver.clone() }

    #[tracing::instrument(level = "debug", skip_all)]
    pub fn add_player(&self, player: Arc<dyn AudioPlayerContext>) {
        player.set_config(self.get_config());
        if let Some(sub) = player.on_transition_subscriber() {
            let tx = self.on_transition.clone();
            sub.listen(move |()| tx.emit(()));
        }
        let id = player.get_id().to_string();
        let mut players = self.players.write().unwrap();
        players.retain(|existing| existing.get_id() != id);
        players.push(player);
    }

    #[tracing::instrument(level = "debug", skip_all)]
    pub fn set_config(&self, config: PlaybackAudioConfig) {
        *self.audio_config.write().unwrap() = config;
        let players = self.players.read().unwrap().clone();
        for player in players {
            player.set_config(config);
        }
    }

    #[tracing::instrument(level = "debug", skip_all)]
    pub fn invalidate_pending_ended(&self) { self.playback_epoch.fetch_add(1, Ordering::SeqCst); }

    /// Returns `true` while a track load, stop, or crossfade holds the
    /// transition lock.
    #[tracing::instrument(level = "debug", skip_all)]
    pub fn is_transitioning(&self) -> bool { self.transition.try_lock().is_err() }

    #[tracing::instrument(level = "debug", skip_all)]
    pub fn get_config(&self) -> PlaybackAudioConfig { *self.audio_config.read().unwrap() }

    #[tracing::instrument(level = "debug", skip_all)]
    pub fn remove_player(&self, id: &str) {
        let mut players = self.players.write().unwrap();
        players.retain(|existing| existing.get_id() != id);
        if self.active_idx.load(Ordering::Acquire) >= players.len() && !players.is_empty() {
            self.active_idx.store(0, Ordering::Release);
            if let Ok(mut transition) = self.transition.try_lock() {
                transition.active.idx = 0;
            }
        }
    }

    #[tracing::instrument(level = "debug", skip_all)]
    pub fn get_player_ids(&self) -> Vec<String> {
        self.players
            .read()
            .unwrap()
            .iter()
            .map(|p| p.get_id().to_string())
            .collect()
    }

    #[tracing::instrument(level = "debug", skip_all)]
    fn get_active_player(&self) -> Option<Arc<dyn AudioPlayerContext>> {
        let players = self.players.read().unwrap();
        let idx = self.active_idx.load(Ordering::Acquire);
        players.get(idx).cloned()
    }

    #[tracing::instrument(level = "debug", skip_all)]
    pub fn get_active_player_id(&self) -> Option<String> {
        self.get_active_player().map(|p| p.get_id().to_string())
    }

    #[tracing::instrument(level = "debug", skip_all)]
    pub async fn get_player_state(&self) -> PlayerState {
        let Some(player) = self.get_active_player() else {
            return PlayerState::Stopped;
        };
        player
            .get_player_state()
            .await
            .unwrap_or(PlayerState::Stopped)
    }

    #[tracing::instrument(level = "debug", skip_all)]
    pub async fn get_volume(&self) -> u8 {
        let Some(player) = self.get_active_player() else {
            return 100;
        };
        player.get_volume().await.unwrap_or(100)
    }

    #[cfg(test)]
    #[tracing::instrument(level = "debug", skip_all)]
    pub async fn can_play(&self, src: ValidSrc<'_>) -> bool {
        if let Some(player) = self.get_active_player() {
            player.can_play(&src).await
        } else {
            false
        }
    }

    #[tracing::instrument(level = "debug", skip_all)]
    pub fn set_resolver(&self, resolver: Arc<dyn SourceResolver>) {
        self.source_resolver.set_resolver(resolver);
    }

    #[tracing::instrument(level = "debug", skip_all)]
    async fn stop_other_players(&self, transition: &mut TransitionState, keep_idx: Option<usize>) {
        if let Some(fade) = transition.cross_fade.take() {
            fade.stop().await;
        }

        let players = self.players.read().unwrap().clone();
        for (player_idx, other_player) in players.into_iter().enumerate() {
            if Some(player_idx) != keep_idx
                && let Err(err) = other_player.stop().await
            {
                tracing::error!("Failed to stop non-active player {}: {:?}", player_idx, err);
            }
        }
    }

    #[tracing::instrument(level = "debug", skip_all)]
    async fn switch_to_player<'a>(
        &self,
        transition: &mut TransitionState,
        idx: usize,
        player: &Arc<dyn AudioPlayerContext>,
        src: &ValidSrc<'a>,
    ) -> Result<(), PlayerError> {
        let (new_events_tx, new_events_rx) = unbounded_channel();
        let prev_idx = transition.active.idx;
        self.active_idx.store(idx, Ordering::Release);
        if let Err(e) = player.set_src(src.clone(), new_events_tx.clone()).await {
            self.active_idx.store(prev_idx, Ordering::Release);
            return Err(e);
        }

        self.replace_events_listener(transition, new_events_tx, new_events_rx);
        transition.active.idx = idx;
        self.stop_other_players(transition, Some(idx)).await;

        Ok(())
    }

    #[tracing::instrument(level = "debug", skip_all)]
    async fn activate_player_for_src<'a>(
        &self,
        transition: &mut TransitionState,
        idx: usize,
        player: &Arc<dyn AudioPlayerContext>,
        src: &ValidSrc<'a>,
    ) -> Result<(), PlayerError> {
        if idx == transition.active.idx {
            self.stop_other_players(transition, Some(idx)).await;
            let (new_events_tx, new_events_rx) = unbounded_channel();
            player.set_src(src.clone(), new_events_tx.clone()).await?;
            self.replace_events_listener(transition, new_events_tx, new_events_rx);
        } else {
            self.switch_to_player(transition, idx, player, src).await?;
        }
        *self.prequeued_src.write().unwrap() = None;
        self.record_cache_status_for_src(src);
        Ok(())
    }

    #[tracing::instrument(level = "debug", skip_all)]
    fn ordered_candidate_players(
        &self,
        current_idx: usize,
        filter: PlayerCandidateFilter<'_>,
    ) -> Vec<(usize, Arc<dyn AudioPlayerContext>)> {
        let players = self.players.read().unwrap().clone();
        match filter {
            PlayerCandidateFilter::Any => {
                let mut ordered = Vec::with_capacity(players.len());
                if let Some(current_player) = players.get(current_idx) {
                    ordered.push((current_idx, Arc::clone(current_player)));
                }
                for (idx, player) in players.into_iter().enumerate() {
                    if idx != current_idx {
                        ordered.push((idx, player));
                    }
                }
                ordered
            }
            PlayerCandidateFilter::OnlyId(target_id) => players
                .into_iter()
                .enumerate()
                .filter(|(_, player)| player.get_id() == target_id)
                .collect(),
            PlayerCandidateFilter::OtherExtensions(blacklist) => players
                .into_iter()
                .enumerate()
                .filter(|(_, player)| {
                    player
                        .get_id()
                        .strip_prefix("extension:")
                        .is_some_and(|extension| !blacklist.contains(extension))
                })
                .collect(),
        }
    }

    #[tracing::instrument(level = "debug", skip_all)]
    async fn try_candidate_players(
        &self,
        action: &mut ResolutionAction<'_>,
        candidates: Vec<(usize, Arc<dyn AudioPlayerContext>)>,
        src: &ValidSrc<'_>,
        tried: &mut HashSet<(String, String, bool)>,
        is_fresh: bool,
        mut failed_extensions: Option<&mut HashSet<String>>,
    ) -> Result<Option<(usize, Arc<dyn AudioPlayerContext>)>, PlayerError> {
        let src_key = src.inner().into_owned();
        for (idx, player) in candidates {
            let attempt_key = (player.get_id().to_string(), src_key.clone(), is_fresh);
            if !tried.contains(&attempt_key) {
                if !player.can_play(src).await {
                    tried.insert(attempt_key);
                } else {
                    match action {
                        ResolutionAction::SelectOnly => return Ok(Some((idx, player))),
                        ResolutionAction::Load(transition) => {
                            match self
                                .activate_player_for_src(transition, idx, &player, src)
                                .await
                            {
                                Ok(()) => return Ok(Some((idx, player))),
                                Err(PlayerError::WidevineConsentRequired) => {
                                    return Err(PlayerError::WidevineConsentRequired);
                                }
                                Err(err) => {
                                    tracing::error!(
                                        "Failed to set src on player {}: {:?}",
                                        idx,
                                        err
                                    );
                                    tried.insert(attempt_key);
                                    if let Some(ref mut blacklist) = failed_extensions
                                        && let Some(extension) =
                                            player.get_id().strip_prefix("extension:")
                                    {
                                        blacklist.insert(extension.to_string());
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
        Ok(None)
    }

    #[tracing::instrument(level = "debug", skip_all)]
    pub async fn load_src<'a>(&self, src: ValidSrc<'a>) -> Result<(), PlayerError> {
        let mut transition = self.transition.lock().await;
        self.load_src_locked(&mut transition, src).await
    }

    #[tracing::instrument(level = "debug", skip_all)]
    async fn load_src_locked<'a>(
        &self,
        transition: &mut TransitionState,
        src: ValidSrc<'a>,
    ) -> Result<(), PlayerError> {
        let candidates =
            self.ordered_candidate_players(transition.active.idx, PlayerCandidateFilter::Any);
        let mut action = ResolutionAction::Load(transition);
        let mut tried = HashSet::new();
        if self
            .try_candidate_players(&mut action, candidates, &src, &mut tried, false, None)
            .await?
            .is_some()
        {
            return Ok(());
        }
        Err(PlayerError::NoPlayerFound(Box::default()))
    }

    #[tracing::instrument(level = "debug", skip_all)]
    pub async fn load(&self, song: &Song) -> Result<(), PlayerError> {
        let src = get_valid_src(song)?;
        match self.load_src(src).await {
            Ok(()) => Ok(()),
            Err(PlayerError::WidevineConsentRequired) => Err(PlayerError::WidevineConsentRequired),
            Err(_) => Err(PlayerError::NoPlayerFound(Box::new(song.clone()))),
        }
    }

    #[tracing::instrument(level = "trace", skip_all)]
    pub fn is_audio_cache_enabled(&self) -> bool {
        self.audio_cache.read().unwrap().is_enabled()
    }

    #[tracing::instrument(level = "debug", skip_all)]
    pub fn set_audio_cache_context(&self, context: Arc<dyn AudioCacheContext>) {
        if let Some(prev) = self.cache_status_cancel_handle.lock().unwrap().take() {
            prev.cancel();
        }
        *self.audio_cache.write().unwrap() = Arc::clone(&context);
        if let Some(sub) = context.on_cache_status_changed() {
            let active_cache_key = Arc::clone(&self.active_cache_key);
            let cache_status = Arc::clone(&self.cache_status);
            let on_cache_status_changed = self.on_cache_status_changed.clone();
            let handle = sub.listen(move |(key, status)| {
                let matches_active =
                    active_cache_key.read().unwrap().as_deref() == Some(key.as_str());
                if matches_active {
                    Self::update_cache_status_if_changed(
                        &cache_status,
                        &on_cache_status_changed,
                        Self::format_cache_status(status),
                    );
                }
            });
            *self.cache_status_cancel_handle.lock().unwrap() = Some(handle);
        }
        let players = self.players.read().unwrap().clone();
        for player in players {
            player.set_audio_cache_context(Arc::clone(&context));
        }
    }

    #[tracing::instrument(level = "debug", skip_all)]
    pub(crate) fn has_completely_cached_src(&self, song: &Song) -> bool {
        let audio_cache = Arc::clone(&self.audio_cache.read().unwrap());
        if get_cached_expired_src(song, audio_cache.as_ref()).is_some() {
            return true;
        }
        song.song
            .as_ref()
            .and_then(|s| s.id.as_deref())
            .is_some_and(|id| audio_cache.load_offline_widevine_src(id).is_some())
    }

    #[tracing::instrument(level = "debug", skip_all)]
    pub async fn set_src(&self, song: &Song) -> Result<(), PlayerError> {
        self.load_song(song).await
    }

    #[tracing::instrument(level = "debug", skip_all)]
    fn active_idx_for_action(&self, action: &ResolutionAction<'_>) -> usize {
        match action {
            ResolutionAction::SelectOnly => self.active_idx.load(Ordering::Acquire),
            ResolutionAction::Load(transition) => transition.active.idx,
        }
    }

    #[tracing::instrument(level = "debug", skip_all)]
    pub async fn load_song(&self, song: &Song) -> Result<(), PlayerError> {
        self.load_song_with_details(song).await.map(|_| ())
    }

    /// Resolves an existing playback URL or an unexpired encrypted Widevine
    /// prefetch sidecar.
    #[tracing::instrument(level = "debug", skip_all)]
    fn existing_src_with_widevine_cache(
        &self,
        song: &Song,
        audio_cache: &dyn AudioCacheContext,
    ) -> Option<(ValidSrc<'static>, ResolvedSongDetails)> {
        if let Ok(src) = get_valid_src(song) {
            return Some((src.into_owned(), ResolvedSongDetails::default()));
        }
        let song_id = song.song.as_ref()?.id.as_deref()?;
        let resp = audio_cache.load_prefetched_widevine(song_id)?;
        let (details, src) = details_from_response(resp);
        Some((src, details))
    }

    #[tracing::instrument(level = "debug", skip_all)]
    async fn resolve_song_pipeline(
        &self,
        song: &Song,
        action: &mut ResolutionAction<'_>,
        mode: ResolveMode,
    ) -> Result<ResolvedTarget, PlayerError> {
        let current_idx = self.active_idx_for_action(action);
        let mut tried = HashSet::new();
        let audio_cache = Arc::clone(&self.audio_cache.read().unwrap());
        let song_id = song.song.as_ref().and_then(|s| s.id.as_deref());

        let existing_src = match mode {
            ResolveMode::Fresh => get_local_src(song),
            ResolveMode::Play | ResolveMode::Prefetch => {
                self.existing_src_with_widevine_cache(song, audio_cache.as_ref())
            }
        };
        if let Some((src, details)) = existing_src {
            let url_extension = match src {
                ValidSrc::Url { .. } => song.song.as_ref().and_then(|s| s.extension.clone()),
                ValidSrc::Path(_) => None,
            };
            let candidates =
                self.ordered_candidate_players(current_idx, PlayerCandidateFilter::Any);
            if let Some((idx, player)) = self
                .try_candidate_players(action, candidates, &src, &mut tried, false, None)
                .await?
            {
                return Ok(ResolvedTarget {
                    idx,
                    player,
                    src,
                    url_extension,
                    fallback_extension: None,
                    details,
                });
            }
        }

        if let Ok(response) = self.source_resolver.resolve(song, mode.is_prefetch()).await {
            if let Some(id) = song_id
                && response.widevine.is_some()
            {
                audio_cache.store_prefetched_widevine(id, &response);
            }
            let (details, src) = details_from_response(response);
            if mode == ResolveMode::Fresh {
                invalidate_cached_src(audio_cache.as_ref(), &src);
            }
            let candidates =
                self.ordered_candidate_players(current_idx, PlayerCandidateFilter::Any);
            if let Some((idx, player)) = self
                .try_candidate_players(action, candidates, &src, &mut tried, true, None)
                .await?
            {
                return Ok(ResolvedTarget {
                    idx,
                    player,
                    src,
                    url_extension: song.song.as_ref().and_then(|s| s.extension.clone()),
                    fallback_extension: None,
                    details,
                });
            }
        }

        let offline_src = (mode != ResolveMode::Fresh)
            .then(|| {
                get_cached_expired_src(song, audio_cache.as_ref())
                    .map(ValidSrc::into_owned)
                    .or_else(|| song_id.and_then(|id| audio_cache.load_offline_widevine_src(id)))
            })
            .flatten();
        if let Some(src) = offline_src {
            let candidates =
                self.ordered_candidate_players(current_idx, PlayerCandidateFilter::Any);
            if let Some((idx, player)) = self
                .try_candidate_players(action, candidates, &src, &mut tried, false, None)
                .await?
            {
                return Ok(ResolvedTarget {
                    idx,
                    player,
                    src,
                    url_extension: song.song.as_ref().and_then(|s| s.extension.clone()),
                    fallback_extension: None,
                    details: ResolvedSongDetails::default(),
                });
            }
        }

        let origin_extension = song.song.as_ref().and_then(|s| s.extension.as_deref());
        let origin_player_id = origin_extension.map(|ext| format!("extension:{ext}"));
        let candidate_src = song
            .song
            .as_ref()
            .and_then(|s| s.url.as_deref())
            .map(ValidSrc::new_url);

        if let Some(ref target_id) = origin_player_id
            && let Some(ref src) = candidate_src
        {
            let candidates = self
                .ordered_candidate_players(current_idx, PlayerCandidateFilter::OnlyId(target_id));
            if let Some((idx, player)) = self
                .try_candidate_players(action, candidates, src, &mut tried, false, None)
                .await?
            {
                return Ok(ResolvedTarget {
                    idx,
                    player,
                    src: src.clone().into_owned(),
                    url_extension: None,
                    fallback_extension: None,
                    details: ResolvedSongDetails::default(),
                });
            }
        }

        // 4. If no, fall back to other extensions to handle the song
        let mut blacklist = HashSet::new();
        if let Some(extension) = origin_extension {
            blacklist.insert(extension.to_string());
        }
        self.try_fallback_sources(
            action,
            song,
            &mut blacklist,
            candidate_src.as_ref(),
            &mut tried,
            mode,
        )
        .await
    }

    #[tracing::instrument(level = "debug", skip_all)]
    pub async fn load_song_with_details(
        &self,
        song: &Song,
    ) -> Result<ResolvedSongDetails, PlayerError> {
        let mut transition = self.transition.lock().await;
        let mut action = ResolutionAction::Load(&mut transition);
        let resolved =
            Box::pin(self.resolve_song_pipeline(song, &mut action, ResolveMode::Play)).await?;
        self.record_playback_source(resolved.url_extension.as_deref());
        Ok(resolved.details)
    }

    /// Loads `song` while ignoring previously resolved URLs and cached audio.
    #[tracing::instrument(level = "debug", skip_all)]
    pub async fn load_song_fresh_with_details(
        &self,
        song: &Song,
    ) -> Result<ResolvedSongDetails, PlayerError> {
        let mut transition = self.transition.lock().await;
        let mut action = ResolutionAction::Load(&mut transition);
        let resolved =
            Box::pin(self.resolve_song_pipeline(song, &mut action, ResolveMode::Fresh)).await?;
        self.record_playback_source(resolved.url_extension.as_deref());
        Ok(resolved.details)
    }

    #[tracing::instrument(level = "debug", skip_all)]
    async fn try_fallback_url_resolvers(
        &self,
        action: &mut ResolutionAction<'_>,
        song: &Song,
        blacklist: &mut HashSet<String>,
        tried: &mut HashSet<(String, String, bool)>,
        mode: ResolveMode,
    ) -> Result<Option<ResolvedTarget>, PlayerError> {
        let current_idx = self.active_idx_for_action(action);
        let audio_cache = Arc::clone(&self.audio_cache.read().unwrap());
        let song_id = song.song.as_ref().and_then(|s| s.id.as_deref());
        loop {
            let excluded: Vec<String> = blacklist.iter().cloned().collect();
            let Ok(resolved) = self
                .source_resolver
                .resolve_fallback_excluding(song, mode.is_prefetch(), &excluded)
                .await
            else {
                return Ok(None);
            };
            if let Some(id) = song_id
                && resolved.response.widevine.is_some()
            {
                audio_cache.store_prefetched_widevine(id, &resolved.response);
            }
            let (details, src) = details_from_response(resolved.response);
            if mode == ResolveMode::Fresh {
                invalidate_cached_src(audio_cache.as_ref(), &src);
            }
            let candidates =
                self.ordered_candidate_players(current_idx, PlayerCandidateFilter::Any);
            if let Some((idx, player)) = self
                .try_candidate_players(action, candidates, &src, tried, true, None)
                .await?
            {
                return Ok(Some(ResolvedTarget {
                    idx,
                    player,
                    src,
                    url_extension: resolved.extension.clone(),
                    fallback_extension: resolved.extension,
                    details,
                }));
            }
            let Some(extension) = resolved.extension else {
                return Ok(None);
            };
            blacklist.insert(extension);
        }
    }

    #[tracing::instrument(level = "debug", skip_all)]
    async fn try_fallback_player_providers(
        &self,
        action: &mut ResolutionAction<'_>,
        blacklist: &mut HashSet<String>,
        candidate_src: Option<&ValidSrc<'_>>,
        tried: &mut HashSet<(String, String, bool)>,
    ) -> Result<Option<ResolvedTarget>, PlayerError> {
        let Some(src) = candidate_src else {
            return Ok(None);
        };
        let current_idx = self.active_idx_for_action(action);
        let candidates = self.ordered_candidate_players(
            current_idx,
            PlayerCandidateFilter::OtherExtensions(blacklist),
        );
        let Some((idx, player)) = self
            .try_candidate_players(action, candidates, src, tried, false, Some(blacklist))
            .await?
        else {
            return Ok(None);
        };
        let fallback_extension = player
            .get_id()
            .strip_prefix("extension:")
            .map(str::to_string);
        Ok(Some(ResolvedTarget {
            idx,
            player,
            src: src.clone().into_owned(),
            url_extension: None,
            fallback_extension,
            details: ResolvedSongDetails::default(),
        }))
    }

    #[tracing::instrument(level = "debug", skip_all)]
    async fn try_fallback_sources(
        &self,
        action: &mut ResolutionAction<'_>,
        song: &Song,
        blacklist: &mut HashSet<String>,
        candidate_src: Option<&ValidSrc<'_>>,
        tried: &mut HashSet<(String, String, bool)>,
        mode: ResolveMode,
    ) -> Result<ResolvedTarget, PlayerError> {
        if let Some(resolved) = self
            .try_fallback_url_resolvers(action, song, blacklist, tried, mode)
            .await?
        {
            return Ok(resolved);
        }
        if let Some(resolved) = self
            .try_fallback_player_providers(action, blacklist, candidate_src, tried)
            .await?
        {
            return Ok(resolved);
        }
        Err(PlayerError::NoPlayerFound(Box::new(song.clone())))
    }

    #[tracing::instrument(level = "debug", skip_all)]
    pub async fn load_song_fallback(
        &self,
        song: &Song,
        blacklist: &mut HashSet<String>,
    ) -> Result<FallbackLoadResult, PlayerError> {
        let mut transition = self.transition.lock().await;
        if let Some(extension) = self
            .get_active_player_id()
            .as_deref()
            .and_then(|id| id.strip_prefix("extension:"))
        {
            blacklist.insert(extension.to_string());
        } else if let Some(extension) = song.song.as_ref().and_then(|s| s.extension.as_deref()) {
            blacklist.insert(extension.to_string());
        }
        let candidate_src = song
            .song
            .as_ref()
            .and_then(|s| s.url.as_deref())
            .map(ValidSrc::new_url);
        let mut action = ResolutionAction::Load(&mut transition);
        let mut tried = HashSet::new();
        let resolved = Box::pin(self.try_fallback_sources(
            &mut action,
            song,
            blacklist,
            candidate_src.as_ref(),
            &mut tried,
            ResolveMode::Play,
        ))
        .await?;
        self.record_playback_source(resolved.url_extension.as_deref());
        Ok(FallbackLoadResult {
            extension: resolved.fallback_extension,
            details: resolved.details,
        })
    }

    #[tracing::instrument(level = "debug", skip_all)]
    pub(crate) async fn has_playable_existing_src(&self, song: &Song) -> bool {
        let current_idx = self.active_idx.load(Ordering::Acquire);
        let mut action = ResolutionAction::SelectOnly;
        let mut tried = HashSet::new();
        let audio_cache = Arc::clone(&self.audio_cache.read().unwrap());
        if let Some((src, _)) = self.existing_src_with_widevine_cache(song, audio_cache.as_ref()) {
            let candidates =
                self.ordered_candidate_players(current_idx, PlayerCandidateFilter::Any);
            if matches!(
                self.try_candidate_players(&mut action, candidates, &src, &mut tried, false, None)
                    .await,
                Ok(Some(_))
            ) {
                return true;
            }
        }
        let offline_src = get_cached_expired_src(song, audio_cache.as_ref())
            .map(ValidSrc::into_owned)
            .or_else(|| {
                song.song
                    .as_ref()
                    .and_then(|s| s.id.as_deref())
                    .and_then(|id| audio_cache.load_offline_widevine_src(id))
            });
        if let Some(src) = offline_src {
            let candidates =
                self.ordered_candidate_players(current_idx, PlayerCandidateFilter::Any);
            if matches!(
                self.try_candidate_players(&mut action, candidates, &src, &mut tried, false, None)
                    .await,
                Ok(Some(_))
            ) {
                return true;
            }
        }
        false
    }

    #[tracing::instrument(level = "debug", skip_all)]
    pub(crate) async fn resolve_song_for_prefetch(
        &self,
        song: &Song,
    ) -> Result<ResolvedSongDetails, PlayerError> {
        let mut action = ResolutionAction::SelectOnly;
        let resolved =
            Box::pin(self.resolve_song_pipeline(song, &mut action, ResolveMode::Prefetch)).await?;
        Ok(resolved.details)
    }

    #[tracing::instrument(level = "debug", skip_all)]
    async fn resolve_song_target(
        &self,
        song: &Song,
        mode: ResolveMode,
    ) -> Result<(usize, Arc<dyn AudioPlayerContext>, ValidSrc<'static>), PlayerError> {
        let mut action = ResolutionAction::SelectOnly;
        let resolved = Box::pin(self.resolve_song_pipeline(song, &mut action, mode)).await?;
        Ok((resolved.idx, resolved.player, resolved.src))
    }

    /// Prefetches `song` on the active player so its transition sources can
    /// consume it.
    #[tracing::instrument(level = "debug", skip_all)]
    pub async fn prefetch_next_song(&self, song: &Song) -> Result<bool, PlayerError> {
        let (target_idx, target_player, src) = self
            .resolve_song_target(song, ResolveMode::Prefetch)
            .await?;
        let current_idx = self.active_idx.load(Ordering::Acquire);
        if target_idx != current_idx {
            return Ok(false);
        }
        let events_tx = self.events_tx.read().unwrap().clone();
        let prefetched = target_player.prefetch_next(src.clone(), events_tx).await?;
        if prefetched {
            *self.prequeued_src.write().unwrap() = Some(src);
        }
        Ok(prefetched)
    }

    /// Clears any prefetched track on the active player.
    #[tracing::instrument(level = "debug", skip_all)]
    pub async fn cancel_prefetch(&self) -> Result<(), PlayerError> {
        *self.prequeued_src.write().unwrap() = None;
        if let Some(player) = self.get_active_player() {
            player.cancel_prefetch().await?;
        }
        Ok(())
    }

    /// Crossfades within the same player via
    /// `AudioPlayerContext::crossfade_to`.
    #[tracing::instrument(level = "debug", skip_all)]
    async fn crossfade_same_player<'a>(
        &self,
        transition: &mut TransitionState,
        player: &Arc<dyn AudioPlayerContext>,
        src: ValidSrc<'a>,
        duration: Duration,
    ) -> Result<bool, PlayerError> {
        let (new_events_tx, new_events_rx) = unbounded_channel();
        if !player
            .crossfade_to(src, duration, new_events_tx.clone())
            .await?
        {
            return Ok(false);
        }
        self.replace_events_listener(transition, new_events_tx, new_events_rx);
        Ok(true)
    }

    /// Crossfades across two different players using abortable volume ramps.
    #[tracing::instrument(level = "debug", skip_all)]
    async fn crossfade_across_players<'a>(
        &self,
        transition: &mut TransitionState,
        target_idx: usize,
        target_player: &Arc<dyn AudioPlayerContext>,
        src: ValidSrc<'a>,
        duration: Duration,
    ) -> Result<bool, PlayerError> {
        if let Some(prev) = transition.cross_fade.take() {
            prev.stop().await;
        }
        let current_player = self.get_active_player();
        let target_vol = target_player.get_volume().await.unwrap_or(100);
        let (new_events_tx, new_events_rx) = unbounded_channel();
        if !duration.is_zero() && target_vol > 0 {
            let _ = target_player.set_volume(0).await;
        }
        target_player.set_src(src, new_events_tx.clone()).await?;
        target_player.play().await?;

        let fade_in_task = (!duration.is_zero() && target_vol > 0)
            .then(|| spawn_volume_ramp(Arc::clone(target_player), 0, target_vol, duration, None));

        if let Some(current) = current_player {
            let current_vol = current.get_volume().await.unwrap_or(100);
            if duration.is_zero() || current_vol == 0 {
                let _ = current.stop().await;
            } else {
                let fade_out_task = Some(spawn_volume_ramp(
                    Arc::clone(&current),
                    current_vol,
                    0,
                    duration,
                    Some(current_vol),
                ));
                transition.cross_fade = Some(CrossPlayerFade {
                    outgoing: current,
                    outgoing_volume: current_vol,
                    fade_out_task,
                    fade_in_task,
                });
            }
        }

        self.replace_events_listener(transition, new_events_tx, new_events_rx);
        transition.active.idx = target_idx;
        self.active_idx.store(target_idx, Ordering::Release);
        Ok(true)
    }

    /// Crossfades to `song` over `duration`: delegates same-player crossfade to
    /// `crossfade_to` and uses abortable volume ramps for cross-player
    /// transitions.
    #[tracing::instrument(level = "debug", skip_all)]
    pub async fn crossfade_to_song(
        &self,
        song: &Song,
        duration: Duration,
    ) -> Result<bool, PlayerError> {
        let mut transition = self.transition.lock().await;
        let (target_idx, target_player, src) =
            self.resolve_song_target(song, ResolveMode::Play).await?;
        let transitioned = if target_idx == transition.active.idx {
            self.crossfade_same_player(&mut transition, &target_player, src.clone(), duration)
                .await?
        } else {
            self.crossfade_across_players(
                &mut transition,
                target_idx,
                &target_player,
                src.clone(),
                duration,
            )
            .await?
        };
        if transitioned {
            *self.prequeued_src.write().unwrap() = None;
            self.record_cache_status_for_src(&src);
        }
        Ok(transitioned)
    }

    #[tracing::instrument(level = "debug", skip_all)]
    fn is_song_id_cached(song: &Song, audio_cache: &dyn AudioCacheContext) -> bool {
        let Some(inner) = song.song.as_ref() else {
            return false;
        };
        let Some(song_id) = inner.id.as_deref().filter(|id| !id.is_empty()) else {
            return false;
        };
        if audio_cache.is_completely_cached("", Some(song_id), None) {
            return true;
        }
        if let Some(ext) = inner.extension.as_deref().filter(|ext| !ext.is_empty())
            && let Some(stripped) = song_id.strip_prefix(&format!("{ext}:"))
            && !stripped.is_empty()
            && audio_cache.is_completely_cached("", Some(stripped), None)
        {
            return true;
        }
        false
    }

    /// Downloads and commits a remote song's entire audio stream into the disk
    /// cache. Local files are skipped cleanly.
    #[tracing::instrument(level = "debug", skip_all)]
    pub async fn cache_song(&self, song: &Song) -> Result<CacheSongOutcome, PlayerError> {
        let resolved_src = match get_valid_src(song) {
            Ok(ValidSrc::Path(_)) => return Ok(CacheSongOutcome::SkippedLocal),
            Ok(src) => src.into_owned(),
            Err(_) => {
                let cache = Arc::clone(&*self.audio_cache.read().unwrap());
                if Self::is_song_id_cached(song, cache.as_ref()) {
                    return Ok(CacheSongOutcome::AlreadyCached);
                }
                if let Some(cached_src) = get_cached_expired_src(song, cache.as_ref()) {
                    cached_src.into_owned()
                } else {
                    let resp = match self.source_resolver.resolve(song, true).await {
                        Ok(resp) if !resp.url.is_empty() => resp,
                        _ => {
                            self.source_resolver
                                .resolve_fallback_excluding(song, true, &[])
                                .await?
                                .response
                        }
                    };
                    if resp.url.is_empty() {
                        return Err(PlayerError::NoSrcFound(Box::new(song.clone())));
                    }
                    let (_, src) = details_from_response(resp);
                    src
                }
            }
        };

        let is_widevine = resolved_src.widevine().is_some();
        let (url, decryption_key, cache_key) = match resolved_src {
            ValidSrc::Path(_) => return Ok(CacheSongOutcome::SkippedLocal),
            ValidSrc::Url {
                url,
                decryption_key,
                cache_key,
                ..
            } => (url, decryption_key, cache_key),
        };

        let cache = Arc::clone(&*self.audio_cache.read().unwrap());
        if let Some(cache_key) = cache_key.as_deref()
            && !cache_key.is_empty()
        {
            cache.register_key(url.as_ref(), cache_key);
        }
        if cache.is_completely_cached(
            url.as_ref(),
            cache_key.as_deref(),
            decryption_key.as_deref(),
        ) {
            return Ok(CacheSongOutcome::AlreadyCached);
        }

        let url_owned = url.into_owned();
        let decryption_owned = decryption_key.clone();
        tokio::task::spawn_blocking(move || -> Result<(), std::io::Error> {
            let mut stream = if is_widevine {
                cache.open_widevine_stream(&url_owned)?
            } else {
                cache.open_stream(&url_owned, decryption_owned.as_deref())?
            };
            std::io::copy(&mut stream, &mut std::io::sink())?;
            Ok(())
        })
        .await
        .map_err(|error| PlayerError::PlaybackUrlResolutionFailed(error.to_string()))?
        .map_err(|error| PlayerError::PlaybackUrlResolutionFailed(error.to_string()))?;

        Ok(CacheSongOutcome::Cached)
    }

    #[tracing::instrument(level = "debug", skip_all)]
    pub async fn play(&self) -> Result<(), PlayerError> {
        let Some(player) = self.get_active_player() else {
            return Err(PlayerError::NoActivePlayer);
        };
        let outgoing = self
            .transition
            .lock()
            .await
            .cross_fade
            .as_ref()
            .map(|f| Arc::clone(&f.outgoing));
        if let Some(outgoing) = outgoing {
            let _ = outgoing.play().await;
        }
        player.play().await
    }

    #[tracing::instrument(level = "debug", skip_all)]
    pub async fn pause(&self) -> Result<(), PlayerError> {
        let Some(player) = self.get_active_player() else {
            return Err(PlayerError::NoActivePlayer);
        };
        let outgoing = self
            .transition
            .lock()
            .await
            .cross_fade
            .as_ref()
            .map(|f| Arc::clone(&f.outgoing));
        if let Some(outgoing) = outgoing {
            let _ = outgoing.pause().await;
        }
        player.pause().await
    }

    #[tracing::instrument(level = "debug", skip_all)]
    pub async fn stop(&self) -> Result<(), PlayerError> {
        let mut transition = self.transition.lock().await;
        let active_player = self.get_active_player();
        self.stop_other_players(&mut transition, None).await;
        *self.prequeued_src.write().unwrap() = None;
        self.set_playback_source(String::new());
        self.clear_cache_status();
        if active_player.is_none() {
            return Err(PlayerError::NoActivePlayer);
        }
        Ok(())
    }

    #[tracing::instrument(level = "debug", skip_all)]
    pub async fn set_volume(&self, volume: u8) -> Result<(), PlayerError> {
        let Some(player) = self.get_active_player() else {
            return Err(PlayerError::NoActivePlayer);
        };
        let outgoing = self
            .transition
            .lock()
            .await
            .cross_fade
            .as_ref()
            .map(|f| Arc::clone(&f.outgoing));
        if let Some(outgoing) = outgoing {
            let _ = outgoing.set_volume(volume).await;
        }
        player.set_volume(volume).await
    }

    #[tracing::instrument(level = "debug", skip_all)]
    pub async fn seek(&self, position: Duration) -> Result<(), PlayerError> {
        if let Some(fade) = self.transition.lock().await.cross_fade.take() {
            fade.stop().await;
        }
        let Some(player) = self.get_active_player() else {
            return Err(PlayerError::NoActivePlayer);
        };
        player.seek(position).await
    }

    #[tracing::instrument(level = "debug", skip_all)]
    pub fn get_current_pos(&self) -> Result<Duration, PlayerError> {
        let Some(player) = self.get_active_player() else {
            return Ok(Duration::default());
        };
        player.get_current_pos()
    }
}
