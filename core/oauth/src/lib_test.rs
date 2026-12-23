use std::{
    path::PathBuf,
    sync::{Arc, Mutex},
};

use assertables::{assert_none, assert_some_eq_x};
use async_trait::async_trait;
use extensions_proto::moosync::types::{
    ExtensionManifest, ManifestPermissions, OauthCallbackRequest, OauthCallbackResponse,
    PerformAccountLoginRequest, PerformAccountLoginResponse, WebviewKeyPermission,
    WebviewLoginConfig, WebviewStorageKind,
};
use tracing_test::traced_test;

use crate::{
    LoginFlow, OauthError, OauthExtensionDispatcher, OauthManager,
    webview::models::WebviewThemeColors,
};

struct MockDispatcher {
    manifest: ExtensionManifest,
    login_response: PerformAccountLoginResponse,
    captured_callback: Arc<Mutex<Option<OauthCallbackRequest>>>,
}

#[async_trait]
impl OauthExtensionDispatcher for MockDispatcher {
    #[tracing::instrument(level = "debug", skip_all)]
    fn get_manifest(&self, _package_name: &str) -> Result<ExtensionManifest, OauthError> {
        Ok(self.manifest.clone())
    }

    #[tracing::instrument(level = "debug", skip_all)]
    fn get_extension_path(&self, _package_name: &str) -> Result<PathBuf, OauthError> {
        Ok(PathBuf::from("/tmp/mock_ext"))
    }

    #[tracing::instrument(level = "debug", skip_all)]
    async fn perform_account_login(
        &self,
        _package_name: &str,
        _request: PerformAccountLoginRequest,
    ) -> Result<PerformAccountLoginResponse, OauthError> {
        Ok(self.login_response.clone())
    }

    #[tracing::instrument(level = "debug", skip_all)]
    async fn oauth_callback(
        &self,
        _package_name: &str,
        request: OauthCallbackRequest,
    ) -> Result<OauthCallbackResponse, OauthError> {
        *self.captured_callback.lock().unwrap() = Some(request);
        Ok(OauthCallbackResponse {
            extra_content: None,
        })
    }
}

#[tracing::instrument(level = "debug", skip_all)]
fn manifest_with_cookie_key() -> ExtensionManifest {
    ExtensionManifest {
        package_name: "app.moosync.sample".to_string(),
        display_name: "Sample".to_string(),
        permissions: Some(ManifestPermissions {
            webview_keys: vec![WebviewKeyPermission {
                storage: WebviewStorageKind::WebviewStorageCookie as i32,
                origin: "https://music.example.com".to_string(),
                key: "session".to_string(),
                database: None,
                store: None,
                justification: "Session auth".to_string(),
            }],
            ..Default::default()
        }),
        ..Default::default()
    }
}

#[test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
fn test_oauth_manager_register_and_find_host() {
    let manager = OauthManager::new();

    manager.register_path("package_a".to_string(), "spotify".to_string());
    manager.register_path("package_b".to_string(), "moosync://youtube".to_string());

    assert_some_eq_x!(manager.find_package_for_host("spotify"), "package_a");
    assert_some_eq_x!(manager.find_package_for_host("youtube"), "package_b");
    assert_none!(manager.find_package_for_host("unknown"));
}

#[test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
fn test_oauth_manager_register_path_fallback() {
    let manager = OauthManager::new();

    manager.register_path("pkg_fallback".to_string(), "://fallback_host/".to_string());

    assert_some_eq_x!(
        manager.find_package_for_host("fallback_host"),
        "pkg_fallback"
    );
}

#[test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
fn test_oauth_manager_find_host_for_package() {
    let manager = OauthManager::new();

    manager.register_path("pkg_multi".to_string(), "first_host".to_string());
    manager.register_path("pkg_multi".to_string(), "second_host".to_string());

    let found_host = manager.find_host_for_package("pkg_multi");
    assert!(matches!(
        found_host.as_deref(),
        Some("first_host") | Some("second_host")
    ));
    assert_some_eq_x!(manager.find_package_for_host("first_host"), "pkg_multi");
    assert_some_eq_x!(manager.find_package_for_host("second_host"), "pkg_multi");
    assert_none!(manager.find_host_for_package("unknown_pkg"));
}

