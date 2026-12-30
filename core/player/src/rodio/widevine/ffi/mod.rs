#[cfg(all(target_os = "windows", target_arch = "x86"))]
compile_error!("32-bit Windows Widevine CDM is unsupported");

mod abi;
mod buffer;
mod file_io;
mod host;

use std::{
    ffi::{CStr, c_void},
    path::{Path, PathBuf},
    ptr,
    sync::{Arc, Mutex, OnceLock},
    thread,
    time::{Duration, Instant},
};

use libloading::{Library, Symbol};
use tracing::{debug, info, warn};

pub(crate) use self::buffer::CdmHostBuffer;
use self::{
    abi::{
        CDM_INIT_DATA_CENC, CDM_SESSION_PERSISTENT_LICENSE, CDM_SESSION_TEMPORARY,
        CDM_STATUS_NO_KEY, CDM_STATUS_SUCCESS, CDM_VERSION_10, CDM_VERSION_11, CreateCdmInstanceFn,
        GetCdmVersionFn, InitializeCdmModuleFn, WIDEVINE_KEY_SYSTEM,
    },
    host::{HostState, PromiseOutcome, get_cdm_host},
};
#[cfg(test)]
pub(crate) use self::{
    abi::{
        CdmInputBuffer2, CdmKeyInformation, CdmPattern, CdmRaw, CdmSubsampleEntry, CdmVtable,
        GetCdmHostFn,
    },
    buffer::CdmDecryptedBlock,
    host::CdmHost,
};
#[cfg(not(test))]
use self::{
    abi::{CdmInputBuffer2, CdmPattern, CdmRaw, CdmSubsampleEntry, CdmVtable},
    buffer::CdmDecryptedBlock,
    host::CdmHost,
};
use super::{DecryptedBuffer, EncryptedSample, EncryptionScheme, SampleDecryptor, WidevineError};

const CDM_CALLBACK_TIMEOUT: Duration = Duration::from_secs(5);
const CDM_TIMER_POLL_CAP: Duration = Duration::from_millis(50);

/// Process-global handle to a dynamically loaded Widevine CDM library.
pub(crate) struct LoadedLibrary {
    _library: Library,
    create_instance: CreateCdmInstanceFn,
    version: Option<String>,
}

unsafe impl Send for LoadedLibrary {}
unsafe impl Sync for LoadedLibrary {}

static LOADED_LIBRARY: OnceLock<Mutex<Option<(PathBuf, Arc<LoadedLibrary>)>>> = OnceLock::new();

#[tracing::instrument(level = "debug", skip_all)]
fn load_library_once(path: &Path) -> Result<Arc<LoadedLibrary>, WidevineError> {
    let slot = LOADED_LIBRARY.get_or_init(|| Mutex::new(None));
    let mut guard = slot.lock().unwrap();
    if let Some((ref loaded_path, ref lib)) = *guard
        && loaded_path == path
    {
        return Ok(Arc::clone(lib));
    }

    let library = unsafe { Library::new(path) }
        .map_err(|err| WidevineError::LoadFailed(format!("dlopen {:?} failed: {err}", path)))?;
    let init_fn: Symbol<'_, InitializeCdmModuleFn> = unsafe {
        library.get(b"InitializeCdmModule_4\0")
    }
    .map_err(|err| WidevineError::LoadFailed(format!("Missing InitializeCdmModule_4: {err}")))?;
    let create_sym: Symbol<'_, CreateCdmInstanceFn> = unsafe {
        library.get(b"CreateCdmInstance\0")
    }
    .map_err(|err| WidevineError::LoadFailed(format!("Missing CreateCdmInstance: {err}")))?;
    let create_instance = *create_sym;
    let version = unsafe { library.get::<GetCdmVersionFn>(b"GetCdmVersion\0") }
        .ok()
        .and_then(|sym| {
            let ptr = unsafe { sym() };
            (!ptr.is_null()).then(|| {
                unsafe { CStr::from_ptr(ptr) }
                    .to_string_lossy()
                    .into_owned()
            })
        });
    unsafe {
        init_fn();
    }
    let loaded = Arc::new(LoadedLibrary {
        _library: library,
        create_instance,
        version,
    });
    *guard = Some((path.to_path_buf(), Arc::clone(&loaded)));
    Ok(loaded)
}

