use std::{
    fs, io,
    path::{Path, PathBuf},
};

use zip_extensions::zip_extract::zip_extract;

#[cfg(target_os = "linux")]
use crate::{context::UpdaterContext, models::UpdateApplyResult};
use crate::{errors::UpdaterError, models::InstallKind};

pub const PORTABLE_MARKER_FILE: &str = ".moosync-portable";
const STAGING_DIR_NAME: &str = ".moosync-update-staging";
const WEBVIEW_LIBRARY_NAME: &str = "libmoosync_webview.so";

#[derive(Debug, Clone, Default)]
pub struct LinuxEnvProbe {
    pub flatpak_id: Option<String>,
    pub has_flatpak_info: bool,
    pub snap: Option<String>,
    pub appimage: Option<PathBuf>,
    pub has_portable_marker: bool,
}

#[tracing::instrument(level = "debug", skip_all)]
fn is_system_install_path(exe_path: &Path) -> bool {
    exe_path.starts_with("/usr/bin")
        || exe_path.starts_with("/usr/local/bin")
        || exe_path.starts_with("/bin")
        || exe_path.starts_with("/opt")
}

#[tracing::instrument(level = "debug", skip_all)]
pub fn classify_linux_install(exe_path: &Path, probe: &LinuxEnvProbe) -> InstallKind {
    if probe.flatpak_id.as_deref().is_some_and(|v| !v.is_empty()) || probe.has_flatpak_info {
        return InstallKind::ManagedByPackageManager {
            manager: "Flatpak".to_string(),
        };
    }
    if probe.snap.as_deref().is_some_and(|v| !v.is_empty()) {
        return InstallKind::ManagedByPackageManager {
            manager: "Snap".to_string(),
        };
    }
    if let Some(appimage_path) = probe.appimage.as_ref()
        && !appimage_path.as_os_str().is_empty()
    {
        return InstallKind::LinuxAppImage {
            appimage_path: appimage_path.clone(),
        };
    }
    if exe_path.starts_with("/nix/store/") {
        return InstallKind::ManagedByPackageManager {
            manager: "Nix".to_string(),
        };
    }
    if probe.has_portable_marker && !is_system_install_path(exe_path) {
        let install_dir = exe_path
            .parent()
            .map(Path::to_path_buf)
            .unwrap_or_else(|| PathBuf::from("."));
        return InstallKind::LinuxPortable { install_dir };
    }
    if is_system_install_path(exe_path) {
        return InstallKind::ManagedByPackageManager {
            manager: "System Package Manager".to_string(),
        };
    }
    InstallKind::Unsupported {
        reason: "Development build".to_string(),
    }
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
fn appimage_staged_path(appimage_path: &Path) -> PathBuf {
    let file_name = appimage_path
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("Moosync.AppImage");
    appimage_path.with_file_name(format!(".{file_name}.new"))
}

#[tracing::instrument(level = "debug", skip_all)]
pub fn replace_appimage(
    appimage_path: &Path,
    verified_appimage: &Path,
) -> Result<(), UpdaterError> {
    let staged_path = appimage_staged_path(appimage_path);
    fs::copy(verified_appimage, &staged_path)?;
    set_unix_mode(&staged_path, 0o755);
    fs::rename(&staged_path, appimage_path).map_err(|err| {
        let _ = fs::remove_file(&staged_path);
        UpdaterError::InstallFailed(format!("Failed replacing AppImage: {err}"))
    })?;
    Ok(())
}

#[tracing::instrument(level = "debug", skip_all)]
fn swap_file_with_backup(staged: &Path, target: &Path, backup: &Path) -> Result<(), UpdaterError> {
    if let Err(err) = fs::remove_file(backup)
        && err.kind() != io::ErrorKind::NotFound
    {
        tracing::error!(
            "Failed removing stale backup '{}': {:?}",
            backup.display(),
            err
        );
    }
    if target.exists() {
        fs::rename(target, backup)?;
    }
    if let Err(err) = fs::rename(staged, target) {
        if backup.exists()
            && let Err(rollback_err) = fs::rename(backup, target)
        {
            tracing::error!(
                "Failed rolling back '{}': {:?}",
                backup.display(),
                rollback_err
            );
        }
        return Err(UpdaterError::InstallFailed(format!(
            "Failed replacing '{}': {err}",
            target.display()
        )));
    }
    Ok(())
}

#[tracing::instrument(level = "debug", skip_all)]
pub fn replace_linux_portable(install_dir: &Path, verified_zip: &Path) -> Result<(), UpdaterError> {
    let staging_dir = install_dir.join(STAGING_DIR_NAME);
    if staging_dir.exists() {
        fs::remove_dir_all(&staging_dir)?;
    }
    fs::create_dir_all(&staging_dir)?;

    zip_extract(&verified_zip.to_path_buf(), &staging_dir).map_err(|err| {
        let _ = fs::remove_dir_all(&staging_dir);
        UpdaterError::InstallFailed(format!("Failed extracting Linux portable archive: {err}"))
    })?;

    let staged_binary = staging_dir.join("moosync");
    let staged_webview = staging_dir.join(WEBVIEW_LIBRARY_NAME);
    let staged_marker = staging_dir.join(PORTABLE_MARKER_FILE);
    if !staged_binary.is_file() || !staged_webview.is_file() || !staged_marker.is_file() {
        let _ = fs::remove_dir_all(&staging_dir);
        return Err(UpdaterError::InstallFailed(
            "Portable update archive is missing moosync, libmoosync_webview.so, or .moosync-portable"
                .to_string(),
        ));
    }

    set_unix_mode(&staged_binary, 0o755);
    set_unix_mode(&staged_webview, 0o644);

    let target_binary = install_dir.join("moosync");
    let backup_binary = install_dir.join("moosync.old");
    let target_webview = install_dir.join(WEBVIEW_LIBRARY_NAME);
    let backup_webview = install_dir.join(format!("{WEBVIEW_LIBRARY_NAME}.old"));

    if let Err(err) = swap_file_with_backup(&staged_binary, &target_binary, &backup_binary) {
        let _ = fs::remove_dir_all(&staging_dir);
        return Err(err);
    }
    if let Err(err) = swap_file_with_backup(&staged_webview, &target_webview, &backup_webview) {
        if backup_binary.exists()
            && let Err(rollback_err) = fs::rename(&backup_binary, &target_binary)
        {
            tracing::error!("Failed rolling back moosync binary: {:?}", rollback_err);
        }
        let _ = fs::remove_dir_all(&staging_dir);
        return Err(err);
    }

    let marker_path = install_dir.join(PORTABLE_MARKER_FILE);
    if !marker_path.exists() {
        fs::rename(&staged_marker, &marker_path)?;
    }

    if let Err(err) = fs::remove_dir_all(&staging_dir) {
        tracing::error!(
            "Failed removing Linux portable staging directory: {:?}",
            err
        );
    }
    Ok(())
}

#[tracing::instrument(level = "debug", skip_all)]
pub fn cleanup_linux_artifacts(install_kind: &InstallKind) -> Result<(), UpdaterError> {
    match install_kind {
        InstallKind::LinuxAppImage { appimage_path } => {
            let staged = appimage_staged_path(appimage_path);
            if staged.exists() {
                fs::remove_file(&staged)?;
            }
        }
        InstallKind::LinuxPortable { install_dir } => {
            let staging_dir = install_dir.join(STAGING_DIR_NAME);
            if staging_dir.exists() {
                fs::remove_dir_all(&staging_dir)?;
            }
            for name in ["moosync.old", "libmoosync_webview.so.old"] {
                let backup = install_dir.join(name);
                if backup.exists() {
                    fs::remove_file(&backup)?;
                }
            }
        }
        _ => {}
    }
    Ok(())
}

#[cfg(target_os = "linux")]
pub struct LinuxUpdaterContext;

#[cfg(target_os = "linux")]
impl UpdaterContext for LinuxUpdaterContext {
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
        let appimage = std::env::var_os("APPIMAGE")
            .map(PathBuf::from)
            .filter(|path| path.is_file());
        let has_portable_marker = exe_path
            .parent()
            .is_some_and(|dir| dir.join(PORTABLE_MARKER_FILE).is_file());
        let probe = LinuxEnvProbe {
            flatpak_id: std::env::var("FLATPAK_ID").ok(),
            has_flatpak_info: Path::new("/.flatpak-info").exists(),
            snap: std::env::var("SNAP").ok(),
            appimage,
            has_portable_marker,
        };
        classify_linux_install(&exe_path, &probe)
    }

    #[tracing::instrument(level = "info", skip_all)]
    fn apply_update(
        &self,
        install_kind: &InstallKind,
        verified_artifact: &Path,
    ) -> Result<UpdateApplyResult, UpdaterError> {
        let relaunch_target = match install_kind {
            InstallKind::LinuxAppImage { appimage_path } => {
                replace_appimage(appimage_path, verified_artifact)?;
                appimage_path.clone()
            }
            InstallKind::LinuxPortable { install_dir } => {
                replace_linux_portable(install_dir, verified_artifact)?;
                install_dir.join("moosync")
            }
            other => return Err(UpdaterError::UnsupportedInstall(other.source_label())),
        };

        let pid = std::process::id().to_string();
        std::process::Command::new("/bin/sh")
            .args([
                "-c",
                "while kill -0 \"$1\" 2>/dev/null; do sleep 0.2; done; exec \"$2\"",
                "_",
                &pid,
                &relaunch_target.to_string_lossy(),
            ])
            .env_remove("APPIMAGE")
            .env_remove("APPDIR")
            .env_remove("ARGV0")
            .spawn()
            .map_err(|err| {
                UpdaterError::InstallFailed(format!("Failed scheduling Linux relaunch: {err}"))
            })?;

        Ok(UpdateApplyResult::ReadyToQuit)
    }

    #[tracing::instrument(level = "debug", skip_all)]
    fn cleanup_previous_update(&self, install_kind: &InstallKind) -> Result<(), UpdaterError> {
        cleanup_linux_artifacts(install_kind)
    }
}
