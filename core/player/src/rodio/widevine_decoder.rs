#[cfg(not(target_os = "android"))]
use std::ffi::c_void;
#[cfg(any(target_os = "android", test))]
use std::mem;
#[cfg(not(target_os = "android"))]
use std::path::PathBuf;
use std::{
    ffi::CStr,
    ptr::{self, NonNull},
    slice,
    sync::Arc,
};

use extensions_proto::moosync::types::WidevineConfig;
#[cfg(target_os = "android")]
use reqwest::Client;
#[cfg(not(target_os = "android"))]
use rsmpeg::avcodec::{AVCodecContext, AVCodecRef};
use rsmpeg::{
    avcodec::AVPacket,
    avformat::{AVFormatContextInput, AVIOContextContainer, AVIOContextCustom},
    ffi::{self, AVMEDIA_TYPE_AUDIO},
};
#[cfg(any(target_os = "android", test))]
use rsmpeg::{ffi::AVSampleFormat, swresample::SwrContext};
use tracing::{trace, warn};
use types::player::AudioCacheContext;

#[cfg(any(target_os = "android", test))]
use super::decoder::{DEFAULT_CONVERSION_FORMAT, convert_samples_into};
#[cfg(not(target_os = "android"))]
use super::widevine::ffi::{CdmHostBuffer, DesktopWidevineDecryptor};
#[cfg(target_os = "android")]
use super::widevine::{
    android::{AndroidWidevineCodec, codec_id_to_mime},
    license::post_provision_request,
};
use super::{
    decoder::{
        AudioPacketDecoder, DecoderError, ReplayGainInfo, build_avio_from_stream,
        extract_replay_gain,
    },
    widevine::{
        DecryptedBuffer, EncryptedSample, EncryptionScheme, SampleDecryptor, SubsampleEntry,
        WidevineError, WidevineManager, license::request_license, pssh::resolve_pssh,
    },
};
use crate::cache::open_in_memory_stream_with_mode;

const SCHEME_CENC: u32 = u32::from_be_bytes(*b"cenc");
const SCHEME_CBCS: u32 = u32::from_be_bytes(*b"cbcs");

struct EncryptionInfoGuard(*mut ffi::AVEncryptionInfo);

impl Drop for EncryptionInfoGuard {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe {
                ffi::av_encryption_info_free(self.0);
            }
        }
    }
}

/// Owned CENC/CBCS packet side-data wrapper borrowing key ID, IV, and payload
/// without copying.
pub(super) struct PacketEncryption {
    guard: EncryptionInfoGuard,
    scheme: EncryptionScheme,
    subsamples: Vec<SubsampleEntry>,
}

impl PacketEncryption {
    /// Parses `AV_PKT_DATA_ENCRYPTION_INFO` side data from `packet`, returning
    /// `Ok(None)` for unencrypted packets.
    #[tracing::instrument(level = "trace", skip_all)]
    pub(super) fn parse(packet: &AVPacket) -> Result<Option<Self>, DecoderError> {
        let raw_pkt = packet.as_ptr();
        let side_data = unsafe {
            ffi::av_packet_side_data_get(
                (*raw_pkt).side_data,
                (*raw_pkt).side_data_elems,
                ffi::AV_PKT_DATA_ENCRYPTION_INFO,
            )
        };
        if side_data.is_null() {
            return Ok(None);
        }
        let info_ptr =
            unsafe { ffi::av_encryption_info_get_side_data((*side_data).data, (*side_data).size) };
        if info_ptr.is_null() {
            return Ok(None);
        }
        let guard = EncryptionInfoGuard(info_ptr);
        let info = unsafe { &*info_ptr };
        let scheme = match info.scheme {
            0 => EncryptionScheme::Unencrypted,
            SCHEME_CENC => EncryptionScheme::Cenc,
            SCHEME_CBCS => EncryptionScheme::Cbcs,
            other => {
                return Err(WidevineError::UnsupportedScheme(format!(
                    "Unsupported CENC scheme 0x{other:08x}"
                ))
                .into());
            }
        };
        if scheme == EncryptionScheme::Unencrypted {
            return Ok(None);
        }
        let subsamples = if !info.subsamples.is_null() && info.subsample_count > 0 {
            unsafe { slice::from_raw_parts(info.subsamples, info.subsample_count as usize) }
                .iter()
                .map(|entry| SubsampleEntry {
                    clear_bytes: entry.bytes_of_clear_data,
                    cipher_bytes: entry.bytes_of_protected_data,
                })
                .collect()
        } else {
            Vec::new()
        };
        Ok(Some(Self {
            guard,
            scheme,
            subsamples,
        }))
    }

