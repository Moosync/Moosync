use std::{
    collections::HashMap,
    fmt::{self, Debug, Formatter},
    fs::{self, File},
    io::{Read, Write},
    path::PathBuf,
    sync::{Arc, Mutex, RwLock},
};

use chacha20poly1305::{
    ChaCha20Poly1305, Key, KeyInit, Nonce,
    aead::{Aead, Generate},
};
use preferences_proto::moosync::types::{PreferenceItem, PreferenceValue, preference_value};
use prost::Message;
use types::{
    plugin::{Plugin, PluginContext},
    subscription::SubscriberList,
};
#[cfg(not(any(target_os = "android", target_os = "ios")))]
use whoami;

#[cfg(target_os = "android")]
use crate::context::AndroidKeyringContext;
#[cfg(target_os = "ios")]
use crate::context::IosKeyringContext;
#[cfg(not(any(target_os = "android", target_os = "ios")))]
use crate::context::KeyringContext;
use crate::{context::Keyring, error::PreferencesError};

pub struct PreferenceConfig {
    pub config_file: Mutex<PathBuf>,
    pub secret: Mutex<Key>,
    pub memcache: RwLock<HashMap<String, PreferenceItem>>,
    pub on_preference_changed: SubscriberList<String>,
}

impl fmt::Debug for PreferenceConfig {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        f.debug_struct("PreferenceConfig")
            .field("config_file", &self.config_file)
            .field("secret", &self.secret)
            .field("memcache", &self.memcache)
            .finish()
    }
}

#[plugin_macro::generate]
impl PreferenceConfig {
    #[tracing::instrument(level = "debug", skip_all)]
    pub fn new(
        data_dir: PathBuf,
        #[cfg(target_os = "android")] android_context: types::android::AndroidJNIContext,
    ) -> Result<Self, PreferencesError> {
        #[cfg(not(any(target_os = "android", target_os = "ios")))]
        let context: Box<dyn Keyring> = {
            let username = whoami::username().unwrap_or_else(|_| "moosync_user".to_string());
            Box::new(KeyringContext::new("moosync", &username).map_err(PreferencesError::Keyring)?)
        };
        #[cfg(target_os = "ios")]
        let context: Box<dyn Keyring> = Box::new(IosKeyringContext);
        #[cfg(target_os = "android")]
        let context: Box<dyn Keyring> = Box::new(AndroidKeyringContext::new(android_context));

        Self::new_with_context(data_dir, context)
    }

    #[tracing::instrument(level = "debug", skip_all)]
    pub fn new_with_context(
        data_dir: PathBuf,
        context: Box<dyn Keyring>,
    ) -> Result<Self, PreferencesError> {
        let config_file_path = data_dir.join("preferences.bin");

        if !data_dir.exists() {
            fs::create_dir_all(&data_dir).map_err(PreferencesError::Io)?;
        }

        let secret = match context.get_secret() {
            Ok(password) => {
                tracing::debug!("Got keystore password");
                Key::try_from(&password[0..32]).unwrap()
            }
            Err(e) => {
                tracing::warn!(
                    "Error getting keystore password: {:?} (May happen if the app is run for the first time)",
                    e
                );
                let key = Key::generate();
                context
                    .set_secret(key.as_slice())
                    .map_err(PreferencesError::Keyring)?;

                match context.get_secret() {
                    Ok(_) => {}
                    Err(_) => panic!("Failed to set secret key"),
                };
                key
            }
        };

        let mut map = HashMap::new();
        if config_file_path.exists() {
            let mut file = File::open(&config_file_path).map_err(PreferencesError::Io)?;
            let mut buf = Vec::new();
            file.read_to_end(&mut buf).map_err(PreferencesError::Io)?;
            let mut slice = &buf[..];
            while !slice.is_empty() {
                match PreferenceItem::decode_length_delimited(&mut slice) {
                    Ok(item) => {
                        map.insert(item.id.clone(), item);
                    }
                    Err(e) => {
                        tracing::warn!("Failed to decode preference item: {:?}", e);
                        break;
                    }
                }
            }
        } else {
            let mut file = File::create(&config_file_path).map_err(PreferencesError::Io)?;
            file.write_all(b"").map_err(PreferencesError::Io)?;
        }

        Ok(PreferenceConfig {
            config_file: Mutex::new(config_file_path),
            secret: Mutex::new(secret),
            memcache: RwLock::new(map),
            on_preference_changed: SubscriberList::new(),
        })
    }

    /// Encrypts plaintext using the keyring-backed key and returns the nonce
    /// alongside ciphertext.
    #[tracing::instrument(level = "debug", skip_all)]
    fn encrypt_with_nonce(&self, plaintext: &[u8]) -> Result<(Nonce, Vec<u8>), PreferencesError> {
        let secret = self.secret.lock().unwrap();
        let cipher = ChaCha20Poly1305::new(&secret);
        let nonce = Nonce::generate();
        let encrypted = cipher
            .encrypt(&nonce, plaintext)
            .map_err(PreferencesError::Encryption)?;
        Ok((nonce, encrypted))
    }

