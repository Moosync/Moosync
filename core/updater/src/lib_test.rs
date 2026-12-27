use std::{
    path::Path,
    sync::{Arc, Mutex},
};

use sha2::{Digest, Sha256};
use tempdir::TempDir;
use tracing_test::traced_test;
use wiremock::{
    Mock, MockServer, ResponseTemplate,
    matchers::{method, path},
};

use crate::{
    UpdaterHandler,
    context::{
        UpdaterContext,
        android::{AndroidInstallCallback, emit_android_callback},
    },
    errors::UpdaterError,
    models::{InstallKind, UpdateApplyResult, UpdaterConfig, UpdaterStatus},
    verify_test::{generate_gpg_keypair, sign_bytes_with_gpg},
};

struct StubUpdaterContext {
    install_kind: InstallKind,
    arch: &'static str,
    apply_result: Mutex<Result<UpdateApplyResult, String>>,
    cleaned_up: Mutex<bool>,
}

impl StubUpdaterContext {
    #[tracing::instrument(level = "debug", skip_all)]
    fn new(
        install_kind: InstallKind,
        arch: &'static str,
        apply_result: Result<UpdateApplyResult, String>,
    ) -> Arc<Self> {
        Arc::new(Self {
            install_kind,
            arch,
            apply_result: Mutex::new(apply_result),
            cleaned_up: Mutex::new(false),
        })
    }
}

impl UpdaterContext for StubUpdaterContext {
    #[tracing::instrument(level = "debug", skip_all)]
    fn detect_install_kind(&self) -> InstallKind { self.install_kind.clone() }

    #[tracing::instrument(level = "debug", skip_all)]
    fn target_arch(&self) -> &'static str { self.arch }

    #[tracing::instrument(level = "debug", skip_all)]
    fn apply_update(
        &self,
        _install_kind: &InstallKind,
        _verified_artifact: &Path,
    ) -> Result<UpdateApplyResult, UpdaterError> {
        self.apply_result
            .lock()
            .unwrap()
            .clone()
            .map_err(UpdaterError::InstallFailed)
    }

    #[tracing::instrument(level = "debug", skip_all)]
    fn cleanup_previous_update(&self, _install_kind: &InstallKind) -> Result<(), UpdaterError> {
        *self.cleaned_up.lock().unwrap() = true;
        Ok(())
    }
}

#[tracing::instrument(level = "debug", skip_all)]
fn test_config(base_url: &str, public_key: Vec<u8>) -> UpdaterConfig {
    UpdaterConfig {
        stable_manifest_url: format!("{base_url}/latest.json"),
        stable_signature_url: format!("{base_url}/latest.json.asc"),
        releases_api_url: format!("{base_url}/releases"),
        allowed_hosts: vec![],
        require_https: false,
        trusted_public_keys: vec![public_key],
    }
}

#[tracing::instrument(level = "debug", skip_all)]
async fn mount_signed_release(
    server: &MockServer,
    key_dir: &TempDir,
    version: &str,
    platform_key: &str,
    artifact_bytes: &[u8],
) {
    let sha256 = hex::encode(Sha256::digest(artifact_bytes));
    let download_url = format!("{}/artifact.bin", server.uri());
    let manifest_bytes = serde_json::json!({
        "version": version,
        "notes": "Updated notes",
        "pub_date": "2026-12-28T00:00:00Z",
        "prerelease": false,
        "platforms": {
            platform_key: {
                "url": download_url,
                "sha256": sha256,
                "size": artifact_bytes.len()
            }
        }
    })
    .to_string()
    .into_bytes();
    let signature_bytes = sign_bytes_with_gpg(key_dir, &manifest_bytes);

    Mock::given(method("GET"))
        .and(path("/latest.json"))
        .respond_with(ResponseTemplate::new(200).set_body_bytes(manifest_bytes))
        .mount(server)
        .await;
    Mock::given(method("GET"))
        .and(path("/latest.json.asc"))
        .respond_with(ResponseTemplate::new(200).set_body_bytes(signature_bytes))
        .mount(server)
        .await;
    Mock::given(method("GET"))
        .and(path("/artifact.bin"))
        .respond_with(ResponseTemplate::new(200).set_body_bytes(artifact_bytes.to_vec()))
        .mount(server)
        .await;
}

#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_updater_handler_unsupported_install_short_circuits() {
    let temp = TempDir::new("updater_unsupported").unwrap();
    let context = StubUpdaterContext::new(
        InstallKind::ManagedByPackageManager {
            manager: "Flatpak".to_string(),
        },
        "x86_64",
        Ok(UpdateApplyResult::ReadyToQuit),
    );
    let handler = UpdaterHandler::new_with_context(
        temp.path().to_path_buf(),
        context,
        UpdaterConfig::production(),
    );

    let result = handler.check_for_updates(false).await;

    assert!(!handler.is_supported());
    assert!(matches!(result, Err(UpdaterError::UnsupportedInstall(_))));
    assert!(matches!(
        handler.snapshot().status,
        UpdaterStatus::Unsupported { .. }
    ));
}

