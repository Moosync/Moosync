use std::io::Cursor;

use pgp::{
    composed::{Deserializable, SignedPublicKey, StandaloneSignature},
    types::PublicKeyTrait,
};

use crate::errors::UpdaterError;

const PGP_PUBLIC_KEY_BEGIN: &str = "-----BEGIN PGP PUBLIC KEY BLOCK-----";
const PGP_PUBLIC_KEY_END: &str = "-----END PGP PUBLIC KEY BLOCK-----";

#[tracing::instrument(level = "debug", skip_all)]
pub fn parse_armored_public_key_blocks(raw: &[u8]) -> Vec<Vec<u8>> {
    let Ok(text) = std::str::from_utf8(raw) else {
        tracing::error!("Embedded release public key file is not valid UTF-8");
        return Vec::new();
    };

    let mut blocks = Vec::new();
    let mut current: Option<String> = None;

    for line in text.lines() {
        let trimmed = line.trim();
        if trimmed == PGP_PUBLIC_KEY_BEGIN {
            let mut block = String::new();
            block.push_str(line);
            block.push('\n');
            current = Some(block);
        } else if let Some(mut block) = current.take() {
            block.push_str(line);
            block.push('\n');
            if trimmed == PGP_PUBLIC_KEY_END {
                blocks.push(block.into_bytes());
            } else {
                current = Some(block);
            }
        }
    }

    blocks
}

#[tracing::instrument(level = "debug", skip_all)]
fn parse_public_key(bytes: &[u8]) -> Result<SignedPublicKey, UpdaterError> {
    let (key, _) = SignedPublicKey::from_reader_single(Cursor::new(bytes))
        .map_err(|err| UpdaterError::InvalidSignature(format!("Invalid public key: {err}")))?;
    Ok(key)
}

#[tracing::instrument(level = "debug", skip_all)]
fn parse_detached_signature(bytes: &[u8]) -> Result<StandaloneSignature, UpdaterError> {
    let (signature, _) = StandaloneSignature::from_reader_single(Cursor::new(bytes))
        .map_err(|err| UpdaterError::InvalidSignature(format!("Invalid signature: {err}")))?;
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

#[tracing::instrument(level = "debug", skip_all)]
pub fn verify_manifest_signature(
    manifest_bytes: &[u8],
    signature_bytes: &[u8],
    trusted_keys: &[Vec<u8>],
) -> Result<String, UpdaterError> {
    if trusted_keys.is_empty() {
        return Err(UpdaterError::InvalidSignature(
            "No trusted release public key configured".to_string(),
        ));
    }

    let signature = parse_detached_signature(signature_bytes)?;

    for key_bytes in trusted_keys {
        match parse_public_key(key_bytes) {
            Ok(public_key) => {
                if verify_with_key(manifest_bytes, &signature, &public_key) {
                    return Ok(hex::encode_upper(public_key.fingerprint().as_bytes()));
                }
            }
            Err(err) => {
                tracing::error!("Failed to parse trusted updater public key: {:?}", err);
            }
        }
    }

    Err(UpdaterError::InvalidSignature(
        "Manifest signature did not match any trusted release key".to_string(),
    ))
}

#[tracing::instrument(level = "debug", skip_all)]
pub fn verify_sha256_hex(actual: &str, expected: &str) -> Result<(), UpdaterError> {
    let expected_lower = expected.trim().to_ascii_lowercase();
    let is_valid_hex =
        expected_lower.len() == 64 && expected_lower.bytes().all(|b| b.is_ascii_hexdigit());
    if !is_valid_hex {
        return Err(UpdaterError::HashMismatch {
            expected: expected.to_string(),
            actual: actual.to_string(),
        });
    }

    let actual_lower = actual.trim().to_ascii_lowercase();
    if actual_lower != expected_lower {
        return Err(UpdaterError::HashMismatch {
            expected: expected_lower,
            actual: actual_lower,
        });
    }

    Ok(())
}