    /// Decrypts ciphertext using the keyring-backed key and the provided nonce.
    #[tracing::instrument(level = "debug", skip_all)]
    fn decrypt_with_nonce(
        &self,
        nonce: &Nonce,
        ciphertext: &[u8],
    ) -> Result<Vec<u8>, PreferencesError> {
        let secret = self.secret.lock().unwrap();
        let cipher = ChaCha20Poly1305::new(&secret);
        cipher
            .decrypt(nonce, ciphertext)
            .map_err(PreferencesError::Decryption)
    }

    /// Encrypts arbitrary bytes with a random 12-byte nonce prefix (`[nonce ||
    /// ciphertext]`).
    #[tracing::instrument(level = "debug", skip_all)]
    pub fn encrypt_bytes(&self, plaintext: &[u8]) -> Result<Vec<u8>, PreferencesError> {
        let (nonce, ciphertext) = self.encrypt_with_nonce(plaintext)?;
        let mut out = Vec::with_capacity(nonce.len() + ciphertext.len());
        out.extend_from_slice(nonce.as_slice());
        out.extend_from_slice(&ciphertext);
        Ok(out)
    }

    /// Decrypts bytes produced by [`PreferenceConfig::encrypt_bytes`].
    #[tracing::instrument(level = "debug", skip_all)]
    pub fn decrypt_bytes(&self, payload: &[u8]) -> Result<Vec<u8>, PreferencesError> {
        if payload.len() < 12 {
            return Err(PreferencesError::InvalidEncryptedPayload);
        }
        let (nonce_bytes, ciphertext) = payload.split_at(12);
        let nonce =
            Nonce::try_from(nonce_bytes).map_err(|_| PreferencesError::InvalidEncryptedPayload)?;
        self.decrypt_with_nonce(&nonce, ciphertext)
    }

    #[tracing::instrument(level = "debug", skip_all)]
    pub fn get_secure<T>(&self, key: String) -> Result<T, PreferencesError>
    where
        T: Message + Default,
    {
        let item = self
            .get(&key)
            .ok_or_else(|| PreferencesError::KeyNotFound(key.clone()))?;
        let data = match item.value.and_then(|v| v.value) {
            Some(preference_value::Value::StringValue(s)) => s,
            _ => return Err(PreferencesError::KeyNotFound(key)),
        };

        if !data.contains(':') {
            let bytes = hex::decode(&data).map_err(PreferencesError::HexDecode)?;
            return Ok(T::decode(&bytes[..])?);
        }

        let mut split = data.split(':');
        let nonce_str = split
            .next()
            .ok_or_else(|| PreferencesError::KeyNotFound(key.clone()))?;
        let nonce_bytes = hex::decode(nonce_str).map_err(PreferencesError::HexDecode)?;
        if nonce_bytes.len() < 12 {
            return Err(PreferencesError::InvalidEncryptedPayload);
        }
        let nonce = Nonce::try_from(&nonce_bytes[0..12])
            .map_err(|_| PreferencesError::InvalidEncryptedPayload)?;
        let ciphertext_str = split
            .next()
            .ok_or_else(|| PreferencesError::KeyNotFound(key))?;
        let ciphertext = hex::decode(ciphertext_str).map_err(PreferencesError::HexDecode)?;
        let decrypted = self.decrypt_with_nonce(&nonce, ciphertext.as_slice())?;

        Ok(T::decode(&decrypted[..])?)
    }

    #[tracing::instrument(level = "debug", skip_all)]
    pub fn set_secure<T>(&self, key: String, value: Option<T>) -> Result<(), PreferencesError>
    where
        T: Message + Clone + Debug,
    {
        if value.is_none() {
            let mut prefs = self.memcache.write().unwrap();
            prefs.remove(&key);
            drop(prefs);
            self.persist()?;
            self.on_preference_changed.emit(key.clone());
            return Ok(());
        }

        let serialized = value.unwrap().encode_to_vec();
        let (nonce, encrypted) = self.encrypt_with_nonce(serialized.as_slice())?;

        let parsed = format!("{}:{}", hex::encode(nonce), hex::encode(encrypted));
        let item = PreferenceItem {
            id: key.clone(),
            value: Some(PreferenceValue {
                value: Some(preference_value::Value::StringValue(parsed)),
            }),
            ..Default::default()
        };
        self.save(item)?;
        Ok(())
    }
}

/// A preference value as it travels between devices. Secure values carry the
/// decrypted protobuf payload so the receiving device can re-encrypt it with
/// its own keyring secret.
#[derive(Debug, Clone, PartialEq)]
pub struct SyncPreferenceValue {
    pub secure: bool,
    pub bytes: Vec<u8>,
}

impl PreferenceConfig {
    #[tracing::instrument(level = "debug", skip_all)]
    pub fn keys(&self) -> Vec<String> { self.memcache.read().unwrap().keys().cloned().collect() }

