use std::ptr;

const FFMPEG_INPUT_PADDING: usize = 64;

#[repr(C)]
struct CdmBufferVtable {
    destroy: unsafe extern "C" fn(*mut CdmHostBuffer),
    capacity: unsafe extern "C" fn(*const CdmHostBuffer) -> u32,
    data: unsafe extern "C" fn(*mut CdmHostBuffer) -> *mut u8,
    set_size: unsafe extern "C" fn(*mut CdmHostBuffer, u32),
    size: unsafe extern "C" fn(*const CdmHostBuffer) -> u32,
    dtor_complete: unsafe extern "C" fn(*mut CdmHostBuffer),
    #[cfg(not(target_os = "windows"))]
    dtor_deleting: unsafe extern "C" fn(*mut CdmHostBuffer),
}

/// Pure-Rust `cdm::Buffer` passed back to FFmpeg with zero copy on destruction.
#[repr(C)]
pub(crate) struct CdmHostBuffer {
    vtable: *const CdmBufferVtable,
    storage: Box<[u8]>,
    used_size: u32,
}

impl CdmHostBuffer {
    /// Allocates a CDM buffer with `capacity` usable bytes plus FFmpeg SIMD
    /// padding.
    #[tracing::instrument(level = "trace", skip_all)]
    pub(crate) fn new(capacity: u32) -> Box<Self> {
        let alloc_len = (capacity as usize).saturating_add(FFMPEG_INPUT_PADDING);
        Box::new(Self {
            vtable: &BUFFER_VTABLE,
            storage: vec![0u8; alloc_len].into_boxed_slice(),
            used_size: 0,
        })
    }

    /// Returns the usable payload capacity excluding trailing FFmpeg padding.
    #[tracing::instrument(level = "trace", skip_all)]
    pub(crate) fn capacity(&self) -> u32 {
        self.storage.len().saturating_sub(FFMPEG_INPUT_PADDING) as u32
    }

    /// Returns the populated payload length in bytes.
    #[tracing::instrument(level = "trace", skip_all)]
    pub(crate) fn size(&self) -> u32 { self.used_size }

    /// Sets the populated payload length clamped to usable capacity.
    #[cfg(test)]
    #[tracing::instrument(level = "trace", skip_all)]
    pub(crate) fn set_size(&mut self, size: u32) { self.used_size = size.min(self.capacity()); }

    /// Returns a mutable pointer to the backing payload bytes.
    #[tracing::instrument(level = "trace", skip_all)]
    pub(crate) fn data_mut_ptr(&mut self) -> *mut u8 { self.storage.as_mut_ptr() }

    /// Returns the full backing allocation including trailing padding bytes.
    #[cfg(test)]
    #[tracing::instrument(level = "trace", skip_all)]
    pub(crate) fn raw_storage(&self) -> &[u8] { &self.storage }
}

unsafe extern "C" fn buffer_destroy(this: *mut CdmHostBuffer) {
    if !this.is_null() {
        unsafe {
            drop(Box::from_raw(this));
        }
    }
}

unsafe extern "C" fn buffer_capacity(this: *const CdmHostBuffer) -> u32 {
    unsafe { (*this).capacity() }
}

unsafe extern "C" fn buffer_data(this: *mut CdmHostBuffer) -> *mut u8 {
    unsafe { (*this).storage.as_mut_ptr() }
}

unsafe extern "C" fn buffer_set_size(this: *mut CdmHostBuffer, size: u32) {
    unsafe {
        let cap = (*this).capacity();
        (*this).used_size = size.min(cap);
    }
}

unsafe extern "C" fn buffer_size(this: *const CdmHostBuffer) -> u32 { unsafe { (*this).used_size } }

unsafe extern "C" fn buffer_dtor(_this: *mut CdmHostBuffer) {}

static BUFFER_VTABLE: CdmBufferVtable = CdmBufferVtable {
    destroy: buffer_destroy,
    capacity: buffer_capacity,
    data: buffer_data,
    set_size: buffer_set_size,
    size: buffer_size,
    dtor_complete: buffer_dtor,
    #[cfg(not(target_os = "windows"))]
    dtor_deleting: buffer_dtor,
};

#[repr(C)]
struct DecryptedBlockVtable {
    set_decrypted_buffer: unsafe extern "C" fn(*mut CdmDecryptedBlock, *mut CdmHostBuffer),
    decrypted_buffer: unsafe extern "C" fn(*mut CdmDecryptedBlock) -> *mut CdmHostBuffer,
    set_timestamp: unsafe extern "C" fn(*mut CdmDecryptedBlock, i64),
    timestamp: unsafe extern "C" fn(*const CdmDecryptedBlock) -> i64,
    dtor_complete: unsafe extern "C" fn(*mut CdmDecryptedBlock),
    #[cfg(not(target_os = "windows"))]
    dtor_deleting: unsafe extern "C" fn(*mut CdmDecryptedBlock),
}

/// Pure-Rust `cdm::DecryptedBlock` receiving ownership of a decrypted
/// [`CdmHostBuffer`].
#[repr(C)]
pub(crate) struct CdmDecryptedBlock {
    vtable: *const DecryptedBlockVtable,
    buffer: *mut CdmHostBuffer,
    timestamp: i64,
}

impl CdmDecryptedBlock {
    /// Creates an empty decrypted block ready for `cdm->Decrypt`.
    #[tracing::instrument(level = "trace", skip_all)]
    pub(crate) fn new() -> Self {
        Self {
            vtable: &DECRYPTED_BLOCK_VTABLE,
            buffer: ptr::null_mut(),
            timestamp: 0,
        }
    }

    /// Transfers ownership of the decrypted buffer out of this block.
    #[tracing::instrument(level = "trace", skip_all)]
    pub(crate) fn take_buffer(&mut self) -> Option<Box<CdmHostBuffer>> {
        if self.buffer.is_null() {
            return None;
        }
        let ptr = self.buffer;
        self.buffer = ptr::null_mut();
        Some(unsafe { Box::from_raw(ptr) })
    }
}

impl Drop for CdmDecryptedBlock {
    fn drop(&mut self) {
        if !self.buffer.is_null() {
            unsafe {
                drop(Box::from_raw(self.buffer));
            }
            self.buffer = ptr::null_mut();
        }
    }
}

unsafe extern "C" fn block_set_buffer(this: *mut CdmDecryptedBlock, buffer: *mut CdmHostBuffer) {
    unsafe {
        (*this).buffer = buffer;
    }
}

unsafe extern "C" fn block_get_buffer(this: *mut CdmDecryptedBlock) -> *mut CdmHostBuffer {
    unsafe { (*this).buffer }
}

unsafe extern "C" fn block_set_timestamp(this: *mut CdmDecryptedBlock, timestamp: i64) {
    unsafe {
        (*this).timestamp = timestamp;
    }
}

unsafe extern "C" fn block_get_timestamp(this: *const CdmDecryptedBlock) -> i64 {
    unsafe { (*this).timestamp }
}

unsafe extern "C" fn block_dtor(_this: *mut CdmDecryptedBlock) {}

static DECRYPTED_BLOCK_VTABLE: DecryptedBlockVtable = DecryptedBlockVtable {
    set_decrypted_buffer: block_set_buffer,
    decrypted_buffer: block_get_buffer,
    set_timestamp: block_set_timestamp,
    timestamp: block_get_timestamp,
    dtor_complete: block_dtor,
    #[cfg(not(target_os = "windows"))]
    dtor_deleting: block_dtor,
};
