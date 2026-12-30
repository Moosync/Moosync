use std::{
    collections::HashMap,
    ffi::{c_char, c_int, c_void},
    path::PathBuf,
    ptr, slice,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

use super::{
    abi::{CDM_KEY_STATUS_USABLE, CDM_VERSION_10, CDM_VERSION_11, CdmKeyInformation},
    buffer::CdmHostBuffer,
    file_io::{CdmFileIo, CdmFileIoClient},
};

/// C++ vtable layout for `cdm::Host_10` / `cdm::Host_11`.
#[repr(C)]
pub(crate) struct Host11Vtable {
    allocate: unsafe extern "C" fn(*mut CdmHost, u32) -> *mut CdmHostBuffer,
    set_timer: unsafe extern "C" fn(*mut CdmHost, i64, *mut c_void),
    get_current_wall_time: unsafe extern "C" fn(*mut CdmHost) -> f64,
    pub(crate) on_initialized: unsafe extern "C" fn(*mut CdmHost, bool),
    on_resolve_key_status_promise: unsafe extern "C" fn(*mut CdmHost, u32, u32),
    on_resolve_new_session_promise: unsafe extern "C" fn(*mut CdmHost, u32, *const c_char, u32),
    on_resolve_promise: unsafe extern "C" fn(*mut CdmHost, u32),
    on_reject_promise: unsafe extern "C" fn(*mut CdmHost, u32, u32, u32, *const c_char, u32),
    on_session_message:
        unsafe extern "C" fn(*mut CdmHost, *const c_char, u32, u32, *const c_char, u32),
    on_session_keys_change:
        unsafe extern "C" fn(*mut CdmHost, *const c_char, u32, bool, *const CdmKeyInformation, u32),
    on_expiration_change: unsafe extern "C" fn(*mut CdmHost, *const c_char, u32, f64),
    on_session_closed: unsafe extern "C" fn(*mut CdmHost, *const c_char, u32),
    send_platform_challenge:
        unsafe extern "C" fn(*mut CdmHost, *const c_char, u32, *const c_char, u32),
    enable_output_protection: unsafe extern "C" fn(*mut CdmHost, u32),
    pub(crate) query_output_protection_status: unsafe extern "C" fn(*mut CdmHost),
    on_deferred_initialization_done: unsafe extern "C" fn(*mut CdmHost, u32, u32),
    pub(crate) create_file_io:
        unsafe extern "C" fn(*mut CdmHost, *mut CdmFileIoClient) -> *mut CdmFileIo,
    request_storage_id: unsafe extern "C" fn(*mut CdmHost, u32),
    report_metrics: unsafe extern "C" fn(*mut CdmHost, u32, u64),
    dtor_complete: unsafe extern "C" fn(*mut CdmHost),
    #[cfg(not(target_os = "windows"))]
    dtor_deleting: unsafe extern "C" fn(*mut CdmHost),
}

/// Resolution result delivered by the CDM for a pending promise ID.
pub(crate) enum PromiseOutcome {
    Resolved,
    NewSession(Option<String>),
    Rejected(String),
}

/// Mutable callback state captured by [`CdmHost`] during synchronous CDM calls.
pub(crate) struct HostState {
    pub(crate) storage_dir: PathBuf,
    pub(crate) allow_persistent: bool,
    pub(crate) initialized: Option<bool>,
    pub(crate) promises: HashMap<u32, PromiseOutcome>,
    pub(crate) pending_messages: Vec<(u32, Vec<u8>)>,
    pub(crate) has_usable_key: bool,
    pub(crate) timers: Vec<(Instant, usize)>,
    pub(crate) pending_storage_id_version: Option<u32>,
}

/// Heap-pinned `cdm::Host_11` object passed to `CreateCdmInstance`.
#[repr(C)]
pub(crate) struct CdmHost {
    pub(crate) vtable: *const Host11Vtable,
    pub(crate) state: HostState,
}

impl CdmHost {
    /// Allocates a new CDM host instance with initial empty callback state.
    #[tracing::instrument(level = "trace", skip_all)]
    pub(crate) fn new(storage_dir: PathBuf, allow_persistent: bool) -> Box<Self> {
        Box::new(Self {
            vtable: &HOST_11_VTABLE,
            state: HostState {
                storage_dir,
                allow_persistent,
                initialized: None,
                promises: HashMap::new(),
                pending_messages: Vec::new(),
                has_usable_key: false,
                timers: Vec::new(),
                pending_storage_id_version: None,
            },
        })
    }
}

/// Host factory callback passed to `CreateCdmInstance` for host v10 and v11.
pub(crate) unsafe extern "C" fn get_cdm_host(
    host_version: c_int,
    user_data: *mut c_void,
) -> *mut c_void {
    if host_version == CDM_VERSION_11 || host_version == CDM_VERSION_10 {
        return user_data;
    }
    ptr::null_mut()
}

unsafe extern "C" fn host_allocate(_this: *mut CdmHost, capacity: u32) -> *mut CdmHostBuffer {
    Box::into_raw(CdmHostBuffer::new(capacity))
}

unsafe extern "C" fn host_set_timer(this: *mut CdmHost, delay_ms: i64, context: *mut c_void) {
    let delay = Duration::from_millis(delay_ms.max(0) as u64);
    unsafe {
        (*this)
            .state
            .timers
            .push((Instant::now() + delay, context as usize));
    }
}

unsafe extern "C" fn host_get_current_wall_time(_this: *mut CdmHost) -> f64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs_f64()
}

unsafe extern "C" fn host_on_initialized(this: *mut CdmHost, success: bool) {
    unsafe {
        (*this).state.initialized = Some(success);
    }
}

