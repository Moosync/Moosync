use std::{
    fs,
    path::{Path, PathBuf},
};

use zip_extensions::zip_extract::zip_extract;

#[cfg(target_os = "macos")]
use crate::{context::UpdaterContext, models::UpdateApplyResult};
use crate::{errors::UpdaterError, models::InstallKind};

const STAGING_DIR_NAME: &str = ".moosync-update-staging";

#[tracing::instrument(level = "debug", skip_all)]
pub fn find_enclosing_app_bundle(exe_path: &Path) -> Option<PathBuf> {
    for ancestor in exe_path.ancestors() {
        let is_app = ancestor
            .extension()
            .and_then(|ext| ext.to_str())
            .is_some_and(|ext| ext.eq_ignore_ascii_case("app"));
        if is_app {
            let contents_macos = ancestor.join("Contents").join("MacOS");
            if exe_path.starts_with(&contents_macos) {
                return Some(ancestor.to_path_buf());
            }
        }
    }
    None
}

#[tracing::instrument(level = "debug", skip_all)]
pub fn classify_macos_install(exe_path: &Path, canonical_bundle: Option<&Path>) -> InstallKind {
    let Some(bundle_path) = find_enclosing_app_bundle(exe_path) else {
        return InstallKind::Unsupported {
            reason: "Not running from a macOS application bundle".to_string(),
        };
    };

    let inspected = canonical_bundle.unwrap_or(&bundle_path);
    if inspected.to_string_lossy().contains("/Caskroom/") {
        return InstallKind::ManagedByPackageManager {
            manager: "Homebrew".to_string(),
        };
    }

    InstallKind::MacOsAppBundle { bundle_path }
}

#[tracing::instrument(level = "debug", skip_all)]
fn set_unix_mode(path: &Path, mode: u32) {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if path.exists()
            && let Err(err) = fs::set_permissions(path, fs::Permissions::from_mode(mode))
        {
            tracing::error!(
                "Failed setting mode {:o} on '{}': {:?}",
                mode,
                path.display(),
                err
            );
        }
    }
    #[cfg(not(unix))]
    {
        let _ = (path, mode);
    }
}

#[tracing::instrument(level = "debug", skip_all)]
fn locate_staged_bundle(staging_dir: &Path) -> Result<PathBuf, UpdaterError> {
    let direct = staging_dir.join("Moosync.app");
    if direct.is_dir() {
        return Ok(direct);
    }
    for entry in fs::read_dir(staging_dir)? {
        let candidate = entry?.path();
        let is_app = candidate
            .extension()
            .and_then(|ext| ext.to_str())
            .is_some_and(|ext| ext.eq_ignore_ascii_case("app"));
        if candidate.is_dir() && is_app {
            return Ok(candidate);
        }
    }
    Err(UpdaterError::InstallFailed(
        "Update archive did not contain a .app bundle".to_string(),
    ))
}