#[tracing::instrument(level = "debug", skip_all)]
fn instantiate_cdm(
    create_instance: CreateCdmInstanceFn,
    host_ptr: *mut CdmHost,
) -> Result<*mut CdmRaw, WidevineError> {
    for version in [CDM_VERSION_11, CDM_VERSION_10] {
        let cdm_ptr = unsafe {
            create_instance(
                version,
                WIDEVINE_KEY_SYSTEM.as_ptr().cast(),
                WIDEVINE_KEY_SYSTEM.len() as u32,
                get_cdm_host,
                host_ptr.cast(),
            )
        }
        .cast::<CdmRaw>();
        if !cdm_ptr.is_null() {
            return Ok(cdm_ptr);
        }
    }
    Err(WidevineError::InitFailed(
        "CreateCdmInstance returned null for CDM v11 and v10".to_string(),
    ))
}

#[tracing::instrument(level = "trace", skip_all)]
fn slice_ptr_or_null<T>(items: &[T]) -> *const T {
    if items.is_empty() {
        ptr::null()
    } else {
        items.as_ptr()
    }
}

/// Per-decoder desktop Widevine CDM session owned on a single decode thread.
pub(crate) struct DesktopWidevineDecryptor {
    _library: Option<Arc<LoadedLibrary>>,
    host: Box<CdmHost>,
    cdm: *mut CdmRaw,
    session_id: Option<String>,
    is_persistent: bool,
    next_promise_id: u32,
}

unsafe impl Send for DesktopWidevineDecryptor {}

impl DesktopWidevineDecryptor {
    /// Instantiates and initializes a new CDM instance for `cdm_path`.
    #[tracing::instrument(level = "debug", skip_all)]
    pub(crate) fn new(
        cdm_path: &Path,
        storage_dir: PathBuf,
        allow_persistent: bool,
    ) -> Result<Self, WidevineError> {
        let library = load_library_once(cdm_path)?;
        info!(
            "Loaded Widevine CDM {:?} (version={:?}, allow_persistent={allow_persistent})",
            cdm_path, library.version
        );
        let create_instance = library.create_instance;
        Self::create_with(
            Some(library),
            storage_dir,
            allow_persistent,
            create_instance,
        )
    }

    /// Instantiates and initializes a CDM instance using `create_instance`.
    #[tracing::instrument(level = "debug", skip_all)]
    pub(crate) fn create_with(
        library: Option<Arc<LoadedLibrary>>,
        storage_dir: PathBuf,
        allow_persistent: bool,
        create_instance: CreateCdmInstanceFn,
    ) -> Result<Self, WidevineError> {
        let mut host = CdmHost::new(storage_dir, allow_persistent);
        let cdm_ptr = instantiate_cdm(create_instance, host.as_mut())?;
        unsafe {
            ((*(*cdm_ptr).vtable).initialize)(cdm_ptr, false, allow_persistent, false);
        }
        let mut decryptor = Self {
            _library: library,
            host,
            cdm: cdm_ptr,
            session_id: None,
            is_persistent: false,
            next_promise_id: 1,
        };
        decryptor.wait_until(CDM_CALLBACK_TIMEOUT, |state| state.initialized.is_some());
        if decryptor.host.state.initialized == Some(false) {
            return Err(WidevineError::InitFailed(
                "CDM OnInitialized(false)".to_string(),
            ));
        }
        Ok(decryptor)
    }

    #[tracing::instrument(level = "trace", skip_all)]
    fn wait_until<F: FnMut(&HostState) -> bool>(&mut self, timeout: Duration, mut ready: F) {
        let deadline = Instant::now() + timeout;
        loop {
            self.flush_pending_callbacks();
            if ready(&self.host.state) {
                return;
            }
            let now = Instant::now();
            if now >= deadline {
                return;
            }
            let Some(next_timer) = self
                .host
                .state
                .timers
                .iter()
                .map(|(timer_deadline, _)| *timer_deadline)
                .min()
            else {
                return;
            };
            let sleep_for = next_timer
                .saturating_duration_since(now)
                .min(deadline.saturating_duration_since(now))
                .min(CDM_TIMER_POLL_CAP);
            if !sleep_for.is_zero() {
                thread::sleep(sleep_for);
            }
        }
    }

    #[tracing::instrument(level = "trace", skip_all)]
    fn await_promise(&mut self, pid: u32) -> Option<PromiseOutcome> {
        self.wait_until(CDM_CALLBACK_TIMEOUT, |state| {
            state.promises.contains_key(&pid)
        });
        self.host.state.promises.remove(&pid)
    }

