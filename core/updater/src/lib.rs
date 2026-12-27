use std::{
    path::PathBuf,
    sync::{
        Arc, RwLock,
        atomic::{AtomicBool, Ordering},
    },
};

use reqwest::Client;
use types::{
    APP_VERSION,
    plugin::{Plugin, PluginContext},
    subscription::{CancelHandle, SubscriberList},
};

use crate::{
    context::{
        UpdaterContext,
        android::{AndroidInstallCallback, subscribe_android_callbacks},
        default_context,
    },
    downloader::download_verified_artifact,
    errors::UpdaterError,
    manifest::check_for_release,
    models::{
        InstallKind, UpdateApplyResult, UpdateInfo, UpdaterConfig, UpdaterSnapshot, UpdaterStatus,
    },
};

pub mod context;
pub mod downloader;
pub mod errors;
pub mod manifest;
pub mod models;
pub mod verify;

#[cfg(test)]
mod downloader_test;
#[cfg(test)]
mod lib_test;
#[cfg(test)]
mod lib_test_smoke;
#[cfg(test)]
mod manifest_test;
#[cfg(test)]
mod models_test;
#[cfg(test)]
mod verify_test;

struct UpdaterStateStore {
    snapshot: RwLock<UpdaterSnapshot>,
    subscribers: SubscriberList<UpdaterSnapshot>,
}

impl UpdaterStateStore {
    #[tracing::instrument(level = "debug", skip_all)]
    fn new(current_version: String, install_kind: InstallKind) -> Self {
        let initial_status = if install_kind.is_supported() {
            UpdaterStatus::Idle
        } else {
            UpdaterStatus::Unsupported {
                label: install_kind.source_label(),
            }
        };
        Self {
            snapshot: RwLock::new(UpdaterSnapshot {
                current_version,
                install_kind,
                status: initial_status,
            }),
            subscribers: SubscriberList::new(),
        }
    }

    #[tracing::instrument(level = "debug", skip_all)]
    fn snapshot(&self) -> UpdaterSnapshot {
        match self.snapshot.read() {
            Ok(guard) => guard.clone(),
            Err(poisoned) => {
                tracing::error!("UpdaterStateStore read lock poisoned");
                poisoned.into_inner().clone()
            }
        }
    }

    #[tracing::instrument(level = "debug", skip_all)]
    fn set_status(&self, status: UpdaterStatus) {
        let updated = match self.snapshot.write() {
            Ok(mut guard) => {
                guard.status = status;
                guard.clone()
            }
            Err(poisoned) => {
                tracing::error!("UpdaterStateStore write lock poisoned");
                let mut guard = poisoned.into_inner();
                guard.status = status;
                guard.clone()
            }
        };
        self.subscribers.emit(updated);
    }

    #[tracing::instrument(level = "debug", skip_all)]
    fn subscribe<F>(&self, subscriber: F) -> CancelHandle
    where
        F: Fn(UpdaterSnapshot) + Send + Sync + 'static,
    {
        self.subscribers.listen(subscriber)
    }

    #[tracing::instrument(level = "debug", skip_all)]
    fn active_update_info(&self) -> Option<UpdateInfo> {
        let snap = self.snapshot();
        match snap.status {
            UpdaterStatus::Available(info)
            | UpdaterStatus::Downloading { info, .. }
            | UpdaterStatus::Verifying { info }
            | UpdaterStatus::Installing { info }
            | UpdaterStatus::NeedsPermission { info, .. }
            | UpdaterStatus::ReadyToQuit { info } => Some(info),
            UpdaterStatus::Error {
                available_update, ..
            } => available_update,
            _ => None,
        }
    }

    #[tracing::instrument(level = "debug", skip_all)]
    fn pending_permission_artifact(&self) -> Option<(UpdateInfo, PathBuf)> {
        match self.snapshot().status {
            UpdaterStatus::NeedsPermission {
                info,
                downloaded_path,
            } => Some((info, downloaded_path)),
            _ => None,
        }
    }
}