    /// Builds a borrowed [`EncryptedSample`] referencing `self` and `packet`.
    #[tracing::instrument(level = "trace", skip_all)]
    pub(super) fn to_encrypted_sample<'a>(&'a self, packet: &'a AVPacket) -> EncryptedSample<'a> {
        let info = unsafe { &*self.guard.0 };
        let key_id = if !info.key_id.is_null() && info.key_id_size > 0 {
            unsafe { slice::from_raw_parts(info.key_id, info.key_id_size as usize) }
        } else {
            &[]
        };
        let iv = if !info.iv.is_null() && info.iv_size > 0 {
            unsafe { slice::from_raw_parts(info.iv, info.iv_size as usize) }
        } else {
            &[]
        };
        let raw_pkt = packet.as_ptr();
        let data =
            unsafe { slice::from_raw_parts((*raw_pkt).data, (*raw_pkt).size.max(0) as usize) };
        EncryptedSample {
            scheme: self.scheme,
            key_id,
            iv,
            crypt_byte_block: info.crypt_byte_block,
            skip_byte_block: info.skip_byte_block,
            subsamples: &self.subsamples,
            data,
            timestamp: unsafe { (*raw_pkt).pts },
        }
    }

    /// Builds an unencrypted [`EncryptedSample`] referencing `packet` directly.
    #[cfg(any(target_os = "android", test))]
    #[tracing::instrument(level = "trace", skip_all)]
    pub(super) fn unencrypted_sample(packet: &AVPacket) -> EncryptedSample<'_> {
        let raw_pkt = packet.as_ptr();
        let data =
            unsafe { slice::from_raw_parts((*raw_pkt).data, (*raw_pkt).size.max(0) as usize) };
        EncryptedSample {
            scheme: EncryptionScheme::Unencrypted,
            key_id: &[],
            iv: &[],
            crypt_byte_block: 0,
            skip_byte_block: 0,
            subsamples: &[],
            data,
            timestamp: unsafe { (*raw_pkt).pts },
        }
    }
}

#[cfg(not(target_os = "android"))]
unsafe extern "C" fn free_cdm_buffer_cb(opaque: *mut c_void, _data: *mut u8) {
    if !opaque.is_null() {
        unsafe {
            drop(Box::from_raw(opaque.cast::<CdmHostBuffer>()));
        }
    }
}

/// Checks that an opened demuxer format name corresponds to ISO BMFF
/// (`mov`/`mp4`/`m4a`/`3gp`).
#[tracing::instrument(level = "trace", skip_all)]
pub(crate) fn is_iso_bmff_format(format_name: &str) -> bool {
    format_name.split(',').any(|token| {
        let trimmed = token.trim();
        matches!(trimmed, "mov" | "mp4" | "m4a" | "3gp" | "3g2" | "mj2")
    })
}

/// Opens a custom AVIO stream without running `avformat_find_stream_info` so
/// encrypted packets stay intact.
#[tracing::instrument(level = "debug", skip_all)]
pub(super) fn open_format_without_probe(
    mut avio: AVIOContextCustom,
) -> Result<AVFormatContextInput, DecoderError> {
    let mut raw_ctx = unsafe { ffi::avformat_alloc_context() };
    if raw_ctx.is_null() {
        return Err(DecoderError::AV(ffi::AVERROR(ffi::ENOMEM)));
    }
    unsafe {
        (*raw_ctx).pb = avio.as_mut_ptr();
    }
    let ret = unsafe {
        ffi::avformat_open_input(&mut raw_ctx, ptr::null(), ptr::null(), ptr::null_mut())
    };
    if ret < 0 {
        return Err(DecoderError::AV(ret));
    }
    let mut format_ctx = unsafe { AVFormatContextInput::from_raw(NonNull::new(raw_ctx).unwrap()) };
    format_ctx.io_context = Some(AVIOContextContainer::Custom(avio));
    let fmt_name = unsafe { CStr::from_ptr((*format_ctx.iformat().as_ptr()).name) }
        .to_string_lossy()
        .into_owned();
    if !is_iso_bmff_format(&fmt_name) {
        return Err(WidevineError::UnsupportedScheme(format!(
            "Widevine playback supports ISO BMFF containers only, got '{fmt_name}'"
        ))
        .into());
    }
    Ok(format_ctx)
}

