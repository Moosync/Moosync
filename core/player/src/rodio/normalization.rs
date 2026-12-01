//! Volume normalization `rodio::Source` wrapper written for Moosync.
//!
//! - Uses the `ebur128` crate (MIT/Apache-2.0) for ITU-R BS.1770 / EBU R128
//!   real-time loudness measurement on untagged local files and remote streams.
//! - Uses standard ReplayGain 2.0 (-18 LUFS reference) dB-to-linear gain
//!   conversion with peak clamping when embedded tags are present, and a
//!   standard `tanh` soft-clip limiter above -1.0 dBFS.

use std::{
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicU32, Ordering},
    },
    time::Duration,
};

use ebur128::{EbuR128, Mode};
use rodio::{ChannelCount, SampleRate, Source, source::SeekError};

use crate::rodio::decoder::ReplayGainInfo;

const REPLAYGAIN_REFERENCE_LUFS: f32 = -18.0;
const MIN_GAIN_DB: f32 = -12.0;
const MAX_GAIN_DB: f32 = 12.0;
const INITIAL_SLEW_DB_PER_SEC: f32 = 18.0;
const STEADY_SLEW_DB_PER_SEC: f32 = 4.0;
const INITIAL_CONVERGENCE_CHUNKS: u32 = 10; // ~1s fast convergence so crossfades are normalized
const SOFT_CLIP_THRESHOLD: f32 = 0.891_250_9; // -1.0 dBFS
const WARMUP_CHUNKS: u32 = 1; // ~100ms before dynamic gain adjusts (uses Mode::M)

#[derive(Debug)]
pub struct NormalizationConfigHandle {
    enabled: AtomicBool,
    target_lufs_bits: AtomicU32,
}

impl NormalizationConfigHandle {
    #[tracing::instrument(level = "debug", skip_all)]
    pub fn new(enabled: bool, target_lufs: f32) -> Self {
        Self {
            enabled: AtomicBool::new(enabled),
            target_lufs_bits: AtomicU32::new(target_lufs.to_bits()),
        }
    }

    #[tracing::instrument(level = "debug", skip_all)]
    pub fn update(&self, enabled: bool, target_lufs: f32) {
        self.enabled.store(enabled, Ordering::Relaxed);
        self.target_lufs_bits
            .store(target_lufs.to_bits(), Ordering::Relaxed);
    }

    #[inline]
    // moosync::no_instrument(reason = "hot loop: read on audio thread")
    pub fn is_enabled(&self) -> bool { self.enabled.load(Ordering::Relaxed) }

    #[inline]
    // moosync::no_instrument(reason = "hot loop: read on audio thread")
    pub fn target_lufs(&self) -> f32 {
        f32::from_bits(self.target_lufs_bits.load(Ordering::Relaxed))
    }
}

#[inline]
// moosync::no_instrument(reason = "hot loop: pure math helper")
pub(crate) fn db_to_linear(db: f32) -> f32 { 10.0_f32.powf(db / 20.0) }

#[inline]
// moosync::no_instrument(reason = "hot loop: pure math helper")
pub(crate) fn soft_clip(sample: f32) -> f32 {
    let abs = sample.abs();
    if abs <= SOFT_CLIP_THRESHOLD {
        return sample;
    }
    let headroom = 1.0 - SOFT_CLIP_THRESHOLD;
    let excess = (abs - SOFT_CLIP_THRESHOLD) / headroom;
    let shaped = SOFT_CLIP_THRESHOLD + headroom * excess.tanh();
    sample.signum() * shaped.min(1.0)
}

#[tracing::instrument(level = "debug", skip_all)]
pub(crate) fn compute_replaygain_linear(info: ReplayGainInfo, target_lufs: f32) -> f32 {
    let Some(gain_db) = info.track_gain_db else {
        return 1.0;
    };
    let adjusted_db =
        (gain_db + (target_lufs - REPLAYGAIN_REFERENCE_LUFS)).clamp(MIN_GAIN_DB, MAX_GAIN_DB);
    let linear = db_to_linear(adjusted_db);
    match info.track_peak {
        Some(peak) if peak > 0.0 => linear.min(1.0 / peak),
        _ => linear,
    }
}

pub struct NormalizedSource<S> {
    source: S,
    replay_gain: Option<ReplayGainInfo>,
    config: Arc<NormalizationConfigHandle>,
    ebur: Option<EbuR128>,
    channels: usize,
    sample_rate: u32,
    analysis_buffer: Vec<f32>,
    chunk_samples: usize,
    chunks_processed: u32,
    current_gain: f32,
    target_gain: f32,
    initial_slew_factor_per_sample: f32,
    steady_slew_factor_per_sample: f32,
}

