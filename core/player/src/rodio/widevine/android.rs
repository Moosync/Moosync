use std::slice;

use jni::{
    Env,
    errors::Result as JniResult,
    jni_sig, jni_str,
    objects::{Global, JByteArray, JByteBuffer, JObject, JString, JValue},
    strings::JNIStr,
};
use rsmpeg::ffi::{
    AV_CODEC_ID_AAC, AV_CODEC_ID_AC3, AV_CODEC_ID_EAC3, AV_CODEC_ID_FLAC, AV_CODEC_ID_MP3,
    AV_CODEC_ID_OPUS, AV_CODEC_ID_VORBIS, AV_SAMPLE_FMT_FLT, AV_SAMPLE_FMT_S16, AVCodecID,
    AVSampleFormat,
};
use tracing::error;
use types::android::AndroidJNIContext;

use super::{EncryptedSample, EncryptionScheme, PcmDecoder, SubsampleEntry, WidevineError};

const ANDROID_PCM_ENCODING_FLOAT: i32 = 4;
const WIDEVINE_DECODER_CLASS: &str = "app.moosync.android.drm.WidevineDecoder";

/// Maps an FFmpeg audio codec ID to its Android `MediaCodec` MIME type.
#[tracing::instrument(level = "trace", skip_all)]
pub(crate) fn codec_id_to_mime(codec_id: AVCodecID) -> Option<&'static str> {
    match codec_id {
        AV_CODEC_ID_AAC => Some("audio/mp4a-latm"),
        AV_CODEC_ID_FLAC => Some("audio/flac"),
        AV_CODEC_ID_OPUS => Some("audio/opus"),
        AV_CODEC_ID_VORBIS => Some("audio/vorbis"),
        AV_CODEC_ID_MP3 => Some("audio/mpeg"),
        AV_CODEC_ID_AC3 => Some("audio/ac3"),
        AV_CODEC_ID_EAC3 => Some("audio/eac3"),
        _ => None,
    }
}

/// Maps an Android `AudioFormat.ENCODING_PCM_*` integer to an FFmpeg sample
/// format.
#[tracing::instrument(level = "trace", skip_all)]
pub(crate) fn pcm_encoding_to_av_format(encoding: i32) -> AVSampleFormat {
    if encoding == ANDROID_PCM_ENCODING_FLOAT {
        AV_SAMPLE_FMT_FLT
    } else {
        AV_SAMPLE_FMT_S16
    }
}

/// Builds the optional Opus `csd-1` (pre-skip ns) and `csd-2` (seek preroll ns)
/// buffers.
#[tracing::instrument(level = "trace", skip_all)]
pub(crate) fn opus_csd_buffers(extradata: &[u8]) -> (Option<Vec<u8>>, Option<Vec<u8>>) {
    if extradata.len() < 12 {
        return (None, None);
    }
    let pre_skip_samples = u16::from_le_bytes([extradata[10], extradata[11]]) as u64;
    let pre_skip_ns = pre_skip_samples * 1_000_000_000 / 48_000;
    let seek_preroll_ns: u64 = 80_000_000;
    (
        Some(pre_skip_ns.to_le_bytes().to_vec()),
        Some(seek_preroll_ns.to_le_bytes().to_vec()),
    )
}

#[tracing::instrument(level = "trace", skip_all)]
fn opt_byte_array<'local>(
    env: &mut Env<'local>,
    bytes: Option<&[u8]>,
) -> JniResult<JObject<'local>> {
    match bytes.filter(|data| !data.is_empty()) {
        Some(data) => Ok(env.byte_array_from_slice(data)?.into()),
        None => Ok(JObject::null()),
    }
}

