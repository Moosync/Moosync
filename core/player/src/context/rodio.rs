use std::{
    num::NonZero,
    sync::{Arc, Mutex, RwLock},
    time::Duration,
};

use async_trait::async_trait;
use extensions_proto::moosync::types::{PlayerState, player_event::Event as PlayerEvent};
use rodio::{MixerDeviceSink, Player, Source};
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
        crossfade::{CrossfadeConfig, CrossfadeControl, CrossfadeSource},
        decoder::FFMPEGDecoder,
        gapless::{GaplessConfig, GaplessSource},
        get_system_sample_rate,
        normalization::{NormalizationConfigHandle, NormalizedSource},
        prefetch::{PlaybackPosition, PrefetchSlot, PrefetchedTrack},
    },
    source::ValidSrc,
};

pub const RODIO_PLAYER_ID: &str = "rodio";

pub struct RodioPlayerContext {
    sink: Mutex<Option<MixerDeviceSink>>,
    primary: Mutex<Option<Player>>,
    position: Arc<PlaybackPosition>,
    prefetch: Arc<PrefetchSlot>,
    crossfade_control: Mutex<Option<Arc<CrossfadeControl>>>,
    /// Broadcasts when `GaplessSource` or `CrossfadeSource` auto-transitions to
    /// the prefetched track.
    pub on_transition: SubscriberList<()>,
    config: RwLock<PlaybackAudioConfig>,
    gapless_config: Arc<GaplessConfig>,
    crossfade_config: Arc<CrossfadeConfig>,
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
            position: Arc::new(PlaybackPosition::new(48000, 2)),
            prefetch: Arc::new(PrefetchSlot::default()),
            crossfade_control: Mutex::new(None),
            on_transition: SubscriberList::new(),
            config: RwLock::new(default_cfg),
            gapless_config: Arc::new(GaplessConfig::new(
                default_cfg.gapless_enabled,
                !default_cfg.crossfade_duration.is_zero(),
            )),
            crossfade_config: Arc::new(CrossfadeConfig::new(default_cfg.crossfade_duration)),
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