#[tracing::instrument(level = "trace", skip_all)]
fn attach_decrypted_buffer(
    packet: &mut AVPacket,
    decrypted: DecryptedBuffer,
) -> Result<(), DecoderError> {
    #[cfg(not(target_os = "android"))]
    {
        let DecryptedBuffer::CdmBuffer(mut cdm_buf) = decrypted;
        let data_ptr = cdm_buf.data_mut_ptr();
        let len = cdm_buf.size() as usize;
        let opaque = Box::into_raw(cdm_buf).cast::<c_void>();
        let buf_ref =
            unsafe { ffi::av_buffer_create(data_ptr, len, Some(free_cdm_buffer_cb), opaque, 0) };
        if buf_ref.is_null() {
            unsafe {
                free_cdm_buffer_cb(opaque, data_ptr);
            }
            return Err(DecoderError::AV(ffi::AVERROR(ffi::ENOMEM)));
        }
        let raw_pkt = packet.as_mut_ptr();
        unsafe {
            ffi::av_buffer_unref(&mut (*raw_pkt).buf);
            (*raw_pkt).buf = buf_ref;
            (*raw_pkt).data = data_ptr;
            (*raw_pkt).size = len as i32;
        }
        Ok(())
    }
    #[cfg(target_os = "android")]
    {
        let _ = (packet, decrypted);
        Err(WidevineError::UnsupportedPlatform.into())
    }
}

/// Decrypts an encrypted FFmpeg packet in place using a zero-copy
/// `AVBufferRef`.
#[tracing::instrument(level = "trace", skip_all)]
pub(super) fn decrypt_packet_zero_copy(
    packet: &mut AVPacket,
    decryptor: &mut dyn SampleDecryptor,
) -> Result<(), DecoderError> {
    let Some(encryption) = PacketEncryption::parse(packet)? else {
        return Ok(());
    };
    let sample = encryption.to_encrypted_sample(packet);
    let decrypted = decryptor.decrypt(&sample)?;
    attach_decrypted_buffer(packet, decrypted)
}

/// Builds an `SwrContext` converting interleaved PCM to `f32` at
/// `output_sample_rate`.
#[cfg(any(target_os = "android", test))]
#[tracing::instrument(level = "debug", skip_all)]
pub(crate) fn build_swr_context_for_pcm(
    channels: i32,
    sample_rate: i32,
    sample_fmt: AVSampleFormat,
    output_sample_rate: i32,
) -> Result<SwrContext, DecoderError> {
    let mut ch_layout: ffi::AVChannelLayout = unsafe { mem::zeroed() };
    unsafe {
        ffi::av_channel_layout_default(&mut ch_layout, channels.max(1));
    }
    let mut ctx = SwrContext::new(
        &ch_layout,
        DEFAULT_CONVERSION_FORMAT,
        output_sample_rate,
        &ch_layout,
        sample_fmt,
        sample_rate.max(1),
    )?;
    ctx.init()?;
    Ok(ctx)
}

/// Rebuilds `swr_ctx` on format change and converts interleaved PCM bytes into
/// `current_frame` before the caller releases the backing buffer.
#[cfg(any(target_os = "android", test))]
#[tracing::instrument(level = "trace", skip_all)]
pub(crate) fn resample_interleaved_pcm_buffer(
    pcm: &[u8],
    out_rate: i32,
    out_ch: i32,
    out_fmt: AVSampleFormat,
    sample_rate: &mut i32,
    channels: &mut i32,
    sample_fmt: &mut AVSampleFormat,
    swr_ctx: &mut SwrContext,
    output_sample_rate: i32,
    current_frame: &mut Vec<f32>,
) -> Result<bool, DecoderError> {
    if out_rate > 0
        && out_ch > 0
        && (out_rate != *sample_rate || out_ch != *channels || out_fmt != *sample_fmt)
    {
        *sample_rate = out_rate;
        *channels = out_ch;
        *sample_fmt = out_fmt;
        *swr_ctx =
            build_swr_context_for_pcm(*channels, *sample_rate, *sample_fmt, output_sample_rate)?;
    }

    let active_channels = (*channels).max(1);
    let bytes_per_sample = if *sample_fmt == ffi::AV_SAMPLE_FMT_FLT {
        4
    } else {
        2
    };
    let frame_bytes = bytes_per_sample * active_channels as usize;
    let frames = if frame_bytes > 0 {
        (pcm.len() / frame_bytes) as i32
    } else {
        0
    };
    if pcm.is_empty() || frames <= 0 {
        return Ok(false);
    }

    let ptrs = [pcm.as_ptr()];
    convert_samples_into(
        swr_ctx,
        active_channels,
        ptrs.as_ptr(),
        frames,
        current_frame,
    )
}

