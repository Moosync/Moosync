use std::{
    env,
    future::pending,
    num::NonZero,
    path::PathBuf,
    sync::{
        Arc, Mutex, RwLock,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

use async_trait::async_trait;
use extensions_proto::moosync::types::{PlayerState, player_event::Event as PlayerEvent};
use rodio::{
    DeviceSinkBuilder, MixerDeviceSink, Player, Source,
    cpal::{Error as CpalError, ErrorKind as CpalErrorKind},
};
use tokio::sync::{Notify, RwLock as AsyncRwLock, mpsc::UnboundedSender};
use tracing::Instrument;
use types::{
    player::{AudioCacheContext, PlaybackAudioConfig},
    subscription::SubscriberList,
};

use crate::{
    cache::{NoopAudioCacheContext, dash::is_dash_url, hls::is_hls_url},
    context::AudioPlayerContext,
    error::PlayerError,
    rodio::{
        buffered::BufferedSource,
        crossfade::{CrossfadeControl, CrossfadeSource},
        decoder::FFMPEGDecoder,
        gapless::GaplessSource,
        get_system_sample_rate,
        normalization::{NormalizationConfigHandle, NormalizedSource},
        prefetch::{PrefetchSlot, PrefetchedTrack},
        sabr::config::is_sabr_url,
        widevine::WidevineManager,
    },
    source::ValidSrc,
};

pub const RODIO_PLAYER_ID: &str = "rodio";
const DEFAULT_SEEK_TIMEOUT: Duration = Duration::from_secs(10);

pub(super) struct SinkHealth {
    invalidated: AtomicBool,
    notify: Notify,
}

impl SinkHealth {
    #[tracing::instrument(level = "debug", skip_all)]
    pub(super) fn new() -> Self {
        Self {
            invalidated: AtomicBool::new(false),
            notify: Notify::new(),
        }
    }

    #[tracing::instrument(level = "trace", skip_all)]
    pub(super) fn is_invalidated(&self) -> bool { self.invalidated.load(Ordering::Acquire) }

    #[tracing::instrument(level = "debug", skip_all)]
    pub(super) fn mark_invalidated(&self) {
        if !self.invalidated.swap(true, Ordering::AcqRel) {
            self.notify.notify_waiters();
        }
    }

    #[tracing::instrument(level = "debug", skip_all)]
    pub(super) async fn wait_invalidated(&self) {
        let notified = self.notify.notified();
        tokio::pin!(notified);
        notified.as_mut().enable();
        if self.is_invalidated() {
            return;
        }
        notified.await;
    }
}

pub(super) struct OutputSink {
    pub(super) stream: Option<MixerDeviceSink>,
    pub(super) health: Arc<SinkHealth>,
}

impl OutputSink {
    #[tracing::instrument(level = "debug", skip_all)]
    fn take_stream(&mut self) -> Option<MixerDeviceSink> { self.stream.take() }
}

pub(super) struct AudioDeck {
    pub(super) sink: Option<OutputSink>,
    pub(super) active_player: Option<Player>,
    crossfade_control: Option<Arc<CrossfadeControl>>,
    volume: u8,
    load_generation: u64,
}

impl AudioDeck {
    #[tracing::instrument(level = "debug", skip_all)]
    fn new() -> Self {
        Self {
            sink: None,
            active_player: None,
            crossfade_control: None,
            volume: 100,
            load_generation: 0,
        }
    }

    #[tracing::instrument(level = "trace", skip_all)]
    fn is_sink_invalidated(&self) -> bool {
        self.sink
            .as_ref()
            .is_some_and(|sink| sink.health.is_invalidated())
    }

    #[tracing::instrument(level = "trace", skip_all)]
    fn sink_health(&self) -> Option<Arc<SinkHealth>> {
        self.sink.as_ref().map(|sink| Arc::clone(&sink.health))
    }

    #[tracing::instrument(level = "trace", skip_all)]
    fn healthy_stream(&self) -> Option<&MixerDeviceSink> {
        let sink = self.sink.as_ref()?;
        if sink.health.is_invalidated() {
            return None;
        }
        sink.stream.as_ref()
    }

    #[tracing::instrument(level = "trace", skip_all)]
    fn healthy_sample_rate(&self) -> Option<u32> {
        self.healthy_stream()
            .map(|stream| stream.config().sample_rate().get())
    }
}

pub(super) struct PipelineState {
    pub(super) prefetch: Arc<PrefetchSlot>,
    pub(super) active_events_tx: Arc<Mutex<Option<UnboundedSender<PlayerEvent>>>>,
    norm_config: Arc<NormalizationConfigHandle>,
    audio_cache: RwLock<Arc<dyn AudioCacheContext>>,
    pub(super) seek_timeout: Duration,
}

impl PipelineState {
    #[tracing::instrument(level = "debug", skip_all)]
    fn new(default_cfg: PlaybackAudioConfig) -> Self {
        Self {
            prefetch: Arc::new(PrefetchSlot::new(default_cfg)),
            active_events_tx: Arc::new(Mutex::new(None)),
            norm_config: Arc::new(NormalizationConfigHandle::new(
                default_cfg.volume_normalization,
                default_cfg.target_lufs,
            )),
            audio_cache: RwLock::new(Arc::new(NoopAudioCacheContext)),
            seek_timeout: DEFAULT_SEEK_TIMEOUT,
        }
    }
}

pub struct RodioPlayerContext {
    pub(super) deck: AsyncRwLock<AudioDeck>,
    pub(super) pipeline: PipelineState,
    widevine: Arc<WidevineManager>,
    #[cfg(target_os = "android")]
    android_context: Option<types::android::AndroidJNIContext>,
}

#[tracing::instrument(level = "debug", skip_all)]
pub(super) fn is_fatal_stream_error(err: &CpalError) -> bool {
    matches!(
        err.kind(),
        CpalErrorKind::DeviceNotAvailable
            | CpalErrorKind::StreamInvalidated
            | CpalErrorKind::HostUnavailable
    )
}

#[tracing::instrument(level = "debug", skip_all)]
fn emit_pause(active_events_tx: &Mutex<Option<UnboundedSender<PlayerEvent>>>) {
    if let Some(ref tx) = *active_events_tx.lock().unwrap() {
        let _ = tx.send(PlayerEvent::Pause(true));
    }
}

#[tracing::instrument(level = "debug", skip_all)]
pub(super) fn handle_stream_error(
    err: &CpalError,
    health: &SinkHealth,
    active_events_tx: &Mutex<Option<UnboundedSender<PlayerEvent>>>,
) {
    if is_fatal_stream_error(err) {
        tracing::error!("Audio output stream lost ({:?}): {}", err.kind(), err);
        health.mark_invalidated();
        emit_pause(active_events_tx);
    } else {
        tracing::warn!(
            "Non-fatal audio output stream error ({:?}): {}",
            err.kind(),
            err
        );
    }
}

#[tracing::instrument(level = "debug", skip_all)]
fn open_device_sink(
    safe_rate: NonZero<u32>,
    health: Arc<SinkHealth>,
    active_events_tx: Arc<Mutex<Option<UnboundedSender<PlayerEvent>>>>,
) -> Result<MixerDeviceSink, PlayerError> {
    let error_callback = move |err: CpalError| {
        handle_stream_error(&err, &health, &active_events_tx);
    };

    let device_builder = DeviceSinkBuilder::from_default_device()
        .map_err(|e| PlayerError::AudioDevice(e.to_string()))?;
    let mut sink = match device_builder
        .with_sample_rate(safe_rate)
        .with_error_callback(error_callback.clone())
        .open_stream()
    {
        Ok(sink) => sink,
        Err(_) => DeviceSinkBuilder::from_default_device()
            .map_err(|e| PlayerError::AudioDevice(e.to_string()))?
            .with_error_callback(error_callback)
            .open_sink_or_fallback()
            .map_err(|e| PlayerError::AudioDevice(e.to_string()))?,
    };
    sink.log_on_drop(false);
    let cfg = sink.config();
    tracing::trace!(
        "Sink requested rate={}, actual channels={}, sample_rate={}, format={:?}",
        safe_rate.get(),
        cfg.channel_count(),
        cfg.sample_rate().get(),
        cfg.sample_format()
    );
    Ok(sink)
}

#[tracing::instrument(level = "debug", skip_all)]
fn drop_stream_async(stream: Option<MixerDeviceSink>) {
    if let Some(dead_stream) = stream {
        tokio::task::spawn_blocking(move || drop(dead_stream));
    }
}

impl Default for RodioPlayerContext {
    #[tracing::instrument(level = "debug", skip_all)]
    fn default() -> Self { Self::new() }
}

impl RodioPlayerContext {
    /// Creates a new Rodio playback context storing Widevine state under a temp
    /// directory.
    #[tracing::instrument(level = "debug", skip_all)]
    pub fn new() -> Self { Self::new_with_data_dir(env::temp_dir().join("moosync_rodio")) }

    /// Creates a new Rodio playback context storing Widevine CDM/licenses under
    /// `data_dir`.
    #[tracing::instrument(level = "debug", skip_all)]
    pub fn new_with_data_dir(data_dir: PathBuf) -> Self {
        Self {
            deck: AsyncRwLock::new(AudioDeck::new()),
            pipeline: PipelineState::new(PlaybackAudioConfig::default()),
            widevine: WidevineManager::new(
                data_dir,
                #[cfg(target_os = "android")]
                None,
            ),
            #[cfg(target_os = "android")]
            android_context: None,
        }
    }

    #[cfg(target_os = "android")]
    #[tracing::instrument(level = "debug", skip_all)]
    pub fn new_with_android(
        data_dir: PathBuf,
        android_context: types::android::AndroidJNIContext,
    ) -> Self {
        Self {
            deck: AsyncRwLock::new(AudioDeck::new()),
            pipeline: PipelineState::new(PlaybackAudioConfig::default()),
            widevine: WidevineManager::new(data_dir, Some(android_context.clone())),
            android_context: Some(android_context),
        }
    }

    /// Returns the shared [`WidevineManager`] owned by this playback context.
    #[tracing::instrument(level = "trace", skip_all)]
    pub fn widevine(&self) -> Arc<WidevineManager> { Arc::clone(&self.widevine) }

    #[tracing::instrument(level = "debug", skip_all)]
    async fn ensure_sink(&self) -> Result<u32, PlayerError> {
        if let Some(rate) = self.deck.read().await.healthy_sample_rate() {
            return Ok(rate);
        }

        let old_stream = {
            let mut deck = self.deck.write().await;
            if let Some(rate) = deck.healthy_sample_rate() {
                return Ok(rate);
            }
            let replaced = deck.sink.take();
            if replaced.is_some() {
                self.pipeline.prefetch.clear();
            }
            replaced.and_then(|mut sink| sink.take_stream())
        };
        drop_stream_async(old_stream);

        let health = Arc::new(SinkHealth::new());
        let health_for_open = Arc::clone(&health);
        let events_tx_for_open = Arc::clone(&self.pipeline.active_events_tx);
        let new_stream = tokio::task::spawn_blocking(move || {
            let system_rate = get_system_sample_rate().max(1);
            let safe_rate = NonZero::new(system_rate).expect("Sample rate is clamped to 1");
            open_device_sink(safe_rate, health_for_open, events_tx_for_open)
        })
        .await
        .map_err(|err| PlayerError::AudioDevice(format!("Sink open task failed: {err}")))??;

        let new_rate = new_stream.config().sample_rate().get();
        let mut deck = self.deck.write().await;
        if let Some(rate) = deck.healthy_sample_rate() {
            drop(deck);
            drop_stream_async(Some(new_stream));
            return Ok(rate);
        }
        deck.sink = Some(OutputSink {
            stream: Some(new_stream),
            health,
        });
        Ok(new_rate)
    }

    #[cfg(target_os = "android")]
    #[tracing::instrument(level = "debug", skip_all)]
    fn open_android_content_decoder(
        &self,
        src_url: &str,
        output_sample_rate: u32,
    ) -> Result<FFMPEGDecoder, PlayerError> {
        let Some(ref android_context) = self.android_context else {
            return Err(PlayerError::Custom(
                "Android JNI context unavailable for content URI".to_string(),
            ));
        };
        let activity = android_context.activity.clone();
        let android_ctx = android_context.clone();
        let fd: i32 = android_ctx
            .call_static(
                "app.moosync.android.scanner.MediaScanner",
                "openContentFd",
                (&activity, src_url),
            )
            .map_err(|e| {
                PlayerError::Custom(format!("Failed to open content URI {src_url}: {e:?}"))
            })?;
        if fd < 0 {
            return Err(PlayerError::Custom(format!(
                "Failed to open content URI {src_url}"
            )));
        }
        // SAFETY: MediaScanner.openContentFd detaches and transfers ownership
        // of a valid FD.
        let owned_fd = unsafe { std::os::fd::FromRawFd::from_raw_fd(fd) };
        FFMPEGDecoder::open_fd(owned_fd, output_sample_rate).map_err(Into::into)
    }

    #[tracing::instrument(level = "debug", skip_all)]
    async fn open_decoder(
        &self,
        src: ValidSrc<'_>,
        output_sample_rate: u32,
    ) -> Result<FFMPEGDecoder, PlayerError> {
        let audio_cache = Arc::clone(&self.pipeline.audio_cache.read().unwrap());
        if let Some(cache_key) = src.cache_key() {
            audio_cache.register_key(&src.inner(), &cache_key);
        }

        let src_url = src.inner().into_owned();
        let decryption_key = src.decryption_key().map(|k| k.into_owned());
        let cache_key = src.cache_key().map(|k| k.into_owned());

        if let Some(widevine_config) = src.widevine() {
            return FFMPEGDecoder::open_widevine(
                &src_url,
                widevine_config,
                output_sample_rate,
                &self.widevine,
                Some(audio_cache),
                cache_key.as_deref(),
            )
            .await
            .map_err(Into::into);
        }

        #[cfg(target_os = "android")]
        if src_url.starts_with("content://") {
            return self.open_android_content_decoder(&src_url, output_sample_rate);
        }

        tokio::task::spawn_blocking(move || {
            FFMPEGDecoder::open(
                &src_url,
                decryption_key.as_deref(),
                output_sample_rate,
                Some(audio_cache.as_ref()),
            )
        })
        .await
        .map_err(|err| PlayerError::DecoderError(err.to_string()))?
        .map_err(Into::into)
    }

    /// Wraps a decoded `FFMPEGDecoder` with normalization into a
    /// `PrefetchedTrack`.
    #[tracing::instrument(level = "debug", skip_all)]
    async fn build_prefetched_track(
        &self,
        src_key: String,
        decoder: FFMPEGDecoder,
        events_tx: UnboundedSender<PlayerEvent>,
    ) -> Result<PrefetchedTrack, PlayerError> {
        let replay_gain = decoder.replay_gain();
        let total_duration = decoder.total_duration();
        let norm_config = Arc::clone(&self.pipeline.norm_config);
        let normalized = tokio::task::spawn_blocking(move || {
            let buffered = BufferedSource::new(decoder);
            NormalizedSource::new(buffered, replay_gain, norm_config)
        })
        .await
        .map_err(|err| PlayerError::DecoderError(err.to_string()))?;
        Ok(PrefetchedTrack {
            src_key,
            source: Box::new(normalized),
            total_duration,
            events_tx,
        })
    }

    /// Reuses a matching pre-decoded track from `PrefetchSlot`, or clears any
    /// stale entry and opens a fresh normalized decoder.
    #[tracing::instrument(level = "debug", skip_all)]
    pub(super) async fn resolve_source_for_src<'a>(
        &self,
        src: ValidSrc<'a>,
        output_sample_rate: u32,
    ) -> Result<(Box<dyn Source<Item = f32> + Send>, u32, u16), PlayerError> {
        let src_key = src.inner().into_owned();
        if let Some(prefetched) = self.pipeline.prefetch.take_matching(&src_key) {
            let sample_rate = prefetched.source.sample_rate().get();
            let channels = prefetched.source.channels().get();
            return Ok((prefetched.source, sample_rate, channels));
        }
        self.pipeline.prefetch.clear();
        let decoder = self.open_decoder(src, output_sample_rate).await?;
        let sample_rate = decoder.sample_rate().get();
        let channels = decoder.channels().get();
        let replay_gain = decoder.replay_gain();
        let needs_buffering = decoder.is_widevine();
        let norm_config = Arc::clone(&self.pipeline.norm_config);
        let normalized: Box<dyn Source<Item = f32> + Send> =
            tokio::task::spawn_blocking(move || {
                if needs_buffering {
                    let buffered = BufferedSource::new(decoder);
                    Box::new(NormalizedSource::new(buffered, replay_gain, norm_config))
                        as Box<dyn Source<Item = f32> + Send>
                } else {
                    Box::new(NormalizedSource::new(decoder, replay_gain, norm_config))
                        as Box<dyn Source<Item = f32> + Send>
                }
            })
            .await
            .map_err(|err| PlayerError::DecoderError(err.to_string()))?;
        Ok((normalized, sample_rate, channels))
    }

    #[tracing::instrument(level = "debug", skip_all)]
    async fn commit_player(
        &self,
        expected_gen: u64,
        source: CrossfadeSource,
        control: Arc<CrossfadeControl>,
        events_tx: UnboundedSender<PlayerEvent>,
        sample_rate: u32,
        channels: u16,
    ) -> Result<(), PlayerError> {
        loop {
            let mut deck = self.deck.write().await;
            if deck.load_generation != expected_gen {
                return Ok(());
            }
            if let Some(stream) = deck.healthy_stream() {
                self.pipeline.prefetch.clear();
                self.pipeline.prefetch.position.reset(sample_rate, channels);

                let player = Player::connect_new(stream.mixer());
                player.pause();
                player.set_volume(deck.volume as f32 / 100.0);
                player.append(source);

                *self.pipeline.active_events_tx.lock().unwrap() = Some(events_tx);
                deck.crossfade_control = Some(control);
                if let Some(old_player) = deck.active_player.replace(player) {
                    old_player.stop();
                }
                return Ok(());
            }
            drop(deck);
            self.ensure_sink().await?;
        }
    }

    #[tracing::instrument(level = "debug", skip_all)]
    fn invalidate_and_detach_sink(&self, deck: &mut AudioDeck, health: Option<&SinkHealth>) {
        if let Some(health) = health {
            health.mark_invalidated();
        }
        let dead_stream = deck.sink.as_mut().and_then(OutputSink::take_stream);
        emit_pause(&self.pipeline.active_events_tx);
        drop_stream_async(dead_stream);
    }
}

#[async_trait]
impl AudioPlayerContext for RodioPlayerContext {
    #[tracing::instrument(level = "debug", skip_all)]
    fn get_id(&self) -> &str { RODIO_PLAYER_ID }

    #[tracing::instrument(level = "debug", skip_all)]
    fn supports_normalization(&self) -> bool { true }

    #[tracing::instrument(level = "debug", skip_all)]
    fn set_config(&self, config: PlaybackAudioConfig) {
        self.pipeline.prefetch.config.update(config);
        self.pipeline
            .norm_config
            .update(config.volume_normalization, config.target_lufs);
    }

    #[tracing::instrument(level = "debug", skip_all)]
    fn on_transition_subscriber(&self) -> Option<&SubscriberList<()>> {
        Some(&self.pipeline.prefetch.on_transition)
    }

    #[tracing::instrument(level = "debug", skip_all)]
    async fn play(&self) -> Result<(), PlayerError> {
        let deck = self.deck.write().await;
        if deck.is_sink_invalidated() {
            return Err(PlayerError::AudioDevice(
                "Audio output sink disconnected; cannot resume".to_string(),
            ));
        }
        if let Some(ref player) = deck.active_player {
            player.play();
        }
        Ok(())
    }

    #[tracing::instrument(level = "debug", skip_all)]
    async fn pause(&self) -> Result<(), PlayerError> {
        let deck = self.deck.write().await;
        if let Some(ref player) = deck.active_player {
            player.pause();
        }
        Ok(())
    }

    #[tracing::instrument(level = "debug", skip_all)]
    async fn stop(&self) -> Result<(), PlayerError> {
        let mut deck = self.deck.write().await;
        deck.load_generation = deck.load_generation.wrapping_add(1);
        self.pipeline.prefetch.clear();
        *self.pipeline.active_events_tx.lock().unwrap() = None;
        deck.crossfade_control = None;
        if let Some(player) = deck.active_player.take() {
            player.stop();
        }
        self.pipeline.prefetch.position.reset(48000, 2);
        Ok(())
    }

    #[tracing::instrument(level = "debug", skip_all)]
    async fn set_volume(&self, volume: u8) -> Result<(), PlayerError> {
        let mut deck = self.deck.write().await;
        deck.volume = volume;
        if let Some(ref player) = deck.active_player {
            player.set_volume(volume as f32 / 100.0);
        }
        Ok(())
    }

    #[tracing::instrument(level = "debug", skip_all)]
    async fn get_volume(&self) -> Result<u8, PlayerError> {
        let deck = self.deck.read().await;
        let Some(ref player) = deck.active_player else {
            return Ok(100);
        };
        Ok((player.volume() * 100.0).round() as u8)
    }

    #[tracing::instrument(level = "debug", skip_all)]
    async fn seek(&self, pos: Duration) -> Result<(), PlayerError> {
        let mut deck = self.deck.write().await;
        self.pipeline.prefetch.clear();
        if deck.is_sink_invalidated() {
            return Err(PlayerError::AudioDevice(
                "Audio output sink disconnected; cannot seek".to_string(),
            ));
        }

        let Some(player) = deck.active_player.take() else {
            return Ok(());
        };
        let health = deck.sink_health();
        let timeout = self.pipeline.seek_timeout;

        // `rodio::Player::try_seek` sends a `SeekOrder` to the audio callback
        // thread and blocks forever on `feedback.recv()` if the OS audio thread
        // has stopped. It cannot be cancelled without patching rodio upstream,
        // so a mid-seek disconnect or timeout leaves this one blocking thread
        // parked until process exit. That leak is bounded to at most once per
        // dead sink because `is_sink_invalidated()` is checked above and set on
        // timeout before returning.
        let mut seek_handle = tokio::task::spawn_blocking(move || {
            let result = player.try_seek(pos);
            (player, result)
        });

        let wait_invalidated = async {
            match health.as_ref() {
                Some(health) => health.wait_invalidated().await,
                None => pending::<()>().await,
            }
        }
        .in_current_span();

        // Race `try_seek` against `SinkHealth::wait_invalidated()` (to catch
        // the narrow race where the OS kills the audio stream right after the
        // pre-check above) and `seek_timeout` (a safety net for silent backend
        // stalls where cpal never invokes its error callback).
        tokio::select! {
            join_res = &mut seek_handle => {
                match join_res {
                    Ok((player, seek_res)) => {
                        deck.active_player = Some(player);
                        seek_res.map_err(|e| PlayerError::SeekError(format!("{e:?}")))
                    }
                    Err(err) => Err(PlayerError::SeekError(format!("Seek task failed: {err}"))),
                }
            }
            _ = wait_invalidated => {
                tracing::warn!("Aborting seek because audio output sink was disconnected");
                self.invalidate_and_detach_sink(&mut deck, health.as_deref());
                Err(PlayerError::AudioDevice(
                    "Audio output sink disconnected during seek".to_string(),
                ))
            }
            _ = tokio::time::sleep(timeout) => {
                tracing::error!(
                    "Audio seek timed out after {:?}; invalidating stalled sink",
                    timeout
                );
                self.invalidate_and_detach_sink(&mut deck, health.as_deref());
                Err(PlayerError::SeekError(format!(
                    "Audio seek timed out after {timeout:?}"
                )))
            }
        }
    }

    #[tracing::instrument(level = "debug", skip_all)]
    fn get_current_pos(&self) -> Result<Duration, PlayerError> {
        Ok(self.pipeline.prefetch.position.current())
    }

    #[tracing::instrument(level = "debug", skip_all)]
    async fn get_player_state(&self) -> Result<PlayerState, PlayerError> {
        let deck = self.deck.read().await;
        #[cfg(target_os = "ios")]
        if ios_bridge::audio::take_output_stalled()
            && let Some(health) = deck.sink_health()
        {
            health.mark_invalidated();
        }
        if deck.is_sink_invalidated() {
            return Ok(PlayerState::Stopped);
        }
        let Some(ref player) = deck.active_player else {
            return Ok(PlayerState::Stopped);
        };
        if player.empty() {
            return Ok(PlayerState::Stopped);
        }
        if player.is_paused() {
            return Ok(PlayerState::Paused);
        }
        Ok(PlayerState::Playing)
    }

    #[tracing::instrument(level = "debug", skip_all)]
    async fn can_play(&self, src: &ValidSrc<'_>) -> bool {
        match src {
            #[cfg(target_os = "android")]
            ValidSrc::Path(path) if path.to_string_lossy().starts_with("content://") => true,
            ValidSrc::Path(path) => path.exists(),
            ValidSrc::Url { url, .. } => {
                url.starts_with("http://")
                    || url.starts_with("https://")
                    || is_sabr_url(url)
                    || is_dash_url(url)
                    || is_hls_url(url)
            }
        }
    }

    #[tracing::instrument(level = "debug", skip_all)]
    async fn set_src<'a>(
        &self,
        src: ValidSrc<'a>,
        events_tx: UnboundedSender<PlayerEvent>,
    ) -> Result<(), PlayerError> {
        let expected_gen = {
            let mut deck = self.deck.write().await;
            deck.load_generation = deck.load_generation.wrapping_add(1);
            deck.load_generation
        };

        let output_sample_rate = self.ensure_sink().await?;
        let (source, sample_rate, channels) =
            self.resolve_source_for_src(src, output_sample_rate).await?;

        let gapless = GaplessSource::new(
            source,
            events_tx.clone(),
            Arc::clone(&self.pipeline.prefetch),
        );
        let control = Arc::new(CrossfadeControl::default());
        let crossfade = CrossfadeSource::new(
            Box::new(gapless),
            Arc::clone(&self.pipeline.prefetch),
            Arc::clone(&control),
        );

        self.commit_player(
            expected_gen,
            crossfade,
            control,
            events_tx,
            sample_rate,
            channels,
        )
        .await
    }

    #[tracing::instrument(level = "debug", skip_all)]
    async fn prefetch_next<'a>(
        &self,
        src: ValidSrc<'a>,
        events_tx: UnboundedSender<PlayerEvent>,
    ) -> Result<bool, PlayerError> {
        let expected_gen = self.pipeline.prefetch.generation();
        let src_key = src.inner().into_owned();
        let output_sample_rate = self.ensure_sink().await?;
        let decoder = self.open_decoder(src, output_sample_rate).await?;
        let track = self
            .build_prefetched_track(src_key, decoder, events_tx)
            .await?;

        Ok(self.pipeline.prefetch.store_if_current(expected_gen, track))
    }

    #[tracing::instrument(level = "debug", skip_all)]
    async fn cancel_prefetch(&self) -> Result<(), PlayerError> {
        self.pipeline.prefetch.clear();
        Ok(())
    }

    #[tracing::instrument(level = "debug", skip_all)]
    async fn crossfade_to<'a>(
        &self,
        src: ValidSrc<'a>,
        duration: Duration,
        events_tx: UnboundedSender<PlayerEvent>,
    ) -> Result<bool, PlayerError> {
        let Some(control) = self.deck.read().await.crossfade_control.clone() else {
            return Ok(false);
        };
        let src_key = src.inner().into_owned();
        let track = if let Some(mut prefetched) = self.pipeline.prefetch.take_matching(&src_key) {
            prefetched.events_tx = events_tx.clone();
            prefetched
        } else {
            self.pipeline.prefetch.clear();
            let output_sample_rate = self.ensure_sink().await?;
            let decoder = self.open_decoder(src, output_sample_rate).await?;
            self.build_prefetched_track(src_key, decoder, events_tx.clone())
                .await?
        };

        let mut deck = self.deck.write().await;
        if deck.is_sink_invalidated() {
            return Err(PlayerError::AudioDevice(
                "Audio output sink disconnected; cannot crossfade".to_string(),
            ));
        }
        let still_current = deck
            .crossfade_control
            .as_ref()
            .is_some_and(|current| Arc::ptr_eq(current, &control));
        if !still_current {
            return Ok(false);
        }

        deck.load_generation = deck.load_generation.wrapping_add(1);
        *self.pipeline.active_events_tx.lock().unwrap() = Some(events_tx);
        control.trigger(track, duration);
        if let Some(ref player) = deck.active_player {
            player.play();
        }
        Ok(true)
    }

    #[tracing::instrument(level = "debug", skip_all)]
    fn set_audio_cache_context(&self, context: Arc<dyn AudioCacheContext>) {
        *self.pipeline.audio_cache.write().unwrap() = context;
    }
}