pub struct UpdaterHandler {
    cache_dir: PathBuf,
    context: Arc<dyn UpdaterContext>,
    config: UpdaterConfig,
    client: Client,
    state: Arc<UpdaterStateStore>,
    cancel_flag: Arc<AtomicBool>,
    in_progress: Arc<AtomicBool>,
    _android_callback_handle: CancelHandle,
}

impl Plugin for UpdaterHandler {
    #[tracing::instrument(level = "info", skip_all)]
    fn init(context: &PluginContext) -> Arc<Self> {
        let platform_context = default_context(context);
        Self::new_with_context(
            context.cache_dir.join("updates"),
            platform_context,
            UpdaterConfig::production(),
        )
    }
}

#[tracing::instrument(level = "debug", skip_all)]
fn apply_android_callback_to_state(
    event: AndroidInstallCallback,
    state: &UpdaterStateStore,
    context: &Arc<dyn UpdaterContext>,
) {
    match event {
        AndroidInstallCallback::InstallResult {
            success,
            status,
            message,
        } => {
            if success {
                tracing::info!("Android package update installed successfully (status={status})");
                state.set_status(UpdaterStatus::Idle);
                return;
            }
            tracing::error!("Android package update failed (status={status}): {message}");
            let available_update = state.active_update_info();
            state.set_status(UpdaterStatus::Error {
                message,
                available_update,
            });
        }
        AndroidInstallCallback::PermissionResult { granted } => {
            let Some((info, downloaded_path)) = state.pending_permission_artifact() else {
                return;
            };
            if !granted {
                tracing::warn!("Android install-unknown-apps permission was not granted");
                return;
            }
            let install_kind = state.snapshot().install_kind;
            state.set_status(UpdaterStatus::Installing { info: info.clone() });
            match context.apply_update(&install_kind, &downloaded_path) {
                Ok(UpdateApplyResult::ReadyToQuit) => {
                    state.set_status(UpdaterStatus::ReadyToQuit { info });
                }
                Ok(UpdateApplyResult::HandedOffToSystem) => {
                    tracing::info!("Android update installer handed off to system");
                }
                Ok(UpdateApplyResult::NeedsPermission) => {
                    state.set_status(UpdaterStatus::NeedsPermission {
                        info,
                        downloaded_path,
                    });
                }
                Err(err) => {
                    tracing::error!("Failed retrying Android update install: {:?}", err);
                    state.set_status(UpdaterStatus::Error {
                        message: err.to_string(),
                        available_update: Some(info),
                    });
                }
            }
        }
    }
}

#[plugin_macro::generate]
impl UpdaterHandler {
    #[tracing::instrument(level = "debug", skip_all)]
    pub fn new_with_context(
        cache_dir: PathBuf,
        context: Arc<dyn UpdaterContext>,
        config: UpdaterConfig,
    ) -> Arc<Self> {
        let install_kind = context.detect_install_kind();
        let state = Arc::new(UpdaterStateStore::new(
            APP_VERSION.to_string(),
            install_kind,
        ));
        let callback_state = state.clone();
        let callback_context = context.clone();
        let android_callback_handle = subscribe_android_callbacks(move |event| {
            apply_android_callback_to_state(event, &callback_state, &callback_context);
        });

        let client = Client::builder().build().unwrap_or_else(|err| {
            tracing::error!("Failed to build custom reqwest client: {:?}", err);
            Client::new()
        });

        Arc::new(Self {
            cache_dir,
            context,
            config,
            client,
            state,
            cancel_flag: Arc::new(AtomicBool::new(false)),
            in_progress: Arc::new(AtomicBool::new(false)),
            _android_callback_handle: android_callback_handle,
        })
    }

    #[tracing::instrument(level = "debug", skip_all)]
    pub fn current_version(&self) -> String { self.state.snapshot().current_version }

    #[tracing::instrument(level = "debug", skip_all)]
    pub fn install_kind(&self) -> InstallKind { self.state.snapshot().install_kind }

    #[tracing::instrument(level = "debug", skip_all)]
    pub fn is_supported(&self) -> bool { self.state.snapshot().install_kind.is_supported() }

