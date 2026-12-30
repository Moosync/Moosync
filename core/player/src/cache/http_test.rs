use std::{
    sync::{Arc, Condvar, Mutex, atomic::AtomicBool},
    time::Duration,
};

use rstest::rstest;
use tokio::sync::Notify;
use tracing_test::traced_test;

use super::{
    downloader::{CacheState, SessionShared},
    http::{SeekInterrupt, ThroughputTracker, classify_seek_interrupt, should_interrupt_for_seek},
    sparse_file::SparseCacheFile,
};

const TEST_CHUNK_SIZE: usize = 32 * 1024;

#[tracing::instrument(level = "debug", skip_all)]
fn build_shared_session(
    range_supported: bool,
    requested_chunk: Option<usize>,
) -> Arc<SessionShared> {
    let mut store = SparseCacheFile::in_memory();
    store.meta.chunk_size = TEST_CHUNK_SIZE as u32;
    store.meta.range_supported = range_supported;

    Arc::new(SessionShared {
        state: Mutex::new(CacheState {
            store,
            requested_chunk,
            fatal_error: None,
            stream_eof: false,
            active_readers: 1,
            seekable_while_downloading: true,
            allow_encrypted: false,
        }),
        condvar: Condvar::new(),
        wake_bg: Notify::new(),
        cancel: AtomicBool::new(false),
    })
}

#[test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
fn test_forward_seek_threshold_defaults_before_measurements() {
    let tracker = ThroughputTracker::new();

    let default_chunks = tracker.forward_seek_threshold_chunks(TEST_CHUNK_SIZE);
    let zero_chunk_size = tracker.forward_seek_threshold_chunks(0);

    assert_eq!(default_chunks, 2);
    assert_eq!(zero_chunk_size, 2);
}

#[rstest]
#[case(128 * 1024, Duration::from_secs(1), Duration::from_millis(300), 2)]
#[case(1024 * 1024, Duration::from_secs(1), Duration::from_millis(300), 9)]
#[case(4 * 1024 * 1024, Duration::from_secs(1), Duration::from_millis(300), 16)]
#[case(512 * 1024, Duration::from_secs(1), Duration::from_millis(600), 9)]
#[case(20 * 1024 * 1024, Duration::from_secs(1), Duration::from_millis(2), 16)]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
fn test_forward_seek_threshold_adapts_and_clamps_by_throughput(
    #[case] bytes: u64,
    #[case] elapsed: Duration,
    #[case] ttfb: Duration,
    #[case] expected_chunks: usize,
) {
    let mut tracker = ThroughputTracker::new();
    tracker.record_ttfb(ttfb);
    tracker.record_transfer(bytes, elapsed);

    let threshold = tracker.forward_seek_threshold_chunks(TEST_CHUNK_SIZE);

    assert_eq!(threshold, expected_chunks);
}

#[test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
fn test_throughput_tracker_ewma_smooths_and_ignores_zero_samples() {
    let mut tracker = ThroughputTracker::new();
    tracker.record_ttfb(Duration::from_millis(300));
    tracker.record_transfer(4 * 1024 * 1024, Duration::from_secs(1));

    tracker.record_ttfb(Duration::ZERO);
    tracker.record_transfer(0, Duration::from_secs(1));
    tracker.record_transfer(1024, Duration::ZERO);
    let after_zero_samples = tracker.forward_seek_threshold_chunks(TEST_CHUNK_SIZE);

    tracker.record_transfer(64 * 1024, Duration::from_secs(1));
    let after_one_slow_sample = tracker.forward_seek_threshold_chunks(TEST_CHUNK_SIZE);

    for _ in 0..12 {
        tracker.record_transfer(64 * 1024, Duration::from_secs(1));
    }
    let after_many_slow_samples = tracker.forward_seek_threshold_chunks(TEST_CHUNK_SIZE);

    assert_eq!(after_zero_samples, 16);
    assert!(after_one_slow_sample > after_many_slow_samples);
    assert_eq!(after_many_slow_samples, 2);
}

#[test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
fn test_should_interrupt_for_seek_respects_adaptive_threshold() {
    let mut tracker = ThroughputTracker::new();
    tracker.record_ttfb(Duration::from_millis(300));
    tracker.record_transfer(4 * 1024 * 1024, Duration::from_secs(1));

    let within_window = build_shared_session(true, Some(10));
    let beyond_window = build_shared_session(true, Some(17));
    let backward_seek = build_shared_session(true, Some(2));
    let no_range_support = build_shared_session(false, Some(50));

    let interrupt_within = should_interrupt_for_seek(&within_window, 0, TEST_CHUNK_SIZE, &tracker);
    let interrupt_beyond = should_interrupt_for_seek(&beyond_window, 0, TEST_CHUNK_SIZE, &tracker);
    let interrupt_backward =
        should_interrupt_for_seek(&backward_seek, 5, TEST_CHUNK_SIZE, &tracker);
    let interrupt_no_range =
        should_interrupt_for_seek(&no_range_support, 0, TEST_CHUNK_SIZE, &tracker);

    assert!(!interrupt_within);
    assert!(interrupt_beyond);
    assert!(interrupt_backward);
    assert!(!interrupt_no_range);
}

#[test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
fn test_classify_seek_interrupt_defers_small_forward_seeks_before_throughput_measured() {
    let tracker = ThroughputTracker::new();
    let small_forward = build_shared_session(true, Some(10));
    let large_forward = build_shared_session(true, Some(40));
    let backward = build_shared_session(true, Some(2));

    let small_result = classify_seek_interrupt(&small_forward, 0, TEST_CHUNK_SIZE, &tracker, true);
    let large_result = classify_seek_interrupt(&large_forward, 0, TEST_CHUNK_SIZE, &tracker, true);
    let backward_result = classify_seek_interrupt(&backward, 5, TEST_CHUNK_SIZE, &tracker, true);

    assert_eq!(small_result, SeekInterrupt::None);
    assert_eq!(large_result, SeekInterrupt::Forward);
    assert_eq!(backward_result, SeekInterrupt::Backward);
}

#[test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
fn test_classify_seek_interrupt_blocks_forward_when_disabled_but_allows_backward() {
    let mut tracker = ThroughputTracker::new();
    tracker.record_ttfb(Duration::from_millis(300));
    tracker.record_transfer(4 * 1024 * 1024, Duration::from_secs(1));
    let far_forward = build_shared_session(true, Some(40));
    let backward = build_shared_session(true, Some(2));

    let forward_result = classify_seek_interrupt(&far_forward, 0, TEST_CHUNK_SIZE, &tracker, false);
    let backward_result = classify_seek_interrupt(&backward, 5, TEST_CHUNK_SIZE, &tracker, false);

    assert_eq!(forward_result, SeekInterrupt::None);
    assert_eq!(backward_result, SeekInterrupt::Backward);
}
