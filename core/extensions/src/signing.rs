use std::{
    collections::{HashMap, HashSet},
    env, fs,
    io::Cursor,
    path::Path,
    sync::LazyLock,
};

use extensions_proto::moosync::types::ExtensionManifest;
use pgp::{
    composed::{Deserializable, SignedPublicKey, StandaloneSignature},
    types::PublicKeyTrait,
};
use regex::Regex;
use sha2::{Digest, Sha256};

use crate::{
    EXTENSION_LOCK_FILE, MANIFEST_FILE, errors::ExtensionError, platform::select_compatible_build,
};

/// Detached ASCII-armored OpenPGP signature file for `manifest.pb`.
pub const MANIFEST_SIGNATURE_FILE: &str = "manifest.pb.asc";
/// Plain-text SHA-256 allowlist for user-approved unsigned extensions.
pub const APPROVED_UNSIGNED_FILE: &str = ".approved_unsigned";

static PACKAGE_NAME_REGEX: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^[a-z][a-z0-9_]*(\.[a-z][a-z0-9_]*){2,}$").unwrap());

/// Signature verification outcome for an extension package.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SignatureStatus {
    Verified,
    Unsigned,
}

/// Result of verifying an extension package's file hashes and OpenPGP
/// signature.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PackageVerification {
    pub status: SignatureStatus,
    pub key_fingerprint: Option<String>,
}

/// Metadata and signature status returned by inspecting a local `.msxt`
/// archive.
#[derive(Debug, Clone)]
pub struct InspectedPackage {
    pub manifest: ExtensionManifest,
    pub signature_status: SignatureStatus,
}

/// Result of comparing an incoming registry public key against the cached key.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum KeyStoreOutcome {
    Stored,
    Unchanged,
    Changed {
        old_fingerprint: String,
        new_fingerprint: String,
    },
}

/// Persistence backend for trusted extension registry OpenPGP public keys.
pub trait RegistryKeyStorage: Send + Sync {
    fn get_registry_key(&self, registry_url: &str) -> Result<Option<Vec<u8>>, ExtensionError>;
    fn set_registry_key(&self, registry_url: &str, public_key: &[u8])
    -> Result<(), ExtensionError>;
    fn remove_registry_key(&self, registry_url: &str) -> Result<(), ExtensionError>;
    fn list_registry_keys(&self) -> Result<Vec<Vec<u8>>, ExtensionError>;
}

/// Validates that `package_name` uses lowercase reverse-domain notation (at
/// least 3 segments).
#[tracing::instrument(level = "debug", skip_all)]
pub fn validate_package_name(package_name: &str) -> Result<(), ExtensionError> {
    if !PACKAGE_NAME_REGEX.is_match(package_name) {
        return Err(ExtensionError::InvalidPackageName(package_name.to_string()));
    }
    Ok(())
}

/// Computes the lowercase hex SHA-256 digest of `bytes`.
#[tracing::instrument(level = "debug", skip_all)]
pub fn compute_sha256_hex(bytes: &[u8]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(bytes);
    hex::encode(hasher.finalize())
}

/// Computes the lowercase hex SHA-256 digest of the file at `path`.
#[tracing::instrument(level = "debug", skip_all)]
pub fn compute_file_sha256_hex(path: &Path) -> Result<String, ExtensionError> {
    let bytes = fs::read(path)?;
    Ok(compute_sha256_hex(&bytes))
}

/// Parses an armored OpenPGP public key and returns its uppercase hex
/// fingerprint.
#[tracing::instrument(level = "debug", skip_all)]
pub fn public_key_fingerprint(public_key_bytes: &[u8]) -> Result<String, ExtensionError> {
    let key = parse_public_key(public_key_bytes)?;
    Ok(hex::encode_upper(key.fingerprint().as_bytes()))
}

/// Stores `public_key` for `registry_url` if unseen, or reports whether it
/// matched or changed.
#[tracing::instrument(level = "debug", skip_all)]
pub fn store_registry_key_checked(
    storage: &dyn RegistryKeyStorage,
    registry_url: &str,
    public_key: &[u8],
) -> Result<KeyStoreOutcome, ExtensionError> {
    let new_fingerprint = public_key_fingerprint(public_key)?;
    if let Some(existing_bytes) = storage.get_registry_key(registry_url)?
        && let Ok(old_fingerprint) = public_key_fingerprint(&existing_bytes)
    {
        if old_fingerprint == new_fingerprint {
            return Ok(KeyStoreOutcome::Unchanged);
        }
        return Ok(KeyStoreOutcome::Changed {
            old_fingerprint,
            new_fingerprint,
        });
    }
    storage.set_registry_key(registry_url, public_key)?;
    Ok(KeyStoreOutcome::Stored)
}

#[tracing::instrument(level = "debug", skip_all)]
fn parse_public_key(public_key_bytes: &[u8]) -> Result<SignedPublicKey, ExtensionError> {
    let (key, _) = SignedPublicKey::from_reader_single(Cursor::new(public_key_bytes))
        .map_err(|err| ExtensionError::InvalidSignature(format!("Invalid public key: {err}")))?;
    Ok(key)
}

