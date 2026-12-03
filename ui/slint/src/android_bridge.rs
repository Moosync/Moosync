use std::{cell::RefCell, sync::Mutex, time::Duration};

use jni::{
    Env, EnvUnowned, NativeMethod, jni_str,
    objects::{JClass, JString},
    sys::{jboolean, jfloat},
};
use slint::{ComponentHandle, Weak};

use crate::{MainWindow, SettingsPages, SettingsState, Theme};

static PENDING_WINDOW_INSETS: Mutex<Option<(f32, f32)>> = Mutex::new(None);

thread_local! {
    static MAIN_WINDOW: RefCell<Option<Weak<MainWindow>>> = const { RefCell::new(None) };
}

#[tracing::instrument(level = "debug", skip_all)]
fn apply_insets_to_window(main_window: &MainWindow, top_dp: f32, bottom_dp: f32) {
    tracing::info!(
        "apply_insets_to_window: top_dp={}, bottom_dp={}",
        top_dp,
        bottom_dp
    );
    let theme = main_window.global::<Theme>();
    theme.set_mobileTopBarPaddingTop(top_dp.max(24.0));
    theme.set_mobileBottomBarPaddingBottom(bottom_dp.max(0.0));
}

#[tracing::instrument(level = "debug", skip_all)]
pub fn set_main_window(main_window: &MainWindow) {
    MAIN_WINDOW.with(|cell| {
        *cell.borrow_mut() = Some(main_window.as_weak());
    });
    match PENDING_WINDOW_INSETS.lock() {
        Ok(guard) => {
            if let Some((top_dp, bottom_dp)) = *guard {
                apply_insets_to_window(main_window, top_dp, bottom_dp);
            }
        }
        Err(err) => {
            tracing::error!("Failed to lock PENDING_WINDOW_INSETS: {:?}", err);
        }
    }
}

#[tracing::instrument(level = "debug", skip_all)]
pub fn with_main_window<F: FnOnce(&MainWindow) + Send + 'static>(callback: F) {
    if let Err(err) = slint::invoke_from_event_loop(move || {
        MAIN_WINDOW.with(|cell| {
            if let Some(main_window) = cell.borrow().as_ref().and_then(|weak| weak.upgrade()) {
                callback(&main_window);
            }
        });
    }) {
        tracing::error!("Failed to dispatch callback to Slint event loop: {:?}", err);
    }
}

#[tracing::instrument(level = "debug", skip_all)]
pub extern "system" fn native_on_window_insets_changed(
    _env: EnvUnowned,
    _class: JClass,
    top_dp: jfloat,
    bottom_dp: jfloat,
) {
    match PENDING_WINDOW_INSETS.lock() {
        Ok(mut guard) => {
            *guard = Some((top_dp, bottom_dp));
        }
        Err(err) => {
            tracing::error!("Failed to lock PENDING_WINDOW_INSETS: {:?}", err);
        }
    }

    if let Err(err) = slint::invoke_from_event_loop(move || {
        MAIN_WINDOW.with(|cell| {
            if let Some(main_window) = cell.borrow().as_ref().and_then(|weak| weak.upgrade()) {
                apply_insets_to_window(&main_window, top_dp, bottom_dp);
            }
        });
    }) {
        tracing::debug!(
            "Could not dispatch window insets to Slint event loop yet: {:?}",
            err
        );
    }
}

#[tracing::instrument(level = "debug", skip_all)]
pub extern "system" fn native_on_back_pressed(_env: EnvUnowned, _class: JClass) -> jboolean {
    let (tx, rx) = std::sync::mpsc::channel();
    let res = slint::invoke_from_event_loop(move || {
        let handled = crate::pages::handle_native_back_press();
        let _ = tx.send(handled);
    });
    if res.is_err() {
        return false;
    }
    rx.recv_timeout(Duration::from_millis(500)).unwrap_or(false)
}