    #[tracing::instrument(level = "debug", skip_all)]
    pub fn snapshot(&self) -> UpdaterSnapshot { self.state.snapshot() }

    #[tracing::instrument(level = "debug", skip_all)]
    pub fn subscribe(
        &self,
        subscriber: Box<dyn Fn(UpdaterSnapshot) + Send + Sync>,
    ) -> CancelHandle {
        self.state.subscribe(move |snapshot| subscriber(snapshot))
    }

    #[tracing::instrument(level = "debug", skip_all)]
    pub fn cleanup_previous_update(&self) {
        let kind = self.install_kind();
        if let Err(err) = self.context.cleanup_previous_update(&kind) {
            tracing::error!("Failed cleaning up previous update artifacts: {:?}", err);
        }
    }

    #[tracing::instrument(level = "info", skip_all)]
    pub async fn check_for_updates(
        &self,
        include_prereleases: bool,
    ) -> Result<Option<UpdateInfo>, UpdaterError> {
        self.check_for_updates_with_skip(include_prereleases, None)
            .await
    }

    #[tracing::instrument(level = "info", skip_all)]
    pub async fn check_for_updates_with_skip(
        &self,
        include_prereleases: bool,
        skipped_version: Option<&str>,
    ) -> Result<Option<UpdateInfo>, UpdaterError> {
        let snapshot = self.state.snapshot();
        if !snapshot.install_kind.is_supported() {
            return Err(UpdaterError::UnsupportedInstall(
                snapshot.install_kind.source_label(),
            ));
        }

        let Some(platform_key) = snapshot
            .install_kind
            .platform_key(self.context.target_arch())
        else {
            return Err(UpdaterError::PlatformAssetMissing(format!(
                "{} ({})",
                snapshot.install_kind.source_label(),
                self.context.target_arch()
            )));
        };

        if self
            .in_progress
            .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
            .is_err()
        {
            return Err(UpdaterError::AlreadyInProgress);
        }

        self.state.set_status(UpdaterStatus::Checking);
        let result = check_for_release(
            &self.client,
            &snapshot.current_version,
            platform_key,
            include_prereleases,
            &self.config,
        )
        .await;
        self.in_progress.store(false, Ordering::SeqCst);

        match result {
            Ok(Some(info)) => {
                if skipped_version
                    .is_some_and(|skipped| !skipped.is_empty() && skipped == info.version)
                {
                    tracing::info!("Ignoring skipped update version {}", info.version);
                    self.state.set_status(UpdaterStatus::UpToDate);
                    return Ok(None);
                }
                tracing::info!(
                    "Update available: {} -> {}",
                    info.current_version,
                    info.version
                );
                self.state
                    .set_status(UpdaterStatus::Available(info.clone()));
                Ok(Some(info))
            }
            Ok(None) => {
                tracing::info!("Moosync is up to date ({})", snapshot.current_version);
                self.state.set_status(UpdaterStatus::UpToDate);
                Ok(None)
            }
            Err(err) => {
                tracing::error!("Update check failed: {:?}", err);
                self.state.set_status(UpdaterStatus::Error {
                    message: err.to_string(),
                    available_update: None,
                });
                Err(err)
            }
        }
    }

