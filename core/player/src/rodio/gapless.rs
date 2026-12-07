use std::{sync::Arc, time::Duration};

use extensions_proto::moosync::types::player_event::Event as PlayerEvent;
use rodio::{ChannelCount, SampleRate, Source, source::SeekError};
use tokio::sync::mpsc::UnboundedSender;

use crate::rodio::prefetch::PrefetchSlot;

/// Plays `current` to EOF, then seamlessly pulls the next track from
/// `PrefetchSlot` when active.
pub(crate) struct GaplessSource {
    current: Box<dyn Source<Item = f32> + Send>,
    events_tx: Option<UnboundedSender<PlayerEvent>>,
    prefetch: Arc<PrefetchSlot>,
}

impl GaplessSource {
    /// Wraps `current` with the shared `prefetch` slot for gapless EOF
    /// transitions.
    #[tracing::instrument(level = "debug", skip_all)]
    pub(crate) fn new(
        current: Box<dyn Source<Item = f32> + Send>,
        events_tx: UnboundedSender<PlayerEvent>,
        prefetch: Arc<PrefetchSlot>,
    ) -> Self {
        Self {
            current,
            events_tx: Some(events_tx),
            prefetch,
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

        if self.prefetch.config.is_gapless_active()
            && let Some(next) = self.prefetch.take()
        {
            self.current = next.source;
            self.events_tx = Some(next.events_tx);
            self.prefetch.position.reset(
                self.current.sample_rate().get(),
                self.current.channels().get(),
            );
            self.prefetch.on_transition.emit(());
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
    fn channels(&self) -> ChannelCount { self.current.channels() }

    #[inline]
    // moosync::no_instrument(reason = "trivial getter called frequently on
    // audio thread")
    fn sample_rate(&self) -> SampleRate { self.current.sample_rate() }

    #[inline]
    #[tracing::instrument(level = "debug", skip_all)]
    fn total_duration(&self) -> Option<Duration> { self.current.total_duration() }

    #[inline]
    #[tracing::instrument(level = "debug", skip_all)]
    fn try_seek(&mut self, pos: Duration) -> Result<(), SeekError> {
        self.current.try_seek(pos)?;
        self.prefetch.position.set_duration(pos);
        Ok(())
    }
}
