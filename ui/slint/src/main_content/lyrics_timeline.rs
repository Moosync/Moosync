use songs_proto::{
    duration_proto::google::protobuf::Duration as ProtoDuration, moosync::types::Lyrics,
};

use crate::LyricLineModel;

const MIN_EARLY_RETRY_MS: i64 = 15;
const EARLY_WAKEUP_THRESHOLD_MS: i64 = 50;
const STALL_BACKOFF_BASE_MS: i64 = 100;
const STALL_BACKOFF_MAX_MS: i64 = 1_000;

pub(crate) struct PreparedLyrics {
    pub models: Vec<LyricLineModel>,
    pub timeline: LyricsTimeline,
    pub offset_ms: i64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct TimelineSnapshot {
    pub active_index: i32,
    pub next_transition_delay_ms: Option<i64>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct LyricsTimeline {
    timestamps_ms: Vec<i64>,
    is_synced: bool,
}

#[tracing::instrument(level = "trace", skip_all)]
pub(crate) fn proto_duration_to_ms(duration: &ProtoDuration) -> i64 {
    duration
        .seconds
        .saturating_mul(1_000)
        .saturating_add((duration.nanos / 1_000_000) as i64)
}

#[tracing::instrument(level = "trace", skip_all)]
pub(crate) fn ms_to_proto_duration(offset_ms: i64) -> ProtoDuration {
    ProtoDuration {
        seconds: offset_ms / 1_000,
        nanos: ((offset_ms % 1_000) * 1_000_000) as i32,
    }
}

impl PreparedLyrics {
    #[tracing::instrument(level = "debug", skip_all)]
    pub(crate) fn new(mut lyrics: Lyrics) -> Self {
        if lyrics.is_synced {
            // Stable sort guarantees UI models and LyricsTimeline share 1:1
            // indices and timestamps are monotonically
            // non-decreasing for binary search.
            lyrics.lines.sort_by_key(|line| line.time_ms);
        }

        let offset_ms = lyrics
            .offset
            .as_ref()
            .map(proto_duration_to_ms)
            .unwrap_or(0);
        let mut models = Vec::with_capacity(lyrics.lines.len());
        let mut timestamps_ms = Vec::with_capacity(lyrics.lines.len());

        for line in lyrics.lines {
            timestamps_ms.push(line.time_ms);
            models.push(LyricLineModel {
                text: line.text.into(),
                time_ms: line.time_ms.clamp(i32::MIN as i64, i32::MAX as i64) as i32,
            });
        }

        Self {
            models,
            timeline: LyricsTimeline::new(timestamps_ms, lyrics.is_synced),
            offset_ms,
        }
    }
}

impl LyricsTimeline {
    #[tracing::instrument(level = "debug", skip_all)]
    pub(crate) fn new(mut timestamps_ms: Vec<i64>, is_synced: bool) -> Self {
        if is_synced {
            timestamps_ms.sort_unstable();
        }
        Self {
            timestamps_ms,
            is_synced,
        }
    }

    #[tracing::instrument(level = "debug", skip_all)]
    pub(crate) fn empty() -> Self {
        Self {
            timestamps_ms: Vec::new(),
            is_synced: false,
        }
    }

    #[tracing::instrument(level = "trace", skip_all)]
    pub(crate) fn is_synced_and_non_empty(&self) -> bool {
        self.is_synced && !self.timestamps_ms.is_empty()
    }

    #[tracing::instrument(level = "trace", skip_all)]
    pub(crate) fn evaluate(&self, position_ms: i64, offset_ms: i64) -> TimelineSnapshot {
        if !self.is_synced_and_non_empty() {
            return TimelineSnapshot {
                active_index: -1,
                next_transition_delay_ms: None,
            };
        }

        let effective_ms = position_ms.saturating_add(offset_ms);
        let next_index = self
            .timestamps_ms
            .partition_point(|&timestamp_ms| timestamp_ms <= effective_ms);
        let active_index = (next_index as i32) - 1;
        let next_transition_delay_ms = self
            .timestamps_ms
            .get(next_index)
            .map(|&next_ms| next_ms.saturating_sub(effective_ms).max(1));

        TimelineSnapshot {
            active_index,
            next_transition_delay_ms,
        }
    }
}

#[tracing::instrument(level = "trace", skip_all)]
pub(crate) fn compute_wakeup_delay_ms(remaining_ms: i64, consecutive_stalls: u32) -> u64 {
    let clamped_remaining = remaining_ms.max(1);
    if consecutive_stalls == 0 {
        return clamped_remaining as u64;
    }
    if consecutive_stalls == 1 && clamped_remaining <= EARLY_WAKEUP_THRESHOLD_MS {
        return clamped_remaining.max(MIN_EARLY_RETRY_MS) as u64;
    }

    let shift = consecutive_stalls.saturating_sub(2).min(4);
    let backoff_ms = STALL_BACKOFF_BASE_MS
        .saturating_mul(1_i64 << shift)
        .min(STALL_BACKOFF_MAX_MS);
    clamped_remaining.max(backoff_ms) as u64
}
