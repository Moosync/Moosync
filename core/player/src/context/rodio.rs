use std::{
    num::NonZero,
    sync::{Arc, Mutex, RwLock},
    time::Duration,
};

use async_trait::async_trait;
use extensions_proto::moosync::types::{PlayerState, player_event::Event as PlayerEvent};
use rodio::{ChannelCount, MixerDeviceSink, Player, SampleRate, Source, source::SeekError};
use tokio::sync::mpsc::UnboundedSender;
use types::player::AudioCacheContext;

use crate::{
    cache::NoopAudioCacheContext,
    context::AudioPlayerContext,
    error::PlayerError,
    rodio::{decoder::FFMPEGDecoder, get_system_sample_rate},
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
    #[tracing::instrument(level = "debug", skip_all)]
    fn current_span_len(&self) -> Option<usize> { self.source.current_span_len() }

    #[inline]
    #[tracing::instrument(level = "debug", skip_all)]
    fn channels(&self) -> ChannelCount { self.source.channels() }

    #[inline]
    #[tracing::instrument(level = "debug", skip_all)]
    fn sample_rate(&self) -> SampleRate { self.source.sample_rate() }

    #[inline]
    #[tracing::instrument(level = "debug", skip_all)]
    fn total_duration(&self) -> Option<Duration> { self.source.total_duration() }

    #[inline]
    #[tracing::instrument(level = "debug", skip_all)]
    fn try_seek(&mut self, pos: Duration) -> Result<(), SeekError> { self.source.try_seek(pos) }
}

pub struct RodioPlayerContext {
    sink: Mutex<Option<MixerDeviceSink>>,
    player: Arc<Mutex<Option<Player>>>,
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
        Self {
            sink: Mutex::new(None),
            player: Arc::new(Mutex::new(None)),
            #[cfg(target_os = "android")]
            android_context: None,
            audio_cache: RwLock::new(Arc::new(NoopAudioCacheContext)),
        }
    }

    #[cfg(target_os = "android")]
    #[tracing::instrument(level = "debug", skip_all)]
    pub fn new_with_android(android_context: types::android::AndroidJNIContext) -> Self {
        Self {
            sink: Mutex::new(None),
            player: Arc::new(Mutex::new(None)),
            android_context: Some(android_context),
            audio_cache: RwLock::new(Arc::new(NoopAudioCacheContext)),
        }
    }
}

#[async_trait]
impl AudioPlayerContext for RodioPlayerContext {
    #[tracing::instrument(level = "debug", skip_all)]
    fn get_id(&self) -> &str { RODIO_PLAYER_ID }
    #[tracing::instrument(level = "debug", skip_all)]
    async fn play(&self) -> Result<(), PlayerError> {
        let guard = self.player.lock().unwrap();
        if let Some(player) = guard.as_ref() {
            player.play();
        }
        Ok(())
    }

    #[tracing::instrument(level = "debug", skip_all)]
    async fn pause(&self) -> Result<(), PlayerError> {
        let guard = self.player.lock().unwrap();
        if let Some(player) = guard.as_ref() {
            player.pause();
        }
        Ok(())
    }

    #[tracing::instrument(level = "debug", skip_all)]
    async fn stop(&self) -> Result<(), PlayerError> {
        let guard = self.player.lock().unwrap();
        if let Some(player) = guard.as_ref() {
            player.stop();
        }
        Ok(())
    }

    #[tracing::instrument(level = "debug", skip_all)]
    async fn set_volume(&self, volume: u8) -> Result<(), PlayerError> {
        let guard = self.player.lock().unwrap();
        if let Some(player) = guard.as_ref() {
            player.set_volume(volume as f32 / 100f32);
        }
        Ok(())
    }

    #[tracing::instrument(level = "debug", skip_all)]
    fn get_volume(&self) -> Result<u8, PlayerError> {
        let guard = self.player.lock().unwrap();
        let Some(player) = guard.as_ref() else {
            return Ok(100);
        };
        Ok((player.volume() * 100.0).round() as u8)
    }

