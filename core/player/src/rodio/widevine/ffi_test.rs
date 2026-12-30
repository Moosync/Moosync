use std::{
    ffi::{c_char, c_int, c_void},
    mem::size_of,
    ptr,
    sync::Mutex,
};

use tempdir::TempDir;

use super::ffi::{
    CdmDecryptedBlock, CdmHost, CdmHostBuffer, CdmInputBuffer2, CdmKeyInformation, CdmPattern,
    CdmRaw, CdmSubsampleEntry, CdmVtable, DesktopWidevineDecryptor, GetCdmHostFn,
};

#[derive(Default)]
struct MockCdmState {
    initialized_args: Option<(bool, bool, bool)>,
    file_io_non_null: Option<bool>,
    query_output_protection_called: bool,
}

static TEST_LOCK: Mutex<()> = Mutex::new(());
static MOCK_STATE: Mutex<MockCdmState> = Mutex::new(MockCdmState {
    initialized_args: None,
    file_io_non_null: None,
    query_output_protection_called: false,
});

struct MockCdm {
    _raw: CdmRaw,
    host: *mut CdmHost,
}

#[tracing::instrument(level = "trace", skip_all)]
unsafe extern "C" fn mock_initialize(
    this: *mut CdmRaw,
    allow_distinctive_identifier: bool,
    allow_persistent_state: bool,
    use_hw_secure_codecs: bool,
) {
    let mock = unsafe { &*(this.cast::<MockCdm>()) };
    let host_vt = unsafe { &*(*mock.host).vtable };
    let file_io = unsafe { (host_vt.create_file_io)(mock.host, ptr::null_mut()) };
    let mut state = MOCK_STATE.lock().unwrap();
    state.initialized_args = Some((
        allow_distinctive_identifier,
        allow_persistent_state,
        use_hw_secure_codecs,
    ));
    state.file_io_non_null = Some(!file_io.is_null());
    if !file_io.is_null() {
        let io_vt = unsafe { &*(*file_io).vtable };
        unsafe { (io_vt.close)(file_io) };
    }
    unsafe { (host_vt.query_output_protection_status)(mock.host) };
    unsafe { (host_vt.on_initialized)(mock.host, true) };
}

unsafe extern "C" fn mock_get_status_for_policy(
    _this: *mut CdmRaw,
    _pid: u32,
    _policy: *const c_void,
) {
}

unsafe extern "C" fn mock_set_server_certificate(
    _this: *mut CdmRaw,
    _pid: u32,
    _cert: *const u8,
    _size: u32,
) {
}

unsafe extern "C" fn mock_create_session(
    _this: *mut CdmRaw,
    _pid: u32,
    _session_type: u32,
    _init_data_type: u32,
    _init_data: *const u8,
    _init_data_size: u32,
) {
}

unsafe extern "C" fn mock_load_session(
    _this: *mut CdmRaw,
    _pid: u32,
    _session_type: u32,
    _session_id: *const c_char,
    _session_id_size: u32,
) {
}

unsafe extern "C" fn mock_update_session(
    _this: *mut CdmRaw,
    _pid: u32,
    _session_id: *const c_char,
    _session_id_size: u32,
    _response: *const u8,
    _response_size: u32,
) {
}

unsafe extern "C" fn mock_session_op(
    _this: *mut CdmRaw,
    _pid: u32,
    _session_id: *const c_char,
    _session_id_size: u32,
) {
}

unsafe extern "C" fn mock_timer_expired(_this: *mut CdmRaw, _context: *mut c_void) {}

unsafe extern "C" fn mock_decrypt(
    _this: *mut CdmRaw,
    _input: *const CdmInputBuffer2,
    _output: *mut CdmDecryptedBlock,
) -> u32 {
    0
}

unsafe extern "C" fn mock_init_decoder(_this: *mut CdmRaw, _config: *const c_void) -> u32 { 0 }

unsafe extern "C" fn mock_decoder_op(_this: *mut CdmRaw, _decoder_type: u32) {}

unsafe extern "C" fn mock_decrypt_and_decode(
    _this: *mut CdmRaw,
    _input: *const CdmInputBuffer2,
    _output: *mut c_void,
) -> u32 {
    0
}

unsafe extern "C" fn mock_platform_challenge(_this: *mut CdmRaw, _response: *const c_void) {}

unsafe extern "C" fn mock_on_query_output_protection_status(
    _this: *mut CdmRaw,
    _result: u32,
    _link_mask: u32,
    _output_protection_mask: u32,
) {
    MOCK_STATE.lock().unwrap().query_output_protection_called = true;
}

unsafe extern "C" fn mock_on_storage_id(
    _this: *mut CdmRaw,
    _version: u32,
    _storage_id: *const u8,
    _storage_id_size: u32,
) {
}

unsafe extern "C" fn mock_destroy(this: *mut CdmRaw) {
    if !this.is_null() {
        unsafe {
            drop(Box::from_raw(this.cast::<MockCdm>()));
        }
    }
}