#[tracing::instrument(level = "trace", skip_all)]
fn build_subsample_arrays<'local>(
    env: &mut Env<'local>,
    subsamples: &[SubsampleEntry],
) -> JniResult<(JObject<'local>, JObject<'local>)> {
    if subsamples.is_empty() {
        return Ok((JObject::null(), JObject::null()));
    }
    let clears: Vec<i32> = subsamples.iter().map(|s| s.clear_bytes as i32).collect();
    let ciphers: Vec<i32> = subsamples.iter().map(|s| s.cipher_bytes as i32).collect();
    let clear_array = env.new_int_array(clears.len())?;
    clear_array.set_region(env, 0, &clears)?;
    let cipher_array = env.new_int_array(ciphers.len())?;
    cipher_array.set_region(env, 0, &ciphers)?;
    Ok((clear_array.into(), cipher_array.into()))
}

/// Persistent Android `WidevineDecoder` JNI wrapper using zero-copy direct
/// `ByteBuffer`s.
pub(crate) struct AndroidWidevineCodec {
    android_context: AndroidJNIContext,
    instance: Global<JObject<'static>>,
}

unsafe impl Send for AndroidWidevineCodec {}

impl AndroidWidevineCodec {
    /// Instantiates `app.moosync.android.drm.WidevineDecoder` with an optional
    /// service cert.
    #[tracing::instrument(level = "debug", skip_all)]
    pub(crate) fn new(
        android_context: AndroidJNIContext,
        service_cert: Option<&[u8]>,
    ) -> Result<Self, WidevineError> {
        let instance = android_context
            .with_env(|env, ctx| {
                let class = ctx.load_class(env, WIDEVINE_DECODER_CLASS)?;
                let cert_obj = opt_byte_array(env, service_cert)?;
                let obj =
                    env.new_object(&class, jni_sig!("([B)V"), &[JValue::Object(&cert_obj)])?;
                env.new_global_ref(obj)
            })
            .map_err(|err| WidevineError::InitFailed(format!("JNI init failed: {err}")))?;
        Ok(Self {
            android_context,
            instance,
        })
    }

    #[tracing::instrument(level = "trace", skip_all)]
    fn read_string_field(&self, env: &mut Env<'_>, name: &JNIStr) -> JniResult<String> {
        let obj = env
            .get_field(self.instance.as_obj(), name, jni_sig!("Ljava/lang/String;"))?
            .l()?;
        if obj.is_null() {
            return Ok(String::new());
        }
        let jstr = unsafe { JString::from_raw(env, obj.into_raw().cast()) };
        Ok(jstr.to_string())
    }

    #[tracing::instrument(level = "trace", skip_all)]
    fn read_int_field(&self, env: &mut Env<'_>, name: &JNIStr) -> JniResult<i32> {
        env.get_field(self.instance.as_obj(), name, jni_sig!("I"))?
            .i()
    }

    #[tracing::instrument(level = "debug", skip_all)]
    fn call_void_method(&self, method_name: &JNIStr) {
        if let Err(err) = self.android_context.with_env(|env, _| {
            env.call_method(self.instance.as_obj(), method_name, jni_sig!("()V"), &[])?;
            Ok(())
        }) {
            error!("JNI {method_name} error: {err:?}");
        }
    }

    /// Reads `(defaultUrl, requestBytes)` when the last DRM call signaled
    /// `PROVISIONING_REQUIRED`.
    #[tracing::instrument(level = "debug", skip_all)]
    pub(crate) fn take_provision_request(&self) -> Option<(String, Vec<u8>)> {
        let result = self.android_context.with_env(|env, _| {
            let url = self.read_string_field(env, jni_str!("provisionUrl"))?;
            let data_obj = env
                .get_field(
                    self.instance.as_obj(),
                    jni_str!("provisionData"),
                    jni_sig!("[B"),
                )?
                .l()?;
            if url.is_empty() || data_obj.is_null() {
                return Ok(None);
            }
            let arr = unsafe { JByteArray::from_raw(env, data_obj.into_raw().cast()) };
            let bytes = env.convert_byte_array(&arr)?;
            Ok(Some((url, bytes)))
        });
        match result {
            Ok(request) => request,
            Err(err) => {
                error!("JNI take_provision_request error: {err:?}");
                None
            }
        }
    }

