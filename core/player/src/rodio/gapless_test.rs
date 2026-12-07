use std::{
    num::NonZero,
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
    time::Duration,
};

use extensions_proto::moosync::types::player_event::Event as PlayerEvent;
use rodio::{ChannelCount, SampleRate, Source, source::SeekError};
use tokio::sync::mpsc::unbounded_channel;
use tracing_test::traced_test;
use types::subscription::SubscriberList;

use crate::rodio::{
    gapless::{GaplessConfig, GaplessSource},
    prefetch::{PlaybackPosition, PrefetchSlot, PrefetchedTrack},
};

struct ToneSource {
    value: f32,
    remaining: usize,
}

impl ToneSource {
    #[tracing::instrument(level = "debug", skip_all)]
    fn new(value: f32, remaining: usize) -> Self { Self { value, remaining } }
}

impl Iterator for ToneSource {
    type Item = f32;

    fn next(&mut self) -> Option<Self::Item> {
        if self.remaining == 0 {
            return None;
        }
        self.remaining -= 1;
        Some(self.value)
    }
}

impl Source for ToneSource {
    fn current_span_len(&self) -> Option<usize> { None }
    fn channels(&self) -> ChannelCount { NonZero::new(1).unwrap() }
    fn sample_rate(&self) -> SampleRate { NonZero::new(1000).unwrap() }
    fn total_duration(&self) -> Option<Duration> {
        Some(Duration::from_millis(self.remaining as u64))
    }
    fn try_seek(&mut self, _pos: Duration) -> Result<(), SeekError> { Ok(()) }
}

#[test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
fn test_gapless_source_transitions_seamlessly_from_prefetch_slot() {
    let prefetch = Arc::new(PrefetchSlot::default());
    let position = Arc::new(PlaybackPosition::new(1000, 1));
    let config = Arc::new(GaplessConfig::new(true, false));
    let on_transition = SubscriberList::new();
    let transitions = Arc::new(AtomicUsize::new(0));
    let transitions_clone = Arc::clone(&transitions);
    on_transition.listen(move |()| {
        transitions_clone.fetch_add(1, Ordering::SeqCst);
    });
    let (tx1, mut rx1) = unbounded_channel();
    let (tx2, mut rx2) = unbounded_channel();
    let generation = prefetch.generation();
    prefetch.store_if_current(
        generation,
        PrefetchedTrack {
            src_key: "track2".to_string(),
            source: Box::new(ToneSource::new(0.5, 3)),
            total_duration: Some(Duration::from_millis(3)),
            events_tx: tx2,
        },
    );
    let source = GaplessSource::new(
        Box::new(ToneSource::new(1.0, 2)),
        tx1,
        prefetch,
        Arc::clone(&position),
        config,
        on_transition,
    );

    let samples: Vec<f32> = source.collect();

    assert_eq!(samples, vec![1.0, 1.0, 0.5, 0.5, 0.5]);
    assert_eq!(transitions.load(Ordering::SeqCst), 1);
    assert!(rx1.try_recv().is_err());
    assert!(matches!(rx2.try_recv(), Ok(PlayerEvent::Ended(_))));
}

#[test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
fn test_gapless_source_emits_ended_when_prefetch_cleared_or_disabled() {
    let prefetch = Arc::new(PrefetchSlot::default());
    let position = Arc::new(PlaybackPosition::new(1000, 1));
    let config = Arc::new(GaplessConfig::new(true, false));
    let (tx1, mut rx1) = unbounded_channel();
    let (tx2, _rx2) = unbounded_channel();
    let generation = prefetch.generation();
    prefetch.store_if_current(
        generation,
        PrefetchedTrack {
            src_key: "stale".to_string(),
            source: Box::new(ToneSource::new(0.5, 5)),
            total_duration: Some(Duration::from_millis(5)),
            events_tx: tx2,
        },
    );
    prefetch.clear();
    let source = GaplessSource::new(
        Box::new(ToneSource::new(1.0, 2)),
        tx1,
        prefetch,
        position,
        config,
        SubscriberList::new(),
    );

    let samples: Vec<f32> = source.collect();

    assert_eq!(samples, vec![1.0, 1.0]);
    assert!(matches!(rx1.try_recv(), Ok(PlayerEvent::Ended(_))));
}

#[test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
fn test_gapless_config_suppressed_when_crossfade_active() {
    let config = GaplessConfig::new(true, false);

    let initially_active = config.is_active();
    config.update(true, true);
    let active_with_crossfade = config.is_active();
    config.update(false, false);
    let active_when_disabled = config.is_active();

    assert!(initially_active);
    assert!(!active_with_crossfade);
    assert!(!active_when_disabled);
}
