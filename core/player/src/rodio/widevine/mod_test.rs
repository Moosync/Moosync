use std::{
    fs,
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
};

use tempdir::TempDir;

use super::{CdmSource, WidevineManager};

#[test]
#[tracing::instrument(level = "debug", skip_all)]
fn test_widevine_manager_streaming_only_host_memoization() {
    let tmp = TempDir::new("wv_manager_hosts").unwrap();
    let manager = WidevineManager::new(
        tmp.path().to_path_buf(),
        #[cfg(target_os = "android")]
        None,
    );

    assert!(!manager.is_streaming_only_host("lic.example.com"));
    manager.mark_streaming_only_host("LIC.Example.Com");

    assert!(manager.is_streaming_only_host("lic.example.com"));
    assert!(manager.is_streaming_only_host("LIC.EXAMPLE.COM"));
}

#[test]
#[tracing::instrument(level = "debug", skip_all)]
fn test_widevine_manager_custom_path_emits_status_change() {
    let tmp = TempDir::new("wv_manager_custom").unwrap();
    let cdm_file = tmp.path().join("libwidevinecdm.so");
    fs::write(&cdm_file, b"fake").unwrap();
    let manager = WidevineManager::new(
        tmp.path().to_path_buf(),
        #[cfg(target_os = "android")]
        None,
    );
    let events = Arc::new(AtomicUsize::new(0));
    let events_clone = Arc::clone(&events);
    let _handle = manager.on_status_changed.listen(move |_| {
        events_clone.fetch_add(1, Ordering::SeqCst);
    });

    manager.set_custom_path(Some(cdm_file.clone()));
    let status = manager.status();

    assert_eq!(events.load(Ordering::SeqCst), 1);
    assert_eq!(manager.custom_path().as_deref(), Some(cdm_file.as_path()));
    #[cfg(not(target_os = "android"))]
    assert_eq!(status.source, CdmSource::Custom);
    #[cfg(target_os = "android")]
    assert_eq!(status.source, CdmSource::BuiltIn);
}

#[cfg(not(target_os = "android"))]
#[test]
#[tracing::instrument(level = "debug", skip_all)]
fn test_widevine_manager_notify_consent_required() {
    let tmp = TempDir::new("wv_manager_consent").unwrap();
    let manager = WidevineManager::new(
        tmp.path().to_path_buf(),
        #[cfg(target_os = "android")]
        None,
    );
    let count = Arc::new(AtomicUsize::new(0));
    let count_clone = Arc::clone(&count);
    let _handle = manager.on_consent_requested.listen(move |()| {
        count_clone.fetch_add(1, Ordering::SeqCst);
    });

    manager.notify_consent_required();

    assert_eq!(count.load(Ordering::SeqCst), 1);
}