    /// Applies the HTTPS provisioning server response to `MediaDrm`.
    #[tracing::instrument(level = "debug", skip_all)]
    pub(crate) fn provide_provision_response(&self, response: &[u8]) -> Result<(), WidevineError> {
        let ok = self
            .android_context
            .with_env(|env, _| {
                let arr = env.byte_array_from_slice(response)?;
                env.call_method(
                    self.instance.as_obj(),
                    jni_str!("provideProvisionResponse"),
                    jni_sig!("([B)Z"),
                    &[JValue::Object(&arr)],
                )?
                .z()
            })
            .map_err(|err| WidevineError::InitFailed(format!("JNI provision error: {err}")))?;
        if ok {
            Ok(())
        } else {
            Err(WidevineError::InitFailed(
                "MediaDrm provisioning failed".into(),
            ))
        }
    }

    /// Attempts to restore a persisted offline Widevine `keySetId`.
    #[tracing::instrument(level = "debug", skip_all)]
    pub(crate) fn restore_keys(&self, key_set_id_b64: &str) -> Result<bool, WidevineError> {
        self.android_context
            .with_env(|env, _| {
                let jstr = env.new_string(key_set_id_b64)?;
                env.call_method(
                    self.instance.as_obj(),
                    jni_str!("restoreKeys"),
                    jni_sig!("(Ljava/lang/String;)Z"),
                    &[JValue::Object(&jstr)],
                )?
                .z()
            })
            .map_err(|err| WidevineError::InitFailed(format!("JNI restoreKeys error: {err}")))
    }

    /// Generates Widevine key request challenge bytes for `pssh`.
    #[tracing::instrument(level = "debug", skip_all)]
    pub(crate) fn get_key_request(
        &self,
        pssh: &[u8],
        mime: &str,
        offline: bool,
    ) -> Result<Option<Vec<u8>>, WidevineError> {
        self.android_context
            .with_env(|env, _| {
                let pssh_arr = env.byte_array_from_slice(pssh)?;
                let mime_str = env.new_string(mime)?;
                let obj = env
                    .call_method(
                        self.instance.as_obj(),
                        jni_str!("getKeyRequest"),
                        jni_sig!("([BLjava/lang/String;Z)[B"),
                        &[
                            JValue::Object(&pssh_arr),
                            JValue::Object(&mime_str),
                            JValue::Bool(offline),
                        ],
                    )?
                    .l()?;
                if obj.is_null() {
                    return Ok(None);
                }
                let arr = unsafe { JByteArray::from_raw(env, obj.into_raw().cast()) };
                Ok(Some(env.convert_byte_array(&arr)?))
            })
            .map_err(|err| WidevineError::InitFailed(format!("JNI getKeyRequest error: {err}")))
    }

    /// Supplies the license response and returns `Some(keySetId)` for offline
    /// licenses.
    #[tracing::instrument(level = "debug", skip_all)]
    pub(crate) fn provide_key_response(
        &self,
        license: &[u8],
    ) -> Result<Option<String>, WidevineError> {
        self.android_context
            .with_env(|env, _| {
                let arr = env.byte_array_from_slice(license)?;
                let obj = env
                    .call_method(
                        self.instance.as_obj(),
                        jni_str!("provideKeyResponse"),
                        jni_sig!("([B)Ljava/lang/String;"),
                        &[JValue::Object(&arr)],
                    )?
                    .l()?;
                if obj.is_null() {
                    return Ok(None);
                }
                let jstr = unsafe { JString::from_raw(env, obj.into_raw().cast()) };
                Ok(Some(jstr.to_string()))
            })
            .map_err(|err| {
                WidevineError::LicenseRejected(format!("JNI provideKeyResponse error: {err}"))
            })
    }

