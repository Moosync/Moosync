// Adapted from https://github.com/tarkah/ffmpeg-decoder-rs

use std::{
    ffi::{CString, NulError, c_int},
    io::SeekFrom,
    num::NonZero,
    ptr, slice,
    str::FromStr,
    sync::{Arc, Mutex},
    time::Duration,
};

use rodio::{ChannelCount, Sample, SampleRate, Source, source::SeekError};
use rsmpeg::{
    avcodec::AVCodecContext,
    avformat::{AVFormatContextInput, AVIOContextContainer, AVIOContextCustom},
    avutil::{AVDictionary, AVFrame, AVMem, AVRational, AVSamples, err2str},
    error::RsmpegError,
    ffi::{
        self, AV_NOPTS_VALUE, AV_SAMPLE_FMT_FLT, AVMEDIA_TYPE_AUDIO, AVSEEK_FLAG_BACKWARD,
        AVSampleFormat,
    },
    swresample::SwrContext,
};
use thiserror::Error;
use tracing::{error, info, trace, warn};
use types::player::{AudioCacheContext, CachedStream};

use super::sabr::{
    SabrError,
    config::{SabrConfig, is_sabr_url},
    reader::SabrStreamReader,
};

const DEFAULT_CONVERSION_FORMAT: AVSampleFormat = AV_SAMPLE_FMT_FLT;
const DEFAULT_FALLBACK_SAMPLE_RATE: u32 = 44100;
const AVIO_BUFFER_SIZE: usize = 32 * 1024;

#[tracing::instrument(level = "debug", skip_all)]
fn build_avio_from_stream(stream: Box<dyn CachedStream>) -> (AVIOContextCustom, bool) {
    let is_seekable = stream.is_seekable();
    let stream = Arc::new(Mutex::new(stream));
    let stream_for_read = Arc::clone(&stream);
    let stream_for_seek = Arc::clone(&stream);

    let seek_callback = is_seekable.then(|| {
        Box::new(move |_: &mut Vec<u8>, offset: i64, whence: i32| -> i64 {
            let mut guard = stream_for_seek.lock().unwrap();
            if whence == ffi::AVSEEK_SIZE as i32 {
                return guard.total_size().map(|s| s as i64).unwrap_or(-1);
            }
            let base_whence = whence & !(ffi::AVSEEK_FORCE as i32);
            let seek_from = match base_whence {
                0 if offset >= 0 => SeekFrom::Start(offset as u64),
                1 => SeekFrom::Current(offset),
                2 => SeekFrom::End(offset),
                _ => return -1,
            };
            match guard.seek(seek_from) {
                Ok(pos) => pos as i64,
                Err(err) => {
                    error!("Cached stream seek error: {:?}", err);
                    -1
                }
            }
        }) as Box<dyn FnMut(&mut Vec<u8>, i64, i32) -> i64 + Send>
    });

    let avio = AVIOContextCustom::alloc_context(
        AVMem::new(AVIO_BUFFER_SIZE),
        false,
        Vec::new(),
        Some(Box::new(move |_, buf| {
            let mut guard = stream_for_read.lock().unwrap();
            match guard.read(buf) {
                Ok(0) => ffi::AVERROR_EOF,
                Ok(n) => n as i32,
                Err(err) => {
                    error!("Cached stream read error: {:?}", err);
                    ffi::AVERROR(ffi::EIO)
                }
            }
        })),
        None,
        seek_callback,
    );
    (avio, is_seekable)
}

