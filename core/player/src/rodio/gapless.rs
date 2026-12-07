use std::{
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

use extensions_proto::moosync::types::player_event::Event as PlayerEvent;
use rodio::{ChannelCount, SampleRate, Source, source::SeekError};
use tokio::sync::mpsc::UnboundedSender;
use types::subscription::SubscriberList;

use crate::rodio::prefetch::{PlaybackPosition, PrefetchSlot};

/// Atomic configuration handle controlling whether `GaplessSource` transitions
/// at EOF.
pub(crate) struct GaplessConfig {
    enabled: AtomicBool,
    crossfade_active: AtomicBool,
}

impl GaplessConfig {
    /// Creates a config handle initialized from the player's gapless and
    /// crossfade settings.
    #[tracing::instrument(level = "debug", skip_all)]
    pub(crate) fn new(enabled: bool, crossfade_active: bool) -> Self {
        Self {
            enabled: AtomicBool::new(enabled),
            crossfade_active: AtomicBool::new(crossfade_active),
        }
    }

    /// Updates gapless/crossfade flags live from `set_config`.
    #[tracing::instrument(level = "debug", skip_all)]
    pub(crate) fn update(&self, enabled: bool, crossfade_active: bool) {
        self.enabled.store(enabled, Ordering::Relaxed);
        self.crossfade_active
            .store(crossfade_active, Ordering::Relaxed);
    }

    /// Returns `true` when gapless EOF handoff should run (gapless enabled and
    /// crossfade off).
    #[inline]
    // moosync::no_instrument(reason = "called on audio thread at track EOF")
    pub(crate) fn is_active(&self) -> bool {
        self.enabled.load(Ordering::Relaxed) && !self.crossfade_active.load(Ordering::Relaxed)
    }
}

/// Plays `current` to EOF, then seamlessly pulls the next track from
/// `PrefetchSlot` when active.
pub(crate) struct GaplessSource {
    current: Box<dyn Source<Item = f32> + Send>,
    total_duration: Option<Duration>,
    events_tx: Option<UnboundedSender<PlayerEvent>>,
    prefetch: Arc<PrefetchSlot>,
    position: Arc<PlaybackPosition>,
    config: Arc<GaplessConfig>,
    on_transition: SubscriberList<()>,
    channels: ChannelCount,
    sample_rate: SampleRate,
}

impl GaplessSource {
    /// Wraps `current` with shared `prefetch`, `position`, and `config`
    /// handles.
    #[tracing::instrument(level = "debug", skip_all)]
    pub(crate) fn new(
        current: Box<dyn Source<Item = f32> + Send>,
        events_tx: UnboundedSender<PlayerEvent>,
        prefetch: Arc<PrefetchSlot>,
        position: Arc<PlaybackPosition>,
        config: Arc<GaplessConfig>,
        on_transition: SubscriberList<()>,
    ) -> Self {
        let channels = current.channels();
        let sample_rate = current.sample_rate();
        let total_duration = current.total_duration();
        Self {
            current,
            total_duration,
            events_tx: Some(events_tx),
            prefetch,
            position,
            config,
            on_transition,
            channels,
            sample_rate,
        }
    }
}

impl Iterator for GaplessSource {
    type Item = f32;

    #[inline]
    // moosync::no_instrument(reason = "hot loop: invoked per audio sample")
    fn next(&mut self) -> Option<Self::Item> {
        if let Some(sample) = self.current.next() {
            return Some(sample);
        }

        if self.config.is_active()
            && let Some(next) = self.prefetch.take()
        {
            self.channels = next.source.channels();
            self.sample_rate = next.source.sample_rate();
            self.total_duration = next.total_duration.or_else(|| next.source.total_duration());
            self.current = next.source;
            self.events_tx = Some(next.events_tx);
            self.position
                .reset(self.sample_rate.get(), self.channels.get());
            self.on_transition.emit(());
            return self.current.next();
        }

        if let Some(tx) = self.events_tx.take() {
            let _ = tx.send(PlayerEvent::Ended(String::new()));
        }
        None
    }

    #[inline]
    // moosync::no_instrument(reason = "hot loop: size_hint on audio thread")
    fn size_hint(&self) -> (usize, Option<usize>) { self.current.size_hint() }
}

impl Source for GaplessSource {
    #[inline]
    // moosync::no_instrument(reason = "trivial getter called frequently on
    // audio thread")
    fn current_span_len(&self) -> Option<usize> { self.current.current_span_len() }

    #[inline]
    // moosync::no_instrument(reason = "trivial getter called frequently on
    // audio thread")
    fn channels(&self) -> ChannelCount { self.channels }

    #[inline]
    // moosync::no_instrument(reason = "trivial getter called frequently on
    // audio thread")
    fn sample_rate(&self) -> SampleRate { self.sample_rate }

    #[inline]
    #[tracing::instrument(level = "debug", skip_all)]
    fn total_duration(&self) -> Option<Duration> { self.total_duration }

    #[inline]
    #[tracing::instrument(level = "debug", skip_all)]
    fn try_seek(&mut self, pos: Duration) -> Result<(), SeekError> {
        self.current.try_seek(pos)?;
        self.position.set_duration(pos);
        Ok(())
    }
}
