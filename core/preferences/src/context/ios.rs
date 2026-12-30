use ios_bridge::keychain;

use super::Keyring;

/// Keeps the secret in the iOS Keychain. The `keyring` crate's default store
/// does not cover iOS.
pub struct IosKeyringContext;

#[tracing::instrument(level = "debug", skip_all)]
fn to_keyring_error(status: i32) -> keyring::Error {
    keyring::Error::PlatformFailure(format!("Keychain returned OSStatus {status}").into())
}

impl Keyring for IosKeyringContext {
    #[tracing::instrument(level = "debug", skip_all)]
    fn set_secret(&self, secret: &[u8]) -> Result<(), keyring::Error> {
        keychain::set_secret(secret).map_err(to_keyring_error)
    }

    #[tracing::instrument(level = "debug", skip_all)]
    fn get_secret(&self) -> Result<Vec<u8>, keyring::Error> {
        keychain::get_secret()
            .map_err(to_keyring_error)?
            .ok_or(keyring::Error::NoEntry)
    }
}