unsafe extern "C" fn host_on_resolve_key_status(this: *mut CdmHost, promise_id: u32, _status: u32) {
    unsafe {
        (*this)
            .state
            .promises
            .insert(promise_id, PromiseOutcome::Resolved);
    }
}

unsafe extern "C" fn host_on_resolve_new_session(
    this: *mut CdmHost,
    promise_id: u32,
    session_id: *const c_char,
    session_id_size: u32,
) {
    unsafe {
        let id = if session_id.is_null() || session_id_size == 0 {
            None
        } else {
            let bytes = slice::from_raw_parts(session_id.cast::<u8>(), session_id_size as usize);
            Some(String::from_utf8_lossy(bytes).into_owned())
        };
        (*this)
            .state
            .promises
            .insert(promise_id, PromiseOutcome::NewSession(id));
    }
}

unsafe extern "C" fn host_on_resolve_promise(this: *mut CdmHost, promise_id: u32) {
    unsafe {
        (*this)
            .state
            .promises
            .insert(promise_id, PromiseOutcome::Resolved);
    }
}

unsafe extern "C" fn host_on_reject_promise(
    this: *mut CdmHost,
    promise_id: u32,
    exception: u32,
    system_code: u32,
    msg: *const c_char,
    msg_size: u32,
) {
    unsafe {
        let text = if msg.is_null() || msg_size == 0 {
            format!("CDM exception={exception}, system_code={system_code}")
        } else {
            let bytes = slice::from_raw_parts(msg.cast::<u8>(), msg_size as usize);
            format!(
                "CDM exception={exception}, system_code={system_code}: {}",
                String::from_utf8_lossy(bytes)
            )
        };
        (*this)
            .state
            .promises
            .insert(promise_id, PromiseOutcome::Rejected(text));
    }
}

unsafe extern "C" fn host_on_session_message(
    this: *mut CdmHost,
    _session_id: *const c_char,
    _session_id_size: u32,
    message_type: u32,
    message: *const c_char,
    message_size: u32,
) {
    unsafe {
        if !message.is_null() && message_size > 0 {
            let bytes = slice::from_raw_parts(message.cast::<u8>(), message_size as usize);
            (*this)
                .state
                .pending_messages
                .push((message_type, bytes.to_vec()));
        }
    }
}

unsafe extern "C" fn host_on_session_keys_change(
    this: *mut CdmHost,
    _session_id: *const c_char,
    _session_id_size: u32,
    has_additional_usable_key: bool,
    keys_info: *const CdmKeyInformation,
    keys_info_count: u32,
) {
    unsafe {
        let mut usable = has_additional_usable_key;
        if !usable && !keys_info.is_null() && keys_info_count > 0 {
            let keys = slice::from_raw_parts(keys_info, keys_info_count as usize);
            usable = keys.iter().any(|k| k.status == CDM_KEY_STATUS_USABLE);
        }
        (*this).state.has_usable_key |= usable;
    }
}

unsafe extern "C" fn host_on_expiration_change(
    _this: *mut CdmHost,
    _session_id: *const c_char,
    _session_id_size: u32,
    _new_expiry_time: f64,
) {
}

unsafe extern "C" fn host_on_session_closed(
    _this: *mut CdmHost,
    _session_id: *const c_char,
    _session_id_size: u32,
) {
}

unsafe extern "C" fn host_send_platform_challenge(
    _this: *mut CdmHost,
    _service_id: *const c_char,
    _service_id_size: u32,
    _challenge: *const c_char,
    _challenge_size: u32,
) {
}

unsafe extern "C" fn host_enable_output_protection(_this: *mut CdmHost, _mask: u32) {}

unsafe extern "C" fn host_query_output_protection_status(_this: *mut CdmHost) {}

unsafe extern "C" fn host_on_deferred_init_done(
    _this: *mut CdmHost,
    _stream_type: u32,
    _status: u32,
) {
}

unsafe extern "C" fn host_create_file_io(
    this: *mut CdmHost,
    client: *mut CdmFileIoClient,
) -> *mut CdmFileIo {
    if !unsafe { (*this).state.allow_persistent } {
        return ptr::null_mut();
    }
    let storage_dir = unsafe { (*this).state.storage_dir.clone() };
    CdmFileIo::into_raw(client, storage_dir)
}

unsafe extern "C" fn host_request_storage_id(this: *mut CdmHost, version: u32) {
    unsafe {
        (*this).state.pending_storage_id_version = Some(version);
    }
}

unsafe extern "C" fn host_report_metrics(_this: *mut CdmHost, _metric_name: u32, _value: u64) {}

unsafe extern "C" fn host_dtor(_this: *mut CdmHost) {}

static HOST_11_VTABLE: Host11Vtable = Host11Vtable {
    allocate: host_allocate,
    set_timer: host_set_timer,
    get_current_wall_time: host_get_current_wall_time,
    on_initialized: host_on_initialized,
    on_resolve_key_status_promise: host_on_resolve_key_status,
    on_resolve_new_session_promise: host_on_resolve_new_session,
    on_resolve_promise: host_on_resolve_promise,
    on_reject_promise: host_on_reject_promise,
    on_session_message: host_on_session_message,
    on_session_keys_change: host_on_session_keys_change,
    on_expiration_change: host_on_expiration_change,
    on_session_closed: host_on_session_closed,
    send_platform_challenge: host_send_platform_challenge,
    enable_output_protection: host_enable_output_protection,
    query_output_protection_status: host_query_output_protection_status,
    on_deferred_initialization_done: host_on_deferred_init_done,
    create_file_io: host_create_file_io,
    request_storage_id: host_request_storage_id,
    report_metrics: host_report_metrics,
    dtor_complete: host_dtor,
    #[cfg(not(target_os = "windows"))]
    dtor_deleting: host_dtor,
};
