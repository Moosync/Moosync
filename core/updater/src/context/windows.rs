use std::{
    fs, io,
    path::{Path, PathBuf},
};

#[cfg(target_os = "windows")]
use crate::{context::UpdaterContext, models::UpdateApplyResult};
use crate::{errors::UpdaterError, models::InstallKind};

#[tracing::instrument(level = "debug", skip_all)]
pub fn classify_windows_install(exe_path: &Path, has_uninstaller: bool) -> InstallKind {
    let normalized = exe_path
        .to_string_lossy()
        .to_ascii_lowercase()
        .replace('/', "\\");
    if normalized.contains("\\windowsapps\\") {
        return InstallKind::ManagedByPackageManager {
            manager: "Microsoft Store".to_string(),
        };
    }
    if normalized.contains("\\scoop\\apps\\") {
        return InstallKind::ManagedByPackageManager {
            manager: "Scoop".to_string(),
        };
    }
    if has_uninstaller {
        let raw = exe_path.to_string_lossy();
        let install_dir = match raw.rfind(['\\', '/']) {
            Some(index) if index > 0 => PathBuf::from(&raw[..index]),
            _ => PathBuf::from("."),
        };
        return InstallKind::WindowsInstaller { install_dir };
    }
    InstallKind::WindowsPortable {
        exe_path: exe_path.to_path_buf(),
    }
}

#[tracing::instrument(level = "debug", skip_all)]
pub fn portable_backup_path(exe_path: &Path) -> PathBuf {
    let file_name = exe_path
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("Moosync.exe");
    exe_path.with_file_name(format!("{file_name}.old"))
}

#[tracing::instrument(level = "debug", skip_all)]
pub fn stage_portable_swap(
    exe_path: &Path,
    verified_artifact: &Path,
) -> Result<PathBuf, UpdaterError> {
    let file_name = exe_path
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("Moosync.exe");
    let staged_path = exe_path.with_file_name(format!("{file_name}.new"));
    let backup_path = portable_backup_path(exe_path);

    if let Err(err) = fs::remove_file(&backup_path)
        && err.kind() != io::ErrorKind::NotFound
    {
        tracing::error!(
            "Failed removing stale backup '{}': {:?}",
            backup_path.display(),
            err
        );
    }

    fs::copy(verified_artifact, &staged_path)?;

    if exe_path.exists() {
        fs::rename(exe_path, &backup_path).map_err(|err| {
            let _ = fs::remove_file(&staged_path);
            UpdaterError::InstallFailed(format!("Failed moving current executable aside: {err}"))
        })?;
    }

    if let Err(err) = fs::rename(&staged_path, exe_path) {
        tracing::error!("Failed promoting staged executable: {:?}", err);
        if backup_path.exists()
            && let Err(rollback_err) = fs::rename(&backup_path, exe_path)
        {
            tracing::error!("Failed rolling back executable backup: {:?}", rollback_err);
        }
        let _ = fs::remove_file(&staged_path);
        return Err(UpdaterError::InstallFailed(format!(
            "Failed replacing portable executable: {err}"
        )));
    }

    Ok(backup_path)
}

#[tracing::instrument(level = "debug", skip_all)]
pub fn cleanup_windows_backup(exe_path: &Path) -> Result<(), UpdaterError> {
    let backup_path = portable_backup_path(exe_path);
    match fs::remove_file(&backup_path) {
        Ok(()) => Ok(()),
        Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(err) => {
            tracing::error!(
                "Failed cleaning up Windows update backup '{}': {:?}",
                backup_path.display(),
                err
            );
            Err(UpdaterError::Io(err))
        }
    }
}

#[cfg(target_os = "windows")]
pub struct WindowsUpdaterContext;

#[cfg(target_os = "windows")]
#[link(name = "shell32")]
unsafe extern "system" {
    fn ShellExecuteW(
        hwnd: *mut std::ffi::c_void,
        operation: *const u16,
        file: *const u16,
        parameters: *const u16,
        directory: *const u16,
        show_cmd: i32,
    ) -> isize;
}

#[cfg(target_os = "windows")]
#[tracing::instrument(level = "debug", skip_all)]
fn to_wide_null(value: &str) -> Vec<u16> {
    use std::os::windows::ffi::OsStrExt;
    std::ffi::OsStr::new(value)
        .encode_wide()
        .chain(std::iter::once(0))
        .collect()
}

#[cfg(target_os = "windows")]
#[tracing::instrument(level = "info", skip_all)]
fn launch_elevated_nsis_installer(
    installer_path: &Path,
    install_dir: &Path,
) -> Result<(), UpdaterError> {
    let operation = to_wide_null("runas");
    let file = to_wide_null(&installer_path.to_string_lossy());
    let params = format!("/S /RELAUNCH /D={}", install_dir.to_string_lossy());
    let parameters = to_wide_null(&params);
    let directory = to_wide_null(&install_dir.to_string_lossy());

    let result = unsafe {
        ShellExecuteW(
            std::ptr::null_mut(),
            operation.as_ptr(),
            file.as_ptr(),
            parameters.as_ptr(),
            directory.as_ptr(),
            1,
        )
    };
    if result <= 32 {
        return Err(UpdaterError::InstallFailed(format!(
            "Failed to launch elevated installer (ShellExecuteW code {result})"
        )));
    }
    Ok(())
}

#[cfg(target_os = "windows")]
impl UpdaterContext for WindowsUpdaterContext {
    #[tracing::instrument(level = "debug", skip_all)]
    fn detect_install_kind(&self) -> InstallKind {
        let exe_path = match std::env::current_exe() {
            Ok(path) => path,
            Err(err) => {
                tracing::error!("Failed to determine current executable path: {:?}", err);
                return InstallKind::Unsupported {
                    reason: "Unable to locate executable".to_string(),
                };
            }
        };
        let has_uninstaller = exe_path
            .parent()
            .is_some_and(|dir| dir.join("Uninstall.exe").exists());
        classify_windows_install(&exe_path, has_uninstaller)
    }

    #[tracing::instrument(level = "info", skip_all)]
    fn apply_update(
        &self,
        install_kind: &InstallKind,
        verified_artifact: &Path,
    ) -> Result<UpdateApplyResult, UpdaterError> {
        match install_kind {
            InstallKind::WindowsInstaller { install_dir } => {
                launch_elevated_nsis_installer(verified_artifact, install_dir)?;
                Ok(UpdateApplyResult::ReadyToQuit)
            }
            InstallKind::WindowsPortable { exe_path } => {
                stage_portable_swap(exe_path, verified_artifact)?;
                std::process::Command::new(exe_path)
                    .spawn()
                    .map_err(|err| {
                        UpdaterError::InstallFailed(format!(
                            "Failed relaunching portable exe: {err}"
                        ))
                    })?;
                Ok(UpdateApplyResult::ReadyToQuit)
            }
            other => Err(UpdaterError::UnsupportedInstall(other.source_label())),
        }
    }

    #[tracing::instrument(level = "debug", skip_all)]
    fn cleanup_previous_update(&self, install_kind: &InstallKind) -> Result<(), UpdaterError> {
        if let InstallKind::WindowsPortable { exe_path } = install_kind {
            cleanup_windows_backup(exe_path)?;
        }
        Ok(())
    }
}
