use std::collections::HashSet;

use assertables::assert_ok;
use extensions_proto::moosync::types::{
    ExtensionBuild, ExtensionManifest, ExtensionRegistryManifest,
};
use preferences::keys::{EXTENSION_REGISTRIES, PreferenceItemExt};
use preferences_proto::moosync::types::{
    PreferenceItem, PreferenceValue, StringList, preference_value::Value,
};
use prost::Message;
use rstest::{fixture, rstest};
use tempdir::TempDir;
use tracing_test::traced_test;
use types::plugin::PluginContext;
use wiremock::{
    Mock, MockServer, ResponseTemplate,
    matchers::{method, path},
};

use crate::{
    StateManager,
    hooks::default_extensions::{
        DefaultExtension, DefaultExtensionsHook, PLAYLIST_CACHE, ProvisionStatus, TASTE_EXPLORER,
    },
};

struct TestContext {
    _tmp: TempDir,
    state_manager: StateManager,
}

#[fixture]
#[tracing::instrument(level = "debug", skip_all)]
fn context() -> TestContext {
    let tmp = TempDir::new("default_extensions_test").unwrap();
    let test_dir = tmp.path().to_path_buf();
    let state_manager = StateManager::new_with_context(PluginContext {
        data_dir: test_dir.clone(),
        cache_dir: test_dir.clone(),
        tmp_dir: test_dir,
        #[cfg(target_os = "android")]
        android_context: types::android::AndroidJNIContext::default(),
    })
    .unwrap();
    TestContext {
        _tmp: tmp,
        state_manager,
    }
}

impl TestContext {
    #[tracing::instrument(level = "debug", skip_all)]
    fn is_provisioned(&self, extension: &DefaultExtension) -> bool {
        self.state_manager
            .get_preference_config()
            .load(extension.provisioned)
            .value::<bool>()
            .unwrap_or(false)
    }

    #[tracing::instrument(level = "debug", skip_all)]
    fn mark_provisioned(&self, extension: &DefaultExtension) {
        let mut preference = PreferenceItem::clone(extension.provisioned);
        preference.value = Some(PreferenceValue {
            value: Some(Value::BoolValue(true)),
        });
        assert_ok!(self.state_manager.get_preference_config().save(preference));
    }
}

#[rstest]
#[case(TASTE_EXPLORER)]
#[case(PLAYLIST_CACHE)]
#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_unreachable_registry_is_retried(
    context: TestContext,
    #[case] extension: DefaultExtension,
) {
    let status = DefaultExtensionsHook::provision(&context.state_manager, &extension).await;

    assert_eq!(status, ProvisionStatus::Retry);
    assert!(!context.is_provisioned(&extension));
}

#[rstest]
#[case(TASTE_EXPLORER)]
#[case(PLAYLIST_CACHE)]
#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_extension_removed_by_the_user_is_not_installed_again(
    context: TestContext,
    #[case] extension: DefaultExtension,
) {
    context.mark_provisioned(&extension);

    let status = DefaultExtensionsHook::provision(&context.state_manager, &extension).await;

    assert_eq!(status, ProvisionStatus::Done);
}

#[rstest]
#[case(TASTE_EXPLORER)]
#[case(PLAYLIST_CACHE)]
#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_removed_official_registry_is_not_polled(
    context: TestContext,
    #[case] extension: DefaultExtension,
) {
    let mut preference = EXTENSION_REGISTRIES.clone();
    preference.value = Some(PreferenceValue {
        value: Some(Value::ListValue(StringList {
            values: vec!["https://example.com/manifest.pb".to_string()],
        })),
    });
    assert_ok!(
        context
            .state_manager
            .get_preference_config()
            .save(preference)
    );

    let status = DefaultExtensionsHook::provision(&context.state_manager, &extension).await;

    assert_eq!(status, ProvisionStatus::Waiting);
}

#[rstest]
#[case(TASTE_EXPLORER)]
#[case(PLAYLIST_CACHE)]
#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_other_registries_cannot_provide_the_extension(
    context: TestContext,
    #[case] extension: DefaultExtension,
) {
    let server = MockServer::start().await;
    let registry = ExtensionRegistryManifest {
        name: "third-party".to_string(),
        extensions: vec![ExtensionManifest {
            package_name: extension.package_name.to_string(),
            version: "99.0.0".to_string(),
            builds: vec![ExtensionBuild {
                url: Some("taste.msxt".to_string()),
                ..Default::default()
            }],
            ..Default::default()
        }],
        ..Default::default()
    };
    Mock::given(method("GET"))
        .and(path("/manifest.pb"))
        .respond_with(ResponseTemplate::new(200).set_body_bytes(registry.encode_to_vec()))
        .mount(&server)
        .await;
    let extensions = context.state_manager.get_extension_handler();
    let registries = HashSet::from([format!("{}/manifest.pb", server.uri())]);
    assert_ok!(extensions.fetch_remote_manifests(registries).await);

    let status = DefaultExtensionsHook::provision(&context.state_manager, &extension).await;

    assert_eq!(status, ProvisionStatus::Retry);
    assert!(extensions.get_install_progress().is_empty());
    assert_eq!(server.received_requests().await.unwrap().len(), 1);
}

#[rstest]
#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_one_missing_extension_keeps_the_hook_going(context: TestContext) {
    context.mark_provisioned(&TASTE_EXPLORER);

    let status = DefaultExtensionsHook::provision_all(&context.state_manager).await;

    assert_eq!(status, ProvisionStatus::Retry);
}

#[rstest]
#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_hook_ends_once_every_extension_is_provisioned(context: TestContext) {
    context.mark_provisioned(&TASTE_EXPLORER);
    context.mark_provisioned(&PLAYLIST_CACHE);

    let status = DefaultExtensionsHook::provision_all(&context.state_manager).await;

    assert_eq!(status, ProvisionStatus::Done);
}