impl<S: Source<Item = f32>> NormalizedSource<S> {
    #[tracing::instrument(level = "debug", skip_all)]
    pub fn new(
        source: S,
        replay_gain: Option<ReplayGainInfo>,
        config: Arc<NormalizationConfigHandle>,
    ) -> Self {
        let channels = source.channels().get() as usize;
        let sample_rate = source.sample_rate().get().max(1);
        let chunk_frames = (sample_rate / 10).max(1) as usize;
        let chunk_samples = chunk_frames * channels;

        let has_static_gain = replay_gain.and_then(|rg| rg.track_gain_db).is_some();
        let ebur = if has_static_gain {
            None
        } else {
            EbuR128::new(channels as u32, sample_rate, Mode::M | Mode::S | Mode::I).ok()
        };

        let initial_gain = replay_gain
            .map(|rg| compute_replaygain_linear(rg, config.target_lufs()))
            .unwrap_or(1.0);

        let total_samples_per_sec = ((sample_rate as f32) * (channels as f32)).max(1.0);
        let initial_slew_factor_per_sample =
            db_to_linear(INITIAL_SLEW_DB_PER_SEC / total_samples_per_sec);
        let steady_slew_factor_per_sample =
            db_to_linear(STEADY_SLEW_DB_PER_SEC / total_samples_per_sec);

        Self {
            source,
            replay_gain,
            config,
            ebur,
            channels,
            sample_rate,
            analysis_buffer: Vec::with_capacity(chunk_samples),
            chunk_samples,
            chunks_processed: 0,
            current_gain: initial_gain,
            target_gain: initial_gain,
            initial_slew_factor_per_sample,
            steady_slew_factor_per_sample,
        }
    }

    #[inline]
    // moosync::no_instrument(reason = "hot loop: invoked per 100ms audio
    // chunk")
    fn update_loudness_estimate(&mut self) {
        let Some(ref mut ebur) = self.ebur else {
            if let Some(rg) = self.replay_gain {
                self.target_gain = compute_replaygain_linear(rg, self.config.target_lufs());
            }
            return;
        };

        if ebur.add_frames_f32(&self.analysis_buffer).is_err() {
            self.analysis_buffer.clear();
            return;
        }
        self.analysis_buffer.clear();
        self.chunks_processed = self.chunks_processed.saturating_add(1);

        if self.chunks_processed < WARMUP_CHUNKS {
            return;
        }

        let measured_lufs = ebur
            .loudness_global()
            .ok()
            .filter(|v| v.is_finite() && *v > -70.0)
            .or_else(|| {
                ebur.loudness_shortterm()
                    .ok()
                    .filter(|v| v.is_finite() && *v > -70.0)
            })
            .or_else(|| {
                ebur.loudness_momentary()
                    .ok()
                    .filter(|v| v.is_finite() && *v > -70.0)
            });

        if let Some(lufs) = measured_lufs {
            let delta_db =
                (self.config.target_lufs() - lufs as f32).clamp(MIN_GAIN_DB, MAX_GAIN_DB);
            self.target_gain = db_to_linear(delta_db);
        }
    }

    #[inline]
    // moosync::no_instrument(reason = "hot loop: invoked per audio sample")
    fn step_gain(&mut self, desired_gain: f32) -> f32 {
        if (self.current_gain - desired_gain).abs() < 1e-5 {
            self.current_gain = desired_gain;
            return self.current_gain;
        }
        let factor = if self.chunks_processed < INITIAL_CONVERGENCE_CHUNKS {
            self.initial_slew_factor_per_sample
        } else {
            self.steady_slew_factor_per_sample
        };
        if self.current_gain < desired_gain {
            self.current_gain = (self.current_gain * factor).min(desired_gain);
        } else {
            self.current_gain = (self.current_gain / factor).max(desired_gain);
        }
        self.current_gain
    }
}

impl<S: Source<Item = f32>> Iterator for NormalizedSource<S> {
    type Item = f32;

    #[inline]
    // moosync::no_instrument(reason = "hot loop: invoked per audio sample")
    fn next(&mut self) -> Option<Self::Item> {
        let sample = self.source.next()?;

        if self.ebur.is_some() {
            self.analysis_buffer.push(sample);
            if self.analysis_buffer.len() >= self.chunk_samples {
                self.update_loudness_estimate();
            }
        } else if self.replay_gain.is_some() {
            self.target_gain = compute_replaygain_linear(
                self.replay_gain.unwrap_or_default(),
                self.config.target_lufs(),
            );
        }

        if !self.config.is_enabled() {
            self.current_gain = 1.0;
            return Some(sample);
        }

        let gain = if self.ebur.is_none() {
            self.current_gain = self.target_gain;
            self.target_gain
        } else {
            self.step_gain(self.target_gain)
        };

        Some(soft_clip(sample * gain))
    }

    #[inline]
    // moosync::no_instrument(reason = "hot loop: size_hint on audio thread")
    fn size_hint(&self) -> (usize, Option<usize>) { self.source.size_hint() }
}

impl<S: Source<Item = f32>> Source for NormalizedSource<S> {
    #[inline]
    // moosync::no_instrument(reason = "trivial getter called frequently on
    // audio thread")
    fn current_span_len(&self) -> Option<usize> { self.source.current_span_len() }

    #[inline]
    // moosync::no_instrument(reason = "trivial getter called frequently on
    // audio thread")
    fn channels(&self) -> ChannelCount { self.source.channels() }

    #[inline]
    // moosync::no_instrument(reason = "trivial getter called frequently on
    // audio thread")
    fn sample_rate(&self) -> SampleRate { self.source.sample_rate() }

    #[inline]
    #[tracing::instrument(level = "debug", skip_all)]
    fn total_duration(&self) -> Option<Duration> { self.source.total_duration() }

    #[inline]
    #[tracing::instrument(level = "debug", skip_all)]
    fn try_seek(&mut self, pos: Duration) -> Result<(), SeekError> {
        self.analysis_buffer.clear();
        if let Some(ref mut ebur) = self.ebur {
            *ebur = EbuR128::new(
                self.channels as u32,
                self.sample_rate,
                Mode::M | Mode::S | Mode::I,
            )
            .unwrap_or_else(|_| panic!("valid ebur128 params"));
            self.chunks_processed = 0;
        }
        self.source.try_seek(pos)
    }
}