    /// Configures and starts the Android `MediaCodec` audio decoder for the
    /// active DRM session.
    #[tracing::instrument(level = "debug", skip_all)]
    pub(crate) fn configure_codec(
        &self,
        mime: &str,
        sample_rate: i32,
        channels: i32,
        extradata: &[u8],
    ) -> Result<(), WidevineError> {
        let (csd1, csd2) = if mime == "audio/opus" {
            opus_csd_buffers(extradata)
        } else {
            (None, None)
        };
        let ok = self
            .android_context
            .with_env(|env, _| {
                let mime_str = env.new_string(mime)?;
                let csd0_obj = opt_byte_array(env, Some(extradata))?;
                let csd1_obj = opt_byte_array(env, csd1.as_deref())?;
                let csd2_obj = opt_byte_array(env, csd2.as_deref())?;
                env.call_method(
                    self.instance.as_obj(),
                    jni_str!("configureCodec"),
                    jni_sig!("(Ljava/lang/String;II[B[B[B)Z"),
                    &[
                        JValue::Object(&mime_str),
                        JValue::Int(sample_rate),
                        JValue::Int(channels),
                        JValue::Object(&csd0_obj),
                        JValue::Object(&csd1_obj),
                        JValue::Object(&csd2_obj),
                    ],
                )?
                .z()
            })
            .map_err(|err| WidevineError::InitFailed(format!("JNI configureCodec error: {err}")))?;
        if ok {
            Ok(())
        } else {
            Err(WidevineError::InitFailed(
                "Android MediaCodec configureCodec failed".into(),
            ))
        }
    }

    #[tracing::instrument(level = "trace", skip_all)]
    fn consume_output_buffer(
        &self,
        env: &mut Env<'_>,
        idx: i32,
        consumer: &mut dyn FnMut(&[u8], i32, i32, AVSampleFormat),
    ) -> JniResult<bool> {
        let buf_obj = env
            .call_method(
                self.instance.as_obj(),
                jni_str!("getOutputBuffer"),
                jni_sig!("(I)Ljava/nio/ByteBuffer;"),
                &[JValue::Int(idx)],
            )?
            .l()?;
        let sample_rate = self.read_int_field(env, jni_str!("outputSampleRate"))?;
        let channels = self.read_int_field(env, jni_str!("outputChannels"))?;
        let pcm_encoding = self.read_int_field(env, jni_str!("outputPcmEncoding"))?;
        let offset = self.read_int_field(env, jni_str!("outputOffset"))?.max(0) as usize;
        let size = self.read_int_field(env, jni_str!("outputSize"))?.max(0) as usize;
        let eos = env
            .get_field(self.instance.as_obj(), jni_str!("outputEos"), jni_sig!("Z"))?
            .z()?;

        let sample_fmt = pcm_encoding_to_av_format(pcm_encoding);
        if !buf_obj.is_null() && size > 0 {
            let jbuf = unsafe { JByteBuffer::from_raw(env, buf_obj.into_raw().cast()) };
            let base_ptr = env.get_direct_buffer_address(&jbuf)?;
            let capacity = env.get_direct_buffer_capacity(&jbuf)?;
            if offset.checked_add(size).is_some_and(|end| end <= capacity) {
                let pcm_slice = unsafe { slice::from_raw_parts(base_ptr.add(offset), size) };
                consumer(pcm_slice, sample_rate, channels, sample_fmt);
            } else {
                error!(
                    "MediaCodec output buffer out of bounds: offset={offset}, size={size}, capacity={capacity}"
                );
                consumer(&[], sample_rate, channels, sample_fmt);
            }
        } else {
            consumer(&[], sample_rate, channels, sample_fmt);
        }
        Ok(eos)
    }
}