    #[tracing::instrument(level = "trace", skip_all)]
    fn alloc_promise(&mut self) -> u32 {
        let id = self.next_promise_id;
        self.next_promise_id = self.next_promise_id.wrapping_add(1).max(1);
        id
    }

    #[tracing::instrument(level = "trace", skip_all)]
    unsafe fn vtable(&self) -> &CdmVtable { unsafe { &*(*self.cdm).vtable } }

    #[tracing::instrument(level = "trace", skip_all)]
    fn flush_pending_callbacks(&mut self) {
        if let Some(version) = self.host.state.pending_storage_id_version.take() {
            unsafe {
                (self.vtable().on_storage_id)(self.cdm, version, ptr::null(), 0);
            }
        }
        let now = Instant::now();
        let mut ready = Vec::new();
        self.host.state.timers.retain(|(deadline, ctx)| {
            if *deadline <= now {
                ready.push(*ctx);
                false
            } else {
                true
            }
        });
        for ctx in ready {
            unsafe {
                (self.vtable().timer_expired)(self.cdm, ctx as *mut c_void);
            }
        }
    }

    /// Applies an optional Widevine server certificate for privacy mode.
    #[tracing::instrument(level = "debug", skip_all)]
    pub(crate) fn set_server_certificate(&mut self, cert: &[u8]) -> Result<(), WidevineError> {
        let pid = self.alloc_promise();
        unsafe {
            (self.vtable().set_server_certificate)(self.cdm, pid, cert.as_ptr(), cert.len() as u32);
        }
        match self.await_promise(pid) {
            Some(PromiseOutcome::Rejected(msg)) => Err(WidevineError::InitFailed(msg)),
            _ => Ok(()),
        }
    }

    /// Attempts to load a previously persisted license session from `FileIO`.
    #[tracing::instrument(level = "debug", skip_all)]
    pub(crate) fn try_load_persistent_session(&mut self, session_id: &str) -> bool {
        let pid = self.alloc_promise();
        self.host.state.has_usable_key = false;
        unsafe {
            (self.vtable().load_session)(
                self.cdm,
                pid,
                CDM_SESSION_PERSISTENT_LICENSE,
                session_id.as_ptr().cast(),
                session_id.len() as u32,
            );
        }
        match self.await_promise(pid) {
            Some(PromiseOutcome::NewSession(Some(loaded))) if self.host.state.has_usable_key => {
                self.session_id = Some(loaded);
                self.is_persistent = true;
                true
            }
            _ => false,
        }
    }

    /// Opens a session (`persistent` or temporary) and returns `(session_id,
    /// challenge_bytes)`.
    #[tracing::instrument(level = "debug", skip_all)]
    pub(crate) fn create_session_and_generate_request(
        &mut self,
        pssh: &[u8],
        persistent: bool,
    ) -> Result<(String, Vec<u8>), WidevineError> {
        let pid = self.alloc_promise();
        let session_type = if persistent {
            CDM_SESSION_PERSISTENT_LICENSE
        } else {
            CDM_SESSION_TEMPORARY
        };
        self.host.state.pending_messages.clear();
        unsafe {
            (self.vtable().create_session_and_generate_request)(
                self.cdm,
                pid,
                session_type,
                CDM_INIT_DATA_CENC,
                pssh.as_ptr(),
                pssh.len() as u32,
            );
        }
        self.wait_until(CDM_CALLBACK_TIMEOUT, |state| {
            match state.promises.get(&pid) {
                Some(PromiseOutcome::Rejected(_)) => true,
                Some(_) => !state.pending_messages.is_empty(),
                None => false,
            }
        });
        let session_id = match self.host.state.promises.remove(&pid) {
            Some(PromiseOutcome::NewSession(Some(id))) => id,
            Some(PromiseOutcome::Rejected(msg)) => return Err(WidevineError::InitFailed(msg)),
            _ => {
                return Err(WidevineError::InitFailed(
                    "CDM did not resolve new session promise".to_string(),
                ));
            }
        };
        let (message_type, challenge) =
            self.host.state.pending_messages.pop().ok_or_else(|| {
                WidevineError::InitFailed("CDM did not emit a license request challenge".into())
            })?;
        debug!(
            "CDM emitted session message: type={message_type}, len={}",
            challenge.len()
        );
        self.session_id = Some(session_id.clone());
        self.is_persistent = persistent;
        Ok((session_id, challenge))
    }

