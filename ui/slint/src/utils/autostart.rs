#[cfg(not(any(target_os = "android", target_os = "ios")))]
use auto_launch::{AutoLaunch, AutoLaunchBuilder, MacOSLaunchMode};

#[cfg(not(any(target_os = "android", target_os = "ios")))]
#[tracing::instrument(level = "debug", skip_all)]
pub fn get_auto_launch() -> Option<AutoLaunch> {
    let current_exe = match std::env::current_exe() {
        Ok(exe) => exe,
        Err(e) => {
            tracing::error!("Failed to get current executable path: {:?}", e);
            return None;
        }
    };

    let app_path = current_exe.to_string_lossy().to_string();
    match AutoLaunchBuilder::new()
        .set_app_name("Moosync")
        .set_app_path(&app_path)
        .set_macos_launch_mode(MacOSLaunchMode::LaunchAgent)
        .build()
    {
        Ok(auto) => Some(auto),
        Err(e) => {
            tracing::error!("Failed to build AutoLaunch instance: {:?}", e);
            None
        }
    }
}

#[tracing::instrument(level = "debug", skip_all)]
pub fn update_auto_startup(_enabled: bool) {
    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    {
        let Some(auto) = get_auto_launch() else {
            return;
        };

        if _enabled {
            if let Err(e) = auto.enable() {
                tracing::error!("Failed to enable auto startup: {:?}", e);
            }
        } else if let Err(e) = auto.disable() {
            tracing::error!("Failed to disable auto startup: {:?}", e);
        }
    }
}
