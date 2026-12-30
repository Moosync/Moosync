#[cfg(target_os = "android")]
pub mod android;
#[cfg(not(any(target_os = "android", target_os = "ios")))]
pub mod desktop;
#[cfg(target_os = "ios")]
pub mod ios;

#[cfg(all(test, target_os = "android"))]
mod android_test;
#[cfg(all(test, not(any(target_os = "android", target_os = "ios"))))]
mod desktop_test;