    /// Feeds the server license response into the active session and verifies
    /// usable keys exist.
    #[tracing::instrument(level = "debug", skip_all)]
    pub(crate) fn update_session(&mut self, license: &[u8]) -> Result<(), WidevineError> {
        let session_id = self
            .session_id
            .clone()
            .ok_or_else(|| WidevineError::InitFailed("No active Widevine session".into()))?;
        let pid = self.alloc_promise();
        unsafe {
            (self.vtable().update_session)(
                self.cdm,
                pid,
                session_id.as_ptr().cast(),
                session_id.len() as u32,
                license.as_ptr(),
                license.len() as u32,
            );
        }
        match self.await_promise(pid) {
            Some(PromiseOutcome::Rejected(msg)) => {
                warn!(
                    "Widevine UpdateSession rejected (allow_persistent={}, license_len={}, session_id_len={}, pending_messages={}): {msg}",
                    self.host.state.allow_persistent,
                    license.len(),
                    session_id.len(),
                    self.host.state.pending_messages.len()
                );
                Err(WidevineError::LicenseRejected(msg))
            }
            _ if self.host.state.has_usable_key => Ok(()),
            _ => Err(WidevineError::LicenseRejected(
                "License did not provide any usable keys".to_string(),
            )),
        }
    }
}

impl SampleDecryptor for DesktopWidevineDecryptor {
    /// Decrypts a CENC/CBCS packet via `cdm->Decrypt` and returns its zero-copy
    /// [`CdmHostBuffer`].
    #[tracing::instrument(level = "trace", skip_all)]
    fn decrypt(&mut self, sample: &EncryptedSample<'_>) -> Result<DecryptedBuffer, WidevineError> {
        self.flush_pending_callbacks();
        let scheme = match sample.scheme {
            EncryptionScheme::Unencrypted => 0,
            EncryptionScheme::Cenc => 1,
            EncryptionScheme::Cbcs => 2,
        };
        let subsamples: Vec<CdmSubsampleEntry> = sample
            .subsamples
            .iter()
            .map(|entry| CdmSubsampleEntry {
                clear_bytes: entry.clear_bytes,
                cipher_bytes: entry.cipher_bytes,
            })
            .collect();
        let input = CdmInputBuffer2 {
            data: sample.data.as_ptr(),
            data_size: sample.data.len() as u32,
            encryption_scheme: scheme,
            key_id: slice_ptr_or_null(sample.key_id),
            key_id_size: sample.key_id.len() as u32,
            _pad0: 0,
            iv: slice_ptr_or_null(sample.iv),
            iv_size: sample.iv.len() as u32,
            _pad1: 0,
            subsamples: slice_ptr_or_null(&subsamples),
            num_subsamples: subsamples.len() as u32,
            _pad2: 0,
            pattern: CdmPattern {
                crypt_byte_block: sample.crypt_byte_block,
                skip_byte_block: sample.skip_byte_block,
            },
            timestamp: sample.timestamp,
        };
        let mut block = CdmDecryptedBlock::new();
        let status = unsafe { (self.vtable().decrypt)(self.cdm, &input, &mut block) };
        if status == CDM_STATUS_NO_KEY {
            return Err(WidevineError::DecryptFailed("CDM reported kNoKey".into()));
        }
        if status != CDM_STATUS_SUCCESS {
            return Err(WidevineError::DecryptFailed(format!(
                "CDM Decrypt failed with status {status}"
            )));
        }
        let buf = block.take_buffer().ok_or_else(|| {
            WidevineError::DecryptFailed("CDM returned empty DecryptedBlock".into())
        })?;
        Ok(DecryptedBuffer::CdmBuffer(buf))
    }

    #[tracing::instrument(level = "trace", skip_all)]
    fn on_seek(&mut self) { self.flush_pending_callbacks(); }
}

impl Drop for DesktopWidevineDecryptor {
    fn drop(&mut self) {
        if !self.is_persistent
            && let Some(session_id) = self.session_id.take()
        {
            let pid = self.alloc_promise();
            unsafe {
                (self.vtable().close_session)(
                    self.cdm,
                    pid,
                    session_id.as_ptr().cast(),
                    session_id.len() as u32,
                );
            }
        }
        if !self.cdm.is_null() {
            unsafe {
                (self.vtable().destroy)(self.cdm);
            }
            self.cdm = ptr::null_mut();
        }
    }
}