static MOCK_CDM_VTABLE: CdmVtable = CdmVtable {
    initialize: mock_initialize,
    get_status_for_policy: mock_get_status_for_policy,
    set_server_certificate: mock_set_server_certificate,
    create_session_and_generate_request: mock_create_session,
    load_session: mock_load_session,
    update_session: mock_update_session,
    close_session: mock_session_op,
    remove_session: mock_session_op,
    timer_expired: mock_timer_expired,
    decrypt: mock_decrypt,
    init_audio_decoder: mock_init_decoder,
    init_video_decoder: mock_init_decoder,
    deinit_decoder: mock_decoder_op,
    reset_decoder: mock_decoder_op,
    decrypt_and_decode_frame: mock_decrypt_and_decode,
    decrypt_and_decode_samples: mock_decrypt_and_decode,
    on_platform_challenge_response: mock_platform_challenge,
    on_query_output_protection_status: mock_on_query_output_protection_status,
    on_storage_id: mock_on_storage_id,
    destroy: mock_destroy,
};

unsafe extern "C" fn mock_create_cdm_instance(
    cdm_interface_version: c_int,
    _key_system: *const c_char,
    _key_system_size: u32,
    get_cdm_host_func: GetCdmHostFn,
    user_data: *mut c_void,
) -> *mut c_void {
    let host = unsafe { get_cdm_host_func(cdm_interface_version, user_data) }.cast::<CdmHost>();
    let mock = Box::new(MockCdm {
        _raw: CdmRaw {
            vtable: &MOCK_CDM_VTABLE,
        },
        host,
    });
    Box::into_raw(mock).cast()
}

#[test]
#[tracing::instrument(level = "debug", skip_all)]
fn test_cdm_streaming_mode_disables_distinctive_id_and_file_io() {
    let _guard = TEST_LOCK.lock().unwrap();
    let temp_dir = TempDir::new("wv_streaming_test").unwrap();
    *MOCK_STATE.lock().unwrap() = MockCdmState::default();

    let decryptor = DesktopWidevineDecryptor::create_with(
        None,
        temp_dir.path().to_path_buf(),
        false,
        mock_create_cdm_instance,
    )
    .unwrap();
    let state = MOCK_STATE.lock().unwrap();
    let initialized_args = state.initialized_args;
    let file_io_non_null = state.file_io_non_null;
    let query_output_protection_called = state.query_output_protection_called;
    drop(state);
    drop(decryptor);

    assert_eq!(initialized_args, Some((false, false, false)));
    assert_eq!(file_io_non_null, Some(false));
    assert!(!query_output_protection_called);
}

#[test]
#[tracing::instrument(level = "debug", skip_all)]
fn test_cdm_persistent_mode_enables_file_io_without_distinctive_id() {
    let _guard = TEST_LOCK.lock().unwrap();
    let temp_dir = TempDir::new("wv_persistent_test").unwrap();
    *MOCK_STATE.lock().unwrap() = MockCdmState::default();

    let decryptor = DesktopWidevineDecryptor::create_with(
        None,
        temp_dir.path().to_path_buf(),
        true,
        mock_create_cdm_instance,
    )
    .unwrap();
    let state = MOCK_STATE.lock().unwrap();
    let initialized_args = state.initialized_args;
    let file_io_non_null = state.file_io_non_null;
    let query_output_protection_called = state.query_output_protection_called;
    drop(state);
    drop(decryptor);

    assert_eq!(initialized_args, Some((false, true, false)));
    assert_eq!(file_io_non_null, Some(true));
    assert!(!query_output_protection_called);
}

#[test]
#[tracing::instrument(level = "debug", skip_all)]
fn test_cdm_struct_sizes_match_chromium_abi() {
    assert_eq!(size_of::<CdmPattern>(), 8);
    assert_eq!(size_of::<CdmSubsampleEntry>(), 8);
    if size_of::<usize>() == 8 {
        assert_eq!(size_of::<CdmInputBuffer2>(), 80);
        assert_eq!(size_of::<CdmKeyInformation>(), 24);
    } else {
        assert_eq!(size_of::<CdmInputBuffer2>(), 64);
        assert_eq!(size_of::<CdmKeyInformation>(), 16);
    }
}

#[test]
#[tracing::instrument(level = "debug", skip_all)]
fn test_host_buffer_and_decrypted_block_roundtrip() {
    let mut buffer = CdmHostBuffer::new(16);
    unsafe {
        ptr::copy_nonoverlapping(b"hello".as_ptr(), buffer.data_mut_ptr(), 5);
    }
    let mut block = CdmDecryptedBlock::new();
    let ptr = Box::into_raw(buffer);
    unsafe {
        (*ptr).data_mut_ptr();
    }
    let mut restored = unsafe { Box::from_raw(ptr) };
    restored.data_mut_ptr();

    assert_eq!(restored.capacity(), 16);
    assert_eq!(restored.raw_storage().len(), 16 + 64);
    assert!(restored.raw_storage()[16..].iter().all(|&byte| byte == 0));
    assert_eq!(restored.size(), 0);
    assert!(block.take_buffer().is_none());
}