#[cfg(target_os = "android")]
pub(super) struct AndroidCodecParSnapshot {
    pub(super) codec_id: ffi::AVCodecID,
    pub(super) sample_rate: i32,
    pub(super) channels: i32,
    pub(super) extradata: Vec<u8>,
}

/// Probed ISO BMFF container metadata needed to establish a Widevine session.
pub(super) struct OpenedWidevineContainer {
    pub(super) format_ctx: AVFormatContextInput,
    pub(super) is_seekable: bool,
    pub(super) stream_idx: usize,
    #[cfg(not(target_os = "android"))]
    pub(super) codec: AVCodecRef<'static>,
    pub(super) pssh: Vec<u8>,
    pub(super) replay_gain: Option<ReplayGainInfo>,
    #[cfg(target_os = "android")]
    pub(super) android_codecpar: AndroidCodecParSnapshot,
}

unsafe impl Send for OpenedWidevineContainer {}

/// Opens the Widevine media container on a blocking thread and extracts PSSH
/// and stream metadata.
#[tracing::instrument(level = "debug", skip_all)]
pub(super) async fn open_widevine_container(
    path: String,
    config_pssh: Option<Vec<u8>>,
    cache_context: Option<Arc<dyn AudioCacheContext>>,
) -> Result<OpenedWidevineContainer, DecoderError> {
    tokio::task::spawn_blocking(move || {
        let stream = match cache_context.as_deref() {
            Some(ctx) => match ctx.open_widevine_stream(&path) {
                Ok(stream) => stream,
                Err(err) => {
                    trace!("Widevine cache context open failed for {}: {:?}", path, err);
                    open_in_memory_stream_with_mode(&path, 0, None, true)
                        .map_err(|e| DecoderError::Stream(e.to_string()))?
                }
            },
            None => open_in_memory_stream_with_mode(&path, 0, None, true)
                .map_err(|e| DecoderError::Stream(e.to_string()))?,
        };
        let (avio, is_seekable) = build_avio_from_stream(stream);
        let format_ctx = open_format_without_probe(avio)?;
        let Some((stream_idx, codec)) = format_ctx.find_best_stream(AVMEDIA_TYPE_AUDIO)? else {
            return Err(DecoderError::NoAudioStream);
        };
        let codecpar = format_ctx.streams().get(stream_idx).unwrap().codecpar();
        let pssh = resolve_pssh(config_pssh.as_deref(), &codecpar)?;
        let replay_gain = extract_replay_gain(&format_ctx, stream_idx);

        #[cfg(target_os = "android")]
        let android_codecpar = {
            let _ = codec;
            let raw_par = codecpar.as_ptr();
            let extradata = if unsafe {
                !(*raw_par).extradata.is_null() && (*raw_par).extradata_size > 0
            } {
                unsafe {
                    slice::from_raw_parts((*raw_par).extradata, (*raw_par).extradata_size as usize)
                }
                .to_vec()
            } else {
                Vec::new()
            };
            AndroidCodecParSnapshot {
                codec_id: unsafe { (*raw_par).codec_id },
                sample_rate: unsafe { (*raw_par).sample_rate },
                channels: unsafe { (*raw_par).ch_layout.nb_channels },
                extradata,
            }
        };

        drop(codecpar);
        Ok(OpenedWidevineContainer {
            format_ctx,
            is_seekable,
            stream_idx,
            #[cfg(not(target_os = "android"))]
            codec,
            pssh,
            replay_gain,
            #[cfg(target_os = "android")]
            android_codecpar,
        })
    })
    .await
    .map_err(|err| DecoderError::Stream(format!("Widevine open task failed: {err}")))?
}