    #[tracing::instrument(level = "trace", skip_all)]
    fn decrypt_secure_string(&self, data: &str) -> Option<Vec<u8>> {
        let (nonce_hex, ciphertext_hex) = data.split_once(':')?;
        let nonce_bytes = hex::decode(nonce_hex).ok()?;
        if nonce_bytes.len() != 12 {
            return None;
        }
        let nonce = Nonce::try_from(&nonce_bytes[..]).ok()?;
        let ciphertext = hex::decode(ciphertext_hex).ok()?;
        let secret = self.secret.lock().unwrap();
        let cipher = ChaCha20Poly1305::new(&secret);
        cipher.decrypt(&nonce, ciphertext.as_slice()).ok()
    }

    /// Reads a stored preference for syncing. Encrypted values are detected by
    /// successfully authenticating them with this device's secret, which
    /// cannot happen by accident for plain values.
    #[tracing::instrument(level = "debug", skip_all)]
    pub fn read_for_sync(&self, key: &str) -> Option<SyncPreferenceValue> {
        let item = self.get(key)?;
        let value = item.value?;
        if let Some(preference_value::Value::StringValue(data)) = &value.value
            && let Some(plain) = self.decrypt_secure_string(data)
        {
            return Some(SyncPreferenceValue {
                secure: true,
                bytes: plain,
            });
        }
        Some(SyncPreferenceValue {
            secure: false,
            bytes: value.encode_to_vec(),
        })
    }

    /// Stores a preference received from another device (or removes it when
    /// `value` is None). Secure values are encrypted with this device's secret.
    #[tracing::instrument(level = "debug", skip_all)]
    pub fn write_from_sync(
        &self,
        key: &str,
        value: Option<SyncPreferenceValue>,
    ) -> Result<(), PreferencesError> {
        let Some(value) = value else {
            return self.remove(&PreferenceItem {
                id: key.to_string(),
                ..Default::default()
            });
        };

        let stored = if value.secure {
            let secret = self.secret.lock().unwrap();
            let cipher = ChaCha20Poly1305::new(&secret);
            let nonce = Nonce::generate();
            let encrypted = cipher
                .encrypt(&nonce, value.bytes.as_slice())
                .map_err(PreferencesError::Encryption)?;
            PreferenceValue {
                value: Some(preference_value::Value::StringValue(format!(
                    "{}:{}",
                    hex::encode(nonce),
                    hex::encode(encrypted)
                ))),
            }
        } else {
            PreferenceValue::decode(value.bytes.as_slice())?
        };

        let mut item = self.get(key).unwrap_or_else(|| PreferenceItem {
            id: key.to_string(),
            ..Default::default()
        });
        item.value = Some(stored);
        self.save(item)
    }

    #[tracing::instrument(level = "debug", skip_all)]
    pub fn load(&self, item: &PreferenceItem) -> PreferenceItem {
        let prefs = self.memcache.read().unwrap();
        if let Some(saved) = prefs.get(&item.id) {
            let mut res = item.clone();
            if saved.value.is_some() {
                res.value = saved.value.clone();
            }
            res
        } else {
            item.clone()
        }
    }

    #[tracing::instrument(level = "debug", skip_all)]
    pub fn get(&self, id: &str) -> Option<PreferenceItem> {
        let prefs = self.memcache.read().unwrap();
        prefs.get(id).cloned()
    }

    #[tracing::instrument(level = "debug", skip_all)]
    pub fn save(&self, pref: PreferenceItem) -> Result<(), PreferencesError> {
        let key = pref.id.clone();
        let mut prefs = self.memcache.write().unwrap();
        prefs.insert(key.clone(), pref);
        drop(prefs);

        self.persist()?;

        self.on_preference_changed.emit(key);

        Ok(())
    }

    #[tracing::instrument(level = "debug", skip_all)]
    pub fn remove(&self, item: &PreferenceItem) -> Result<(), PreferencesError> {
        let key = item.id.clone();
        let mut prefs = self.memcache.write().unwrap();
        prefs.remove(&key);
        drop(prefs);

        self.persist()?;

        self.on_preference_changed.emit(key);

        Ok(())
    }

    #[tracing::instrument(level = "debug", skip_all)]
    fn persist(&self) -> Result<(), PreferencesError> {
        let prefs = self.memcache.read().unwrap();
        let mut buf = Vec::new();
        for item in prefs.values() {
            item.encode_length_delimited(&mut buf)
                .map_err(PreferencesError::Encode)?;
        }

        let config_file_path = self.config_file.lock().expect("poisoned");
        let mut config_file =
            File::create(config_file_path.as_os_str()).map_err(PreferencesError::Io)?;
        config_file.write_all(&buf).map_err(PreferencesError::Io)?;
        config_file.flush().map_err(PreferencesError::Io)?;

        Ok(())
    }
}

impl Plugin for PreferenceConfig {
    #[tracing::instrument(level = "debug", skip_all)]
    fn init(context: &PluginContext) -> Arc<Self> {
        let instance = PreferenceConfig::new(
            context.data_dir.clone(),
            #[cfg(target_os = "android")]
            context.android_context.clone(),
        );
        Arc::new(instance.expect("Failed to initialize PreferenceConfig"))
    }
}
