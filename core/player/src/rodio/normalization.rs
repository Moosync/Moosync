//! Volume normalization `rodio::Source` wrapper written for Moosync.
//!
//! - Uses the `ebur128` crate (MIT/Apache-2.0) for ITU-R BS.1770 / EBU R128
//!   real-time loudness measurement with a 400ms sliding lookahead on untagged
//!   local files and remote streams so attenuation applies immediately on start
//!   and seek.
//! - Uses standard ReplayGain 2.0 (-18 LUFS reference) dB-to-linear gain
//!   conversion with peak clamping when embedded tags are present, and a
//!   standard `tanh` soft-clip limiter above -1.0 dBFS.

use std::{
    collections::VecDeque,
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicU32, Ordering},
    },
    time::Duration,
};

use ebur128::{EbuR128, Mode};
use rodio::{ChannelCount, SampleRate, Source, source::SeekError};
use tracing::error;

use crate::rodio::decoder::ReplayGainInfo;

const REPLAYGAIN_REFERENCE_LUFS: f32 = -18.0;
const MIN_GAIN_DB: f32 = -24.0;
const MAX_GAIN_DB: f32 = 12.0;
const ATTACK_SLEW_DB_PER_SEC: f32 = 40.0;
const RELEASE_SLEW_DB_PER_SEC: f32 = 4.0;
const LOOKAHEAD_CHUNKS: usize = 4; // 400ms = 1 complete ITU-R BS.1770 gating block
const MOMENTARY_HEADROOM_DB: f32 = 3.0;
const SOFT_CLIP_THRESHOLD: f32 = 0.891_250_9; // -1.0 dBFS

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

#[inline]
// moosync::no_instrument(reason = "hot loop: invoked per 100ms audio chunk")
fn feed_ebur_frames(ebur: &mut EbuR128, frames_fed: &mut usize, channels: usize, samples: &[f32]) {
    let frames = samples.len() / channels.max(1);
    if frames == 0 {
        return;
    }
    let aligned_len = frames * channels;
    match ebur.add_frames_f32(&samples[..aligned_len]) {
        Ok(()) => *frames_fed = frames_fed.saturating_add(frames),
        Err(err) => error!("ebur128 add_frames_f32 failed: {:?}", err),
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
    lookahead: VecDeque<f32>,
    chunk_samples: usize,
    lookahead_frames: usize,
    lookahead_samples: usize,
    frames_fed: usize,
    source_eof: bool,
    primed: bool,
    current_gain: f32,
    target_gain: f32,
    attack_slew_factor_per_sample: f32,
    release_slew_factor_per_sample: f32,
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
        let chunk_frames = ((sample_rate as usize) + 5) / 10;
        let chunk_frames = chunk_frames.max(1);
        let chunk_samples = chunk_frames * channels;
        let lookahead_frames = chunk_frames * LOOKAHEAD_CHUNKS;
        let lookahead_samples = chunk_samples * LOOKAHEAD_CHUNKS;

        let has_static_gain = replay_gain.and_then(|rg| rg.track_gain_db).is_some();
        let ebur = if has_static_gain {
            None
        } else {
            EbuR128::new(channels as u32, sample_rate, Mode::M | Mode::I).ok()
        };

        let initial_gain = replay_gain
            .map(|rg| compute_replaygain_linear(rg, config.target_lufs()))
            .unwrap_or(1.0);

        let total_samples_per_sec = ((sample_rate as f32) * (channels as f32)).max(1.0);
        let attack_slew_factor_per_sample =
            db_to_linear(ATTACK_SLEW_DB_PER_SEC / total_samples_per_sec);
        let release_slew_factor_per_sample =
            db_to_linear(RELEASE_SLEW_DB_PER_SEC / total_samples_per_sec);
        let lookahead_capacity = if ebur.is_some() {
            lookahead_samples + 1
        } else {
            0
        };

        let mut instance = Self {
            source,
            replay_gain,
            config,
            ebur,
            channels,
            sample_rate,
            analysis_buffer: Vec::with_capacity(chunk_samples),
            lookahead: VecDeque::with_capacity(lookahead_capacity),
            chunk_samples,
            lookahead_frames,
            lookahead_samples,
            frames_fed: 0,
            source_eof: false,
            primed: false,
            current_gain: initial_gain,
            target_gain: initial_gain,
            attack_slew_factor_per_sample,
            release_slew_factor_per_sample,
        };

        if instance.ebur.is_some() && instance.config.is_enabled() {
            instance.prime_lookahead();
        }

        instance
    }

    #[inline]
    // moosync::no_instrument(reason = "hot loop: invoked per 100ms audio
    // chunk")
    fn measure_loudness(&self) -> Option<f32> {
        let ebur = self.ebur.as_ref()?;
        let global = ebur
            .loudness_global()
            .ok()
            .filter(|v| v.is_finite() && *v > -70.0)
            .map(|v| v as f32);

        let momentary = if self.frames_fed >= self.lookahead_frames {
            ebur.loudness_momentary()
                .ok()
                .filter(|v| v.is_finite() && *v > -70.0)
                .map(|v| v as f32)
        } else if self.source_eof && self.frames_fed > 0 {
            let window_ms =
                (((self.frames_fed as u64) * 1000) / self.sample_rate as u64).min(400) as u32;
            if window_ms > 0 {
                ebur.loudness_window(window_ms)
                    .ok()
                    .filter(|v| v.is_finite() && *v > -70.0)
                    .map(|v| v as f32)
            } else {
                None
            }
        } else {
            None
        };

        match (global, momentary) {
            (Some(g), Some(m)) => Some(g.max(m - MOMENTARY_HEADROOM_DB)),
            (Some(g), None) => Some(g),
            (None, Some(m)) => Some(m),
            (None, None) => None,
        }
    }

    #[inline]
    // moosync::no_instrument(reason = "hot loop: invoked per 100ms audio
    // chunk")
    fn update_target_gain_from_ebur(&mut self) {
        if let Some(lufs) = self.measure_loudness() {
            let delta_db = (self.config.target_lufs() - lufs).clamp(MIN_GAIN_DB, MAX_GAIN_DB);
            self.target_gain = db_to_linear(delta_db);
        }
    }

    #[tracing::instrument(level = "debug", skip_all)]
    fn prime_lookahead(&mut self) {
        self.primed = true;
        if self.ebur.is_none() {
            return;
        }

        while self.lookahead.len() < self.lookahead_samples && !self.source_eof {
            let Some(sample) = self.source.next() else {
                self.source_eof = true;
                break;
            };
            self.lookahead.push_back(sample);
            self.analysis_buffer.push(sample);
            if self.analysis_buffer.len() >= self.chunk_samples {
                if let Some(ref mut ebur) = self.ebur {
                    feed_ebur_frames(
                        ebur,
                        &mut self.frames_fed,
                        self.channels,
                        &self.analysis_buffer,
                    );
                }
                self.analysis_buffer.clear();
            }
        }

        if self.source_eof && !self.analysis_buffer.is_empty() {
            if let Some(ref mut ebur) = self.ebur {
                feed_ebur_frames(
                    ebur,
                    &mut self.frames_fed,
                    self.channels,
                    &self.analysis_buffer,
                );
            }
            self.analysis_buffer.clear();
        }

        if let Some(lufs) = self.measure_loudness() {
            let delta_db = (self.config.target_lufs() - lufs).clamp(MIN_GAIN_DB, MAX_GAIN_DB);
            self.target_gain = db_to_linear(delta_db);
            self.current_gain = self.target_gain.min(1.0);
        } else {
            self.target_gain = self.target_gain.min(1.0);
            self.current_gain = self.current_gain.min(1.0);
        }
    }

    #[inline]
    // moosync::no_instrument(reason = "hot loop: invoked per 100ms audio
    // chunk")
    fn flush_analysis_chunk(&mut self) {
        if let Some(ref mut ebur) = self.ebur {
            feed_ebur_frames(
                ebur,
                &mut self.frames_fed,
                self.channels,
                &self.analysis_buffer,
            );
        }
        self.analysis_buffer.clear();
        self.update_target_gain_from_ebur();
    }

    #[inline]
    // moosync::no_instrument(reason = "hot loop: invoked per audio sample")
    fn step_gain(&mut self, desired_gain: f32) -> f32 {
        if (self.current_gain - desired_gain).abs() < 1e-5 {
            self.current_gain = desired_gain;
            return self.current_gain;
        }
        if self.current_gain > desired_gain {
            self.current_gain =
                (self.current_gain / self.attack_slew_factor_per_sample).max(desired_gain);
        } else {
            self.current_gain =
                (self.current_gain * self.release_slew_factor_per_sample).min(desired_gain);
        }
        self.current_gain
    }
}

