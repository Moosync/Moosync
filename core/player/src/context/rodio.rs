use std::{
    num::NonZero,
    sync::{
        Arc, Mutex, RwLock,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
    time::Duration,
};

use async_trait::async_trait;
use extensions_proto::moosync::types::{PlayerState, player_event::Event as PlayerEvent};
use rodio::{ChannelCount, MixerDeviceSink, Player, SampleRate, Source, source::SeekError};
use tokio::sync::mpsc::UnboundedSender;
use types::{
    player::{AudioCacheContext, PlaybackAudioConfig},
    subscription::SubscriberList,
};

use crate::{
    cache::NoopAudioCacheContext,
    context::AudioPlayerContext,
    error::PlayerError,
    rodio::{
        crossfade::{FadeInSource, FadeOutSource, GatedGaplessSource},
        decoder::FFMPEGDecoder,
        get_system_sample_rate,
        normalization::{NormalizationConfigHandle, NormalizedSource},
    },
    source::ValidSrc,
};

pub const RODIO_PLAYER_ID: &str = "rodio";

struct OnEnded<S> {
    source: S,
    on_ended: Option<Box<dyn FnOnce() + Send>>,
}

impl<S> OnEnded<S> {
    #[tracing::instrument(level = "debug", skip_all)]
    fn new(source: S, on_ended: Box<dyn FnOnce() + Send>) -> Self {
        Self {
            source,
            on_ended: Some(on_ended),
        }
    }
}

impl<S: Source> Iterator for OnEnded<S> {
    type Item = S::Item;

    #[inline]
    // moosync::no_instrument(reason = "hot loop: invoked per audio sample (~96k
    // times/sec)")
    fn next(&mut self) -> Option<Self::Item> {
        let sample = self.source.next();
        if sample.is_none()
            && let Some(on_ended) = self.on_ended.take()
        {
            on_ended();
        }
        sample
    }

    #[inline]
    // moosync::no_instrument(reason = "trivial getter called frequently on
    // audio thread")
    fn size_hint(&self) -> (usize, Option<usize>) { self.source.size_hint() }
}

impl<S: Source> Source for OnEnded<S> {
    #[inline]
    // moosync::no_instrument(reason = "trivial getter called frequently on
    // audio rendering thread")
    fn current_span_len(&self) -> Option<usize> { self.source.current_span_len() }

    #[inline]
    // moosync::no_instrument(reason = "trivial getter called frequently on
    // audio rendering thread")
    fn channels(&self) -> ChannelCount { self.source.channels() }

    #[inline]
    // moosync::no_instrument(reason = "trivial getter called frequently on
    // audio rendering thread")
    fn sample_rate(&self) -> SampleRate { self.source.sample_rate() }

    #[inline]
    #[tracing::instrument(level = "debug", skip_all)]
    fn total_duration(&self) -> Option<Duration> { self.source.total_duration() }

    #[inline]
    #[tracing::instrument(level = "debug", skip_all)]
    fn try_seek(&mut self, pos: Duration) -> Result<(), SeekError> { self.source.try_seek(pos) }
}

/// Represents a currently playing (or fading-out) Rodio `Player` deck along
/// with its sample-accurate fade-out control handles.
struct ActiveDeck {
    player: Player,
    fade_trigger: Arc<AtomicBool>,
    fade_samples: Arc<AtomicU64>,
    sample_rate: u32,
    channels: u16,
}

/// Holds a pre-decoded upcoming track ready for either sample-accurate gapless
/// append (`decoder` is `Some`) or crossfade (`crossfade_player` is `Some` and
/// paused until the crossfade window begins).
struct QueuedNext {
    track_id: u64,
    decoder: Option<FFMPEGDecoder>,
    crossfade_player: Option<Player>,
    fade_trigger: Arc<AtomicBool>,
    fade_samples: Arc<AtomicU64>,
    sample_rate: u32,
    channels: u16,
    events_tx: UnboundedSender<PlayerEvent>,
}

/// Extracted crossfade-ready track returned when activating a prequeued
/// crossfade.
struct CrossfadeNext {
    track_id: u64,
    player: Player,
    fade_trigger: Arc<AtomicBool>,
    fade_samples: Arc<AtomicU64>,
    sample_rate: u32,
    channels: u16,
}

/// Extracted gapless decoder and its generation returned when committing
/// gapless playback.
struct GaplessNext {
    generation: u64,
    track_id: u64,
    decoder: FFMPEGDecoder,
    events_tx: UnboundedSender<PlayerEvent>,
}

/// Owns the prequeued track alongside a monotonic generation counter to reject
/// stale async decodes.
#[derive(Default)]
struct QueuedNextSlot {
    entry: Option<QueuedNext>,
    generation: u64,
}

impl QueuedNextSlot {
    /// Returns the current generation before starting an async decode in
    /// `queue_next_src`.
    #[tracing::instrument(level = "debug", skip_all)]
    fn generation(&self) -> u64 { self.generation }

    /// Invalidates in-flight decodes and stops any paused prequeued crossfade
    /// player.
    #[tracing::instrument(level = "debug", skip_all)]
    fn clear(&mut self) {
        self.generation = self.generation.wrapping_add(1);
        if let Some(queued) = self.entry.take()
            && let Some(player) = queued.crossfade_player
        {
            player.stop();
        }
    }

    /// Stores `next` only if `expected_gen` still matches; otherwise stops it
    /// and returns `false`. Called at the end of `queue_next_src` after
    /// `open_decoder` finishes.
    #[tracing::instrument(level = "debug", skip_all)]
    fn store_if_current(&mut self, expected_gen: u64, next: QueuedNext) -> bool {
        if self.generation != expected_gen {
            if let Some(player) = next.crossfade_player {
                player.stop();
            }
            return false;
        }
        if let Some(old) = self.entry.replace(next)
            && let Some(player) = old.crossfade_player
        {
            player.stop();
        }
        true
    }

    /// Consumes a crossfade-ready track and bumps generation; returns `None` if
    /// empty or gapless-only. Used by `trigger_queued_crossfade` when
    /// `duration` is non-zero.
    #[tracing::instrument(level = "debug", skip_all)]
    fn take_crossfade(&mut self) -> Option<CrossfadeNext> {
        if !self
            .entry
            .as_ref()
            .is_some_and(|q| q.crossfade_player.is_some())
        {
            return None;
        }
        self.generation = self.generation.wrapping_add(1);
        let queued = self.entry.take()?;
        Some(CrossfadeNext {
            track_id: queued.track_id,
            player: queued.crossfade_player?,
            fade_trigger: queued.fade_trigger,
            fade_samples: queued.fade_samples,
            sample_rate: queued.sample_rate,
            channels: queued.channels,
        })
    }

    /// Consumes a gapless-ready decoder along with its generation; returns
    /// `None` if empty or crossfade. Used by `commit_gapless_next` right
    /// before appending to the active deck.
    #[tracing::instrument(level = "debug", skip_all)]
    fn take_gapless(&mut self) -> Option<GaplessNext> {
        if !self
            .entry
            .as_ref()
            .is_some_and(|q| q.crossfade_player.is_none() && q.decoder.is_some())
        {
            return None;
        }
        let generation = self.generation;
        let queued = self.entry.take()?;
        Some(GaplessNext {
            generation,
            track_id: queued.track_id,
            decoder: queued.decoder?,
            events_tx: queued.events_tx,
        })
    }
}

/// Output of wrapping a decoded `FFMPEGDecoder` in normalization, fade-out,
/// optional fade-in, and `OnEnded` adapters.
struct WrappedDeckSource {
    source: Box<dyn Source<Item = f32> + Send>,
    fade_trigger: Arc<AtomicBool>,
    fade_samples: Arc<AtomicU64>,
    sample_rate: u32,
    channels: u16,
}

pub struct RodioPlayerContext {
    sink: Mutex<Option<MixerDeviceSink>>,
    primary: Mutex<Option<ActiveDeck>>,
    fading: Mutex<Option<ActiveDeck>>,
    queued_next: Mutex<QueuedNextSlot>,
    /// Broadcasts when a pre-queued gapless or crossfaded track becomes active.
    pub on_transition: SubscriberList<()>,
    /// Monotonic generation ID of the currently active track.
    ///
    /// Each source's `OnEnded` callback captures its own `track_id` and checks
    /// it against `current_track_id`:
    /// - If `track_id == current_track_id` and `gapless_next_track_id == 0`, no
    ///   successor was pre-queued; `OnEnded` emits `PlayerEvent::Ended(true)`
    ///   so `PlayerHandler::on_song_ended()` advances and loads the next track.
    /// - If a gapless successor was committed (`gapless_next_track_id != 0`),
    ///   `rodio::Player` is already playing the successor gaplessly on the
    ///   audio thread; `OnEnded` updates `current_track_id` and emits
    ///   `on_transition` without emitting `PlayerEvent::Ended`.
    /// - If a crossfade, skip, stop, or `set_src` already advanced
    ///   `current_track_id`, `track_id != current_track_id` and the outgoing
    ///   fading-out deck's `OnEnded` is gracefully ignored.
    current_track_id: Arc<AtomicU64>,
    next_track_id: AtomicU64,
    gapless_next_track_id: Arc<AtomicU64>,
    config: RwLock<PlaybackAudioConfig>,
    norm_config: Arc<NormalizationConfigHandle>,
    volume: RwLock<u8>,
    #[cfg(target_os = "android")]
    android_context: Option<types::android::AndroidJNIContext>,
    audio_cache: RwLock<Arc<dyn AudioCacheContext>>,
}

impl Default for RodioPlayerContext {
    #[tracing::instrument(level = "debug", skip_all)]
    fn default() -> Self { Self::new() }
}

impl RodioPlayerContext {
    #[tracing::instrument(level = "debug", skip_all)]
    pub fn new() -> Self {
        let default_cfg = PlaybackAudioConfig::default();
        Self {
            sink: Mutex::new(None),
            primary: Mutex::new(None),
            fading: Mutex::new(None),
            queued_next: Mutex::new(QueuedNextSlot::default()),
            on_transition: SubscriberList::new(),
            current_track_id: Arc::new(AtomicU64::new(0)),
            next_track_id: AtomicU64::new(1),
            gapless_next_track_id: Arc::new(AtomicU64::new(0)),
            config: RwLock::new(default_cfg),
            norm_config: Arc::new(NormalizationConfigHandle::new(
                default_cfg.volume_normalization,
                default_cfg.target_lufs,
            )),
            volume: RwLock::new(100),
            #[cfg(target_os = "android")]
            android_context: None,
            audio_cache: RwLock::new(Arc::new(NoopAudioCacheContext)),
        }
    }

    #[cfg(target_os = "android")]
    #[tracing::instrument(level = "debug", skip_all)]
    pub fn new_with_android(android_context: types::android::AndroidJNIContext) -> Self {
        let mut instance = Self::new();
        instance.android_context = Some(android_context);
        instance
    }

    #[tracing::instrument(level = "debug", skip_all)]
    fn ensure_sink(&self) -> Result<u32, PlayerError> {
        let mut sink_guard = self.sink.lock().unwrap();
        if let Some(ref sink) = *sink_guard {
            return Ok(sink.config().sample_rate().get());
        }

        let system_rate = get_system_sample_rate().max(1);
        let safe_rate = NonZero::new(system_rate).expect("Sample rate is clamped to 1");
        let device_builder = rodio::DeviceSinkBuilder::from_default_device()?;
        let mut sink = match device_builder.with_sample_rate(safe_rate).open_stream() {
            Ok(sink) => sink,
            Err(_) => rodio::DeviceSinkBuilder::open_default_sink()?,
        };
        sink.log_on_drop(false);
        let cfg = sink.config();
        let output_sample_rate = cfg.sample_rate().get();
        tracing::trace!(
            "Sink requested rate={}, actual channels={}, sample_rate={}, format={:?}",
            system_rate,
            cfg.channel_count(),
            output_sample_rate,
            cfg.sample_format()
        );
        *sink_guard = Some(sink);
        Ok(output_sample_rate)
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
        let audio_cache = Arc::clone(&self.audio_cache.read().unwrap());
        if let Some(cache_key) = src.cache_key() {
            audio_cache.register_key(&src.inner(), &cache_key);
        }

        let src_url = src.inner().into_owned();
        let decryption_key = src.decryption_key().map(|k| k.into_owned());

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

    #[tracing::instrument(level = "debug", skip_all)]
    fn build_on_ended_callback(
        track_id: u64,
        current_track_id: Arc<AtomicU64>,
        gapless_next_track_id: Arc<AtomicU64>,
        on_transition: SubscriberList<()>,
        events_tx: UnboundedSender<PlayerEvent>,
    ) -> Box<dyn FnOnce() + Send> {
        Box::new(move || {
            if current_track_id.load(Ordering::SeqCst) != track_id {
                return;
            }
            let next_id = gapless_next_track_id.swap(0, Ordering::SeqCst);
            if next_id != 0 {
                current_track_id.store(next_id, Ordering::SeqCst);
                on_transition.emit(());
                return;
            }
            let _ = events_tx.send(PlayerEvent::Ended(String::new()));
        })
    }

    #[tracing::instrument(level = "debug", skip_all)]
    fn wrap_source(
        &self,
        decoder: FFMPEGDecoder,
        track_id: u64,
        fade_in_duration: Option<Duration>,
        events_tx: UnboundedSender<PlayerEvent>,
    ) -> WrappedDeckSource {
        let replay_gain = decoder.replay_gain();
        let sample_rate = decoder.sample_rate().get();
        let channels = decoder.channels().get();
        let fade_trigger = Arc::new(AtomicBool::new(false));
        let fade_samples = Arc::new(AtomicU64::new(0));
        let on_ended = Self::build_on_ended_callback(
            track_id,
            Arc::clone(&self.current_track_id),
            Arc::clone(&self.gapless_next_track_id),
            self.on_transition.clone(),
            events_tx,
        );

        let normalized = NormalizedSource::new(decoder, replay_gain, Arc::clone(&self.norm_config));
        let fade_out = FadeOutSource::new(
            normalized,
            Arc::clone(&fade_trigger),
            Arc::clone(&fade_samples),
        );

        let source: Box<dyn Source<Item = f32> + Send> = match fade_in_duration {
            Some(dur) if !dur.is_zero() => {
                Box::new(OnEnded::new(FadeInSource::new(fade_out, dur), on_ended))
            }
            _ => Box::new(OnEnded::new(fade_out, on_ended)),
        };

        WrappedDeckSource {
            source,
            fade_trigger,
            fade_samples,
            sample_rate,
            channels,
        }
    }

    #[tracing::instrument(level = "debug", skip_all)]
    fn create_deck_player(&self) -> Result<Player, PlayerError> {
        let sink_guard = self.sink.lock().unwrap();
        let Some(ref sink) = *sink_guard else {
            return Err(PlayerError::AudioDevice(
                "Rodio mixer sink not initialized".to_string(),
            ));
        };
        Ok(Player::connect_new(sink.mixer()))
    }

    #[tracing::instrument(level = "debug", skip_all)]
    fn clear_fading_deck(&self) {
        if let Some(deck) = self.fading.lock().unwrap().take() {
            deck.player.stop();
        }
    }

    #[tracing::instrument(level = "debug", skip_all)]
    fn start_fade_out_on_primary(&self, duration: Duration) {
        self.clear_fading_deck();
        if let Some(deck) = self.primary.lock().unwrap().take() {
            let samples = FadeOutSource::<FFMPEGDecoder>::duration_to_samples(
                duration,
                deck.sample_rate,
                deck.channels,
            );
            deck.fade_samples.store(samples, Ordering::Relaxed);
            deck.fade_trigger.store(true, Ordering::Relaxed);
            *self.fading.lock().unwrap() = Some(deck);
        }
    }

    /// Cancels any pending or committed prequeued track and bumps the prequeue
    /// generation.
    #[tracing::instrument(level = "debug", skip_all)]
    fn clear_queued_next(&self) {
        self.gapless_next_track_id.store(0, Ordering::SeqCst);
        self.queued_next.lock().unwrap().clear();
    }

    #[tracing::instrument(level = "debug", skip_all)]
    pub fn commit_gapless_next(&self) -> bool {
        let Some(gapless) = self.queued_next.lock().unwrap().take_gapless() else {
            return false;
        };

        let wrapped = self.wrap_source(gapless.decoder, gapless.track_id, None, gapless.events_tx);
        let gated = GatedGaplessSource::new(
            wrapped.source,
            gapless.track_id,
            Arc::clone(&self.current_track_id),
        );

        let primary_guard = self.primary.lock().unwrap();
        let Some(ref deck) = *primary_guard else {
            return false;
        };
        if self.queued_next.lock().unwrap().generation() != gapless.generation {
            return false;
        }
        self.gapless_next_track_id
            .store(gapless.track_id, Ordering::SeqCst);
        deck.player.append(gated);
        true
    }
}

#[async_trait]
impl AudioPlayerContext for RodioPlayerContext {
    #[tracing::instrument(level = "debug", skip_all)]
    fn get_id(&self) -> &str { RODIO_PLAYER_ID }

    #[tracing::instrument(level = "debug", skip_all)]
    fn supports_gapless(&self) -> bool { true }

    #[tracing::instrument(level = "debug", skip_all)]
    fn supports_crossfade(&self) -> bool { true }

    #[tracing::instrument(level = "debug", skip_all)]
    fn supports_normalization(&self) -> bool { true }

    #[tracing::instrument(level = "debug", skip_all)]
    fn set_config(&self, config: PlaybackAudioConfig) {
        let transition_mode_changed = {
            let mut guard = self.config.write().unwrap();
            let changed = guard.gapless_enabled != config.gapless_enabled
                || guard.crossfade_duration != config.crossfade_duration;
            *guard = config;
            changed
        };
        self.norm_config
            .update(config.volume_normalization, config.target_lufs);
        if transition_mode_changed {
            self.clear_queued_next();
        }
    }

    #[tracing::instrument(level = "debug", skip_all)]
    fn on_transition_subscriber(&self) -> Option<&SubscriberList<()>> { Some(&self.on_transition) }

    #[tracing::instrument(level = "debug", skip_all)]
    async fn play(&self) -> Result<(), PlayerError> {
        if let Some(ref deck) = *self.primary.lock().unwrap() {
            deck.player.play();
        }
        if let Some(ref deck) = *self.fading.lock().unwrap() {
            deck.player.play();
        }
        Ok(())
    }

    #[tracing::instrument(level = "debug", skip_all)]
    async fn pause(&self) -> Result<(), PlayerError> {
        if let Some(ref deck) = *self.primary.lock().unwrap() {
            deck.player.pause();
        }
        if let Some(ref deck) = *self.fading.lock().unwrap() {
            deck.player.pause();
        }
        Ok(())
    }

    #[tracing::instrument(level = "debug", skip_all)]
    async fn stop(&self) -> Result<(), PlayerError> {
        self.next_track_id.fetch_add(1, Ordering::SeqCst);
        self.current_track_id
            .store(self.next_track_id.load(Ordering::SeqCst), Ordering::SeqCst);
        self.clear_queued_next();
        self.clear_fading_deck();
        if let Some(ref deck) = *self.primary.lock().unwrap() {
            deck.player.stop();
        }
        Ok(())
    }

    #[tracing::instrument(level = "debug", skip_all)]
    async fn set_volume(&self, volume: u8) -> Result<(), PlayerError> {
        let scaled = volume as f32 / 100.0;
        let primary = self.primary.lock().unwrap();
        if let Some(ref deck) = *primary {
            *self.volume.write().unwrap() = volume;
            deck.player.set_volume(scaled);
        }
        if let Some(ref deck) = *self.fading.lock().unwrap() {
            deck.player.set_volume(scaled);
        }
        Ok(())
    }

    #[tracing::instrument(level = "debug", skip_all)]
    fn get_volume(&self) -> Result<u8, PlayerError> {
        let primary = self.primary.lock().unwrap();
        let Some(ref deck) = *primary else {
            return Ok(100);
        };
        Ok((deck.player.volume() * 100.0).round() as u8)
    }

    #[tracing::instrument(level = "debug", skip_all)]
    async fn seek(&self, pos: Duration) -> Result<(), PlayerError> {
        self.clear_fading_deck();
        self.clear_queued_next();
        if let Some(ref deck) = *self.primary.lock().unwrap() {
            deck.player
                .try_seek(pos)
                .map_err(|e| PlayerError::SeekError(format!("{e:?}")))?;
        }
        Ok(())
    }

    #[tracing::instrument(level = "debug", skip_all)]
    fn get_current_pos(&self) -> Result<Duration, PlayerError> {
        if let Some(ref deck) = *self.primary.lock().unwrap() {
            return Ok(deck.player.get_pos());
        }
        Ok(Duration::default())
    }

    #[tracing::instrument(level = "debug", skip_all)]
    fn get_player_state(&self) -> Result<PlayerState, PlayerError> {
        let guard = self.primary.lock().unwrap();
        let Some(ref deck) = *guard else {
            return Ok(PlayerState::Stopped);
        };
        if deck.player.empty() {
            return Ok(PlayerState::Stopped);
        }
        if deck.player.is_paused() {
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
            ValidSrc::Url { url, .. } => url.starts_with("http://") || url.starts_with("https://"),
        }
    }

    #[tracing::instrument(level = "debug", skip_all)]
    async fn set_src<'a>(
        &self,
        src: ValidSrc<'a>,
        events_tx: UnboundedSender<PlayerEvent>,
    ) -> Result<(), PlayerError> {
        let output_sample_rate = self.ensure_sink()?;
        let decoder = self.open_decoder(src, output_sample_rate).await?;

        let track_id = self.next_track_id.fetch_add(1, Ordering::SeqCst);
        self.current_track_id.store(track_id, Ordering::SeqCst);
        self.clear_queued_next();
        self.clear_fading_deck();

        let wrapped = self.wrap_source(decoder, track_id, None, events_tx);

        let player = self.create_deck_player()?;
        player.append(wrapped.source);
        player.pause();
        player.set_volume(*self.volume.read().unwrap() as f32 / 100.0);

        if let Some(old_deck) = self.primary.lock().unwrap().replace(ActiveDeck {
            player,
            fade_trigger: wrapped.fade_trigger,
            fade_samples: wrapped.fade_samples,
            sample_rate: wrapped.sample_rate,
            channels: wrapped.channels,
        }) {
            old_deck.player.stop();
        }
        Ok(())
    }

    #[tracing::instrument(level = "debug", skip_all)]
    async fn queue_next_src<'a>(
        &self,
        src: ValidSrc<'a>,
        events_tx: UnboundedSender<PlayerEvent>,
    ) -> Result<bool, PlayerError> {
        let cfg = *self.config.read().unwrap();
        if !cfg.gapless_enabled && cfg.crossfade_duration.is_zero() {
            return Ok(false);
        }

        let expected_gen = self.queued_next.lock().unwrap().generation();
        let output_sample_rate = self.ensure_sink()?;
        let decoder = self.open_decoder(src, output_sample_rate).await?;
        let track_id = self.next_track_id.fetch_add(1, Ordering::SeqCst);

        let next_entry = if !cfg.crossfade_duration.is_zero() {
            let wrapped = self.wrap_source(
                decoder,
                track_id,
                Some(cfg.crossfade_duration),
                events_tx.clone(),
            );
            let player = self.create_deck_player()?;
            player.append(wrapped.source);
            player.pause();
            player.set_volume(*self.volume.read().unwrap() as f32 / 100.0);

            QueuedNext {
                track_id,
                decoder: None,
                crossfade_player: Some(player),
                fade_trigger: wrapped.fade_trigger,
                fade_samples: wrapped.fade_samples,
                sample_rate: wrapped.sample_rate,
                channels: wrapped.channels,
                events_tx,
            }
        } else {
            let sample_rate = decoder.sample_rate().get();
            let channels = decoder.channels().get();
            QueuedNext {
                track_id,
                decoder: Some(decoder),
                crossfade_player: None,
                fade_trigger: Arc::new(AtomicBool::new(false)),
                fade_samples: Arc::new(AtomicU64::new(0)),
                sample_rate,
                channels,
                events_tx,
            }
        };

        Ok(self
            .queued_next
            .lock()
            .unwrap()
            .store_if_current(expected_gen, next_entry))
    }

    #[tracing::instrument(level = "debug", skip_all)]
    async fn trigger_queued_crossfade(&self, duration: Duration) -> Result<bool, PlayerError> {
        if duration.is_zero() {
            return Ok(self.commit_gapless_next());
        }
        let Some(next) = self.queued_next.lock().unwrap().take_crossfade() else {
            return Ok(false);
        };

        self.gapless_next_track_id.store(0, Ordering::SeqCst);
        self.current_track_id.store(next.track_id, Ordering::SeqCst);
        self.start_fade_out_on_primary(duration);

        next.player
            .set_volume(*self.volume.read().unwrap() as f32 / 100.0);
        next.player.play();

        *self.primary.lock().unwrap() = Some(ActiveDeck {
            player: next.player,
            fade_trigger: next.fade_trigger,
            fade_samples: next.fade_samples,
            sample_rate: next.sample_rate,
            channels: next.channels,
        });

        Ok(true)
    }

    #[tracing::instrument(level = "debug", skip_all)]
    async fn cancel_queued_next(&self) -> Result<(), PlayerError> {
        self.clear_queued_next();
        Ok(())
    }

    #[tracing::instrument(level = "debug", skip_all)]
    async fn fade_out(&self, duration: Duration) -> Result<(), PlayerError> {
        self.next_track_id.fetch_add(1, Ordering::SeqCst);
        self.current_track_id
            .store(self.next_track_id.load(Ordering::SeqCst), Ordering::SeqCst);
        self.clear_queued_next();
        self.start_fade_out_on_primary(duration);
        Ok(())
    }

    #[tracing::instrument(level = "debug", skip_all)]
    async fn fade_in_src<'a>(
        &self,
        src: ValidSrc<'a>,
        duration: Duration,
        events_tx: UnboundedSender<PlayerEvent>,
    ) -> Result<(), PlayerError> {
        let output_sample_rate = self.ensure_sink()?;
        let decoder = self.open_decoder(src, output_sample_rate).await?;

        let track_id = self.next_track_id.fetch_add(1, Ordering::SeqCst);
        self.current_track_id.store(track_id, Ordering::SeqCst);
        self.clear_queued_next();

        let wrapped = self.wrap_source(decoder, track_id, Some(duration), events_tx);

        let player = self.create_deck_player()?;
        player.append(wrapped.source);
        player.set_volume(*self.volume.read().unwrap() as f32 / 100.0);
        player.play();

        if let Some(old_deck) = self.primary.lock().unwrap().replace(ActiveDeck {
            player,
            fade_trigger: wrapped.fade_trigger,
            fade_samples: wrapped.fade_samples,
            sample_rate: wrapped.sample_rate,
            channels: wrapped.channels,
        }) {
            old_deck.player.stop();
        }
        Ok(())
    }

    #[tracing::instrument(level = "debug", skip_all)]
    fn set_audio_cache_context(&self, context: Arc<dyn AudioCacheContext>) {
        *self.audio_cache.write().unwrap() = context;
    }
}