    #[tracing::instrument(level = "debug", skip_all)]
    async fn seek(&self, pos: Duration) -> Result<(), PlayerError> {
        let guard = self.player.lock().unwrap();
        if let Some(player) = guard.as_ref() {
            player
                .try_seek(pos)
                .map_err(|e| PlayerError::SeekError(format!("{e:?}")))?;
        }
        Ok(())
    }

    #[tracing::instrument(level = "debug", skip_all)]
    fn get_current_pos(&self) -> Result<Duration, PlayerError> {
        let guard = self.player.lock().unwrap();
        if let Some(player) = guard.as_ref() {
            return Ok(player.get_pos());
        }
        Ok(Duration::default())
    }

    #[tracing::instrument(level = "debug", skip_all)]
    fn get_player_state(&self) -> Result<PlayerState, PlayerError> {
        let guard = self.player.lock().unwrap();
        let Some(player) = guard.as_ref() else {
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
        let old_volume = self.get_volume().unwrap_or(50);

        let system_rate = get_system_sample_rate().max(1);
        let safe_rate = NonZero::new(system_rate).expect("Sample rate is clamped to 1");

        let device_builder = rodio::DeviceSinkBuilder::from_default_device()?;
        let mut sink = if let Ok(sink) = device_builder.with_sample_rate(safe_rate).open_stream() {
            sink
        } else {
            rodio::DeviceSinkBuilder::open_default_sink()?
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

        let audio_cache = Arc::clone(&self.audio_cache.read().unwrap());
        if let Some(cache_key) = src.cache_key() {
            audio_cache.register_key(&src.inner(), &cache_key);
        }

        let src_url = src.inner().into_owned();
        let decryption_key = src.decryption_key().map(|k| k.into_owned());
        let decoder = {
            #[cfg(target_os = "android")]
            {
                if src_url.starts_with("content://") {
                    let Some(ref android_context) = self.android_context else {
                        return Err(PlayerError::Custom(
                            "Android JNI context unavailable for content URI".to_string(),
                        ));
                    };
                    let activity = android_context.activity.clone();
                    let uri = src_url.clone();
                    let android_ctx = android_context.clone();
                    let fd: i32 = android_ctx
                        .call_static(
                            "app.moosync.android.scanner.MediaScanner",
                            "openContentFd",
                            (&activity, uri.as_str()),
                        )
                        .map_err(|e| {
                            PlayerError::Custom(format!("Failed to open content URI {uri}: {e:?}"))
                        })?;
                    if fd < 0 {
                        return Err(PlayerError::Custom(format!(
                            "Failed to open content URI {uri}"
                        )));
                    }
                    // SAFETY: MediaScanner.openContentFd detaches and transfers
                    // ownership of a valid FD.
                    let owned_fd = unsafe { std::os::fd::FromRawFd::from_raw_fd(fd) };
                    FFMPEGDecoder::open_fd(owned_fd, output_sample_rate)?
                } else {
                    tokio::task::spawn_blocking(move || {
                        FFMPEGDecoder::open(
                            &src_url,
                            decryption_key.as_deref(),
                            output_sample_rate,
                            Some(audio_cache.as_ref()),
                        )
                    })
                    .await
                    .map_err(|err| PlayerError::DecoderError(err.to_string()))??
                }
            }
            #[cfg(not(target_os = "android"))]
            {
                tokio::task::spawn_blocking(move || {
                    FFMPEGDecoder::open(
                        &src_url,
                        decryption_key.as_deref(),
                        output_sample_rate,
                        Some(audio_cache.as_ref()),
                    )
                })
                .await
                .map_err(|err| PlayerError::DecoderError(err.to_string()))??
            }
        };
        let player = rodio::Player::connect_new(sink.mixer());
        let source = OnEnded::new(
            decoder,
            Box::new(move || {
                let _ = events_tx.send(PlayerEvent::Ended(true));
            }),
        );
        player.append(source);
        player.pause();
        player.set_volume(old_volume as f32 / 100f32);

        *self.player.lock().unwrap() = Some(player);
        *self.sink.lock().unwrap() = Some(sink);
        Ok(())
    }

    #[tracing::instrument(level = "debug", skip_all)]
    fn set_audio_cache_context(&self, context: Arc<dyn AudioCacheContext>) {
        *self.audio_cache.write().unwrap() = context;
    }
}
