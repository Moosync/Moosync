use std::sync::OnceLock;

use types::subscription::{CancelHandle, SubscriberList};

use crate::models::InstallKind;

pub const OWN_ANDROID_PACKAGE: &str = "app.moosync.android";

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AndroidInstallCallback {
    InstallResult {
        success: bool,
        status: i32,
        message: String,
    },
    PermissionResult {
        granted: bool,
    },
}

static CALLBACKS: OnceLock<SubscriberList<AndroidInstallCallback>> = OnceLock::new();

#[tracing::instrument(level = "debug", skip_all)]
fn callback_list() -> &'static SubscriberList<AndroidInstallCallback> {
    CALLBACKS.get_or_init(SubscriberList::new)
}

#[tracing::instrument(level = "debug", skip_all)]
pub fn subscribe_android_callbacks<F>(subscriber: F) -> CancelHandle
where
    F: Fn(AndroidInstallCallback) + Send + Sync + 'static,
{
    callback_list().listen(subscriber)
}

#[tracing::instrument(level = "debug", skip_all)]
pub fn emit_android_callback(event: AndroidInstallCallback) { callback_list().emit(event); }

#[tracing::instrument(level = "debug", skip_all)]
pub fn classify_android_installer(installer: Option<&str>, own_package: &str) -> InstallKind {
    let normalized = installer.map(str::trim).unwrap_or_default();
    if normalized.is_empty()
        || normalized == own_package
        || matches!(
            normalized,
            "com.google.android.packageinstaller"
                | "com.android.packageinstaller"
                | "com.samsung.android.packageinstaller"
                | "com.miui.packageinstaller"
                | "com.oplus.appdetail"
                | "com.coloros.appdetail"
                | "com.android.shell"
        )
    {
        return InstallKind::AndroidManual;
    }

    let manager = match normalized {
        "com.android.vending" => "Google Play",
        "org.fdroid.fdroid"
        | "org.fdroid.basic"
        | "com.looker.droidify"
        | "com.machiav3lli.fdroid" => "F-Droid",
        "com.aurora.store" => "Aurora Store",
        "dev.imranr.obtainium" => "Obtainium",
        "com.sec.android.app.samsungapps" => "Galaxy Store",
        "com.amazon.venezia" => "Amazon Appstore",
        "app.accrescent.client" => "Accrescent",
        _ => "App Store",
    };

    InstallKind::ManagedByPackageManager {
        manager: manager.to_string(),
    }
}

#[cfg(target_os = "android")]
mod platform {
    use std::path::Path;

    use jni::{
        Env, EnvUnowned, NativeMethod, jni_str,
        objects::{JClass, JString},
        sys::{jboolean, jint},
    };
    use types::android::AndroidJNIContext;

    use super::{
        AndroidInstallCallback, OWN_ANDROID_PACKAGE, classify_android_installer,
        emit_android_callback,
    };
    use crate::{
        context::UpdaterContext,
        errors::UpdaterError,
        models::{InstallKind, UpdateApplyResult},
    };

    const UPDATE_INSTALL_RECEIVER_CLASS: &str = "app.moosync.android.UpdateInstallReceiver";

    #[tracing::instrument(level = "debug", skip_all)]
    pub extern "system" fn native_on_update_install_result(
        mut env: EnvUnowned,
        _class: JClass,
        success: jboolean,
        status: jint,
        message: JString,
    ) {
        let outcome = env.with_env(|env| -> Result<(), jni::errors::Error> {
            let message_str = message.try_to_string(env)?;
            emit_android_callback(AndroidInstallCallback::InstallResult {
                success,
                status,
                message: message_str,
            });
            Ok(())
        });
        outcome.resolve::<jni::errors::ThrowRuntimeExAndDefault>();
    }

    #[tracing::instrument(level = "debug", skip_all)]
    pub extern "system" fn native_on_install_permission_result(
        _env: EnvUnowned,
        _class: JClass,
        granted: jboolean,
    ) {
        emit_android_callback(AndroidInstallCallback::PermissionResult { granted });
    }