/// Shared inputs for acquiring a desktop or Android Widevine license.
pub(super) struct WidevineLicenseContext<'a> {
    pub(super) config: &'a WidevineConfig,
    pub(super) manager: &'a WidevineManager,
    pub(super) server_cert: Option<Vec<u8>>,
    pub(super) host: Option<&'a str>,
    pub(super) stored_license: Option<String>,
    pub(super) cache_context: Option<&'a dyn AudioCacheContext>,
    pub(super) cache_key: Option<&'a str>,
}

impl WidevineLicenseContext<'_> {
    #[tracing::instrument(level = "trace", skip_all)]
    fn should_try_persistent(&self) -> bool {
        !self
            .host
            .is_some_and(|host| self.manager.is_streaming_only_host(host))
    }

    #[tracing::instrument(level = "debug", skip_all)]
    fn mark_streaming_only(&self) {
        if let Some(host) = self.host {
            self.manager.mark_streaming_only_host(host);
        }
    }

    #[tracing::instrument(level = "debug", skip_all)]
    fn persist_license(&self, license_id: &str) {
        if let (Some(cache_context), Some(cache_key)) = (self.cache_context, self.cache_key) {
            cache_context.set_persistent_license(cache_key, Some(license_id));
        }
    }
}

#[cfg(not(target_os = "android"))]
#[tracing::instrument(level = "debug", skip_all)]
async fn init_desktop_decryptor(
    cdm_path: PathBuf,
    storage_dir: PathBuf,
    server_cert: Option<Vec<u8>>,
    allow_persistent: bool,
    stored_license: Option<String>,
) -> Result<(DesktopWidevineDecryptor, bool), DecoderError> {
    tokio::task::spawn_blocking(move || {
        let mut decryptor =
            DesktopWidevineDecryptor::new(&cdm_path, storage_dir, allow_persistent)?;
        if let Some(ref cert) = server_cert {
            decryptor.set_server_certificate(cert)?;
        }
        let loaded = stored_license
            .as_deref()
            .is_some_and(|session_id| decryptor.try_load_persistent_session(session_id));
        Ok::<_, WidevineError>((decryptor, loaded))
    })
    .await
    .map_err(|err| DecoderError::Stream(format!("CDM init task failed: {err}")))?
    .map_err(Into::into)
}

#[cfg(not(target_os = "android"))]
#[tracing::instrument(level = "debug", skip_all)]
async fn generate_desktop_challenge(
    mut decryptor: DesktopWidevineDecryptor,
    pssh: Vec<u8>,
    persistent: bool,
) -> Result<
    (
        DesktopWidevineDecryptor,
        Result<(String, Vec<u8>), WidevineError>,
    ),
    DecoderError,
> {
    tokio::task::spawn_blocking(move || {
        let result = decryptor.create_session_and_generate_request(&pssh, persistent);
        (decryptor, result)
    })
    .await
    .map_err(|err| DecoderError::Stream(format!("CDM session task failed: {err}")))
}

#[cfg(not(target_os = "android"))]
#[tracing::instrument(level = "debug", skip_all)]
async fn apply_desktop_license(
    mut decryptor: DesktopWidevineDecryptor,
    license_bytes: Vec<u8>,
) -> Result<(DesktopWidevineDecryptor, Result<(), WidevineError>), DecoderError> {
    tokio::task::spawn_blocking(move || {
        let result = decryptor.update_session(&license_bytes);
        (decryptor, result)
    })
    .await
    .map_err(|err| DecoderError::Stream(format!("CDM update task failed: {err}")))
}

