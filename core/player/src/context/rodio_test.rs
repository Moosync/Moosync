use std::{
    num::NonZero,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    thread,
    time::{Duration, Instant},
};

use extensions_proto::moosync::types::{PlayerState, player_event::Event as PlayerEvent};
use rodio::{
    Player,
    buffer::SamplesBuffer,
    cpal::{Error as CpalError, ErrorKind as CpalErrorKind},
    queue::SourcesQueueOutput,
};
use rstest::rstest;
use tokio::{
    runtime::Builder,
    sync::mpsc::{UnboundedReceiver, unbounded_channel},
    time::timeout,
};
use tracing_test::traced_test;

use super::{
    AudioPlayerContext,
    rodio::{
        OutputSink, RodioPlayerContext, SinkHealth, handle_stream_error, is_fatal_stream_error,
    },
};
use crate::{error::PlayerError, rodio::prefetch::PrefetchedTrack, source::ValidSrc};

#[tracing::instrument(level = "debug", skip_all)]
fn build_context_with_unpolled_player(
    seek_timeout: Duration,
) -> (
    Arc<RodioPlayerContext>,
    Arc<SinkHealth>,
    UnboundedReceiver<PlayerEvent>,
    SourcesQueueOutput,
) {
    let mut ctx = RodioPlayerContext::new();
    ctx.pipeline.seek_timeout = seek_timeout;
    let (player, output_queue) = Player::new();
    let sample_rate = NonZero::new(48000).unwrap();
    let channels = NonZero::new(2).unwrap();
    let samples = vec![0.0_f32; 48000 * 2 * 4];
    player.append(SamplesBuffer::new(channels, sample_rate, samples));

    let health = Arc::new(SinkHealth::new());
    let (events_tx, events_rx) = unbounded_channel();
    {
        let mut deck = ctx.deck.try_write().unwrap();
        deck.sink = Some(OutputSink {
            stream: None,
            health: Arc::clone(&health),
        });
        deck.active_player = Some(player);
    }
    *ctx.pipeline.active_events_tx.lock().unwrap() = Some(events_tx);

    (Arc::new(ctx), health, events_rx, output_queue)
}

#[rstest]
#[case(CpalErrorKind::DeviceNotAvailable, true)]
#[case(CpalErrorKind::StreamInvalidated, true)]
#[case(CpalErrorKind::HostUnavailable, true)]
#[case(CpalErrorKind::DeviceChanged, false)]
#[case(CpalErrorKind::Xrun, false)]
#[case(CpalErrorKind::RealtimeDenied, false)]
#[case(CpalErrorKind::DeviceBusy, false)]
#[case(CpalErrorKind::BackendError, false)]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
fn test_is_fatal_stream_error_classification(
    #[case] kind: CpalErrorKind,
    #[case] expected_fatal: bool,
) {
    let err = CpalError::new(kind);

    let is_fatal = is_fatal_stream_error(&err);

    assert_eq!(is_fatal, expected_fatal);
}

#[rstest]
#[case(CpalErrorKind::DeviceNotAvailable, true)]
#[case(CpalErrorKind::StreamInvalidated, true)]
#[case(CpalErrorKind::HostUnavailable, true)]
#[case(CpalErrorKind::DeviceChanged, false)]
#[case(CpalErrorKind::BackendError, false)]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
fn test_fatal_stream_error_callback_invalidates_and_emits_pause(
    #[case] kind: CpalErrorKind,
    #[case] should_invalidate: bool,
) {
    let health = SinkHealth::new();
    let (events_tx, mut events_rx) = unbounded_channel();
    let active_events_tx = Mutex::new(Some(events_tx));
    let err = CpalError::new(kind);

    handle_stream_error(&err, &health, &active_events_tx);

    assert_eq!(health.is_invalidated(), should_invalidate);
    if should_invalidate {
        let event = events_rx.try_recv().expect("expected Pause event");
        assert!(matches!(event, PlayerEvent::Pause(true)));
    } else {
        assert!(events_rx.try_recv().is_err());
    }
}

#[tracing::instrument(level = "debug", skip_all)]
fn drain_queue_for_cleanup(mut output_queue: SourcesQueueOutput) {
    for _ in 0..2048 {
        if output_queue.next().is_none() {
            break;
        }
    }
}

#[test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
fn test_seek_on_dead_sink_does_not_starve_tokio() {
    let runtime = Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .unwrap();
    let (ctx, health, mut events_rx, output_queue) =
        build_context_with_unpolled_player(Duration::from_millis(150));

    let (seek_res, states, unrelated) = runtime.block_on(async {
        let ctx_seek = Arc::clone(&ctx);
        let seek_task = tokio::spawn(async move { ctx_seek.seek(Duration::from_secs(1)).await });

        let mut state_tasks = Vec::new();
        for _ in 0..5 {
            let ctx_state = Arc::clone(&ctx);
            state_tasks.push(tokio::spawn(
                async move { ctx_state.get_player_state().await },
            ));
        }

        let unrelated_res = timeout(Duration::from_millis(50), tokio::spawn(async { 42 }))
            .await
            .unwrap()
            .unwrap();
        let seek_res = seek_task.await.unwrap();
        let mut states = Vec::new();
        for task in state_tasks {
            states.push(task.await.unwrap().unwrap());
        }
        (seek_res, states, unrelated_res)
    });

    drain_queue_for_cleanup(output_queue);
    runtime.shutdown_timeout(Duration::from_millis(200));

    assert_eq!(unrelated, 42);
    assert!(
        matches!(seek_res, Err(PlayerError::SeekError(_))),
        "got {seek_res:?}"
    );
    assert!(health.is_invalidated());
    assert!(matches!(events_rx.try_recv(), Ok(PlayerEvent::Pause(true))));
    assert_eq!(states.len(), 5);
    assert!(states.into_iter().all(|s| s == PlayerState::Stopped));
}

