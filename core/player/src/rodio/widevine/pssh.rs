use std::{ptr, slice};

use rsmpeg::{avcodec::AVCodecParametersRef, ffi};

use super::WidevineError;

/// Official ISO/IEC 23001-7 Widevine DRM system ID.
pub(crate) const WIDEVINE_SYSTEM_ID: [u8; 16] = [
    0xed, 0xef, 0x8b, 0xa9, 0x79, 0xd6, 0x4a, 0xce, 0xa3, 0xc8, 0x27, 0xdc, 0xd5, 0x1d, 0x21, 0xed,
];

struct InitInfoGuard(*mut ffi::AVEncryptionInitInfo);

impl Drop for InitInfoGuard {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe {
                ffi::av_encryption_init_info_free(self.0);
            }
        }
    }
}

/// Validates that `bytes` starts with a well-formed ISO BMFF `pssh` box header.
#[tracing::instrument(level = "trace", skip_all)]
pub(crate) fn is_valid_pssh_box(bytes: &[u8]) -> bool {
    if bytes.len() < 12 || &bytes[4..8] != b"pssh" {
        return false;
    }
    let declared_size = u32::from_be_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]) as usize;
    declared_size >= 12 && declared_size <= bytes.len()
}

/// Serializes parsed `AVEncryptionInitInfo` fields into a standard ISO BMFF
/// `pssh` box.
#[tracing::instrument(level = "debug", skip_all)]
pub(crate) fn build_pssh_box(system_id: &[u8; 16], key_ids: &[[u8; 16]], data: &[u8]) -> Vec<u8> {
    let version: u8 = if key_ids.is_empty() { 0 } else { 1 };
    let kids_len = if version == 1 {
        4 + key_ids.len() * 16
    } else {
        0
    };
    let total_size = 4 + 4 + 4 + 16 + kids_len + 4 + data.len();
    let mut out = Vec::with_capacity(total_size);
    out.extend_from_slice(&(total_size as u32).to_be_bytes());
    out.extend_from_slice(b"pssh");
    out.push(version);
    out.extend_from_slice(&[0, 0, 0]);
    out.extend_from_slice(system_id);
    if version == 1 {
        out.extend_from_slice(&(key_ids.len() as u32).to_be_bytes());
        for kid in key_ids {
            out.extend_from_slice(kid);
        }
    }
    out.extend_from_slice(&(data.len() as u32).to_be_bytes());
    out.extend_from_slice(data);
    out
}

#[tracing::instrument(level = "trace", skip_all)]
fn extract_init_key_ids(info: &ffi::AVEncryptionInitInfo) -> Vec<[u8; 16]> {
    if info.key_id_size != 16 || info.key_ids.is_null() {
        return Vec::new();
    }
    let mut key_ids = Vec::with_capacity(info.num_key_ids as usize);
    for idx in 0..info.num_key_ids as usize {
        let kid_ptr = unsafe { *info.key_ids.add(idx) };
        if !kid_ptr.is_null() {
            let mut kid = [0u8; 16];
            unsafe {
                ptr::copy_nonoverlapping(kid_ptr, kid.as_mut_ptr(), 16);
            }
            key_ids.push(kid);
        }
    }
    key_ids
}

/// Extracts and re-boxes the first Widevine `AV_PKT_DATA_ENCRYPTION_INIT_INFO`
/// entry from `codecpar`.
#[tracing::instrument(level = "debug", skip_all)]
pub(crate) fn extract_pssh_from_codecpar(codecpar: &AVCodecParametersRef<'_>) -> Option<Vec<u8>> {
    let raw_ptr = codecpar.as_ptr();
    let side_data = unsafe {
        ffi::av_packet_side_data_get(
            (*raw_ptr).coded_side_data,
            (*raw_ptr).nb_coded_side_data,
            ffi::AV_PKT_DATA_ENCRYPTION_INIT_INFO,
        )
    };
    if side_data.is_null() {
        return None;
    }

    let head =
        unsafe { ffi::av_encryption_init_info_get_side_data((*side_data).data, (*side_data).size) };
    if head.is_null() {
        return None;
    }
    let _guard = InitInfoGuard(head);

    let mut cursor = head;
    while !cursor.is_null() {
        let info = unsafe { &*cursor };
        let sys_id_matches = info.system_id_size == 16
            && !info.system_id.is_null()
            && unsafe { slice::from_raw_parts(info.system_id, 16) } == WIDEVINE_SYSTEM_ID;
        if sys_id_matches {
            let key_ids = extract_init_key_ids(info);
            let data = if info.data_size > 0 && !info.data.is_null() {
                unsafe { slice::from_raw_parts(info.data, info.data_size as usize) }
            } else {
                &[]
            };
            return Some(build_pssh_box(&WIDEVINE_SYSTEM_ID, &key_ids, data));
        }
        cursor = info.next;
    }
    None
}

/// Resolves the ISO BMFF Widevine PSSH box from extension config or container
/// `codecpar`.
#[tracing::instrument(level = "debug", skip_all)]
pub(crate) fn resolve_pssh(
    config_pssh: Option<&[u8]>,
    codecpar: &AVCodecParametersRef<'_>,
) -> Result<Vec<u8>, WidevineError> {
    if let Some(provided) = config_pssh {
        if !is_valid_pssh_box(provided) {
            return Err(WidevineError::InvalidPssh(
                "Extension-supplied pssh must be a valid ISO BMFF pssh box".to_string(),
            ));
        }
        return Ok(provided.to_vec());
    }
    extract_pssh_from_codecpar(codecpar).ok_or_else(|| {
        WidevineError::InvalidPssh("No Widevine PSSH found in config or media container".into())
    })
}