#[cfg(not(target_os = "android"))]
#[tracing::instrument(level = "debug", skip_all)]
async fn try_desktop_persistent_session(
    cdm_path: PathBuf,
    storage_dir: PathBuf,
    pssh: &[u8],
    try_new_persistent: bool,
    license_context: &WidevineLicenseContext<'_>,
) -> Result<Option<DesktopWidevineDecryptor>, DecoderError> {
    let (decryptor, loaded_persistent) = init_desktop_decryptor(
        cdm_path,
        storage_dir,
        license_context.server_cert.clone(),
        true,
        license_context.stored_license.clone(),
    )
    .await?;
    if loaded_persistent {
        return Ok(Some(decryptor));
    }
    if !try_new_persistent {
        return Ok(None);
    }

    let (decryptor, challenge_res) =
        generate_desktop_challenge(decryptor, pssh.to_vec(), true).await?;
    let (session_id, challenge) = match challenge_res {
        Ok(pair) => pair,
        Err(err) => {
            warn!("Persistent Widevine challenge failed; falling back to streaming: {err}");
            license_context.mark_streaming_only();
            return Ok(None);
        }
    };

    let license_bytes = match request_license(
        license_context.manager.http_client(),
        license_context.config,
        &challenge,
    )
    .await
    {
        Ok(bytes) => bytes,
        Err(err) => {
            warn!("Persistent Widevine license request failed; falling back to streaming: {err}");
            license_context.mark_streaming_only();
            return Ok(None);
        }
    };

    let (decryptor, update_res) = apply_desktop_license(decryptor, license_bytes).await?;
    match update_res {
        Ok(()) => {
            license_context.persist_license(&session_id);
            Ok(Some(decryptor))
        }
        Err(err) => {
            warn!("Persistent Widevine license rejected; falling back to streaming: {err}");
            license_context.mark_streaming_only();
            Ok(None)
        }
    }
}

#[cfg(not(target_os = "android"))]
#[tracing::instrument(level = "debug", skip_all)]
async fn open_desktop_streaming_session(
    cdm_path: PathBuf,
    storage_dir: PathBuf,
    pssh: Vec<u8>,
    license_context: &WidevineLicenseContext<'_>,
) -> Result<DesktopWidevineDecryptor, DecoderError> {
    let (decryptor, _) = init_desktop_decryptor(
        cdm_path,
        storage_dir,
        license_context.server_cert.clone(),
        false,
        None,
    )
    .await?;
    let (decryptor, session_res) = generate_desktop_challenge(decryptor, pssh, false).await?;
    let (_, challenge) = session_res?;
    let license_bytes = request_license(
        license_context.manager.http_client(),
        license_context.config,
        &challenge,
    )
    .await?;
    let (decryptor, update_res) = apply_desktop_license(decryptor, license_bytes).await?;
    update_res?;
    Ok(decryptor)
}

/// Acquires a desktop Widevine license and returns the ready decryptor.
#[cfg(not(target_os = "android"))]
#[tracing::instrument(level = "debug", skip_all)]
pub(super) async fn acquire_desktop_widevine_decryptor(
    pssh: &[u8],
    license_context: &WidevineLicenseContext<'_>,
) -> Result<DesktopWidevineDecryptor, DecoderError> {
    let cdm_path = license_context.manager.require_cdm_path()?;
    let storage_dir = license_context.manager.storage_dir();
    let try_persistent = license_context.should_try_persistent();

    if license_context.stored_license.is_some() || try_persistent {
        if let Some(decryptor) = try_desktop_persistent_session(
            cdm_path.clone(),
            storage_dir.clone(),
            pssh,
            try_persistent,
            license_context,
        )
        .await?
        {
            return Ok(decryptor);
        }
    }

    open_desktop_streaming_session(cdm_path, storage_dir, pssh.to_vec(), license_context).await
}

/// Opens the FFmpeg audio codec for `container` paired with `decryptor`.
#[cfg(not(target_os = "android"))]
#[tracing::instrument(level = "debug", skip_all)]
pub(super) fn build_desktop_packet_decoder(
    container: &OpenedWidevineContainer,
    decryptor: DesktopWidevineDecryptor,
) -> Result<AudioPacketDecoder, DecoderError> {
    let mut codec_ctx = AVCodecContext::new(&container.codec);
    codec_ctx.apply_codecpar(
        &container
            .format_ctx
            .streams()
            .get(container.stream_idx)
            .unwrap()
            .codecpar(),
    )?;
    codec_ctx.open(None)?;
    Ok(AudioPacketDecoder::Ffmpeg {
        codec_ctx,
        decryptor: Some(Box::new(decryptor)),
    })
}

