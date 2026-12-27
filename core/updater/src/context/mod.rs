use std::{path::Path, sync::Arc};

use types::plugin::PluginContext;

use crate::{
    errors::UpdaterError,
    models::{InstallKind, UpdateApplyResult},
};

pub mod android;
pub mod linux;
pub mod macos;
pub mod windows;

#[cfg(test)]
mod android_test;
#[cfg(test)]
mod linux_test;
#[cfg(test)]
mod macos_test;
#[cfg(test)]
mod windows_test;

pub trait UpdaterContext: Send + Sync {
    fn detect_install_kind(&self) -> InstallKind;

    #[tracing::instrument(level = "debug", skip_all)]
    fn target_arch(&self) -> &'static str { std::env::consts::ARCH }

    fn apply_update(
        &self,
        install_kind: &InstallKind,
        verified_artifact: &Path,
    ) -> Result<UpdateApplyResult, UpdaterError>;

    fn cleanup_previous_update(&self, install_kind: &InstallKind) -> Result<(), UpdaterError>;

    #[tracing::instrument(level = "debug", skip_all)]
    fn open_install_permission_settings(&self) -> Result<(), UpdaterError> { Ok(()) }
}

#[tracing::instrument(level = "debug", skip_all)]
pub fn default_context(_plugin_context: &PluginContext) -> Arc<dyn UpdaterContext> {
    #[cfg(target_os = "windows")]
    {
        return Arc::new(windows::WindowsUpdaterContext);
    }
    #[cfg(target_os = "macos")]
    {
        return Arc::new(macos::MacOsUpdaterContext);
    }
    #[cfg(target_os = "linux")]
    {
        return Arc::new(linux::LinuxUpdaterContext);
    }
    #[cfg(target_os = "android")]
    {
        return Arc::new(android::AndroidUpdaterContext::new(
            _plugin_context.android_context.clone(),
        ));
    }
    #[cfg(not(any(
        target_os = "windows",
        target_os = "macos",
        target_os = "linux",
        target_os = "android"
    )))]
    {
        Arc::new(FallbackUpdaterContext)
    }
}

#[cfg(not(any(
    target_os = "windows",
    target_os = "macos",
    target_os = "linux",
    target_os = "android"
)))]
struct FallbackUpdaterContext;

#[cfg(not(any(
    target_os = "windows",
    target_os = "macos",
    target_os = "linux",
    target_os = "android"
)))]
impl UpdaterContext for FallbackUpdaterContext {
    #[tracing::instrument(level = "debug", skip_all)]
    fn detect_install_kind(&self) -> InstallKind {
        InstallKind::Unsupported {
            reason: format!("Unsupported OS: {}", std::env::consts::OS),
        }
    }

    #[tracing::instrument(level = "debug", skip_all)]
    fn apply_update(
        &self,
        _install_kind: &InstallKind,
        _verified_artifact: &Path,
    ) -> Result<UpdateApplyResult, UpdaterError> {
        Err(UpdaterError::UnsupportedInstall(
            std::env::consts::OS.to_string(),
        ))
    }

    #[tracing::instrument(level = "debug", skip_all)]
    fn cleanup_previous_update(&self, _install_kind: &InstallKind) -> Result<(), UpdaterError> {
        Ok(())
    }
}