    #[tracing::instrument(level = "debug", skip_all)]
    pub fn register_updater_natives(
        env: &mut Env,
        class: &JClass,
    ) -> Result<(), jni::errors::Error> {
        let methods = [
            unsafe {
                NativeMethod::from_raw_parts(
                    jni_str!("nativeOnUpdateInstallResult"),
                    jni_str!("(ZILjava/lang/String;)V"),
                    native_on_update_install_result as *mut _,
                )
            },
            unsafe {
                NativeMethod::from_raw_parts(
                    jni_str!("nativeOnInstallPermissionResult"),
                    jni_str!("(Z)V"),
                    native_on_install_permission_result as *mut _,
                )
            },
        ];
        unsafe { env.register_native_methods(class, &methods) }
    }

    pub struct AndroidUpdaterContext {
        android_context: AndroidJNIContext,
    }

    impl AndroidUpdaterContext {
        #[tracing::instrument(level = "debug", skip_all)]
        pub fn new(android_context: AndroidJNIContext) -> Self { Self { android_context } }
    }

    impl UpdaterContext for AndroidUpdaterContext {
        #[tracing::instrument(level = "debug", skip_all)]
        fn detect_install_kind(&self) -> InstallKind {
            let installer: Result<String, _> = self.android_context.call_static(
                UPDATE_INSTALL_RECEIVER_CLASS,
                "getInstallerPackageName",
                &self.android_context.activity,
            );
            match installer {
                Ok(pkg) => classify_android_installer(Some(&pkg), OWN_ANDROID_PACKAGE),
                Err(err) => {
                    tracing::error!("Failed querying Android installer package: {:?}", err);
                    InstallKind::Unsupported {
                        reason: "Unable to determine install source".to_string(),
                    }
                }
            }
        }

        #[tracing::instrument(level = "info", skip_all)]
        fn apply_update(
            &self,
            install_kind: &InstallKind,
            verified_artifact: &Path,
        ) -> Result<UpdateApplyResult, UpdaterError> {
            if *install_kind != InstallKind::AndroidManual {
                return Err(UpdaterError::UnsupportedInstall(
                    install_kind.source_label(),
                ));
            }

            let can_install: bool = self
                .android_context
                .call_static(
                    UPDATE_INSTALL_RECEIVER_CLASS,
                    "canRequestPackageInstalls",
                    &self.android_context.activity,
                )
                .map_err(|err| {
                    UpdaterError::InstallFailed(format!(
                        "canRequestPackageInstalls failed: {err:?}"
                    ))
                })?;

            if !can_install {
                return Ok(UpdateApplyResult::NeedsPermission);
            }

            let apk_path = verified_artifact.to_string_lossy().to_string();
            let started: bool = self
                .android_context
                .call_static(
                    UPDATE_INSTALL_RECEIVER_CLASS,
                    "installApk",
                    (&self.android_context.activity, apk_path.as_str()),
                )
                .map_err(|err| {
                    UpdaterError::InstallFailed(format!("installApk failed: {err:?}"))
                })?;

            if !started {
                return Err(UpdaterError::InstallFailed(
                    "Android PackageInstaller session failed to start".to_string(),
                ));
            }

            Ok(UpdateApplyResult::HandedOffToSystem)
        }

        #[tracing::instrument(level = "debug", skip_all)]
        fn cleanup_previous_update(&self, _install_kind: &InstallKind) -> Result<(), UpdaterError> {
            Ok(())
        }

        #[tracing::instrument(level = "debug", skip_all)]
        fn open_install_permission_settings(&self) -> Result<(), UpdaterError> {
            self.android_context
                .call_static::<_, ()>(
                    UPDATE_INSTALL_RECEIVER_CLASS,
                    "openUnknownSourcesSettings",
                    &self.android_context.activity,
                )
                .map_err(|err| {
                    UpdaterError::InstallFailed(format!(
                        "openUnknownSourcesSettings failed: {err:?}"
                    ))
                })
        }
    }
}

#[cfg(target_os = "android")]
pub use platform::{AndroidUpdaterContext, register_updater_natives};
