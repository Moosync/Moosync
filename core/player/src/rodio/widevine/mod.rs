#[cfg(target_os = "android")]
pub(crate) mod android;
#[cfg(not(target_os = "android"))]
pub(crate) mod download;
#[cfg(not(target_os = "android"))]
pub(crate) mod ffi;
pub(crate) mod license;
#[cfg(not(target_os = "android"))]
pub(crate) mod locator;
pub(crate) mod pssh;

#[cfg(all(test, target_os = "android"))]
mod android_test;
#[cfg(all(test, not(target_os = "android")))]
mod ffi_test;
#[cfg(test)]
mod license_test;
#[cfg(all(test, not(target_os = "android")))]
mod locator_test;
#[cfg(test)]
mod mod_test;
#[cfg(test)]
mod pssh_test;

use std::{
    collections::HashSet,
    path::PathBuf,
    sync::{Arc, RwLock},
};

use reqwest::Client;
#[cfg(any(target_os = "android", test))]
use rsmpeg::ffi::AVSampleFormat;
use thiserror::Error;
#[cfg(target_os = "android")]
use types::android::AndroidJNIContext;
use types::subscription::SubscriberList;

#[cfg(not(target_os = "android"))]
use self::ffi::CdmHostBuffer;

/// Common Encryption (ISO/IEC 23001-7) cipher scheme for a sample.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum EncryptionScheme {
    Unencrypted,
    Cenc,
    Cbcs,
}

/// Clear/encrypted byte run inside a subsample-encrypted packet.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct SubsampleEntry {
    pub(crate) clear_bytes: u32,
    pub(crate) cipher_bytes: u32,
}

/// Borrowed encrypted packet metadata passed to a [`SampleDecryptor`].
pub(crate) struct EncryptedSample<'a> {
    pub(crate) scheme: EncryptionScheme,
    pub(crate) key_id: &'a [u8],
    pub(crate) iv: &'a [u8],
    pub(crate) crypt_byte_block: u32,
    pub(crate) skip_byte_block: u32,
    pub(crate) subsamples: &'a [SubsampleEntry],
    pub(crate) data: &'a [u8],
    pub(crate) timestamp: i64,
}

/// Owned decrypted sample buffer transferred into FFmpeg without copying.
pub(crate) enum DecryptedBuffer {
    #[cfg(not(target_os = "android"))]
    CdmBuffer(Box<CdmHostBuffer>),
}

/// Decrypts compressed CENC/CBCS audio packets into clear bytes for FFmpeg.
pub(crate) trait SampleDecryptor: Send {
    /// Decrypts a single encrypted sample, returning an owned zero-copy buffer.
    fn decrypt(&mut self, sample: &EncryptedSample<'_>) -> Result<DecryptedBuffer, WidevineError>;

    /// Flushes any pending host timers or internal state after a seek.
    #[tracing::instrument(level = "trace", skip_all)]
    fn on_seek(&mut self) {}
}

/// Hardware DRM audio decoder yielding scoped PCM slices released on return.
#[cfg(any(target_os = "android", test))]
pub(crate) trait PcmDecoder: Send {
    /// Queues an encrypted packet into the hardware decoder.
    fn queue_packet(&mut self, sample: &EncryptedSample<'_>) -> Result<bool, WidevineError>;

    /// Signals end-of-stream so buffered PCM frames drain.
    fn queue_eos(&mut self);

    /// Invokes `consumer` with a live PCM slice and releases it before
    /// returning; returns `Ok(Some(eos))` when a buffer was dequeued.
    fn with_next_pcm_buffer(
        &mut self,
        consumer: &mut dyn FnMut(&[u8], i32, i32, AVSampleFormat),
    ) -> Result<Option<bool>, WidevineError>;

    /// Flushes buffered decoded frames after a seek.
    fn flush(&mut self);
}

/// Errors produced during Widevine CDM discovery, licensing, or decryption.
#[derive(Debug, Error, Clone, PartialEq, Eq)]
pub enum WidevineError {
    #[error("Widevine CDM library not found")]
    LibraryNotFound,
    #[error("Widevine CDM download consent required")]
    ConsentRequired,
    #[error("Widevine CDM download failed: {0}")]
    DownloadFailed(String),
    #[error("Widevine CDM integrity verification failed: {0}")]
    IntegrityMismatch(String),
    #[error("Failed to load Widevine CDM library: {0}")]
    LoadFailed(String),
    #[error("Widevine CDM initialization failed: {0}")]
    InitFailed(String),
    #[error("Missing or invalid Widevine PSSH box: {0}")]
    InvalidPssh(String),
    #[error("Widevine license request failed: {0}")]
    LicenseRequestFailed(String),
    #[error("Widevine license rejected: {0}")]
    LicenseRejected(String),
    #[error("Widevine decryption failed: {0}")]
    DecryptFailed(String),
    #[error("Unsupported encryption scheme: {0}")]
    UnsupportedScheme(String),
    #[error("Widevine is not supported on this platform")]
    UnsupportedPlatform,
}

/// Where the active desktop Widevine CDM binary was discovered.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CdmSource {
    Custom,
    SystemBrowser,
    Downloaded,
    BuiltIn,
    Missing,
}

/// Snapshot of the current Widevine CDM installation state for UI display.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CdmStatus {
    pub source: CdmSource,
    pub path: Option<PathBuf>,
    pub version: Option<String>,
}