#[tracing::instrument(level = "debug", skip_all)]
pub extern "system" fn native_on_deep_link(mut env: EnvUnowned, _class: JClass, url: JString) {
    let outcome = env.with_env(|env| -> Result<(), jni::errors::Error> {
        let url_str = url.try_to_string(env)?;
        if url_str == "moosync://settings/cache" {
            with_main_window(|main_window| {
                let settings = main_window.global::<SettingsState>();
                settings.set_show_settings(true);
                settings.set_active_page(SettingsPages::Cache);
            });
            return Ok(());
        }
        crate::accounts::on_deep_link(url_str);
        Ok(())
    });
    outcome.resolve::<jni::errors::ThrowRuntimeExAndDefault>();
}

#[tracing::instrument(level = "debug", skip_all)]
pub extern "system" fn native_on_directory_picked(
    mut env: EnvUnowned,
    _class: JClass,
    path: JString,
) {
    let outcome = env.with_env(|env| -> Result<(), jni::errors::Error> {
        let path_str = path.try_to_string(env)?;
        crate::settings::on_directory_picked(path_str);
        Ok(())
    });
    outcome.resolve::<jni::errors::ThrowRuntimeExAndDefault>();
}

#[tracing::instrument(level = "debug", skip_all)]
pub extern "system" fn native_on_file_picked(mut env: EnvUnowned, _class: JClass, path: JString) {
    let outcome = env.with_env(|env| -> Result<(), jni::errors::Error> {
        let path_str = path.try_to_string(env)?;
        crate::settings::on_file_picked(path_str);
        Ok(())
    });
    outcome.resolve::<jni::errors::ThrowRuntimeExAndDefault>();
}

#[tracing::instrument(level = "debug", skip_all)]
pub fn register_ui_natives(env: &mut Env, class: &JClass) -> Result<(), jni::errors::Error> {
    let methods = [
        unsafe {
            NativeMethod::from_raw_parts(
                jni_str!("nativeOnBackPressed"),
                jni_str!("()Z"),
                native_on_back_pressed as *mut _,
            )
        },
        unsafe {
            NativeMethod::from_raw_parts(
                jni_str!("nativeOnDeepLink"),
                jni_str!("(Ljava/lang/String;)V"),
                native_on_deep_link as *mut _,
            )
        },
        unsafe {
            NativeMethod::from_raw_parts(
                jni_str!("nativeOnDirectoryPicked"),
                jni_str!("(Ljava/lang/String;)V"),
                native_on_directory_picked as *mut _,
            )
        },
        unsafe {
            NativeMethod::from_raw_parts(
                jni_str!("nativeOnFilePicked"),
                jni_str!("(Ljava/lang/String;)V"),
                native_on_file_picked as *mut _,
            )
        },
        unsafe {
            NativeMethod::from_raw_parts(
                jni_str!("nativeOnWindowInsetsChanged"),
                jni_str!("(FF)V"),
                native_on_window_insets_changed as *mut _,
            )
        },
    ];
    unsafe { env.register_native_methods(class, &methods) }
}

#[unsafe(no_mangle)]
#[tracing::instrument(level = "debug", skip_all)]
pub unsafe extern "system" fn JNI_OnLoad(
    raw_vm: *mut jni::sys::JavaVM,
    _reserved: *mut std::ffi::c_void,
) -> jni::sys::jint {
    let vm = unsafe { jni::JavaVM::from_raw(raw_vm) };
    let outcome = vm.attach_current_thread(|env| {
        state_manager::android::register_all_natives(env, &[&register_ui_natives])
    });
    match outcome {
        Ok(_) => {
            tracing::info!("JNI_OnLoad: successfully registered all native methods");
            jni::sys::JNI_VERSION_1_6
        }
        Err(e) => {
            tracing::error!("JNI_OnLoad: failed to register native methods: {:?}", e);
            jni::sys::JNI_ERR
        }
    }
}