#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_seek_aborts_immediately_when_sink_invalidated() {
    let (ctx, health, mut events_rx, output_queue) =
        build_context_with_unpolled_player(Duration::from_secs(5));
    let health_trigger = Arc::clone(&health);
    let started = Instant::now();

    let trigger_task = tokio::spawn(async move {
        tokio::time::sleep(Duration::from_millis(25)).await;
        health_trigger.mark_invalidated();
    });
    let seek_res = ctx.seek(Duration::from_secs(1)).await;
    let elapsed = started.elapsed();
    trigger_task.await.unwrap();
    drain_queue_for_cleanup(output_queue);

    assert!(matches!(seek_res, Err(PlayerError::AudioDevice(_))));
    assert!(elapsed < Duration::from_millis(500));
    assert!(health.is_invalidated());
    assert!(matches!(events_rx.try_recv(), Ok(PlayerEvent::Pause(true))));
}

#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_seek_fails_fast_when_sink_already_invalidated() {
    let (ctx, health, _events_rx, _output_queue) =
        build_context_with_unpolled_player(Duration::from_secs(5));
    health.mark_invalidated();

    let seek_res = ctx.seek(Duration::from_secs(1)).await;
    let state = ctx.get_player_state().await.unwrap();

    assert!(matches!(seek_res, Err(PlayerError::AudioDevice(_))));
    assert_eq!(state, PlayerState::Stopped);
}

#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_seek_succeeds_on_healthy_active_player() {
    let (ctx, _health, _events_rx, mut output_queue) =
        build_context_with_unpolled_player(Duration::from_secs(2));
    let stop_poller = Arc::new(AtomicBool::new(false));
    let stop_flag = Arc::clone(&stop_poller);
    let poller = thread::spawn(move || {
        while !stop_flag.load(Ordering::Relaxed) {
            if output_queue.next().is_none() {
                break;
            }
            thread::sleep(Duration::from_millis(1));
        }
    });

    let seek_res = ctx.seek(Duration::from_secs(1)).await;
    let has_active_player = ctx.deck.read().await.active_player.is_some();
    stop_poller.store(true, Ordering::Relaxed);
    poller.join().unwrap();

    assert!(seek_res.is_ok(), "got {seek_res:?}");
    assert!(has_active_player);
}

#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_resolve_source_reuses_matching_prefetched_track() {
    let ctx = RodioPlayerContext::new();
    let sample_rate = NonZero::new(48000).unwrap();
    let channels = NonZero::new(2).unwrap();
    let (events_tx, _events_rx) = unbounded_channel();
    let track = PrefetchedTrack {
        src_key: "https://example.com/prefetched.mp3".to_string(),
        source: Box::new(SamplesBuffer::new(channels, sample_rate, vec![0.0_f32; 64])),
        total_duration: None,
        events_tx,
    };
    let generation = ctx.pipeline.prefetch.generation();
    assert!(ctx.pipeline.prefetch.store_if_current(generation, track));

    let result = ctx
        .resolve_source_for_src(
            ValidSrc::new_url("https://example.com/prefetched.mp3"),
            48000,
        )
        .await;
    let remaining = ctx.pipeline.prefetch.take();

    assert!(result.is_ok());
    let (_, resolved_rate, resolved_channels) = result.unwrap();
    assert_eq!(resolved_rate, 48000);
    assert_eq!(resolved_channels, 2);
    assert!(remaining.is_none());
}

#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_resolve_source_clears_mismatched_prefetched_track() {
    let ctx = RodioPlayerContext::new();
    let sample_rate = NonZero::new(48000).unwrap();
    let channels = NonZero::new(2).unwrap();
    let (events_tx, _events_rx) = unbounded_channel();
    let track = PrefetchedTrack {
        src_key: "https://example.com/other.mp3".to_string(),
        source: Box::new(SamplesBuffer::new(channels, sample_rate, vec![0.0_f32; 64])),
        total_duration: None,
        events_tx,
    };
    let generation = ctx.pipeline.prefetch.generation();
    assert!(ctx.pipeline.prefetch.store_if_current(generation, track));

    let result = ctx
        .resolve_source_for_src(
            ValidSrc::Path(std::path::PathBuf::from("/nonexistent/audio.mp3")),
            48000,
        )
        .await;
    let remaining = ctx.pipeline.prefetch.take();

    assert!(result.is_err());
    assert!(remaining.is_none());
}
