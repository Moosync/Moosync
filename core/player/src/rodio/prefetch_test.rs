use std::{num::NonZero, time::Duration};

use rodio::{ChannelCount, SampleRate, Source, source::SeekError};
use tokio::sync::mpsc::unbounded_channel;
use tracing_test::traced_test;
use types::player::PlaybackAudioConfig;

use crate::rodio::prefetch::{PlaybackPosition, PrefetchSlot, PrefetchedTrack, TransitionConfig};

struct DummySource;

impl Iterator for DummySource {
    type Item = f32;
    fn next(&mut self) -> Option<Self::Item> { None }
}

impl Source for DummySource {
    fn current_span_len(&self) -> Option<usize> { None }
    fn channels(&self) -> ChannelCount { NonZero::new(2).unwrap() }
    fn sample_rate(&self) -> SampleRate { NonZero::new(48000).unwrap() }
    fn total_duration(&self) -> Option<Duration> { Some(Duration::from_secs(10)) }
    fn try_seek(&mut self, _pos: Duration) -> Result<(), SeekError> { Ok(()) }
}

#[tracing::instrument(level = "debug", skip_all)]
fn make_track(key: &str) -> PrefetchedTrack {
    let (tx, _rx) = unbounded_channel();
    PrefetchedTrack {
        src_key: key.to_string(),
        source: Box::new(DummySource),
        total_duration: Some(Duration::from_secs(10)),
        events_tx: tx,
    }
}

#[test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
fn test_prefetch_slot_rejects_stale_generation_after_clear() {
    let slot = PrefetchSlot::default();
    let generation = slot.generation();
    slot.clear();

    let stored = slot.store_if_current(generation, make_track("song_a"));

    assert!(!stored);
    assert!(slot.take().is_none());
}

#[test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
fn test_prefetch_slot_take_matching_only_consumes_matching_src() {
    let slot = PrefetchSlot::default();
    let generation = slot.generation();
    assert!(slot.store_if_current(generation, make_track("https://example.com/2")));

    let miss = slot.take_matching("https://example.com/3");
    let hit = slot.take_matching("https://example.com/2");

    assert!(miss.is_none());
    let track = hit.unwrap();
    assert_eq!(track.src_key, "https://example.com/2");
    assert_eq!(track.total_duration, Some(Duration::from_secs(10)));
    assert_eq!(track.source.sample_rate().get(), 48000);
    assert!(track.events_tx.is_closed());
    assert!(slot.take().is_none());
}

#[test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
fn test_playback_position_advance_seek_and_reset() {
    let pos = PlaybackPosition::new(1000, 2);

    pos.advance(2000);
    let after_advance = pos.current();
    pos.set_duration(Duration::from_secs(5));
    let after_seek = pos.current();
    pos.reset(1000, 2);
    let after_reset = pos.current();

    assert_eq!(after_advance, Duration::from_secs(1));
    assert_eq!(after_seek, Duration::from_secs(5));
    assert_eq!(after_reset, Duration::ZERO);
}

#[test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
fn test_transition_config_tracks_gapless_and_crossfade() {
    let config = TransitionConfig::new(PlaybackAudioConfig::default());

    let initially_gapless = config.is_gapless_active();
    config.update(PlaybackAudioConfig {
        gapless_enabled: true,
        crossfade_duration: Duration::from_secs(3),
        ..Default::default()
    });
    let gapless_with_crossfade = config.is_gapless_active();
    let duration = config.crossfade_duration();

    assert!(initially_gapless);
    assert!(!gapless_with_crossfade);
    assert_eq!(duration, Duration::from_secs(3));
}