#[derive(Error, Debug, PartialEq, Eq)]
pub enum DecoderError {
    #[error("Could not find any audio stream")]
    NoAudioStream,
    #[error("Rsmpeg generic error: {0}")]
    Rsmpeg(#[from] RsmpegError),
    #[error("Error parsing string: {0}")]
    String(#[from] NulError),
    #[error("AVERROR({code}): `{msg}`", code = .0, msg = err2str(*.0).unwrap_or_else(|| "Unknown error code.".to_string()))]
    AV(c_int),
    #[error("SABR stream error: {0}")]
    Sabr(#[from] SabrError),
}

impl From<DecoderError> for SeekError {
    fn from(e: DecoderError) -> SeekError { SeekError::Other(Arc::new(e)) }
}

#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct ReplayGainInfo {
    pub track_gain_db: Option<f32>,
    pub track_peak: Option<f32>,
}

#[tracing::instrument(level = "debug", skip_all)]
pub(crate) fn parse_replay_gain_db(raw: &str) -> Option<f32> {
    let trimmed = raw
        .trim()
        .strip_suffix("dB")
        .or_else(|| raw.trim().strip_suffix("db"))
        .or_else(|| raw.trim().strip_suffix("DB"))
        .unwrap_or(raw)
        .trim();
    trimmed.parse::<f32>().ok().filter(|v| v.is_finite())
}

const TAG_REPLAYGAIN_TRACK_GAIN: &str = "REPLAYGAIN_TRACK_GAIN";
const TAG_R128_TRACK_GAIN: &str = "R128_TRACK_GAIN";
const TAG_REPLAYGAIN_TRACK_PEAK: &str = "REPLAYGAIN_TRACK_PEAK";

#[tracing::instrument(level = "debug", skip_all)]
pub(crate) fn parse_r128_gain_db(raw: &str) -> Option<f32> {
    let q78 = raw.trim().parse::<f32>().ok().filter(|v| v.is_finite())?;
    // Per RFC 7845 Section 5.1 & 5.2 (Ogg Opus), R128_TRACK_GAIN is a Q7.8
    // signed fixed-point value in 1/256 dB units relative to the EBU R128
    // -23 LUFS reference. Shift by +5 dB to align with ReplayGain 2.0 (-18
    // LUFS).
    Some(q78 / 256.0 + 5.0)
}

#[tracing::instrument(level = "debug", skip_all)]
pub(crate) fn parse_replay_gain_peak(raw: &str) -> Option<f32> {
    raw.trim()
        .parse::<f32>()
        .ok()
        .filter(|v| v.is_finite() && *v > 0.0)
}

#[tracing::instrument(level = "debug", skip_all)]
fn read_metadata_entry(dict: &rsmpeg::avutil::AVDictionaryRef<'_>, key: &str) -> Option<String> {
    let c_key = CString::new(key).ok()?;
    let entry = dict.get(&c_key, None, 0)?;
    Some(entry.value().to_string_lossy().into_owned())
}

#[tracing::instrument(level = "debug", skip_all)]
fn extract_replay_gain(
    format_ctx: &AVFormatContextInput,
    stream_idx: usize,
) -> Option<ReplayGainInfo> {
    let mut info = ReplayGainInfo::default();
    let stream_meta = format_ctx
        .streams()
        .get(stream_idx)
        .and_then(|s| s.metadata());
    let container_meta = format_ctx.metadata();

    for meta in [stream_meta, container_meta].into_iter().flatten() {
        if info.track_gain_db.is_none() {
            if let Some(val) = read_metadata_entry(&meta, TAG_REPLAYGAIN_TRACK_GAIN) {
                info.track_gain_db = parse_replay_gain_db(&val);
            } else if let Some(val) = read_metadata_entry(&meta, TAG_R128_TRACK_GAIN) {
                info.track_gain_db = parse_r128_gain_db(&val);
            }
        }
        if info.track_peak.is_none()
            && let Some(val) = read_metadata_entry(&meta, TAG_REPLAYGAIN_TRACK_PEAK)
        {
            info.track_peak = parse_replay_gain_peak(&val);
        }
    }

    if info.track_gain_db.is_some() || info.track_peak.is_some() {
        Some(info)
    } else {
        None
    }
}

pub struct FFMPEGDecoder {
    format_ctx: AVFormatContextInput,
    stream_idx: usize,
    codec_ctx: AVCodecContext,
    swr_ctx: SwrContext,
    current_frame: Vec<f32>,
    current_frame_cursor: usize,
    requested_seek_timestamp: i64,
    output_sample_rate: u32,
    demuxer_eof: bool,
    is_seekable: bool,
    sabr_config: Option<SabrConfig>,
    replay_gain: Option<ReplayGainInfo>,
    #[cfg(target_os = "android")]
    _owned_fd: Option<std::os::fd::OwnedFd>,
}

#[tracing::instrument(level = "debug", skip_all)]
fn open_sabr_format_context(
    path: &str,
    decryption_key: Option<&str>,
    options: &mut Option<AVDictionary>,
    cache_context: Option<&dyn AudioCacheContext>,
) -> Result<(AVFormatContextInput, bool), DecoderError> {
    if let Some(ctx) = cache_context {
        match ctx.open_stream(path, decryption_key) {
            Ok(stream) => {
                tracing::info!("Opening SABR audio stream via AudioCacheContext");
                let (avio, is_seekable) = build_avio_from_stream(stream);
                let fmt_ctx = AVFormatContextInput::builder()
                    .io_context(AVIOContextContainer::Custom(avio))
                    .options(options)
                    .open()
                    .map_err(|err| {
                        error!("Cached SABR AVIO open failed for {}: {:?}", path, err);
                        DecoderError::AV(err.raw_error().unwrap_or_default())
                    })?;
                return Ok((fmt_ctx, is_seekable));
            }
            Err(err) => {
                trace!("AudioCacheContext did not open SABR {}: {:?}", path, err);
            }
        }
    }

    let config = SabrConfig::parse(path)?;
    let reader = SabrStreamReader::open(config);
    let (avio, is_seekable) = build_avio_from_stream(Box::new(reader));
    let fmt_ctx = AVFormatContextInput::builder()
        .io_context(AVIOContextContainer::Custom(avio))
        .options(options)
        .open()
        .map_err(|err| {
            error!("Direct SABR AVIO open failed for {}: {:?}", path, err);
            DecoderError::AV(err.raw_error().unwrap_or_default())
        })?;
    Ok((fmt_ctx, is_seekable))
}

#[tracing::instrument(level = "debug", skip_all)]
fn format_input_url(path: &str) -> Result<CString, NulError> {
    if path.starts_with("http") {
        return CString::from_str(path);
    }
    CString::from_str(&format!("file:{}", path))
}

#[tracing::instrument(level = "debug", skip_all)]
pub(crate) fn calculate_seek_timestamp(pos: Duration, time_base: AVRational) -> i64 {
    if time_base.den <= 0 || time_base.num <= 0 {
        return 0;
    }
    (pos.as_secs_f64() * time_base.den as f64 / time_base.num as f64).round() as i64
}

impl FFMPEGDecoder {
    /// Initializes the libswresample context for converting audio format and
    /// sample rate.
    #[tracing::instrument(level = "debug", skip_all)]
    fn initialize_swr_context(
        codec_ctx: &AVCodecContext,
        output_sample_rate: i32,
    ) -> Result<SwrContext, DecoderError> {
        trace!(
            "DECODER: sample_fmt={}, sample_rate={} -> {}, channels={}",
            codec_ctx.sample_fmt,
            codec_ctx.sample_rate,
            output_sample_rate,
            codec_ctx.ch_layout.nb_channels
        );

        let mut ctx = SwrContext::new(
            &codec_ctx.ch_layout,
            DEFAULT_CONVERSION_FORMAT,
            output_sample_rate,
            &codec_ctx.ch_layout,
            codec_ctx.sample_fmt,
            codec_ctx.sample_rate,
        )?;
        ctx.init()?;
        Ok(ctx)
    }

    #[tracing::instrument(level = "debug", skip_all)]
    pub(crate) fn build_format_options(
        path: &str,
        decryption_key: Option<&str>,
    ) -> Option<AVDictionary> {
        let mut options: Option<AVDictionary> = None;

        let mut set_opt = |key: &str, val: &str| {
            if let (Ok(c_key), Ok(c_val)) = (CString::new(key), CString::new(val)) {
                options = Some(match options.take() {
                    Some(dict) => dict.set(&c_key, &c_val, 0),
                    None => AVDictionary::new(&c_key, &c_val, 0),
                });
            }
        };

        if path.starts_with("http") {
            set_opt("seekable", "1");
            set_opt("reconnect", "1");
            set_opt("reconnect_streamed", "1");
            set_opt("reconnect_delay_max", "5");
            set_opt("http_persistent", "1");
            set_opt("multiple_requests", "1");
            set_opt("user_agent", "Mozilla/5.0 (Windows NT 10.0; Win64; x64)");
        }

        if let Some(key) = decryption_key {
            let key = key.split(':').next_back().unwrap_or(key).trim();
            set_opt("decryption_key", key);
        }

        tracing::debug!(
            "build_format_options for path={}, options is_some={}",
            path,
            options.is_some()
        );

        options
    }

    /// Opens an audio file or stream from the given path/URL and initializes
    /// the decoder.
    #[tracing::instrument(level = "debug", skip_all)]
    pub fn open(
        path: &str,
        decryption_key: Option<&str>,
        output_sample_rate: u32,
        cache_context: Option<&dyn AudioCacheContext>,
    ) -> Result<FFMPEGDecoder, DecoderError> {
        Self::open_internal(
            path,
            decryption_key,
            output_sample_rate,
            cache_context,
            #[cfg(target_os = "android")]
            None,
        )
    }

    #[cfg(target_os = "android")]
    #[tracing::instrument(level = "debug", skip_all)]
    pub fn open_fd(
        fd: std::os::fd::OwnedFd,
        output_sample_rate: u32,
    ) -> Result<FFMPEGDecoder, DecoderError> {
        let fd_path = format!("/proc/self/fd/{}", std::os::fd::AsRawFd::as_raw_fd(&fd));
        Self::open_internal(&fd_path, None, output_sample_rate, None, Some(fd))
    }

    #[tracing::instrument(level = "debug", skip_all)]
    fn open_internal(
        path: &str,
        decryption_key: Option<&str>,
        output_sample_rate: u32,
        cache_context: Option<&dyn AudioCacheContext>,
        #[cfg(target_os = "android")] owned_fd: Option<std::os::fd::OwnedFd>,
    ) -> Result<FFMPEGDecoder, DecoderError> {
        let mut options = Self::build_format_options(path, decryption_key);

        let (sabr_config, (format_ctx, is_seekable)) = if is_sabr_url(path) {
            let parsed = SabrConfig::parse(path)?;
            let opened =
                open_sabr_format_context(path, decryption_key, &mut options, cache_context)?;
            (Some(parsed), opened)
        } else {
            let input_path = format_input_url(path)?;
            let cached_ctx = if (path.starts_with("http://") || path.starts_with("https://"))
                && let Some(ctx) = cache_context
            {
                match ctx.open_stream(path, decryption_key) {
                    Ok(stream) => {
                        let (avio, is_seekable) = build_avio_from_stream(stream);
                        match AVFormatContextInput::builder()
                            .io_context(AVIOContextContainer::Custom(avio))
                            .options(&mut options)
                            .open()
                        {
                            Ok(fmt_ctx) => Some((fmt_ctx, is_seekable)),
                            Err(err) => {
                                warn!(
                                    "Cached AVIO open failed for {}, falling back to direct FFmpeg open: {:?}",
                                    path, err
                                );
                                options = Self::build_format_options(path, decryption_key);
                                None
                            }
                        }
                    }
                    Err(err) => {
                        trace!("AudioCacheContext did not open {}: {:?}", path, err);
                        None
                    }
                }
            } else {
                None
            };

            match cached_ctx {
                Some(pair) => (None, pair),
                None => {
                    let fmt_ctx = AVFormatContextInput::builder()
                        .url(&input_path)
                        .options(&mut options)
                        .open()
                        .map_err(|e| {
                            tracing::error!(
                                "avformat_open_input error {:?}, remaining options: {:?}",
                                e,
                                options
                            );
                            DecoderError::AV(e.raw_error().unwrap_or_default())
                        })?;
                    (None, (fmt_ctx, true))
                }
            }
        };

        let stream = format_ctx.find_best_stream(AVMEDIA_TYPE_AUDIO)?;
        let Some((stream_idx, codec)) = stream else {
            return Err(DecoderError::NoAudioStream);
        };

        let mut codec_ctx = AVCodecContext::new(&codec);
        codec_ctx.apply_codecpar(&format_ctx.streams().get(stream_idx).unwrap().codecpar())?;
        codec_ctx.open(None)?;

        let target_sample_rate = if output_sample_rate > 0 {
            output_sample_rate
        } else {
            codec_ctx
                .sample_rate
                .max(DEFAULT_FALLBACK_SAMPLE_RATE as i32) as u32
        };

        let swr_ctx = Self::initialize_swr_context(&codec_ctx, target_sample_rate as i32)?;
        let replay_gain = extract_replay_gain(&format_ctx, stream_idx);
        trace!(
            "Stream details: bitrate: {}, channels: {}, codec: {:?}, source_rate: {}, output_rate: {}, replay_gain: {:?}",
            codec_ctx.bit_rate,
            codec_ctx.ch_layout.nb_channels,
            codec_ctx.codec,
            codec_ctx.sample_rate,
            target_sample_rate,
            replay_gain
        );

        Ok(FFMPEGDecoder {
            format_ctx,
            stream_idx,
            codec_ctx,
            swr_ctx,
            current_frame: Vec::new(),
            current_frame_cursor: 0,
            requested_seek_timestamp: 0,
            output_sample_rate: target_sample_rate,
            demuxer_eof: false,
            is_seekable,
            sabr_config,
            replay_gain,
            #[cfg(target_os = "android")]
            _owned_fd: owned_fd,
        })
    }

    #[tracing::instrument(level = "debug", skip_all)]
    pub fn replay_gain(&self) -> Option<ReplayGainInfo> { self.replay_gain }

    #[tracing::instrument(level = "debug", skip_all)]
    fn seek_sabr_at(&mut self, config: &SabrConfig, pos: Duration) -> Result<(), SeekError> {
        let start_ms = i64::try_from(pos.as_millis()).unwrap_or(i64::MAX);
        info!("seek_sabr_at start_ms={}", start_ms);
        let reader = SabrStreamReader::open_at_with_handle(config.clone(), start_ms, None);
        let (avio, _) = build_avio_from_stream(Box::new(reader));
        let mut options = None;
        let format_ctx = AVFormatContextInput::builder()
            .io_context(AVIOContextContainer::Custom(avio))
            .options(&mut options)
            .open()
            .map_err(|err| {
                error!("seek_sabr_at open failed: {:?}", err);
                SeekError::from(DecoderError::AV(err.raw_error().unwrap_or_default()))
            })?;

        let stream = format_ctx
            .find_best_stream(AVMEDIA_TYPE_AUDIO)
            .map_err(|err| SeekError::from(DecoderError::from(err)))?;
        let Some((stream_idx, codec)) = stream else {
            return Err(SeekError::from(DecoderError::NoAudioStream));
        };

        let mut codec_ctx = AVCodecContext::new(&codec);
        codec_ctx
            .apply_codecpar(&format_ctx.streams().get(stream_idx).unwrap().codecpar())
            .map_err(|err| SeekError::from(DecoderError::from(err)))?;
        codec_ctx
            .open(None)
            .map_err(|err| SeekError::from(DecoderError::from(err)))?;

        let swr_ctx = Self::initialize_swr_context(&codec_ctx, self.output_sample_rate as i32)
            .map_err(SeekError::from)?;

        self.flush_buffers();
        self.format_ctx = format_ctx;
        self.stream_idx = stream_idx;
        self.codec_ctx = codec_ctx;
        self.swr_ctx = swr_ctx;
        self.demuxer_eof = false;
        self.requested_seek_timestamp = 0;
        info!("seek_sabr_at succeeded at start_ms={}", start_ms);
        Ok(())
    }

    /// Resamples audio samples from `in_data` and appends them to
    /// `self.current_frame`. Pass `in_data = null` and `in_count = 0` to
    /// drain trailing buffered samples from `SwrContext` at EOF.
    #[tracing::instrument(level = "trace", skip_all)]
    fn convert_and_store_samples(
        &mut self,
        in_data: *const *const u8,
        in_count: i32,
    ) -> Result<bool, DecoderError> {
        let out_samples = self.swr_ctx.get_out_samples(in_count);
        if out_samples <= 0 {
            return Ok(false);
        }

        let num_channels = self.codec_ctx.ch_layout.nb_channels;
        let mut samples = AVSamples::new(num_channels, out_samples, DEFAULT_CONVERSION_FORMAT, 0)
            .expect("AVSamples allocation failed");

        let converted = unsafe {
            self.swr_ctx.convert(
                samples.audio_data.as_mut_ptr(),
                out_samples,
                in_data,
                in_count,
            )?
        };

        if converted <= 0 {
            return Ok(false);
        }

        let total_samples = (converted * num_channels) as usize;
        let sample_slice =
            unsafe { slice::from_raw_parts(samples.audio_data[0] as *const f32, total_samples) };
        self.current_frame.extend_from_slice(sample_slice);
        Ok(true)
    }

    /// Reads demuxer packets until finding the next packet for our stream,
    /// sending it to the codec. Sends `None` to the codec once when EOF is
    /// reached to initiate codec flushing.
    #[tracing::instrument(level = "trace", skip_all)]
    fn read_and_send_packet(&mut self) -> Result<bool, DecoderError> {
        if self.demuxer_eof {
            return Ok(false);
        }

        while let Some(packet) = self.format_ctx.read_packet()? {
            if packet.stream_index as usize == self.stream_idx {
                self.codec_ctx.send_packet(Some(&packet))?;
                return Ok(true);
            }
        }

        self.demuxer_eof = true;
        self.codec_ctx.send_packet(None)?;
        Ok(false)
    }

    /// Pulls a decoded frame from the codec, feeding packets as needed until a
    /// frame is produced or EOF.
    #[tracing::instrument(level = "trace", skip_all)]
    fn receive_frame(&mut self) -> Result<Option<AVFrame>, DecoderError> {
        loop {
            match self.codec_ctx.receive_frame() {
                Ok(frame) => return Ok(Some(frame)),
                Err(RsmpegError::DecoderDrainError) => {
                    let has_more = self.read_and_send_packet()?;
                    if !has_more {
                        match self.codec_ctx.receive_frame() {
                            Ok(frame) => return Ok(Some(frame)),
                            Err(
                                RsmpegError::DecoderDrainError | RsmpegError::DecoderFlushedError,
                            ) => {
                                return Ok(None);
                            }
                            Err(e) => {
                                return Err(DecoderError::Rsmpeg(e));
                            }
                        }
                    }
                }
                Err(RsmpegError::DecoderFlushedError) => {
                    return Ok(None);
                }
                Err(e) => {
                    return Err(DecoderError::Rsmpeg(e));
                }
            }
        }
    }

    /// Decodes the next available audio frame, or drains the resampler if at
    /// EOF.
    #[tracing::instrument(level = "trace", skip_all)]
    fn decode_next_frame(&mut self) -> Result<bool, DecoderError> {
        if let Some(frame) = self.receive_frame()? {
            return self.convert_and_store_samples(frame.extended_data.cast(), frame.nb_samples);
        }

        self.convert_and_store_samples(ptr::null(), 0)
    }

    /// Refills `self.current_frame` when all samples from the current batch
    /// have been consumed.
    #[tracing::instrument(level = "debug", skip_all)]
    fn process_next_frame(&mut self) -> Result<bool, DecoderError> {
        if self.current_frame_cursor < self.current_frame.len() {
            return Ok(true);
        }

        self.flush_buffers();

        while self.current_frame.is_empty() {
            let has_more = self.decode_next_frame()?;
            if !has_more && self.current_frame.is_empty() {
                return Ok(false);
            }
        }

        Ok(true)
    }

    /// Clears internal decoded sample buffers and resets the read cursor.
    #[tracing::instrument(level = "debug", skip_all)]
    fn flush_buffers(&mut self) {
        self.current_frame.clear();
        self.current_frame_cursor = 0;
    }

    /// Skips decoded frames after a seek until reaching the target timestamp.
    #[tracing::instrument(level = "debug", skip_all)]
    fn resync_after_seek(&mut self) -> Result<(), DecoderError> {
        while let Some(frame) = self.receive_frame()? {
            if frame.best_effort_timestamp == AV_NOPTS_VALUE
                || frame.best_effort_timestamp >= self.requested_seek_timestamp
            {
                self.convert_and_store_samples(frame.extended_data.cast(), frame.nb_samples)?;
                return Ok(());
            }
        }

        Ok(())
    }

    /// Yields the next individual f32 sample from the buffer.
    #[inline]
    // moosync::no_instrument(reason = "hot loop: invoked per audio sample (~96k
    // times/sec)")
    fn next_sample(&mut self) -> Sample {
        if self.current_frame_cursor >= self.current_frame.len() {
            return 0f32;
        }
        let sample = self.current_frame[self.current_frame_cursor];
        self.current_frame_cursor += 1;
        sample.clamp(-1.0, 1.0)
    }
}

unsafe impl Send for FFMPEGDecoder {}

impl Iterator for FFMPEGDecoder {
    type Item = Sample;

    #[inline]
    // moosync::no_instrument(reason = "hot loop: invoked per audio sample (~96k
    // times/sec)")
    fn next(&mut self) -> Option<Self::Item> {
        if self.current_frame_cursor < self.current_frame.len() {
            return Some(self.next_sample());
        }

        match self.process_next_frame() {
            Ok(true) => Some(self.next_sample()),
            Ok(false) => None,
            Err(e) => {
                error!("Error filling buffer: {:?}", e);
                self.flush_buffers();
                None
            }
        }
    }
}

impl Source for FFMPEGDecoder {
    #[inline]
    // moosync::no_instrument(reason = "trivial getter called frequently on
    // audio rendering thread")
    fn channels(&self) -> ChannelCount {
        NonZero::new(self.codec_ctx.ch_layout.nb_channels.max(1) as u16).unwrap()
    }

    #[inline]
    // moosync::no_instrument(reason = "trivial getter called frequently on
    // audio rendering thread")
    fn sample_rate(&self) -> SampleRate {
        NonZero::new(self.output_sample_rate)
            .unwrap_or_else(|| NonZero::new(DEFAULT_FALLBACK_SAMPLE_RATE).expect("non-zero"))
    }

    #[inline]
    #[tracing::instrument(level = "debug", skip_all)]
    fn total_duration(&self) -> Option<Duration> {
        let stream = &self.format_ctx.streams()[self.stream_idx];
        let time_base = stream.time_base;

        if stream.duration > 0 && time_base.den > 0 && time_base.num > 0 {
            let micros = (stream.duration as u64)
                .saturating_mul(time_base.num as u64)
                .saturating_mul(1_000_000)
                / (time_base.den as u64);
            return Some(Duration::from_micros(micros));
        }

        let duration = self.format_ctx.duration();
        if duration > 0 {
            return Some(Duration::from_micros(duration as u64));
        }

        None
    }

    #[inline]
    // moosync::no_instrument(reason = "trivial getter called frequently on
    // audio rendering thread")
    fn current_span_len(&self) -> Option<usize> { None }

    #[tracing::instrument(level = "debug", skip_all)]
    fn try_seek(&mut self, pos: Duration) -> Result<(), SeekError> {
        info!(
            "FFMPEGDecoder::try_seek pos={:?} is_seekable={} has_sabr={}",
            pos,
            self.is_seekable,
            self.sabr_config.is_some()
        );
        if !self.is_seekable {
            if let Some(config) = self.sabr_config.clone() {
                return self.seek_sabr_at(&config, pos);
            }
            return Err(SeekError::NotSupported {
                underlying_source: "FFMPEGDecoder",
            });
        }
        let stream = &self.format_ctx.streams()[self.stream_idx];
        let timestamp = calculate_seek_timestamp(pos, stream.time_base);

        self.flush_buffers();

        self.format_ctx
            .seek(
                self.stream_idx as i32,
                timestamp,
                AVSEEK_FLAG_BACKWARD as i32,
            )
            .map_err(|e| SeekError::from(DecoderError::from(e)))?;

        self.codec_ctx.flush_buffers();
        self.demuxer_eof = false;
        self.swr_ctx =
            Self::initialize_swr_context(&self.codec_ctx, self.output_sample_rate as i32)
                .map_err(SeekError::from)?;
        self.requested_seek_timestamp = timestamp;
        self.resync_after_seek().map_err(SeekError::from)?;

        Ok(())
    }
}

impl Drop for FFMPEGDecoder {
    fn drop(&mut self) {
        trace!("Dropping ffmpeg decoder");
    }
}