impl<S: Source<Item = f32>> Iterator for NormalizedSource<S> {
    type Item = f32;

    #[inline]
    // moosync::no_instrument(reason = "hot loop: invoked per audio sample")
    fn next(&mut self) -> Option<Self::Item> {
        let enabled = self.config.is_enabled();

        let sample = if self.ebur.is_some() {
            if enabled && !self.primed && self.frames_fed < self.lookahead_frames {
                self.prime_lookahead();
            }

            if !self.source_eof {
                match self.source.next() {
                    Some(incoming) => {
                        self.lookahead.push_back(incoming);
                        self.analysis_buffer.push(incoming);
                        if self.analysis_buffer.len() >= self.chunk_samples {
                            self.flush_analysis_chunk();
                        }
                    }
                    None => {
                        self.source_eof = true;
                        if !self.analysis_buffer.is_empty() {
                            self.flush_analysis_chunk();
                        }
                    }
                }
            }

            self.lookahead.pop_front()?
        } else {
            let sample = self.source.next()?;
            if let Some(replay_gain) = self.replay_gain {
                self.target_gain =
                    compute_replaygain_linear(replay_gain, self.config.target_lufs());
            }
            sample
        };

        if !enabled {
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
    fn size_hint(&self) -> (usize, Option<usize>) {
        let buffered = self.lookahead.len();
        let (low, high) = self.source.size_hint();
        (
            low.saturating_add(buffered),
            high.map(|h| h.saturating_add(buffered)),
        )
    }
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
        self.source.try_seek(pos)?;
        self.analysis_buffer.clear();
        self.lookahead.clear();
        self.source_eof = false;
        self.frames_fed = 0;
        self.primed = false;
        if let Some(ref mut ebur) = self.ebur {
            ebur.reset();
            if self.config.is_enabled() {
                self.prime_lookahead();
            }
        }
        Ok(())
    }
}