#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_updater_handler_check_download_and_apply() {
    let Some((key_dir, public_key)) = generate_gpg_keypair("handler1@moosync.app") else {
        return;
    };
    let temp = TempDir::new("updater_full_flow").unwrap();
    let server = MockServer::start().await;
    mount_signed_release(
        &server,
        &key_dir,
        "99.0.0",
        "linux-x86_64-appimage",
        b"verified-appimage",
    )
    .await;
    let context = StubUpdaterContext::new(
        InstallKind::LinuxAppImage {
            appimage_path: temp.path().join("Moosync.AppImage"),
        },
        "x86_64",
        Ok(UpdateApplyResult::ReadyToQuit),
    );
    let handler = UpdaterHandler::new_with_context(
        temp.path().to_path_buf(),
        context.clone(),
        test_config(&server.uri(), public_key),
    );

    let check = handler.check_for_updates(false).await;
    let apply = handler.download_and_install().await;
    handler.cleanup_previous_update();

    assert_eq!(check.unwrap().unwrap().version, "99.0.0");
    assert_eq!(apply.unwrap(), UpdateApplyResult::ReadyToQuit);
    assert!(matches!(
        handler.snapshot().status,
        UpdaterStatus::ReadyToQuit { .. }
    ));
    assert!(*context.cleaned_up.lock().unwrap());
}

#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_updater_handler_skips_matching_version() {
    let Some((key_dir, public_key)) = generate_gpg_keypair("handler2@moosync.app") else {
        return;
    };
    let temp = TempDir::new("updater_skip").unwrap();
    let server = MockServer::start().await;
    mount_signed_release(
        &server,
        &key_dir,
        "99.0.0",
        "linux-x86_64-appimage",
        b"payload",
    )
    .await;
    let context = StubUpdaterContext::new(
        InstallKind::LinuxAppImage {
            appimage_path: temp.path().join("Moosync.AppImage"),
        },
        "x86_64",
        Ok(UpdateApplyResult::ReadyToQuit),
    );
    let handler = UpdaterHandler::new_with_context(
        temp.path().to_path_buf(),
        context,
        test_config(&server.uri(), public_key),
    );

    let result = handler
        .check_for_updates_with_skip(false, Some("99.0.0"))
        .await;

    assert!(result.unwrap().is_none());
    assert_eq!(handler.snapshot().status, UpdaterStatus::UpToDate);
}

#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_updater_handler_android_permission_callback_retries_install() {
    let Some((key_dir, public_key)) = generate_gpg_keypair("handler3@moosync.app") else {
        return;
    };
    let temp = TempDir::new("updater_android_perm").unwrap();
    let server = MockServer::start().await;
    mount_signed_release(&server, &key_dir, "99.0.0", "android-aarch64", b"apk-bytes").await;
    let context = StubUpdaterContext::new(
        InstallKind::AndroidManual,
        "aarch64",
        Ok(UpdateApplyResult::NeedsPermission),
    );
    let handler = UpdaterHandler::new_with_context(
        temp.path().to_path_buf(),
        context.clone(),
        test_config(&server.uri(), public_key),
    );

    let _ = handler.check_for_updates(false).await.unwrap();
    let first_apply = handler.download_and_install().await.unwrap();
    *context.apply_result.lock().unwrap() = Ok(UpdateApplyResult::HandedOffToSystem);
    emit_android_callback(AndroidInstallCallback::PermissionResult { granted: true });

    assert_eq!(first_apply, UpdateApplyResult::NeedsPermission);
    assert!(matches!(
        handler.snapshot().status,
        UpdaterStatus::Installing { .. }
    ));
}

#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_updater_handler_clear_available_update_resets_to_idle() {
    let Some((key_dir, public_key)) = generate_gpg_keypair("handler4@moosync.app") else {
        return;
    };
    let temp = TempDir::new("updater_clear").unwrap();
    let server = MockServer::start().await;
    mount_signed_release(
        &server,
        &key_dir,
        "99.0.0",
        "linux-x86_64-appimage",
        b"payload",
    )
    .await;
    let context = StubUpdaterContext::new(
        InstallKind::LinuxAppImage {
            appimage_path: temp.path().join("Moosync.AppImage"),
        },
        "x86_64",
        Ok(UpdateApplyResult::ReadyToQuit),
    );
    let handler = UpdaterHandler::new_with_context(
        temp.path().to_path_buf(),
        context,
        test_config(&server.uri(), public_key),
    );
    let _ = handler.check_for_updates(false).await.unwrap();

    handler.clear_available_update();

    assert_eq!(handler.snapshot().status, UpdaterStatus::Idle);
}
