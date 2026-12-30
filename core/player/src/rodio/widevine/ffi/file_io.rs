use std::{
    ffi::{c_char, c_void},
    fs,
    io::ErrorKind,
    path::PathBuf,
    process, ptr, slice, str,
};

use tracing::{error, warn};

use super::abi::{CDM_FILE_IO_ERROR, CDM_FILE_IO_SUCCESS};

#[repr(C)]
struct FileIoClientVtable {
    on_open_complete: unsafe extern "C" fn(*mut c_void, u32),
    on_read_complete: unsafe extern "C" fn(*mut c_void, u32, *const u8, u32),
    on_write_complete: unsafe extern "C" fn(*mut c_void, u32),
}

/// Opaque CDM-owned `cdm::FileIOClient` callback target.
#[repr(C)]
pub(crate) struct CdmFileIoClient {
    vtable: *const FileIoClientVtable,
}

/// C++ vtable layout for `cdm::FileIO`.
#[repr(C)]
pub(crate) struct FileIoVtable {
    open: unsafe extern "C" fn(*mut CdmFileIo, *const c_char, u32),
    read: unsafe extern "C" fn(*mut CdmFileIo),
    write: unsafe extern "C" fn(*mut CdmFileIo, *const u8, u32),
    pub(crate) close: unsafe extern "C" fn(*mut CdmFileIo),
    dtor_complete: unsafe extern "C" fn(*mut CdmFileIo),
    #[cfg(not(target_os = "windows"))]
    dtor_deleting: unsafe extern "C" fn(*mut CdmFileIo),
}

/// Atomic temp-file-backed `cdm::FileIO` implementation for persistent
/// licenses.
#[repr(C)]
pub(crate) struct CdmFileIo {
    pub(crate) vtable: *const FileIoVtable,
    client: *mut CdmFileIoClient,
    storage_dir: PathBuf,
    file_path: Option<PathBuf>,
}

impl CdmFileIo {
    /// Allocates a new heap-owned `CdmFileIo` bound to `storage_dir`.
    #[tracing::instrument(level = "trace", skip_all)]
    pub(crate) fn into_raw(client: *mut CdmFileIoClient, storage_dir: PathBuf) -> *mut Self {
        Box::into_raw(Box::new(Self {
            vtable: &FILE_IO_VTABLE,
            client,
            storage_dir,
            file_path: None,
        }))
    }
}

#[tracing::instrument(level = "trace", skip_all)]
fn is_valid_cdm_filename(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 256
        && !name.starts_with('_')
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
}

unsafe extern "C" fn file_io_open(this: *mut CdmFileIo, name: *const c_char, name_size: u32) {
    unsafe {
        let io = &mut *this;
        let client_vt = &*(*io.client).vtable;
        if name.is_null() {
            (client_vt.on_open_complete)(io.client.cast(), CDM_FILE_IO_ERROR);
            return;
        }
        let raw = slice::from_raw_parts(name.cast::<u8>(), name_size as usize);
        let file_name = match str::from_utf8(raw) {
            Ok(valid) => valid,
            Err(err) => {
                error!("Widevine FileIO open received non-UTF-8 filename: {err:?}");
                (client_vt.on_open_complete)(io.client.cast(), CDM_FILE_IO_ERROR);
                return;
            }
        };
        if !is_valid_cdm_filename(file_name) {
            warn!("Widevine FileIO rejected invalid filename '{file_name}'");
            (client_vt.on_open_complete)(io.client.cast(), CDM_FILE_IO_ERROR);
            return;
        }
        if let Err(err) = fs::create_dir_all(&io.storage_dir) {
            error!(
                "Widevine FileIO failed to create storage dir {:?}: {err:?}",
                io.storage_dir
            );
            (client_vt.on_open_complete)(io.client.cast(), CDM_FILE_IO_ERROR);
            return;
        }
        io.file_path = Some(io.storage_dir.join(file_name));
        (client_vt.on_open_complete)(io.client.cast(), CDM_FILE_IO_SUCCESS);
    }
}

unsafe extern "C" fn file_io_read(this: *mut CdmFileIo) {
    unsafe {
        let io = &mut *this;
        let client_vt = &*(*io.client).vtable;
        let Some(ref path) = io.file_path else {
            (client_vt.on_read_complete)(io.client.cast(), CDM_FILE_IO_ERROR, ptr::null(), 0);
            return;
        };
        if !path.exists() {
            (client_vt.on_read_complete)(io.client.cast(), CDM_FILE_IO_SUCCESS, ptr::null(), 0);
            return;
        }
        match fs::read(path) {
            Ok(data) => {
                let ptr = if data.is_empty() {
                    ptr::null()
                } else {
                    data.as_ptr()
                };
                (client_vt.on_read_complete)(
                    io.client.cast(),
                    CDM_FILE_IO_SUCCESS,
                    ptr,
                    data.len() as u32,
                );
            }
            Err(err) => {
                error!("Widevine FileIO read failed for {:?}: {err:?}", path);
                (client_vt.on_read_complete)(io.client.cast(), CDM_FILE_IO_ERROR, ptr::null(), 0);
            }
        }
    }
}

unsafe extern "C" fn file_io_write(this: *mut CdmFileIo, data: *const u8, data_size: u32) {
    unsafe {
        let io = &mut *this;
        let client_vt = &*(*io.client).vtable;
        let Some(ref path) = io.file_path else {
            (client_vt.on_write_complete)(io.client.cast(), CDM_FILE_IO_ERROR);
            return;
        };
        let bytes = if data.is_null() || data_size == 0 {
            &[]
        } else {
            slice::from_raw_parts(data, data_size as usize)
        };
        let tmp_name = format!(
            ".{}.{}.tmp",
            path.file_name().and_then(|n| n.to_str()).unwrap_or("cdm"),
            process::id()
        );
        let tmp_path = path.with_file_name(tmp_name);
        // instrument: ignore
        let write_ok = fs::write(&tmp_path, bytes).and_then(|()| fs::rename(&tmp_path, path));
        match write_ok {
            Ok(()) => (client_vt.on_write_complete)(io.client.cast(), CDM_FILE_IO_SUCCESS),
            Err(err) => {
                if let Err(rm_err) = fs::remove_file(&tmp_path)
                    && rm_err.kind() != ErrorKind::NotFound
                {
                    warn!(
                        "Failed to clean up Widevine temp file {:?}: {rm_err:?}",
                        tmp_path
                    );
                }
                error!("Widevine FileIO write failed for {:?}: {err:?}", path);
                (client_vt.on_write_complete)(io.client.cast(), CDM_FILE_IO_ERROR);
            }
        }
    }
}

unsafe extern "C" fn file_io_close(this: *mut CdmFileIo) {
    if !this.is_null() {
        unsafe {
            drop(Box::from_raw(this));
        }
    }
}

unsafe extern "C" fn file_io_dtor(_this: *mut CdmFileIo) {}

static FILE_IO_VTABLE: FileIoVtable = FileIoVtable {
    open: file_io_open,
    read: file_io_read,
    write: file_io_write,
    close: file_io_close,
    dtor_complete: file_io_dtor,
    #[cfg(not(target_os = "windows"))]
    dtor_deleting: file_io_dtor,
};