    /// Wraps a decoded `FFMPEGDecoder` with normalization into a
    /// `PrefetchedTrack`.
    #[tracing::instrument(level = "debug", skip_all)]
    fn build_prefetched_track(
        &self,
        src_key: String,
        decoder: FFMPEGDecoder,
        events_tx: UnboundedSender<PlayerEvent>,
    ) -> PrefetchedTrack {
        let replay_gain = decoder.replay_gain();
        let total_duration = decoder.total_duration();
        let normalized = NormalizedSource::new(decoder, replay_gain, Arc::clone(&self.norm_config));
        PrefetchedTrack {
            src_key,
            source: Box::new(normalized),
            total_duration,
            events_tx,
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
}

#[async_trait]
impl AudioPlayerContext for RodioPlayerContext {
    #[tracing::instrument(level = "debug", skip_all)]
    fn get_id(&self) -> &str { RODIO_PLAYER_ID }

    #[tracing::instrument(level = "debug", skip_all)]
    fn supports_normalization(&self) -> bool { true }

    #[tracing::instrument(level = "debug", skip_all)]
    fn set_config(&self, config: PlaybackAudioConfig) {
        *self.config.write().unwrap() = config;
        self.gapless_config
            .update(config.gapless_enabled, !config.crossfade_duration.is_zero());
        self.crossfade_config.update(config.crossfade_duration);
        self.norm_config
            .update(config.volume_normalization, config.target_lufs);
    }

    #[tracing::instrument(level = "debug", skip_all)]
    fn on_transition_subscriber(&self) -> Option<&SubscriberList<()>> { Some(&self.on_transition) }

    #[tracing::instrument(level = "debug", skip_all)]
    async fn play(&self) -> Result<(), PlayerError> {
        if let Some(ref player) = *self.primary.lock().unwrap() {
            player.play();
        }
        Ok(())
    }

    #[tracing::instrument(level = "debug", skip_all)]
    async fn pause(&self) -> Result<(), PlayerError> {
        if let Some(ref player) = *self.primary.lock().unwrap() {
            player.pause();
        }
        Ok(())
    }

    #[tracing::instrument(level = "debug", skip_all)]
    async fn stop(&self) -> Result<(), PlayerError> {
        self.prefetch.clear();
        *self.crossfade_control.lock().unwrap() = None;
        if let Some(player) = self.primary.lock().unwrap().take() {
            player.stop();
        }
        self.position.reset(48000, 2);
        Ok(())
    }

    #[tracing::instrument(level = "debug", skip_all)]
    async fn set_volume(&self, volume: u8) -> Result<(), PlayerError> {
        let scaled = volume as f32 / 100.0;
        *self.volume.write().unwrap() = volume;
        if let Some(ref player) = *self.primary.lock().unwrap() {
            player.set_volume(scaled);
        }
        Ok(())
    }

    #[tracing::instrument(level = "debug", skip_all)]
    fn get_volume(&self) -> Result<u8, PlayerError> {
        let primary = self.primary.lock().unwrap();
        let Some(ref player) = *primary else {
            return Ok(100);
        };
        Ok((player.volume() * 100.0).round() as u8)
    }

    #[tracing::instrument(level = "debug", skip_all)]
    async fn seek(&self, pos: Duration) -> Result<(), PlayerError> {
        self.prefetch.clear();
        if let Some(ref player) = *self.primary.lock().unwrap() {
            player
                .try_seek(pos)
                .map_err(|e| PlayerError::SeekError(format!("{e:?}")))?;
        }
        Ok(())
    }

    #[tracing::instrument(level = "debug", skip_all)]
    fn get_current_pos(&self) -> Result<Duration, PlayerError> { Ok(self.position.current()) }

    #[tracing::instrument(level = "debug", skip_all)]
    fn get_player_state(&self) -> Result<PlayerState, PlayerError> {
        let guard = self.primary.lock().unwrap();
        let Some(ref player) = *guard else {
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

        self.prefetch.clear();
        let sample_rate = decoder.sample_rate().get();
        let channels = decoder.channels().get();
        self.position.reset(sample_rate, channels);

        let replay_gain = decoder.replay_gain();
        let normalized = NormalizedSource::new(decoder, replay_gain, Arc::clone(&self.norm_config));
        let gapless = GaplessSource::new(
            Box::new(normalized),
            events_tx,
            Arc::clone(&self.prefetch),
            Arc::clone(&self.position),
            Arc::clone(&self.gapless_config),
            self.on_transition.clone(),
        );
        let control = Arc::new(CrossfadeControl::default());
        let crossfade = CrossfadeSource::new(
            Box::new(gapless),
            Arc::clone(&self.prefetch),
            Arc::clone(&self.position),
            Arc::clone(&self.crossfade_config),
            Arc::clone(&control),
            self.on_transition.clone(),
        );

        let player = self.create_deck_player()?;
        player.append(crossfade);
        player.pause();
        player.set_volume(*self.volume.read().unwrap() as f32 / 100.0);

        *self.crossfade_control.lock().unwrap() = Some(control);
        if let Some(old_player) = self.primary.lock().unwrap().replace(player) {
            old_player.stop();
        }
        Ok(())
    }

    #[tracing::instrument(level = "debug", skip_all)]
    async fn prefetch_next<'a>(
        &self,
        src: ValidSrc<'a>,
        events_tx: UnboundedSender<PlayerEvent>,
    ) -> Result<bool, PlayerError> {
        let cfg = *self.config.read().unwrap();
        if !cfg.gapless_enabled && cfg.crossfade_duration.is_zero() {
            return Ok(false);
        }

        let expected_gen = self.prefetch.generation();
        let src_key = src.inner().into_owned();
        let output_sample_rate = self.ensure_sink()?;
        let decoder = self.open_decoder(src, output_sample_rate).await?;
        let track = self.build_prefetched_track(src_key, decoder, events_tx);

        Ok(self.prefetch.store_if_current(expected_gen, track))
    }

    #[tracing::instrument(level = "debug", skip_all)]
    async fn cancel_prefetch(&self) -> Result<(), PlayerError> {
        self.prefetch.clear();
        Ok(())
    }

    #[tracing::instrument(level = "debug", skip_all)]
    async fn crossfade_to<'a>(
        &self,
        src: ValidSrc<'a>,
        duration: Duration,
        events_tx: UnboundedSender<PlayerEvent>,
    ) -> Result<bool, PlayerError> {
        let Some(control) = self.crossfade_control.lock().unwrap().clone() else {
            return Ok(false);
        };
        let src_key = src.inner().into_owned();
        let track = if let Some(mut prefetched) = self.prefetch.take_matching(&src_key) {
            prefetched.events_tx = events_tx;
            prefetched
        } else {
            self.prefetch.clear();
            let output_sample_rate = self.ensure_sink()?;
            let decoder = self.open_decoder(src, output_sample_rate).await?;
            self.build_prefetched_track(src_key, decoder, events_tx)
        };

        control.trigger(track, duration);
        if let Some(ref player) = *self.primary.lock().unwrap() {
            player.play();
        }
        Ok(true)
    }

    #[tracing::instrument(level = "debug", skip_all)]
    fn set_audio_cache_context(&self, context: Arc<dyn AudioCacheContext>) {
        *self.audio_cache.write().unwrap() = context;
    }
}
