const ERR_SEC_ITEM_NOT_FOUND: i32 = -25300;
const MAX_SECRET_SIZE: usize = 256;

unsafe extern "C" {
    fn moosync_ios_keychain_set(bytes: *const u8, length: usize) -> i32;
    fn moosync_ios_keychain_get(buffer: *mut u8, capacity: usize, length: *mut usize) -> i32;
}

/// Stores the app's secret in the Keychain. Fails with an `OSStatus`.
#[tracing::instrument(level = "debug", skip_all)]
pub fn set_secret(secret: &[u8]) -> Result<(), i32> {
    match unsafe { moosync_ios_keychain_set(secret.as_ptr(), secret.len()) } {
        0 => Ok(()),
        status => Err(status),
    }
}

/// Reads the app's secret, or `None` when there is none yet. Fails with an
/// `OSStatus`.
#[tracing::instrument(level = "debug", skip_all)]
pub fn get_secret() -> Result<Option<Vec<u8>>, i32> {
    let mut buffer = vec![0u8; MAX_SECRET_SIZE];
    let mut length = 0;
    let status =
        unsafe { moosync_ios_keychain_get(buffer.as_mut_ptr(), buffer.len(), &mut length) };
    match status {
        0 => {
            buffer.truncate(length);
            Ok(Some(buffer))
        }
        ERR_SEC_ITEM_NOT_FOUND => Ok(None),
        status => Err(status),
    }
}
