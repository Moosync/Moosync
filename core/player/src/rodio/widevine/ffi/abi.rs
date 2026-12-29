use std::ffi::{c_char, c_int, c_void};

use super::buffer::CdmDecryptedBlock;

pub(crate) const WIDEVINE_KEY_SYSTEM: &str = "com.widevine.alpha";
pub(crate) const CDM_VERSION_11: c_int = 11;
pub(crate) const CDM_VERSION_10: c_int = 10;

pub(crate) const CDM_STATUS_SUCCESS: u32 = 0;
pub(crate) const CDM_STATUS_NO_KEY: u32 = 2;
pub(crate) const CDM_INIT_DATA_CENC: u32 = 0;
pub(crate) const CDM_SESSION_TEMPORARY: u32 = 0;
pub(crate) const CDM_SESSION_PERSISTENT_LICENSE: u32 = 1;
pub(crate) const CDM_KEY_STATUS_USABLE: u32 = 0;
pub(crate) const CDM_FILE_IO_SUCCESS: u32 = 0;
pub(crate) const CDM_FILE_IO_ERROR: u32 = 2;

/// Entry point exported by the CDM library to initialize module-global state.
pub(crate) type InitializeCdmModuleFn = unsafe extern "C" fn();

/// Entry point exported by the CDM library to instantiate a CDM interface.
pub(crate) type CreateCdmInstanceFn = unsafe extern "C" fn(
    cdm_interface_version: c_int,
    key_system: *const c_char,
    key_system_size: u32,
    get_cdm_host_func: GetCdmHostFn,
    user_data: *mut c_void,
) -> *mut c_void;

/// Callback invoked by the CDM to obtain a versioned host interface pointer.
pub(crate) type GetCdmHostFn =
    unsafe extern "C" fn(host_interface_version: c_int, user_data: *mut c_void) -> *mut c_void;

/// Optional entry point returning the null-terminated CDM version string.
pub(crate) type GetCdmVersionFn = unsafe extern "C" fn() -> *const c_char;

/// CENC/CBCS encryption pattern matching `cdm::Pattern`.
#[repr(C)]
#[derive(Clone, Copy)]
pub(crate) struct CdmPattern {
    pub(crate) crypt_byte_block: u32,
    pub(crate) skip_byte_block: u32,
}

/// Clear/cipher byte run matching `cdm::SubsampleEntry`.
#[repr(C)]
#[derive(Clone, Copy)]
pub(crate) struct CdmSubsampleEntry {
    pub(crate) clear_bytes: u32,
    pub(crate) cipher_bytes: u32,
}

/// Encrypted packet descriptor matching Chromium `cdm::InputBuffer_2`.
#[repr(C)]
pub(crate) struct CdmInputBuffer2 {
    pub(crate) data: *const u8,
    pub(crate) data_size: u32,
    pub(crate) encryption_scheme: u32,
    pub(crate) key_id: *const u8,
    pub(crate) key_id_size: u32,
    pub(crate) _pad0: u32,
    pub(crate) iv: *const u8,
    pub(crate) iv_size: u32,
    pub(crate) _pad1: u32,
    pub(crate) subsamples: *const CdmSubsampleEntry,
    pub(crate) num_subsamples: u32,
    pub(crate) _pad2: u32,
    pub(crate) pattern: CdmPattern,
    pub(crate) timestamp: i64,
}

/// Key status entry matching `cdm::KeyInformation`.
#[repr(C)]
pub(crate) struct CdmKeyInformation {
    pub(crate) key_id: *const u8,
    pub(crate) key_id_size: u32,
    pub(crate) status: u32,
    pub(crate) system_code: u32,
}

/// C++ vtable layout for `cdm::ContentDecryptionModule_10` / `_11`.
#[repr(C)]
pub(crate) struct CdmVtable {
    pub(crate) initialize: unsafe extern "C" fn(*mut CdmRaw, bool, bool, bool),
    pub(crate) get_status_for_policy: unsafe extern "C" fn(*mut CdmRaw, u32, *const c_void),
    pub(crate) set_server_certificate: unsafe extern "C" fn(*mut CdmRaw, u32, *const u8, u32),
    pub(crate) create_session_and_generate_request:
        unsafe extern "C" fn(*mut CdmRaw, u32, u32, u32, *const u8, u32),
    pub(crate) load_session: unsafe extern "C" fn(*mut CdmRaw, u32, u32, *const c_char, u32),
    pub(crate) update_session:
        unsafe extern "C" fn(*mut CdmRaw, u32, *const c_char, u32, *const u8, u32),
    pub(crate) close_session: unsafe extern "C" fn(*mut CdmRaw, u32, *const c_char, u32),
    pub(crate) remove_session: unsafe extern "C" fn(*mut CdmRaw, u32, *const c_char, u32),
    pub(crate) timer_expired: unsafe extern "C" fn(*mut CdmRaw, *mut c_void),
    pub(crate) decrypt:
        unsafe extern "C" fn(*mut CdmRaw, *const CdmInputBuffer2, *mut CdmDecryptedBlock) -> u32,
    pub(crate) init_audio_decoder: unsafe extern "C" fn(*mut CdmRaw, *const c_void) -> u32,
    pub(crate) init_video_decoder: unsafe extern "C" fn(*mut CdmRaw, *const c_void) -> u32,
    pub(crate) deinit_decoder: unsafe extern "C" fn(*mut CdmRaw, u32),
    pub(crate) reset_decoder: unsafe extern "C" fn(*mut CdmRaw, u32),
    pub(crate) decrypt_and_decode_frame:
        unsafe extern "C" fn(*mut CdmRaw, *const CdmInputBuffer2, *mut c_void) -> u32,
    pub(crate) decrypt_and_decode_samples:
        unsafe extern "C" fn(*mut CdmRaw, *const CdmInputBuffer2, *mut c_void) -> u32,
    pub(crate) on_platform_challenge_response: unsafe extern "C" fn(*mut CdmRaw, *const c_void),
    pub(crate) on_query_output_protection_status: unsafe extern "C" fn(*mut CdmRaw, u32, u32, u32),
    pub(crate) on_storage_id: unsafe extern "C" fn(*mut CdmRaw, u32, *const u8, u32),
    pub(crate) destroy: unsafe extern "C" fn(*mut CdmRaw),
}

/// Raw CDM instance pointer starting with its C++ vtable pointer.
#[repr(C)]
pub(crate) struct CdmRaw {
    pub(crate) vtable: *const CdmVtable,
}