#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_start_account_login_returns_external_browser_when_no_webview_requested() {
    let manager = OauthManager::new();
    manager.set_dispatcher(Arc::new(MockDispatcher {
        manifest: manifest_with_cookie_key(),
        login_response: PerformAccountLoginResponse {
            url: "https://music.example.com/oauth".to_string(),
            device_code: Some("ABCD".to_string()),
            extra_content: None,
            webview: None,
        },
        captured_callback: Arc::new(Mutex::new(None)),
    }));

    let flow = manager
        .start_account_login("app.moosync.sample", "acc_1", WebviewThemeColors::default())
        .await
        .unwrap();

    assert!(matches!(
        flow,
        LoginFlow::ExternalBrowser {
            package_name,
            url,
            device_code: Some(code),
        } if package_name == "app.moosync.sample"
            && url == "https://music.example.com/oauth"
            && code == "ABCD"
    ));
}

#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_start_account_login_returns_extra_content_when_markdown_present() {
    let manager = OauthManager::new();
    manager.set_dispatcher(Arc::new(MockDispatcher {
        manifest: manifest_with_cookie_key(),
        login_response: PerformAccountLoginResponse {
            url: String::new(),
            device_code: None,
            extra_content: Some("# Pair Device".to_string()),
            webview: None,
        },
        captured_callback: Arc::new(Mutex::new(None)),
    }));

    let flow = manager
        .start_account_login("app.moosync.sample", "acc_1", WebviewThemeColors::default())
        .await
        .unwrap();

    assert!(matches!(
        flow,
        LoginFlow::ExtraContent { markdown, .. } if markdown == "# Pair Device"
    ));
}

#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_start_account_login_returns_webview_consent_when_requested() {
    let manager = OauthManager::new();
    manager.set_dispatcher(Arc::new(MockDispatcher {
        manifest: manifest_with_cookie_key(),
        login_response: PerformAccountLoginResponse {
            url: "https://music.example.com/login".to_string(),
            device_code: None,
            extra_content: None,
            webview: Some(WebviewLoginConfig::default()),
        },
        captured_callback: Arc::new(Mutex::new(None)),
    }));

    let flow = manager
        .start_account_login("app.moosync.sample", "acc_1", WebviewThemeColors::default())
        .await
        .unwrap();

    assert!(matches!(
        flow,
        LoginFlow::WebviewConsentRequired { spec, .. }
            if spec.allowed_keys.len() == 1 && spec.allowed_keys[0].key == "session"
    ));
}

#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_cancel_webview_login_removes_pending_session() {
    let manager = OauthManager::new();
    manager.set_dispatcher(Arc::new(MockDispatcher {
        manifest: manifest_with_cookie_key(),
        login_response: PerformAccountLoginResponse {
            url: "https://music.example.com/login".to_string(),
            webview: Some(WebviewLoginConfig::default()),
            ..Default::default()
        },
        captured_callback: Arc::new(Mutex::new(None)),
    }));
    let LoginFlow::WebviewConsentRequired { session_id, .. } = manager
        .start_account_login("app.moosync.sample", "acc_1", WebviewThemeColors::default())
        .await
        .unwrap()
    else {
        panic!("expected WebviewConsentRequired");
    };

    manager.cancel_webview_login(&session_id);
    let result = manager.confirm_webview_login(&session_id).await;

    assert!(matches!(result, Err(OauthError::SessionNotFound(_))));
}

#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_handle_oauth_callback_invokes_dispatcher() {
    let captured = Arc::new(Mutex::new(None));
    let manager = OauthManager::new();
    manager.set_dispatcher(Arc::new(MockDispatcher {
        manifest: manifest_with_cookie_key(),
        login_response: PerformAccountLoginResponse::default(),
        captured_callback: Arc::clone(&captured),
    }));
    manager.register_path("app.moosync.sample".to_string(), "sample_auth".to_string());

    let result = manager
        .handle_oauth_callback("moosync://sample_auth?code=abc")
        .await;

    assert!(result.is_ok());
    assert_eq!(
        captured.lock().unwrap().as_ref().unwrap().callback_uri,
        "moosync://sample_auth?code=abc"
    );
}
