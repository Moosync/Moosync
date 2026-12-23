#[cfg(target_os = "android")]
pub mod android;
#[cfg(not(target_os = "android"))]
pub mod desktop;

#[cfg(all(test, target_os = "android"))]
mod android_test;
#[cfg(all(test, not(target_os = "android")))]
mod desktop_test;
