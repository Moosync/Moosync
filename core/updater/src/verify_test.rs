use std::{fs, process::Command};

use rstest::rstest;
use tempdir::TempDir;
use tracing_test::traced_test;

use crate::{
    errors::UpdaterError,
    verify::{parse_armored_public_key_blocks, verify_manifest_signature, verify_sha256_hex},
};

#[tracing::instrument(level = "debug", skip_all)]
pub(crate) fn generate_gpg_keypair(email: &str) -> Option<(TempDir, Vec<u8>)> {
    if Command::new("gpg").arg("--version").output().is_err() {
        return None;
    }

    let temp = TempDir::new("updater_gpg_test").unwrap();
    let gnupg_home = temp.path().join("gnupg");
    fs::create_dir_all(&gnupg_home).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&gnupg_home, fs::Permissions::from_mode(0o700)).unwrap();
    }

    let config = format!(
        "%no-protection\nKey-Type: eddsa\nKey-Curve: ed25519\nName-Real: Moosync Updater Test\nName-Email: {email}\n%commit\n"
    );
    let config_path = temp.path().join("keygen.txt");
    fs::write(&config_path, config).unwrap();

    let gen_out = Command::new("gpg")
        .env("GNUPGHOME", &gnupg_home)
        .args(["--batch", "--gen-key", config_path.to_str().unwrap()])
        .output()
        .unwrap();
    assert!(gen_out.status.success());

    let export_out = Command::new("gpg")
        .env("GNUPGHOME", &gnupg_home)
        .args(["--batch", "--armor", "--export"])
        .output()
        .unwrap();
    assert!(export_out.status.success());

    Some((temp, export_out.stdout))
}

#[tracing::instrument(level = "debug", skip_all)]
pub(crate) fn sign_bytes_with_gpg(key_dir: &TempDir, payload: &[u8]) -> Vec<u8> {
    let gnupg_home = key_dir.path().join("gnupg");
    let data_path = key_dir.path().join("payload.json");
    let signature_path = key_dir.path().join("payload.json.asc");
    fs::write(&data_path, payload).unwrap();

    let output = Command::new("gpg")
        .env("GNUPGHOME", &gnupg_home)
        .args([
            "--batch",
            "--yes",
            "--detach-sign",
            "--armor",
            "-o",
            signature_path.to_str().unwrap(),
            data_path.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert!(output.status.success());

    fs::read(&signature_path).unwrap()
}

#[test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
fn test_parse_armored_public_key_blocks_ignores_comments() {
    let raw = b"# comment\n\n-----BEGIN PGP PUBLIC KEY BLOCK-----\nabc\n-----END PGP PUBLIC KEY BLOCK-----\n# trailing\n-----BEGIN PGP PUBLIC KEY BLOCK-----\ndef\n-----END PGP PUBLIC KEY BLOCK-----\n";

    let blocks = parse_armored_public_key_blocks(raw);

    assert_eq!(blocks.len(), 2);
}

#[test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
fn test_verify_manifest_signature_empty_keys_fails_closed() {
    let payload = br#"{"version":"12.1.0","platforms":{}}"#;
    let signature = b"not used";

    let result = verify_manifest_signature(payload, signature, &[]);

    assert!(matches!(result, Err(UpdaterError::InvalidSignature(_))));
}

#[test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
fn test_verify_manifest_signature_valid() {
    let Some((key_dir, public_key)) = generate_gpg_keypair("valid@moosync.app") else {
        return;
    };
    let payload = br#"{"version":"12.1.0","platforms":{}}"#;
    let signature = sign_bytes_with_gpg(&key_dir, payload);

    let result = verify_manifest_signature(payload, &signature, &[public_key]);

    assert!(result.is_ok());
    assert!(!result.unwrap().is_empty());
}

#[test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
fn test_verify_manifest_signature_tampered_payload() {
    let Some((key_dir, public_key)) = generate_gpg_keypair("tampered@moosync.app") else {
        return;
    };
    let payload = br#"{"version":"12.1.0","platforms":{}}"#;
    let signature = sign_bytes_with_gpg(&key_dir, payload);
    let tampered = br#"{"version":"12.9.9","platforms":{}}"#;

    let result = verify_manifest_signature(tampered, &signature, &[public_key]);

    assert!(matches!(result, Err(UpdaterError::InvalidSignature(_))));
}

#[test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
fn test_verify_manifest_signature_wrong_key() {
    let Some((key_dir_one, _public_key_one)) = generate_gpg_keypair("one@moosync.app") else {
        return;
    };
    let Some((_key_dir_two, public_key_two)) = generate_gpg_keypair("two@moosync.app") else {
        return;
    };
    let payload = br#"{"version":"12.1.0","platforms":{}}"#;
    let signature = sign_bytes_with_gpg(&key_dir_one, payload);

    let result = verify_manifest_signature(payload, &signature, &[public_key_two]);

    assert!(matches!(result, Err(UpdaterError::InvalidSignature(_))));
}

#[test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
fn test_verify_manifest_signature_rotation_accepts_second_key() {
    let Some((_key_dir_old, public_key_old)) = generate_gpg_keypair("old@moosync.app") else {
        return;
    };
    let Some((key_dir_new, public_key_new)) = generate_gpg_keypair("new@moosync.app") else {
        return;
    };
    let payload = br#"{"version":"12.2.0","platforms":{}}"#;
    let signature = sign_bytes_with_gpg(&key_dir_new, payload);

    let result = verify_manifest_signature(payload, &signature, &[public_key_old, public_key_new]);

    assert!(result.is_ok());
}

#[test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
fn test_verify_manifest_signature_malformed_signature() {
    let Some((_key_dir, public_key)) = generate_gpg_keypair("malformed@moosync.app") else {
        return;
    };
    let payload = br#"{"version":"12.1.0","platforms":{}}"#;

    let result = verify_manifest_signature(payload, b"garbage", &[public_key]);

    assert!(matches!(result, Err(UpdaterError::InvalidSignature(_))));
}

#[rstest]
#[case(
    "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef",
    "0123456789ABCDEF0123456789ABCDEF0123456789ABCDEF0123456789ABCDEF",
    true
)]
#[case(
    "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef",
    "ffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffff",
    false
)]
#[case(
    "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef",
    "short",
    false
)]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
fn test_verify_sha256_hex(#[case] actual: &str, #[case] expected: &str, #[case] valid: bool) {
    let result = verify_sha256_hex(actual, expected);

    assert_eq!(result.is_ok(), valid);
}