#[cfg(target_os = "android")]
#[tracing::instrument(level = "debug", skip_all)]
async fn android_key_request_with_provision(
    codec: &AndroidWidevineCodec,
    client: &Client,
    pssh: &[u8],
    mime: &str,
    offline: bool,
) -> Result<Vec<u8>, WidevineError> {
    if let Some(challenge) = codec.get_key_request(pssh, mime, offline)? {
        return Ok(challenge);
    }
    let Some((url, req)) = codec.take_provision_request() else {
        return Err(WidevineError::InitFailed(
            "Android MediaDrm returned no challenge and no provision request".into(),
        ));
    };
    let response = post_provision_request(client, &url, &req).await?;
    codec.provide_provision_response(&response)?;
    codec.get_key_request(pssh, mime, offline)?.ok_or_else(|| {
        WidevineError::InitFailed(
            "Android MediaDrm returned no challenge after provisioning".into(),
        )
    })
}

#[cfg(target_os = "android")]
#[tracing::instrument(level = "debug", skip_all)]
async fn try_android_offline_session(
    android_codec: &AndroidWidevineCodec,
    pssh: &[u8],
    mime: &str,
    license_context: &WidevineLicenseContext<'_>,
) -> bool {
    let client = license_context.manager.http_client();
    let challenge =
        match android_key_request_with_provision(android_codec, client, pssh, mime, true).await {
            Ok(bytes) => bytes,
            Err(err) => {
                warn!("Android offline challenge failed; falling back to streaming: {err}");
                license_context.mark_streaming_only();
                return false;
            }
        };
    let license_bytes = match request_license(client, license_context.config, &challenge).await {
        Ok(bytes) => bytes,
        Err(err) => {
            warn!("Android offline license request failed; falling back to streaming: {err}");
            license_context.mark_streaming_only();
            return false;
        }
    };
    match android_codec.provide_key_response(&license_bytes) {
        Ok(key_set_id) => {
            if let Some(id) = key_set_id.as_deref() {
                license_context.persist_license(id);
            }
            true
        }
        Err(err) => {
            warn!("Android offline license rejected; falling back to streaming: {err}");
            license_context.mark_streaming_only();
            false
        }
    }
}

/// Acquires an Android `MediaDrm` license and configures the hardware
/// `MediaCodec` PCM decoder.
#[cfg(target_os = "android")]
#[tracing::instrument(level = "debug", skip_all)]
pub(super) async fn open_android_widevine_decoder(
    pssh: &[u8],
    codec_par: &AndroidCodecParSnapshot,
    license_context: &WidevineLicenseContext<'_>,
) -> Result<AudioPacketDecoder, DecoderError> {
    let mime = codec_id_to_mime(codec_par.codec_id).ok_or_else(|| {
        WidevineError::UnsupportedScheme(format!(
            "Unsupported Android codec ID {}",
            codec_par.codec_id
        ))
    })?;
    let android_context = license_context
        .manager
        .android_context()
        .cloned()
        .ok_or(WidevineError::UnsupportedPlatform)?;
    let android_codec =
        AndroidWidevineCodec::new(android_context, license_context.server_cert.as_deref())?;

    let mut licensed = match license_context.stored_license.as_deref() {
        Some(key_set_id) => match android_codec.restore_keys(key_set_id) {
            Ok(restored) => restored,
            Err(err) => {
                warn!("Android restore_keys failed; acquiring fresh license: {err}");
                false
            }
        },
        None => false,
    };

    if !licensed && license_context.should_try_persistent() {
        licensed = try_android_offline_session(&android_codec, pssh, mime, license_context).await;
    }

    if !licensed {
        let client = license_context.manager.http_client();
        let challenge =
            android_key_request_with_provision(&android_codec, client, pssh, mime, false).await?;
        let license_bytes = request_license(client, license_context.config, &challenge).await?;
        android_codec.provide_key_response(&license_bytes)?;
    }

    android_codec.configure_codec(
        mime,
        codec_par.sample_rate.max(1),
        codec_par.channels.max(1),
        &codec_par.extradata,
    )?;
    Ok(AudioPacketDecoder::HardwarePcm {
        codec: Box::new(android_codec),
        channels: codec_par.channels.max(1),
        sample_rate: codec_par.sample_rate.max(1),
        sample_fmt: ffi::AV_SAMPLE_FMT_S16,
        eos_sent: false,
    })
}