    #[tracing::instrument(level = "info", skip_all)]
    pub async fn download_and_install(&self) -> Result<UpdateApplyResult, UpdaterError> {
        let install_kind = self.install_kind();
        if !install_kind.is_supported() {
            return Err(UpdaterError::UnsupportedInstall(
                install_kind.source_label(),
            ));
        }
        let Some(info) = self.state.active_update_info() else {
            return Err(UpdaterError::PlatformAssetMissing(
                "No update is currently available".to_string(),
            ));
        };

        if self
            .in_progress
            .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
            .is_err()
        {
            return Err(UpdaterError::AlreadyInProgress);
        }
        self.cancel_flag.store(false, Ordering::SeqCst);

        let progress_state = self.state.clone();
        let progress_info = info.clone();
        let download_result = download_verified_artifact(
            &self.client,
            &info,
            &self.cache_dir,
            &self.cancel_flag,
            move |downloaded_bytes, total_bytes| {
                progress_state.set_status(UpdaterStatus::Downloading {
                    info: progress_info.clone(),
                    downloaded_bytes,
                    total_bytes,
                });
            },
        )
        .await;

        let verified_path = match download_result {
            Ok(path) => path,
            Err(UpdaterError::Cancelled) => {
                self.in_progress.store(false, Ordering::SeqCst);
                self.state.set_status(UpdaterStatus::Available(info));
                return Err(UpdaterError::Cancelled);
            }
            Err(err) => {
                self.in_progress.store(false, Ordering::SeqCst);
                tracing::error!("Update download failed: {:?}", err);
                self.state.set_status(UpdaterStatus::Error {
                    message: err.to_string(),
                    available_update: Some(info),
                });
                return Err(err);
            }
        };

        self.state
            .set_status(UpdaterStatus::Verifying { info: info.clone() });
        self.state
            .set_status(UpdaterStatus::Installing { info: info.clone() });

        let apply_result = self.context.apply_update(&install_kind, &verified_path);
        self.in_progress.store(false, Ordering::SeqCst);

        match apply_result {
            Ok(UpdateApplyResult::ReadyToQuit) => {
                self.state.set_status(UpdaterStatus::ReadyToQuit { info });
                Ok(UpdateApplyResult::ReadyToQuit)
            }
            Ok(UpdateApplyResult::HandedOffToSystem) => Ok(UpdateApplyResult::HandedOffToSystem),
            Ok(UpdateApplyResult::NeedsPermission) => {
                self.state.set_status(UpdaterStatus::NeedsPermission {
                    info,
                    downloaded_path: verified_path,
                });
                Ok(UpdateApplyResult::NeedsPermission)
            }
            Err(err) => {
                tracing::error!("Failed applying update: {:?}", err);
                self.state.set_status(UpdaterStatus::Error {
                    message: err.to_string(),
                    available_update: Some(info),
                });
                Err(err)
            }
        }
    }

    #[tracing::instrument(level = "info", skip_all)]
    pub fn retry_install_after_permission(&self) -> Result<UpdateApplyResult, UpdaterError> {
        let Some((info, downloaded_path)) = self.state.pending_permission_artifact() else {
            return Err(UpdaterError::InstallFailed(
                "No pending update artifact waiting for permission".to_string(),
            ));
        };
        let install_kind = self.install_kind();
        self.state
            .set_status(UpdaterStatus::Installing { info: info.clone() });
        match self.context.apply_update(&install_kind, &downloaded_path) {
            Ok(UpdateApplyResult::ReadyToQuit) => {
                self.state.set_status(UpdaterStatus::ReadyToQuit { info });
                Ok(UpdateApplyResult::ReadyToQuit)
            }
            Ok(UpdateApplyResult::HandedOffToSystem) => Ok(UpdateApplyResult::HandedOffToSystem),
            Ok(UpdateApplyResult::NeedsPermission) => {
                self.state.set_status(UpdaterStatus::NeedsPermission {
                    info,
                    downloaded_path,
                });
                Ok(UpdateApplyResult::NeedsPermission)
            }
            Err(err) => {
                tracing::error!("Retry install failed: {:?}", err);
                self.state.set_status(UpdaterStatus::Error {
                    message: err.to_string(),
                    available_update: Some(info),
                });
                Err(err)
            }
        }
    }

    #[tracing::instrument(level = "debug", skip_all)]
    pub fn open_install_permission_settings(&self) -> Result<(), UpdaterError> {
        self.context.open_install_permission_settings()
    }

    #[tracing::instrument(level = "info", skip_all)]
    pub fn cancel_download(&self) { self.cancel_flag.store(true, Ordering::SeqCst); }

    #[tracing::instrument(level = "debug", skip_all)]
    pub fn clear_available_update(&self) {
        if self.is_supported() {
            self.state.set_status(UpdaterStatus::Idle);
        }
    }
}