impl PcmDecoder for AndroidWidevineCodec {
    /// Submits an encrypted packet to `MediaCodec` using a zero-copy direct
    /// `ByteBuffer`.
    #[tracing::instrument(level = "trace", skip_all)]
    fn queue_packet(&mut self, sample: &EncryptedSample<'_>) -> Result<bool, WidevineError> {
        let mode = match sample.scheme {
            EncryptionScheme::Unencrypted => 0,
            EncryptionScheme::Cenc => 1,
            EncryptionScheme::Cbcs => 2,
        };
        self.android_context
            .with_env(|env, _| {
                let direct_buf = unsafe {
                    env.new_direct_byte_buffer(sample.data.as_ptr().cast_mut(), sample.data.len())?
                };
                let key_id_obj = opt_byte_array(env, Some(sample.key_id))?;
                let iv_obj = opt_byte_array(env, Some(sample.iv))?;
                let (clear_obj, cipher_obj) = build_subsample_arrays(env, sample.subsamples)?;
                env.call_method(
                    self.instance.as_obj(),
                    jni_str!("queuePacket"),
                    jni_sig!("(Ljava/nio/ByteBuffer;IJIII[B[B[I[I)Z"),
                    &[
                        JValue::Object(&direct_buf),
                        JValue::Int(sample.data.len() as i32),
                        JValue::Long(sample.timestamp),
                        JValue::Int(mode),
                        JValue::Int(sample.crypt_byte_block as i32),
                        JValue::Int(sample.skip_byte_block as i32),
                        JValue::Object(&key_id_obj),
                        JValue::Object(&iv_obj),
                        JValue::Object(&clear_obj),
                        JValue::Object(&cipher_obj),
                    ],
                )?
                .z()
            })
            .map_err(|err| WidevineError::DecryptFailed(format!("JNI queuePacket error: {err}")))
    }

    /// Signals EOS to `MediaCodec` so trailing PCM frames drain.
    #[tracing::instrument(level = "debug", skip_all)]
    fn queue_eos(&mut self) { self.call_void_method(jni_str!("queueEos")); }

    /// Dequeues one decoded PCM direct `ByteBuffer` and passes it as a scoped
    /// slice to `consumer` before releasing the buffer.
    #[tracing::instrument(level = "trace", skip_all)]
    fn with_next_pcm_buffer(
        &mut self,
        consumer: &mut dyn FnMut(&[u8], i32, i32, AVSampleFormat),
    ) -> Result<Option<bool>, WidevineError> {
        self.android_context
            .with_env(|env, _| {
                let idx = env
                    .call_method(
                        self.instance.as_obj(),
                        jni_str!("dequeueOutputBuffer"),
                        jni_sig!("()I"),
                        &[],
                    )?
                    .i()?;
                if idx < 0 {
                    return Ok(None);
                }

                match self.consume_output_buffer(env, idx, consumer) {
                    Ok(eos) => {
                        env.call_method(
                            self.instance.as_obj(),
                            jni_str!("releaseOutputBuffer"),
                            jni_sig!("(I)V"),
                            &[JValue::Int(idx)],
                        )?;
                        Ok(Some(eos))
                    }
                    Err(err) => {
                        if !env.exception_check() {
                            if let Err(release_err) = env.call_method(
                                self.instance.as_obj(),
                                jni_str!("releaseOutputBuffer"),
                                jni_sig!("(I)V"),
                                &[JValue::Int(idx)],
                            ) {
                                error!("JNI releaseOutputBuffer cleanup error: {release_err:?}");
                            }
                        }
                        Err(err)
                    }
                }
            })
            .map_err(|err| WidevineError::DecryptFailed(format!("JNI output buffer error: {err}")))
    }

    /// Flushes `MediaCodec` internal buffers after a seek.
    #[tracing::instrument(level = "debug", skip_all)]
    fn flush(&mut self) { self.call_void_method(jni_str!("flush")); }
}

impl Drop for AndroidWidevineCodec {
    fn drop(&mut self) { self.call_void_method(jni_str!("release")); }
}