#[tracing::instrument(level = "debug", skip_all)]
pub fn stage_and_swap_app_bundle(
    bundle_path: &Path,
    verified_zip: &Path,
) -> Result<(), UpdaterError> {
    let parent_dir = bundle_path.parent().ok_or_else(|| {
        UpdaterError::InstallFailed("Application bundle has no parent directory".to_string())
    })?;
    let staging_dir = parent_dir.join(STAGING_DIR_NAME);
    let backup_path = bundle_path.with_extension("app.old");

    if staging_dir.exists() {
        fs::remove_dir_all(&staging_dir)?;
    }
    if backup_path.exists() {
        fs::remove_dir_all(&backup_path)?;
    }
    fs::create_dir_all(&staging_dir).map_err(|err| {
        UpdaterError::InstallFailed(format!(
            "Insufficient permissions to stage update in '{}': {err}",
            parent_dir.display()
        ))
    })?;

    zip_extract(&verified_zip.to_path_buf(), &staging_dir).map_err(|err| {
        let _ = fs::remove_dir_all(&staging_dir);
        UpdaterError::InstallFailed(format!("Failed extracting macOS update archive: {err}"))
    })?;

    let staged_bundle = match locate_staged_bundle(&staging_dir) {
        Ok(path) => path,
        Err(err) => {
            let _ = fs::remove_dir_all(&staging_dir);
            return Err(err);
        }
    };

    let main_binary = staged_bundle.join("Contents").join("MacOS").join("Moosync");
    let info_plist = staged_bundle.join("Contents").join("Info.plist");
    if !main_binary.is_file() || !info_plist.is_file() {
        let _ = fs::remove_dir_all(&staging_dir);
        return Err(UpdaterError::InstallFailed(
            "Extracted .app bundle is missing Contents/MacOS/Moosync or Contents/Info.plist"
                .to_string(),
        ));
    }

    set_unix_mode(&main_binary, 0o755);
    set_unix_mode(
        &staged_bundle
            .join("Contents")
            .join("Frameworks")
            .join("libmoosync_webview.dylib"),
        0o644,
    );

    if bundle_path.exists() {
        fs::rename(bundle_path, &backup_path).map_err(|err| {
            let _ = fs::remove_dir_all(&staging_dir);
            UpdaterError::InstallFailed(format!("Failed backing up current app bundle: {err}"))
        })?;
    }

    if let Err(err) = fs::rename(&staged_bundle, bundle_path) {
        tracing::error!("Failed moving updated app bundle into place: {:?}", err);
        if backup_path.exists()
            && let Err(rollback_err) = fs::rename(&backup_path, bundle_path)
        {
            tracing::error!("Failed rolling back app bundle backup: {:?}", rollback_err);
        }
        let _ = fs::remove_dir_all(&staging_dir);
        return Err(UpdaterError::InstallFailed(format!(
            "Failed installing updated app bundle: {err}"
        )));
    }

    if let Err(err) = fs::remove_dir_all(&staging_dir) {
        tracing::error!("Failed removing macOS staging directory: {:?}", err);
    }
    Ok(())
}

#[tracing::instrument(level = "debug", skip_all)]
pub fn cleanup_macos_staging(bundle_path: &Path) -> Result<(), UpdaterError> {
    let backup_path = bundle_path.with_extension("app.old");
    if backup_path.exists() {
        fs::remove_dir_all(&backup_path)?;
    }
    if let Some(parent_dir) = bundle_path.parent() {
        let staging_dir = parent_dir.join(STAGING_DIR_NAME);
        if staging_dir.exists() {
            fs::remove_dir_all(&staging_dir)?;
        }
    }
    Ok(())
}

#[cfg(target_os = "macos")]
pub struct MacOsUpdaterContext;

#[cfg(target_os = "macos")]
impl UpdaterContext for MacOsUpdaterContext {
    #[tracing::instrument(level = "debug", skip_all)]
    fn detect_install_kind(&self) -> InstallKind {
        let exe_path = match std::env::current_exe() {
            Ok(path) => path,
            Err(err) => {
                tracing::error!("Failed determining current executable path: {:?}", err);
                return InstallKind::Unsupported {
                    reason: "Unable to locate executable".to_string(),
                };
            }
        };
        let canonical =
            find_enclosing_app_bundle(&exe_path).and_then(|bundle| bundle.canonicalize().ok());
        classify_macos_install(&exe_path, canonical.as_deref())
    }

    #[tracing::instrument(level = "info", skip_all)]
    fn apply_update(
        &self,
        install_kind: &InstallKind,
        verified_artifact: &Path,
    ) -> Result<UpdateApplyResult, UpdaterError> {
        let InstallKind::MacOsAppBundle { bundle_path } = install_kind else {
            return Err(UpdaterError::UnsupportedInstall(
                install_kind.source_label(),
            ));
        };

        stage_and_swap_app_bundle(bundle_path, verified_artifact)?;

        let pid = std::process::id().to_string();
        std::process::Command::new("/bin/sh")
            .args([
                "-c",
                "while kill -0 \"$1\" 2>/dev/null; do sleep 0.2; done; open -n \"$2\"",
                "_",
                &pid,
                &bundle_path.to_string_lossy(),
            ])
            .spawn()
            .map_err(|err| {
                UpdaterError::InstallFailed(format!("Failed scheduling app relaunch: {err}"))
            })?;

        Ok(UpdateApplyResult::ReadyToQuit)
    }

    #[tracing::instrument(level = "debug", skip_all)]
    fn cleanup_previous_update(&self, install_kind: &InstallKind) -> Result<(), UpdaterError> {
        if let InstallKind::MacOsAppBundle { bundle_path } = install_kind {
            cleanup_macos_staging(bundle_path)?;
        }
        Ok(())
    }
}