#[tracing::instrument(level = "debug", skip_all)]
fn parse_detached_signature(signature_bytes: &[u8]) -> Result<StandaloneSignature, ExtensionError> {
    let (signature, _) = StandaloneSignature::from_reader_single(Cursor::new(signature_bytes))
        .map_err(|err| ExtensionError::InvalidSignature(format!("Invalid signature: {err}")))?;
    Ok(signature)
}

#[tracing::instrument(level = "debug", skip_all)]
fn verify_with_key(
    data: &[u8],
    signature: &StandaloneSignature,
    public_key: &SignedPublicKey,
) -> bool {
    if signature.verify(public_key, data).is_ok() {
        return true;
    }
    public_key
        .public_subkeys
        .iter()
        .any(|subkey| signature.verify(subkey, data).is_ok())
}

/// Returns the uppercase hex fingerprint of the key in `keys` that signed
/// `manifest.pb.asc`, if any.
#[tracing::instrument(level = "debug", skip_all)]
pub fn read_signing_key_fingerprint(
    extracted_dir: &Path,
    keys: &[Vec<u8>],
) -> Result<Option<String>, ExtensionError> {
    let signature_path = extracted_dir.join(MANIFEST_SIGNATURE_FILE);
    if !signature_path.exists() {
        return Ok(None);
    }
    let signature_bytes = fs::read(&signature_path)?;
    let signature = parse_detached_signature(&signature_bytes)?;
    let manifest_bytes = fs::read(extracted_dir.join(MANIFEST_FILE))?;

    for key_bytes in keys {
        match parse_public_key(key_bytes) {
            Ok(public_key) => {
                if verify_with_key(&manifest_bytes, &signature, &public_key) {
                    return Ok(Some(hex::encode_upper(public_key.fingerprint().as_bytes())));
                }
            }
            Err(err) => {
                tracing::error!("Failed to parse cached registry key: {:?}", err);
            }
        }
    }
    Ok(None)
}

#[tracing::instrument(level = "debug", skip_all)]
fn verify_file_hashes(
    extracted_dir: &Path,
    file_hashes: &HashMap<String, String>,
) -> Result<(), ExtensionError> {
    for (filename, expected_hash) in file_hashes {
        let file_path = extracted_dir.join(filename);
        if !file_path.exists() {
            return Err(ExtensionError::InvalidSignature(format!(
                "Missing hashed file: {filename}"
            )));
        }
        let actual_hash = compute_file_sha256_hex(&file_path)?;
        if actual_hash != *expected_hash {
            return Err(ExtensionError::HashMismatch {
                expected: expected_hash.clone(),
                actual: actual_hash,
            });
        }
    }
    Ok(())
}

#[tracing::instrument(level = "debug", skip_all)]
fn ensure_no_unhashed_files(
    extracted_dir: &Path,
    allowed_files: &HashSet<&str>,
) -> Result<(), ExtensionError> {
    if allowed_files.is_empty() {
        return Ok(());
    }
    for entry in fs::read_dir(extracted_dir)? {
        let path = entry?.path();
        if path.is_file()
            && let Some(name) = path.file_name().and_then(|n| n.to_str())
            && name != MANIFEST_FILE
            && name != MANIFEST_SIGNATURE_FILE
            && name != EXTENSION_LOCK_FILE
            && !allowed_files.contains(name)
        {
            return Err(ExtensionError::InvalidSignature(format!(
                "Unhashed file in package: {name}"
            )));
        }
    }
    Ok(())
}

/// Verifies all file hashes and checks `manifest.pb.asc` against trusted
/// `keys`.
#[tracing::instrument(level = "debug", skip_all)]
pub fn verify_package_contents(
    extracted_dir: &Path,
    manifest: &ExtensionManifest,
    keys: &[Vec<u8>],
) -> Result<PackageVerification, ExtensionError> {
    if !manifest.builds.is_empty() {
        let matched = select_compatible_build(
            &manifest.builds,
            env::consts::OS,
            env::consts::ARCH,
            &manifest.package_name,
        )?
        .ok_or_else(|| ExtensionError::IncompatiblePlatform {
            package_name: manifest.package_name.clone(),
            host_os: env::consts::OS.to_string(),
            host_arch: env::consts::ARCH.to_string(),
        })?;
        verify_file_hashes(extracted_dir, &matched.file_hashes)?;
        if !matched.file_hashes.is_empty() {
            let allowed_files: HashSet<&str> = manifest
                .builds
                .iter()
                .flat_map(|build| build.file_hashes.keys().map(String::as_str))
                .collect();
            ensure_no_unhashed_files(extracted_dir, &allowed_files)?;
        }
    }

    let key_fingerprint = read_signing_key_fingerprint(extracted_dir, keys)?;
    let status = if key_fingerprint.is_some() {
        SignatureStatus::Verified
    } else {
        SignatureStatus::Unsigned
    };
    Ok(PackageVerification {
        status,
        key_fingerprint,
    })
}