/// Coordinates Widevine CDM discovery, consent, download, and license caching.
pub struct WidevineManager {
    #[cfg(not(target_os = "android"))]
    data_dir: PathBuf,
    #[cfg(target_os = "android")]
    android_context: Option<AndroidJNIContext>,
    http_client: Client,
    custom_path: RwLock<Option<PathBuf>>,
    streaming_only_hosts: RwLock<HashSet<String>>,
    /// Emitted when playback needs the official CDM downloaded and none is
    /// installed.
    pub on_consent_requested: SubscriberList<()>,
    /// Emitted whenever CDM status changes (custom path set or download
    /// finishes).
    pub on_status_changed: SubscriberList<CdmStatus>,
}

impl WidevineManager {
    /// Creates a new manager storing downloaded CDM binaries and persistent
    /// state under `data_dir`.
    #[tracing::instrument(level = "debug", skip_all)]
    pub fn new(
        #[cfg_attr(target_os = "android", allow(unused_variables))] data_dir: PathBuf,
        #[cfg(target_os = "android")] android_context: Option<AndroidJNIContext>,
    ) -> Arc<Self> {
        Arc::new(Self {
            #[cfg(not(target_os = "android"))]
            data_dir,
            #[cfg(target_os = "android")]
            android_context,
            http_client: Client::new(),
            custom_path: RwLock::new(None),
            streaming_only_hosts: RwLock::new(HashSet::new()),
            on_consent_requested: SubscriberList::new(),
            on_status_changed: SubscriberList::new(),
        })
    }

    /// Returns the shared async HTTP client used for license and certificate
    /// requests.
    #[tracing::instrument(level = "trace", skip_all)]
    pub(crate) fn http_client(&self) -> &Client { &self.http_client }

    /// Returns the Android JNI context when running on Android.
    #[cfg(target_os = "android")]
    #[tracing::instrument(level = "trace", skip_all)]
    pub(crate) fn android_context(&self) -> Option<&AndroidJNIContext> {
        self.android_context.as_ref()
    }

    #[cfg(not(target_os = "android"))]
    #[tracing::instrument(level = "trace", skip_all)]
    pub fn cdm_dir(&self) -> PathBuf { self.data_dir.join("widevine").join("cdm") }

    #[cfg(not(target_os = "android"))]
    #[tracing::instrument(level = "trace", skip_all)]
    pub fn storage_dir(&self) -> PathBuf { self.data_dir.join("widevine").join("storage") }

    /// Overrides the desktop CDM library path, or clears the override when
    /// `None`.
    #[tracing::instrument(level = "debug", skip_all)]
    pub fn set_custom_path(&self, path: Option<PathBuf>) {
        *self.custom_path.write().unwrap() = path;
        self.on_status_changed.emit(self.status());
    }

    /// Returns the currently configured custom CDM library path override, if
    /// any.
    #[tracing::instrument(level = "trace", skip_all)]
    pub fn custom_path(&self) -> Option<PathBuf> { self.custom_path.read().unwrap().clone() }

    /// Returns `true` when `host` previously rejected persistent licensing in
    /// this session.
    #[tracing::instrument(level = "trace", skip_all)]
    pub(crate) fn is_streaming_only_host(&self, host: &str) -> bool {
        self.streaming_only_hosts
            .read()
            .unwrap()
            .contains(&host.to_ascii_lowercase())
    }

    /// Remembers that `host` only issues temporary streaming licenses for this
    /// session.
    #[tracing::instrument(level = "debug", skip_all)]
    pub(crate) fn mark_streaming_only_host(&self, host: &str) {
        self.streaming_only_hosts
            .write()
            .unwrap()
            .insert(host.to_ascii_lowercase());
    }

    /// Reports the currently available Widevine CDM source, path, and version.
    #[tracing::instrument(level = "debug", skip_all)]
    pub fn status(&self) -> CdmStatus {
        #[cfg(target_os = "android")]
        {
            CdmStatus {
                source: CdmSource::BuiltIn,
                path: None,
                version: None,
            }
        }
        #[cfg(not(target_os = "android"))]
        {
            let custom = self.custom_path();
            match locator::locate_cdm(&self.cdm_dir(), custom.as_deref()) {
                Some(found) => CdmStatus {
                    source: found.source,
                    path: Some(found.path),
                    version: found.version,
                },
                None => CdmStatus {
                    source: CdmSource::Missing,
                    path: None,
                    version: None,
                },
            }
        }
    }

    /// Requests the UI consent modal when no local CDM binary is present.
    #[cfg(not(target_os = "android"))]
    #[tracing::instrument(level = "debug", skip_all)]
    pub(crate) fn notify_consent_required(&self) { self.on_consent_requested.emit(()); }

    /// Downloads and verifies the official Google Widevine CDM into
    /// [`Self::cdm_dir`].
    #[tracing::instrument(level = "debug", skip_all)]
    pub async fn download_cdm(&self) -> Result<PathBuf, WidevineError> {
        #[cfg(target_os = "android")]
        {
            Err(WidevineError::UnsupportedPlatform)
        }
        #[cfg(not(target_os = "android"))]
        {
            let path = download::download_official_cdm(&self.http_client, &self.cdm_dir()).await?;
            self.on_status_changed.emit(self.status());
            Ok(path)
        }
    }

    /// Locates the desktop CDM binary or emits a consent prompt when missing.
    #[cfg(not(target_os = "android"))]
    #[tracing::instrument(level = "debug", skip_all)]
    pub(crate) fn require_cdm_path(&self) -> Result<PathBuf, WidevineError> {
        let custom = self.custom_path();
        if let Some(found) = locator::locate_cdm(&self.cdm_dir(), custom.as_deref()) {
            return Ok(found.path);
        }
        self.notify_consent_required();
        Err(WidevineError::ConsentRequired)
    }
}