/// Computes a deterministic SHA-256 digest over `manifest.pb` and the resolved
/// extension entry binary so approvals stay valid across restarts and
/// invalidate automatically if either file changes.
#[tracing::instrument(level = "debug", skip_all)]
pub fn compute_unsigned_extension_fingerprint(
    manifest_path: &Path,
) -> Result<String, ExtensionError> {
    let manifest_bytes = fs::read(manifest_path)?;
    let manifest = <ExtensionManifest as prost::Message>::decode(manifest_bytes.as_slice())?;
    let mut hasher = Sha256::new();
    hasher.update(&manifest_bytes);

    let ext_dir = manifest_path.parent().unwrap_or_else(|| Path::new("."));
    if !manifest.extension_entry.is_empty() {
        let entry_path = ext_dir.join(&manifest.extension_entry);
        if entry_path.is_file() {
            let entry_bytes = fs::read(&entry_path)?;
            hasher.update(&entry_bytes);
        }
    } else if !manifest.builds.is_empty()
        && let Ok(Some(build)) = select_compatible_build(
            &manifest.builds,
            env::consts::OS,
            env::consts::ARCH,
            &manifest.package_name,
        )
    {
        let mut names: Vec<&String> = build.file_hashes.keys().collect();
        names.sort();
        for name in names {
            let file_path = ext_dir.join(name);
            if file_path.is_file() {
                let file_bytes = fs::read(&file_path)?;
                hasher.update(name.as_bytes());
                hasher.update(&file_bytes);
            }
        }
    }

    Ok(hex::encode(hasher.finalize()))
}

/// Loads persisted `package_name=sha256` approvals from `extensions_dir`.
#[tracing::instrument(level = "debug", skip_all)]
pub fn load_approved_unsigned_map(extensions_dir: &Path) -> HashMap<String, String> {
    let path = extensions_dir.join(APPROVED_UNSIGNED_FILE);
    let Ok(content) = fs::read_to_string(path) else {
        return HashMap::new();
    };
    content
        .lines()
        .filter_map(|line| {
            let trimmed = line.trim();
            if trimmed.is_empty() || trimmed.starts_with('#') {
                return None;
            }
            let (pkg, digest) = trimmed.split_once('=')?;
            let pkg = pkg.trim();
            let digest = digest.trim();
            (!pkg.is_empty() && !digest.is_empty()).then(|| (pkg.to_string(), digest.to_string()))
        })
        .collect()
}

/// Atomically persists `package_name=sha256` approvals into `extensions_dir`.
#[tracing::instrument(level = "debug", skip_all)]
pub fn save_approved_unsigned_map(
    extensions_dir: &Path,
    map: &HashMap<String, String>,
) -> Result<(), ExtensionError> {
    fs::create_dir_all(extensions_dir)?;
    let mut entries: Vec<(&String, &String)> = map.iter().collect();
    entries.sort_by_key(|(pkg, _)| *pkg);
    let mut content = String::new();
    for (pkg, digest) in entries {
        content.push_str(pkg);
        content.push('=');
        content.push_str(digest);
        content.push('\n');
    }
    let path = extensions_dir.join(APPROVED_UNSIGNED_FILE);
    let tmp_path = extensions_dir.join(format!("{APPROVED_UNSIGNED_FILE}.tmp"));
    fs::write(&tmp_path, content)?; // instrument: ignore
    fs::rename(&tmp_path, &path)?;
    Ok(())
}

/// Records the current SHA-256 fingerprint for an approved unsigned extension.
#[tracing::instrument(level = "debug", skip_all)]
pub fn record_approved_unsigned_extension(
    extensions_dir: &Path,
    package_name: &str,
    manifest_path: &Path,
) -> Result<(), ExtensionError> {
    let fingerprint = compute_unsigned_extension_fingerprint(manifest_path)?;
    let mut map = load_approved_unsigned_map(extensions_dir);
    map.insert(package_name.to_string(), fingerprint);
    save_approved_unsigned_map(extensions_dir, &map)
}

/// Returns `true` when `package_name`'s current fingerprint matches a stored
/// user approval.
#[tracing::instrument(level = "debug", skip_all)]
pub fn is_unsigned_extension_approved(
    extensions_dir: &Path,
    package_name: &str,
    manifest_path: &Path,
) -> bool {
    let map = load_approved_unsigned_map(extensions_dir);
    let Some(expected) = map.get(package_name) else {
        return false;
    };
    compute_unsigned_extension_fingerprint(manifest_path).is_ok_and(|actual| actual == *expected)
}

/// Removes any persisted unsigned approval for `package_name`.
#[tracing::instrument(level = "debug", skip_all)]
pub fn remove_approved_unsigned_extension(extensions_dir: &Path, package_name: &str) {
    let mut map = load_approved_unsigned_map(extensions_dir);
    if map.remove(package_name).is_some() {
        if let Err(err) = save_approved_unsigned_map(extensions_dir, &map) {
            tracing::warn!(
                "Failed to update {} after removing {}: {:?}",
                APPROVED_UNSIGNED_FILE,
                package_name,
                err
            );
        }
    }
}
