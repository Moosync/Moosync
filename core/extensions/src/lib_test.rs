use std::{
    any::Any,
    collections::{HashMap, HashSet},
    fs,
    process::Command,
    sync::{
        Arc, Mutex,
        atomic::{AtomicUsize, Ordering},
    },
    time::Duration,
};

use assertables::assert_is_empty;
use extensions_proto::moosync::types::{ExtensionAccountDetail, ExtensionBuild, ExtensionManifest};
use preferences_proto::moosync::types::PreferenceItem;
use prost::Message;
use rstest::{fixture, rstest};
use songs_proto::moosync::types::{Album, Artist, Genre, GetSongOptions, Playlist, Song};
use tempdir::TempDir;
use tokio::{sync::Notify, time::timeout};
use tracing_test::traced_test;
use wiremock::{Mock, MockServer, ResponseTemplate, matchers::method};
use zip_extensions::zip_writer::zip_create_from_directory;

use crate::{
    ExtensionHandler, ExtensionInfo, MANIFEST_FILE, MANIFEST_SIGNATURE_FILE, RegistryKeyStorage,
    ReplyHandler, errors::ExtensionError, panic_payload_message, signing::compute_sha256_hex,
};

struct DummyReply;
impl ReplyHandler for DummyReply {
    #[tracing::instrument(level = "debug", skip_all)]
    fn get_song(&self, _: &str, _: GetSongOptions) -> Result<Vec<Song>, ExtensionError> {
        Ok(vec![])
    }
    #[tracing::instrument(level = "debug", skip_all)]
    fn get_albums(&self, _: &str, _: Album, _: bool) -> Result<Vec<Album>, ExtensionError> {
        Ok(vec![])
    }
    fn get_artists(&self, _: &str, _: Artist, _: bool) -> Result<Vec<Artist>, ExtensionError> {
        Ok(vec![])
    }
    fn get_genres(&self, _: &str, _: Genre, _: bool) -> Result<Vec<Genre>, ExtensionError> {
        Ok(vec![])
    }
    fn get_playlists(
        &self,
        _: &str,
        _: Playlist,
        _: bool,
    ) -> Result<Vec<Playlist>, ExtensionError> {
        Ok(vec![])
    }
    #[tracing::instrument(level = "debug", skip_all)]
    fn get_current_song(&self, _: &str) -> Result<Option<Song>, ExtensionError> { Ok(None) }
    #[tracing::instrument(level = "debug", skip_all)]
    fn get_player_state(&self, _: &str) -> Result<i32, ExtensionError> { Ok(0) }
    #[tracing::instrument(level = "debug", skip_all)]
    fn get_volume(&self, _: &str) -> Result<f64, ExtensionError> { Ok(1.0) }
    #[tracing::instrument(level = "debug", skip_all)]
    fn get_time(&self, _: &str) -> Result<f64, ExtensionError> { Ok(0.0) }
    #[tracing::instrument(level = "debug", skip_all)]
    fn get_queue(&self, _: &str) -> Result<(Vec<Song>, usize), ExtensionError> { Ok((vec![], 0)) }
    #[tracing::instrument(level = "debug", skip_all)]
    fn get_preference(
        &self,
        _: &str,
        _: &str,
    ) -> Result<Option<extensions_proto::struct_proto::google::protobuf::Value>, ExtensionError>
    {
        Ok(None)
    }
    #[tracing::instrument(level = "debug", skip_all)]
    fn set_preference(
        &self,
        _: &str,
        _: &str,
        _: extensions_proto::struct_proto::google::protobuf::Value,
    ) -> Result<bool, ExtensionError> {
        Ok(true)
    }
    #[tracing::instrument(level = "debug", skip_all)]
    fn get_secure(
        &self,
        _: &str,
        _: &str,
    ) -> Result<Option<extensions_proto::struct_proto::google::protobuf::Value>, ExtensionError>
    {
        Ok(None)
    }
    #[tracing::instrument(level = "debug", skip_all)]
    fn set_secure(
        &self,
        _: &str,
        _: &str,
        _: extensions_proto::struct_proto::google::protobuf::Value,
    ) -> Result<bool, ExtensionError> {
        Ok(true)
    }
    #[tracing::instrument(level = "debug", skip_all)]
    fn add_songs(&self, _: &str, _: Vec<Song>) -> Result<Vec<Song>, ExtensionError> { Ok(vec![]) }
    #[tracing::instrument(level = "debug", skip_all)]
    fn remove_song(&self, _: &str, _: Song) -> Result<bool, ExtensionError> { Ok(true) }
    #[tracing::instrument(level = "debug", skip_all)]
    fn update_song(&self, _: &str, s: Song) -> Result<Song, ExtensionError> { Ok(s) }
    #[tracing::instrument(level = "debug", skip_all)]
    fn add_playlist(&self, _: &str, _: Playlist) -> Result<String, ExtensionError> {
        Ok("".to_string())
    }
    #[tracing::instrument(level = "debug", skip_all)]
    fn add_to_playlist(&self, _: &str, _: String, _: Vec<Song>) -> Result<bool, ExtensionError> {
        Ok(true)
    }
    #[tracing::instrument(level = "debug", skip_all)]
    fn register_oauth(&self, _: &str, _: String) -> Result<bool, ExtensionError> { Ok(true) }
    #[tracing::instrument(level = "debug", skip_all)]
    fn open_external_url(&self, _: &str, _: String) -> Result<bool, ExtensionError> { Ok(true) }
    #[tracing::instrument(level = "debug", skip_all)]
    fn set_account(&self, _: &str, _: ExtensionAccountDetail) -> Result<bool, ExtensionError> {
        Ok(true)
    }
    #[tracing::instrument(level = "debug", skip_all)]
    fn register_user_preference(
        &self,
        _: &str,
        _: Vec<PreferenceItem>,
    ) -> Result<bool, ExtensionError> {
        Ok(true)
    }
    #[tracing::instrument(level = "debug", skip_all)]
    fn unregister_user_preference(&self, _: &str, _: Vec<String>) -> Result<bool, ExtensionError> {
        Ok(true)
    }
    #[tracing::instrument(level = "debug", skip_all)]
    fn extensions_updated(&self, _: &str) -> Result<(), ExtensionError> { Ok(()) }
    #[tracing::instrument(level = "debug", skip_all)]
    fn get_app_version(&self, _: &str) -> Result<String, ExtensionError> { Ok("1.0.0".to_string()) }
    #[tracing::instrument(level = "debug", skip_all)]
    fn get_cache(&self, _: &str, _: &str) -> Result<Option<Vec<u8>>, ExtensionError> { Ok(None) }
    #[tracing::instrument(level = "debug", skip_all)]
    fn set_cache(
        &self,
        _: &str,
        _: &str,
        _: Vec<u8>,
        _: Option<u64>,
    ) -> Result<bool, ExtensionError> {
        Ok(true)
    }
}

struct TestHandlerContext {
    pub _temp_dir: TempDir,
    pub handler: ExtensionHandler,
}

#[fixture]
#[tracing::instrument(level = "debug", skip_all)]
fn handler_context() -> TestHandlerContext {
    let temp_dir = TempDir::new("moosync_ext_lib").expect("failed to create temp dir");
    let ext_dir = temp_dir.path().join("exts");
    let tmp_dir = temp_dir.path().join("tmp");
    let cache_dir = temp_dir.path().join("cache");
    fs::create_dir_all(&ext_dir).unwrap();
    fs::create_dir_all(&tmp_dir).unwrap();
    fs::create_dir_all(&cache_dir).unwrap();

    let handler = ExtensionHandler::new(ext_dir, tmp_dir, cache_dir);
    handler.set_reply_handler(Arc::new(DummyReply));
    TestHandlerContext {
        _temp_dir: temp_dir,
        handler,
    }
}

#[rstest]
#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_extension_handler_init_and_get_all(handler_context: TestHandlerContext) {
    let TestHandlerContext { handler, .. } = handler_context;

    let all = handler.get_all_extensions().await;

    assert_is_empty!(&all);
    assert!(!handler.has_updates());
}

#[rstest]
#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_extension_handler_check_for_updates_v1(handler_context: TestHandlerContext) {
    let ext_dir = handler_context.handler.extensions_dir.join("app.test.ext");
    fs::create_dir_all(&ext_dir).unwrap();
    let manifest = extensions_proto::moosync::types::ExtensionManifest {
        package_name: "app.test.ext".to_string(),
        display_name: "Test Extension".to_string(),
        version: "1.0.0".to_string(),
        extension_entry: "main.wasm".to_string(),
        icon: "icon.png".to_string(),
        author: Some("Tester".to_string()),
        ..Default::default()
    };
    fs::write(
        ext_dir.join("manifest.pb"),
        prost::Message::encode_to_vec(&manifest),
    )
    .unwrap();
    let empty_wasm = vec![0x00, 0x61, 0x73, 0x6d, 0x01, 0x00, 0x00, 0x00];
    fs::write(ext_dir.join("main.wasm"), empty_wasm.clone()).unwrap();
    let lock_data = extensions_proto::moosync::types::ExtensionLockData {
        registry: "local".to_string(),
    };
    fs::write(
        ext_dir.join("extension.lock"),
        prost::Message::encode_to_vec(&lock_data),
    )
    .unwrap();
    handler_context
        .handler
        .load_extension(&ext_dir.join("manifest.pb"), true)
        .await
        .unwrap();

    let remote_manifests = vec![extensions_proto::moosync::types::ExtensionManifest {
        moosync_extension: false,
        display_name: "Test Extension".to_string(),
        extension_entry: "".to_string(),
        author: None,
        package_name: "app.test.ext".to_string(),
        version: "1.1.0".to_string(),
        icon: "".to_string(),
        permissions: None,
        description: None,
        registry: Some("default".to_string()),
        builds: vec![extensions_proto::moosync::types::ExtensionBuild {
            url: Some("https://example.com/test_ext.msxt".to_string()),
            ..Default::default()
        }],
        scopes: vec![],
    }];
    handler_context
        .handler
        .set_remote_manifests(remote_manifests);

    let has_updates = handler_context.handler.check_for_updates();
    let updatables = handler_context.handler.get_updatable_extensions();

    assert!(has_updates);
    assert!(handler_context.handler.has_updates());
    assert_eq!(updatables.len(), 1);
    assert_eq!(updatables[0].package_name, "app.test.ext");
    assert_eq!(updatables[0].version, "1.1.0");
}

#[rstest]
#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_extension_handler_check_for_updates_older_remote(
    handler_context: TestHandlerContext,
) {
    let ext_dir = handler_context.handler.extensions_dir.join("app.test.ext");
    fs::create_dir_all(&ext_dir).unwrap();
    let manifest = extensions_proto::moosync::types::ExtensionManifest {
        package_name: "app.test.ext".to_string(),
        display_name: "Test Extension".to_string(),
        version: "1.2.0".to_string(),
        extension_entry: "main.wasm".to_string(),
        icon: "icon.png".to_string(),
        author: Some("Tester".to_string()),
        ..Default::default()
    };
    fs::write(
        ext_dir.join("manifest.pb"),
        prost::Message::encode_to_vec(&manifest),
    )
    .unwrap();
    let empty_wasm = vec![0x00, 0x61, 0x73, 0x6d, 0x01, 0x00, 0x00, 0x00];
    fs::write(ext_dir.join("main.wasm"), empty_wasm.clone()).unwrap();
    let lock_data = extensions_proto::moosync::types::ExtensionLockData {
        registry: "local".to_string(),
    };
    fs::write(
        ext_dir.join("extension.lock"),
        prost::Message::encode_to_vec(&lock_data),
    )
    .unwrap();
    handler_context
        .handler
        .load_extension(&ext_dir.join("manifest.pb"), true)
        .await
        .unwrap();

    let remote_manifests = vec![extensions_proto::moosync::types::ExtensionManifest {
        moosync_extension: false,
        display_name: "Test Extension".to_string(),
        extension_entry: "".to_string(),
        author: None,
        package_name: "app.test.ext".to_string(),
        version: "1.1.0".to_string(),
        icon: "".to_string(),
        permissions: None,
        description: None,
        registry: Some("default".to_string()),
        builds: vec![extensions_proto::moosync::types::ExtensionBuild {
            url: Some("https://example.com/test_ext.msxt".to_string()),
            ..Default::default()
        }],
        scopes: vec![],
    }];
    handler_context
        .handler
        .set_remote_manifests(remote_manifests);

    let has_updates = handler_context.handler.check_for_updates();
    let updatables = handler_context.handler.get_updatable_extensions();

    assert!(!has_updates);
    assert!(!handler_context.handler.has_updates());
    assert_is_empty!(&updatables);
}

#[rstest]
#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_extension_handler_update_all_extensions_no_updates(
    handler_context: TestHandlerContext,
) {
    let res = handler_context.handler.update_all_extensions().await;
    assert!(res.is_ok());
    assert!(!handler_context.handler.has_updates());
}

#[rstest]
#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_extension_handler_update_all_extensions_failed(handler_context: TestHandlerContext) {
    let ext_dir = handler_context.handler.extensions_dir.join("app.test.ext");
    fs::create_dir_all(&ext_dir).unwrap();
    let manifest = extensions_proto::moosync::types::ExtensionManifest {
        package_name: "app.test.ext".to_string(),
        display_name: "Test Extension".to_string(),
        version: "1.0.0".to_string(),
        extension_entry: "main.wasm".to_string(),
        icon: "icon.png".to_string(),
        author: Some("Tester".to_string()),
        ..Default::default()
    };
    fs::write(
        ext_dir.join("manifest.pb"),
        prost::Message::encode_to_vec(&manifest),
    )
    .unwrap();
    let empty_wasm = vec![0x00, 0x61, 0x73, 0x6d, 0x01, 0x00, 0x00, 0x00];
    fs::write(ext_dir.join("main.wasm"), empty_wasm).unwrap();
    let lock_data = extensions_proto::moosync::types::ExtensionLockData {
        registry: "local".to_string(),
    };
    fs::write(
        ext_dir.join("extension.lock"),
        prost::Message::encode_to_vec(&lock_data),
    )
    .unwrap();
    handler_context
        .handler
        .load_extension(&ext_dir.join("manifest.pb"), true)
        .await
        .unwrap();

    let remote_manifests = vec![extensions_proto::moosync::types::ExtensionManifest {
        moosync_extension: false,
        display_name: "Test Extension".to_string(),
        extension_entry: "".to_string(),
        author: None,
        package_name: "app.test.ext".to_string(),
        version: "1.1.0".to_string(),
        icon: "".to_string(),
        permissions: None,
        description: None,
        registry: Some("default".to_string()),
        builds: vec![extensions_proto::moosync::types::ExtensionBuild {
            url: Some("http://127.0.0.1:9/non_existent.msxt".to_string()),
            ..Default::default()
        }],
        scopes: vec![],
    }];
    handler_context
        .handler
        .set_remote_manifests(remote_manifests);
    handler_context.handler.check_for_updates();
    assert!(handler_context.handler.has_updates());

    let res = handler_context.handler.update_all_extensions().await;
    assert!(res.is_err());
    assert!(handler_context.handler.has_updates());
}

#[rstest]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
fn test_extension_info_methods_and_traits() {
    use std::{
        collections::hash_map::DefaultHasher,
        hash::{Hash, Hasher},
    };

    let local_info =
        crate::ExtensionInfo::Local(extensions_proto::moosync::types::ExtensionDetail {
            package_name: "test.pkg".to_string(),
            ..Default::default()
        });
    let remote_info =
        crate::ExtensionInfo::Remote(extensions_proto::moosync::types::ExtensionManifest {
            package_name: "test.pkg".to_string(),
            ..Default::default()
        });
    let path_info = crate::ExtensionInfo::LocalPath(std::path::PathBuf::from("/some/path"));

    assert_eq!(local_info.package_name(), "test.pkg");
    assert_eq!(remote_info.package_name(), "test.pkg");
    assert_eq!(path_info.package_name(), "");

    assert_eq!(local_info, remote_info);
    assert_ne!(local_info, path_info);

    let mut h1 = DefaultHasher::new();
    local_info.hash(&mut h1);
    let mut h2 = DefaultHasher::new();
    remote_info.hash(&mut h2);
    assert_eq!(h1.finish(), h2.finish());
}

#[rstest]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
fn test_extension_handler_triggers(handler_context: TestHandlerContext) {
    let handler = &handler_context.handler;

    handler.trigger_accounts_updated(Some("acc_1".to_string()));
    handler.trigger_accounts_updated(None);
    handler.trigger_preferences_updated("pkg.name".to_string());

    assert_eq!(handler.get_active_extensions().len(), 0);
}

#[rstest]
#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_extension_handler_get_active_and_toggle(handler_context: TestHandlerContext) {
    let ext_dir = handler_context.handler.extensions_dir.join("active_ext");
    fs::create_dir_all(&ext_dir).unwrap();
    let manifest = extensions_proto::moosync::types::ExtensionManifest {
        package_name: "app.test.active".to_string(),
        display_name: "Active Extension".to_string(),
        version: "1.0.0".to_string(),
        extension_entry: "main.wasm".to_string(),
        builds: vec![],
        scopes: vec![extensions_proto::moosync::types::ScopePermission {
            scope: extensions_proto::moosync::types::ExtensionProviderScope::Search as i32,
            justification: "Search".to_string(),
        }],
        ..Default::default()
    };
    fs::write(
        ext_dir.join("manifest.pb"),
        prost::Message::encode_to_vec(&manifest),
    )
    .unwrap();
    fs::write(ext_dir.join("main.wasm"), b"wasm bytes").unwrap();

    let handler = &handler_context.handler;
    handler
        .load_extension(&ext_dir.join("manifest.pb"), true)
        .await
        .unwrap();

    let ext = handler.get_extension("app.test.active");
    assert!(ext.is_ok());

    use futures::StreamExt;

    use crate::extension::ExtensionGroupExt;

    let scoped_group = handler
        .get_extensions_with_scope(extensions_proto::moosync::types::ExtensionProviderScope::Search)
        .await;
    let scoped: Vec<_> = scoped_group.with(|ext| async move { ext }).collect().await;
    assert_eq!(scoped.len(), 1);

    let all = handler.get_all_extensions().await;
    assert_eq!(all.len(), 1);

    let ext_arc = ext.unwrap();
    assert_eq!(handler.get_active_extensions().len(), 0);

    let detail = ext_arc.get_extension_detail();
    let toggle_res = handler
        .toggle_extension(crate::ExtensionInfo::Local(detail))
        .await;
    assert!(toggle_res.is_ok());
    assert!(handler.get_extension("app.test.active").is_err());

    let invalid_toggle = handler
        .toggle_extension(crate::ExtensionInfo::Remote(manifest))
        .await;
    assert!(invalid_toggle.is_err());
}

#[rstest]
#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_extension_version_and_installation(handler_context: TestHandlerContext) {
    let handler = &handler_context.handler;
    let temp_dir = TempDir::new("ext_version_test").unwrap();
    let valid_dir = temp_dir.path().join("valid");
    fs::create_dir_all(&valid_dir).unwrap();
    let manifest = extensions_proto::moosync::types::ExtensionManifest {
        moosync_extension: true,
        package_name: "app.test.zip".to_string(),
        display_name: "Zip Extension".to_string(),
        version: "2.3.4".to_string(),
        extension_entry: "main.wasm".to_string(),
        ..Default::default()
    };
    fs::write(
        valid_dir.join("manifest.pb"),
        prost::Message::encode_to_vec(&manifest),
    )
    .unwrap();
    fs::write(valid_dir.join("main.wasm"), b"wasm bytes").unwrap();

    let local_install = handler
        .install_extension(crate::ExtensionInfo::Local(
            extensions_proto::moosync::types::ExtensionDetail::default(),
        ))
        .await;
    assert!(local_install.is_ok());

    let zip_file = temp_dir.path().join("zip_ext.msxt");
    zip_create_from_directory(&zip_file, &valid_dir).unwrap();

    let zip_install = handler
        .install_extension(crate::ExtensionInfo::LocalPath(zip_file))
        .await;
    assert!(zip_install.is_ok());

    let installed_ext = handler.get_extension("app.test.zip");
    assert!(installed_ext.is_ok());

    let remote_fetch_res = handler
        .fetch_remote_manifests(std::collections::HashSet::new())
        .await;
    assert!(remote_fetch_res.is_ok());
}

#[rstest]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
fn test_check_for_updates_invalid_semver_edge_cases(handler_context: TestHandlerContext) {
    let handler = &handler_context.handler;

    let remote_manifests = vec![
        extensions_proto::moosync::types::ExtensionManifest {
            package_name: "uninstalled_ext".to_string(),
            version: "1.0.0".to_string(),
            ..Default::default()
        },
        extensions_proto::moosync::types::ExtensionManifest {
            package_name: "bad_remote_ver".to_string(),
            version: "invalid-semver".to_string(),
            ..Default::default()
        },
    ];
    handler.set_remote_manifests(remote_manifests);
    let has_updates = handler.check_for_updates();
    assert!(!has_updates);
}

#[rstest]
#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_remove_extension_mismatched_dir_name(handler_context: TestHandlerContext) {
    let handler = &handler_context.handler;
    let ext_dir = handler.extensions_dir.join("mismatched_dir");
    fs::create_dir_all(&ext_dir).unwrap();
    let manifest = extensions_proto::moosync::types::ExtensionManifest {
        package_name: "actual.package.name".to_string(),
        display_name: "Mismatched Dir Extension".to_string(),
        version: "1.0.0".to_string(),
        extension_entry: "main.wasm".to_string(),
        ..Default::default()
    };
    fs::write(
        ext_dir.join("manifest.pb"),
        prost::Message::encode_to_vec(&manifest),
    )
    .unwrap();
    fs::write(ext_dir.join("main.wasm"), b"wasm bytes").unwrap();
    handler
        .load_extension(&ext_dir.join("manifest.pb"), true)
        .await
        .unwrap();

    handler
        .remove_extension("actual.package.name".to_string())
        .await
        .unwrap();

    assert!(!ext_dir.exists());
    assert!(handler.get_extension("actual.package.name").is_err());
}

#[rstest]
#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_update_signing_key_mismatch_and_match(handler_context: TestHandlerContext) {
    if std::process::Command::new("gpg")
        .arg("--version")
        .output()
        .is_err()
    {
        return;
    }

    let handler = &handler_context.handler;
    let temp = TempDir::new("update_key_mismatch_test").unwrap();

    let make_key = |sub: &str| -> (std::path::PathBuf, Vec<u8>) {
        let gnupg = temp.path().join(sub);
        fs::create_dir_all(&gnupg).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&gnupg, fs::Permissions::from_mode(0o700)).unwrap();
        }
        let cfg = temp.path().join(format!("{sub}.cfg"));
        fs::write(
            &cfg,
            "%no-protection\nKey-Type: eddsa\nKey-Curve: ed25519\nName-Real: Test\nName-Email: test@moosync.app\n%commit\n",
        )
        .unwrap();
        assert!(
            std::process::Command::new("gpg")
                .env("GNUPGHOME", &gnupg)
                .args(["--batch", "--gen-key", cfg.to_str().unwrap()])
                .output()
                .unwrap()
                .status
                .success()
        );
        let pub_bytes = std::process::Command::new("gpg")
            .env("GNUPGHOME", &gnupg)
            .args(["--batch", "--armor", "--export"])
            .output()
            .unwrap()
            .stdout;
        (gnupg, pub_bytes)
    };

    let (gnupg1, pub1) = make_key("k1");
    let (gnupg2, pub2) = make_key("k2");

    #[derive(Default)]
    struct TestKeyStorage(std::sync::Mutex<std::collections::HashMap<String, Vec<u8>>>);
    impl RegistryKeyStorage for TestKeyStorage {
        #[tracing::instrument(level = "debug", skip_all)]
        fn get_registry_key(&self, registry_url: &str) -> Result<Option<Vec<u8>>, ExtensionError> {
            Ok(self.0.lock().unwrap().get(registry_url).cloned())
        }
        #[tracing::instrument(level = "debug", skip_all)]
        fn set_registry_key(
            &self,
            registry_url: &str,
            public_key: &[u8],
        ) -> Result<(), ExtensionError> {
            self.0
                .lock()
                .unwrap()
                .insert(registry_url.to_string(), public_key.to_vec());
            Ok(())
        }
        #[tracing::instrument(level = "debug", skip_all)]
        fn remove_registry_key(&self, registry_url: &str) -> Result<(), ExtensionError> {
            self.0.lock().unwrap().remove(registry_url);
            Ok(())
        }
        #[tracing::instrument(level = "debug", skip_all)]
        fn list_registry_keys(&self) -> Result<Vec<Vec<u8>>, ExtensionError> {
            Ok(self.0.lock().unwrap().values().cloned().collect())
        }
    }

    let key_store = Arc::new(TestKeyStorage::default());
    key_store
        .set_registry_key("https://reg1.example/manifest.pb", &pub1)
        .unwrap();
    key_store
        .set_registry_key("https://reg2.example/manifest.pb", &pub2)
        .unwrap();
    handler.set_registry_key_storage(key_store);

    let build_signed_msxt = |ver: &str, gnupg: &std::path::Path| -> std::path::PathBuf {
        let dir = temp.path().join(format!(
            "pkg_{ver}_{}",
            gnupg.file_name().unwrap().to_str().unwrap()
        ));
        fs::create_dir_all(&dir).unwrap();
        let wasm = b"wasm bytes";
        fs::write(dir.join("main.wasm"), wasm).unwrap();
        let mut hashes = std::collections::HashMap::new();
        hashes.insert(
            "main.wasm".to_string(),
            crate::signing::compute_sha256_hex(wasm),
        );
        let manifest = extensions_proto::moosync::types::ExtensionManifest {
            moosync_extension: true,
            package_name: "app.test.signed_update".to_string(),
            display_name: "Signed Update".to_string(),
            version: ver.to_string(),
            extension_entry: "main.wasm".to_string(),
            builds: vec![extensions_proto::moosync::types::ExtensionBuild {
                file_hashes: hashes,
                ..Default::default()
            }],
            ..Default::default()
        };
        let manifest_path = dir.join(crate::MANIFEST_FILE);
        fs::write(&manifest_path, prost::Message::encode_to_vec(&manifest)).unwrap();
        let sig_path = dir.join(crate::MANIFEST_SIGNATURE_FILE);
        assert!(
            std::process::Command::new("gpg")
                .env("GNUPGHOME", gnupg)
                .args([
                    "--batch",
                    "--yes",
                    "--detach-sign",
                    "--armor",
                    "-o",
                    sig_path.to_str().unwrap(),
                    manifest_path.to_str().unwrap(),
                ])
                .output()
                .unwrap()
                .status
                .success()
        );
        let zip_path = temp.path().join(format!("ext_{ver}.msxt"));
        zip_create_from_directory(&zip_path, &dir).unwrap();
        zip_path
    };

    let v1_msxt = build_signed_msxt("1.0.0", &gnupg1);
    handler
        .install_extension(crate::ExtensionInfo::LocalPath(v1_msxt))
        .await
        .unwrap();

    // Update signed by a DIFFERENT key must fail with UpdateSigningKeyMismatch
    let v2_diff_key = build_signed_msxt("2.0.0", &gnupg2);
    let err = handler
        .install_extension(crate::ExtensionInfo::LocalPath(v2_diff_key))
        .await
        .unwrap_err();
    assert!(matches!(
        err,
        crate::ExtensionError::UpdateSigningKeyMismatch(_)
    ));

    // Update signed by the SAME key must succeed
    let v2_same_key = build_signed_msxt("2.0.0", &gnupg1);
    assert!(
        handler
            .install_extension(crate::ExtensionInfo::LocalPath(v2_same_key))
            .await
            .is_ok()
    );
}

#[rstest]
#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_fetch_remote_manifests_empty_registries_and_no_extensions_updated(
    handler_context: TestHandlerContext,
) {
    let handler = &handler_context.handler;
    let updated_count = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let updated_count_clone = Arc::clone(&updated_count);
    let _cancel = handler.on_extensions_updated.listen(move |_| {
        updated_count_clone.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    });

    handler
        .fetch_remote_manifests(std::collections::HashSet::new())
        .await
        .unwrap();

    assert_eq!(updated_count.load(std::sync::atomic::Ordering::SeqCst), 0);
    assert!(handler.get_all_extensions().await.is_empty());
}

#[rstest]
#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_get_extensions_with_scope_waits_for_pending_unsigned_approval_and_rejection(
    handler_context: TestHandlerContext,
) {
    use futures::StreamExt;

    use crate::extension::ExtensionGroupExt;

    let handler = &handler_context.handler;
    let ext_dir = handler.extensions_dir.join("app.test.pending");
    fs::create_dir_all(&ext_dir).unwrap();
    let manifest_path = ext_dir.join("manifest.pb");
    let manifest = extensions_proto::moosync::types::ExtensionManifest {
        moosync_extension: true,
        package_name: "app.test.pending".to_string(),
        display_name: "Pending Ext".to_string(),
        version: "1.0.0".to_string(),
        extension_entry: "main.wasm".to_string(),
        scopes: vec![extensions_proto::moosync::types::ScopePermission {
            scope: extensions_proto::moosync::types::ExtensionProviderScope::Search as i32,
            justification: "Search".to_string(),
        }],
        ..Default::default()
    };
    fs::write(&manifest_path, prost::Message::encode_to_vec(&manifest)).unwrap();
    fs::write(ext_dir.join("main.wasm"), b"wasm bytes").unwrap();

    handler.find_new_extensions().await.unwrap();
    assert_eq!(handler.get_pending_unsigned_extensions().len(), 1);

    let group = handler
        .get_extensions_with_scope(extensions_proto::moosync::types::ExtensionProviderScope::Search)
        .await;
    let mut stream = group.with(|ext| async move { ext.get_package_name().to_string() });

    let timed_out = tokio::time::timeout(std::time::Duration::from_millis(50), stream.next()).await;
    assert!(timed_out.is_err());

    handler.load_extension(&manifest_path, true).await.unwrap();
    assert_eq!(stream.next().await.as_deref(), Some("app.test.pending"));
    assert_eq!(stream.next().await, None);

    let rej_dir = handler.extensions_dir.join("app.test.rejected");
    fs::create_dir_all(&rej_dir).unwrap();
    let rej_manifest_path = rej_dir.join("manifest.pb");
    let rej_manifest = extensions_proto::moosync::types::ExtensionManifest {
        moosync_extension: true,
        package_name: "app.test.rejected".to_string(),
        display_name: "Rejected Ext".to_string(),
        version: "1.0.0".to_string(),
        extension_entry: "main.wasm".to_string(),
        scopes: vec![extensions_proto::moosync::types::ScopePermission {
            scope: extensions_proto::moosync::types::ExtensionProviderScope::Search as i32,
            justification: "Search".to_string(),
        }],
        ..Default::default()
    };
    fs::write(
        &rej_manifest_path,
        prost::Message::encode_to_vec(&rej_manifest),
    )
    .unwrap();
    fs::write(rej_dir.join("main.wasm"), b"wasm bytes").unwrap();

    handler.find_new_extensions().await.unwrap();
    let group2 = handler
        .get_extensions_with_scope(extensions_proto::moosync::types::ExtensionProviderScope::Search)
        .await;
    let mut stream2 = group2.with(|ext| async move { ext.get_package_name().to_string() });

    assert_eq!(stream2.next().await.as_deref(), Some("app.test.pending"));
    let timed_out2 =
        tokio::time::timeout(std::time::Duration::from_millis(50), stream2.next()).await;
    assert!(timed_out2.is_err());

    handler.reject_unsigned_extension("app.test.rejected");
    assert_eq!(stream2.next().await, None);
}

#[rstest]
#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_start_discovery_causes_get_extensions_with_scope_to_wait(
    handler_context: TestHandlerContext,
) {
    use futures::StreamExt;

    use crate::extension::ExtensionGroupExt;

    let handler = &handler_context.handler;
    let ext_dir = handler.extensions_dir.join("app.test.discovered");
    fs::create_dir_all(&ext_dir).unwrap();
    let manifest_path = ext_dir.join("manifest.pb");
    let manifest = extensions_proto::moosync::types::ExtensionManifest {
        moosync_extension: true,
        package_name: "app.test.discovered".to_string(),
        display_name: "Discovered Ext".to_string(),
        version: "1.0.0".to_string(),
        extension_entry: "main.wasm".to_string(),
        scopes: vec![extensions_proto::moosync::types::ScopePermission {
            scope: extensions_proto::moosync::types::ExtensionProviderScope::Search as i32,
            justification: "Search".to_string(),
        }],
        ..Default::default()
    };
    fs::write(&manifest_path, prost::Message::encode_to_vec(&manifest)).unwrap();
    fs::write(ext_dir.join("main.wasm"), b"wasm bytes").unwrap();

    handler.start_discovery();
    let group = handler
        .get_extensions_with_scope(extensions_proto::moosync::types::ExtensionProviderScope::Search)
        .await;
    let mut stream = group.with(|ext| async move { ext.get_package_name().to_string() });
    let pending_timeout =
        tokio::time::timeout(std::time::Duration::from_millis(50), stream.next()).await;
    assert!(pending_timeout.is_err());

    handler.load_extension(&manifest_path, true).await.unwrap();
    let resolved = tokio::time::timeout(std::time::Duration::from_secs(2), stream.next())
        .await
        .expect("stream timed out waiting for approved extension");
    assert_eq!(resolved.as_deref(), Some("app.test.discovered"));
}

#[rstest]
#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_install_progress_lifecycle(handler_context: TestHandlerContext) {
    let handler = &handler_context.handler;
    let received = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    let received_clone = std::sync::Arc::clone(&received);
    let _handle = handler
        .on_extension_install_progress
        .listen(move |progress| {
            received_clone.lock().unwrap().push(progress);
        });

    handler.set_install_progress(
        "app.test.spotify",
        crate::ExtensionInstallStage::Downloading,
        Some(0.5),
    );
    let active = handler.get_install_progress();
    handler.clear_install_progress("app.test.spotify");
    let after_clear = handler.get_install_progress();

    let entry = active.get("app.test.spotify").unwrap();
    assert_eq!(entry.stage, crate::ExtensionInstallStage::Downloading);
    assert_eq!(entry.progress, Some(0.5));
    assert!(after_clear.is_empty());
    assert_eq!(received.lock().unwrap().len(), 1);
}

#[rstest]
#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_extension_handler_resolve_extension_icon_all_sources(
    handler_context: TestHandlerContext,
) {
    use extensions_proto::moosync::types::ExtensionManifest;
    use prost::Message;
    use wiremock::{Mock, MockServer, ResponseTemplate, matchers::method};

    let png_bytes: &[u8] = &[
        0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a, 0x00, 0x00, 0x00, 0x0d, 0x49, 0x48, 0x44,
        0x52, 0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x06, 0x00, 0x00, 0x00, 0x1f,
        0x15, 0xc4, 0x89, 0x00, 0x00, 0x00, 0x0a, 0x49, 0x44, 0x41, 0x54, 0x78, 0x9c, 0x63, 0x00,
        0x01, 0x00, 0x00, 0x05, 0x00, 0x01, 0x0d, 0x0a, 0x2d, 0xb4, 0x00, 0x00, 0x00, 0x00, 0x49,
        0x45, 0x4e, 0x44, 0xae, 0x42, 0x60, 0x82,
    ];
    let handler = &handler_context.handler;
    let installed_dir = handler.extensions_dir.join("app.test.installed");
    fs::create_dir_all(&installed_dir).unwrap();
    let installed_icon = installed_dir.join("icon.png");
    fs::write(&installed_icon, png_bytes).unwrap();
    fs::write(installed_dir.join("main.wasm"), b"wasm").unwrap();
    let installed_manifest = ExtensionManifest {
        moosync_extension: true,
        package_name: "app.test.installed".to_string(),
        display_name: "Installed".to_string(),
        version: "1.0.0".to_string(),
        extension_entry: "main.wasm".to_string(),
        icon: "icon.png".to_string(),
        ..Default::default()
    };
    let installed_manifest_path = installed_dir.join("manifest.pb");
    fs::write(&installed_manifest_path, installed_manifest.encode_to_vec()).unwrap();
    handler
        .load_extension(&installed_manifest_path, true)
        .await
        .unwrap();

    let pending_dir = handler.extensions_dir.join("app.test.unsigned");
    fs::create_dir_all(&pending_dir).unwrap();
    let pending_icon = pending_dir.join("pending.png");
    fs::write(&pending_icon, png_bytes).unwrap();
    fs::write(pending_dir.join("main.wasm"), b"wasm").unwrap();
    let pending_manifest = ExtensionManifest {
        moosync_extension: true,
        package_name: "app.test.unsigned".to_string(),
        display_name: "Unsigned".to_string(),
        version: "1.0.0".to_string(),
        extension_entry: "main.wasm".to_string(),
        icon: "pending.png".to_string(),
        ..Default::default()
    };
    let pending_manifest_path = pending_dir.join("manifest.pb");
    fs::write(&pending_manifest_path, pending_manifest.encode_to_vec()).unwrap();
    handler.find_new_extensions().await.unwrap();

    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .respond_with(
            ResponseTemplate::new(200)
                .insert_header("content-type", "image/png")
                .set_body_bytes(png_bytes.to_vec()),
        )
        .mount(&server)
        .await;
    let remote_icon_url = format!("{}/remote.png", server.uri());
    handler.set_remote_manifests(vec![ExtensionManifest {
        package_name: "app.test.remote".to_string(),
        display_name: "Remote".to_string(),
        version: "1.0.0".to_string(),
        icon: remote_icon_url,
        ..Default::default()
    }]);

    let loaded = Arc::new(std::sync::Mutex::new(Vec::new()));
    let loaded_clone = Arc::clone(&loaded);
    let _handle = handler.on_extension_icon_loaded.listen(move |pkg| {
        loaded_clone.lock().unwrap().push(pkg);
    });

    let inspect_src_dir = handler.tmp_dir.join("inspect_src");
    fs::create_dir_all(&inspect_src_dir).unwrap();
    fs::write(inspect_src_dir.join("main.wasm"), b"wasm").unwrap();
    fs::write(inspect_src_dir.join("icon.png"), png_bytes).unwrap();
    let inspected_manifest = ExtensionManifest {
        moosync_extension: true,
        package_name: "app.test.inspected".to_string(),
        display_name: "Inspected".to_string(),
        version: "1.0.0".to_string(),
        extension_entry: "main.wasm".to_string(),
        icon: "icon.png".to_string(),
        ..Default::default()
    };
    fs::write(
        inspect_src_dir.join("manifest.pb"),
        inspected_manifest.encode_to_vec(),
    )
    .unwrap();
    let msxt_path = handler.tmp_dir.join("inspected.msxt");
    zip_create_from_directory(&msxt_path, &inspect_src_dir).unwrap();
    let inspected = handler.inspect_extension_package(&msxt_path).unwrap();

    let installed_resolved = handler.resolve_extension_icon("app.test.installed");
    let pending_resolved = handler.resolve_extension_icon("app.test.unsigned");
    let inspected_resolved = handler.resolve_extension_icon("app.test.inspected");
    let remote_initial = handler.resolve_extension_icon("app.test.remote");
    for _ in 0..50 {
        if !loaded.lock().unwrap().is_empty() {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
    let remote_cached = handler.resolve_extension_icon("app.test.remote");

    assert_eq!(
        installed_resolved.unwrap(),
        fs::canonicalize(&installed_icon).unwrap()
    );
    assert_eq!(
        pending_resolved.unwrap(),
        fs::canonicalize(&pending_icon).unwrap()
    );
    assert_eq!(
        inspected_resolved.unwrap(),
        std::path::PathBuf::from(&inspected.manifest.icon)
    );
    assert!(remote_initial.is_none());
    assert_eq!(loaded.lock().unwrap().as_slice(), &["app.test.remote"]);
    assert!(remote_cached.is_some());
}

#[derive(Default)]
struct MemoryRegistryKeyStorage(Mutex<HashMap<String, Vec<u8>>>);

impl RegistryKeyStorage for MemoryRegistryKeyStorage {
    #[tracing::instrument(level = "debug", skip_all)]
    fn get_registry_key(&self, registry_url: &str) -> Result<Option<Vec<u8>>, ExtensionError> {
        Ok(self.0.lock().unwrap().get(registry_url).cloned())
    }

    #[tracing::instrument(level = "debug", skip_all)]
    fn set_registry_key(
        &self,
        registry_url: &str,
        public_key: &[u8],
    ) -> Result<(), ExtensionError> {
        self.0
            .lock()
            .unwrap()
            .insert(registry_url.to_string(), public_key.to_vec());
        Ok(())
    }

    #[tracing::instrument(level = "debug", skip_all)]
    fn remove_registry_key(&self, registry_url: &str) -> Result<(), ExtensionError> {
        self.0.lock().unwrap().remove(registry_url);
        Ok(())
    }

    #[tracing::instrument(level = "debug", skip_all)]
    fn list_registry_keys(&self) -> Result<Vec<Vec<u8>>, ExtensionError> {
        Ok(self.0.lock().unwrap().values().cloned().collect())
    }
}

#[tracing::instrument(level = "debug", skip_all)]
async fn setup_signed_duplicate_remote_extension(
    handler: &ExtensionHandler,
    package_name: &str,
) -> (TempDir, MockServer, ExtensionManifest) {
    let temp = TempDir::new("dup_respawn").unwrap();
    let gnupg = temp.path().join("gpg");
    fs::create_dir_all(&gnupg).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&gnupg, fs::Permissions::from_mode(0o700)).unwrap();
    }
    let key_cfg = temp.path().join("gpg.cfg");
    fs::write(
        &key_cfg,
        "%no-protection\nKey-Type: eddsa\nKey-Curve: ed25519\nName-Real: Test\nName-Email: test@moosync.app\n%commit\n",
    )
    .unwrap();
    assert!(
        Command::new("gpg")
            .env("GNUPGHOME", &gnupg)
            .args(["--batch", "--gen-key", key_cfg.to_str().unwrap()])
            .output()
            .unwrap()
            .status
            .success()
    );
    let public_key = Command::new("gpg")
        .env("GNUPGHOME", &gnupg)
        .args(["--batch", "--armor", "--export"])
        .output()
        .unwrap()
        .stdout;

    let registry_url = "https://reg.example/manifest.pb";
    let key_store = Arc::new(MemoryRegistryKeyStorage::default());
    key_store
        .set_registry_key(registry_url, &public_key)
        .unwrap();
    handler.set_registry_key_storage(key_store);

    let ext_dir = handler.extensions_dir.join(package_name);
    fs::create_dir_all(&ext_dir).unwrap();
    let wasm_bytes = b"wasm bytes";
    fs::write(ext_dir.join("main.wasm"), wasm_bytes).unwrap();
    let mut file_hashes = HashMap::new();
    file_hashes.insert("main.wasm".to_string(), compute_sha256_hex(wasm_bytes));
    let manifest = ExtensionManifest {
        moosync_extension: true,
        package_name: package_name.to_string(),
        display_name: "Dup Respawn".to_string(),
        version: "1.0.0".to_string(),
        extension_entry: "main.wasm".to_string(),
        builds: vec![ExtensionBuild {
            file_hashes,
            ..Default::default()
        }],
        ..Default::default()
    };
    let manifest_path = ext_dir.join(MANIFEST_FILE);
    fs::write(&manifest_path, manifest.encode_to_vec()).unwrap();
    let sig_path = ext_dir.join(MANIFEST_SIGNATURE_FILE);
    assert!(
        Command::new("gpg")
            .env("GNUPGHOME", &gnupg)
            .args([
                "--batch",
                "--yes",
                "--detach-sign",
                "--armor",
                "-o",
                sig_path.to_str().unwrap(),
                manifest_path.to_str().unwrap(),
            ])
            .output()
            .unwrap()
            .status
            .success()
    );

    let msxt_path = temp.path().join("dup.msxt");
    zip_create_from_directory(&msxt_path, &ext_dir).unwrap();
    let msxt_bytes = fs::read(&msxt_path).unwrap();
    let msxt_sha256 = compute_sha256_hex(&msxt_bytes);

    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .respond_with(ResponseTemplate::new(200).set_body_bytes(msxt_bytes))
        .mount(&server)
        .await;

    let remote_manifest = ExtensionManifest {
        moosync_extension: true,
        package_name: package_name.to_string(),
        display_name: "Dup Respawn".to_string(),
        version: "1.0.0".to_string(),
        extension_entry: "main.wasm".to_string(),
        registry: Some(registry_url.to_string()),
        builds: vec![ExtensionBuild {
            url: Some(format!("{}/dup.msxt", server.uri())),
            sha256: Some(msxt_sha256),
            ..Default::default()
        }],
        ..Default::default()
    };

    (temp, server, remote_manifest)
}

#[rstest]
#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_install_remote_duplicate_spawns_unloaded_extension(
    handler_context: TestHandlerContext,
) {
    let handler = &handler_context.handler;
    let package_name = "app.test.dup_respawn";
    let (_temp, _server, remote_manifest) =
        setup_signed_duplicate_remote_extension(handler, package_name).await;
    let updated_count = Arc::new(AtomicUsize::new(0));
    let updated_count_clone = Arc::clone(&updated_count);
    let _cancel = handler.on_extensions_updated.listen(move |_| {
        updated_count_clone.fetch_add(1, Ordering::SeqCst);
    });

    let result = handler
        .install_extension(ExtensionInfo::Remote(remote_manifest))
        .await;

    assert!(matches!(
        result,
        Err(ExtensionError::DuplicateExtension(ref name)) if name == package_name
    ));
    assert!(handler.get_extension(package_name).is_ok());
    assert_eq!(updated_count.load(Ordering::SeqCst), 1);
    assert!(fs::read_dir(&handler.tmp_dir).unwrap().next().is_none());
}

#[rstest]
#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_install_remote_duplicate_skips_respawn_when_already_spawned(
    handler_context: TestHandlerContext,
) {
    let handler = &handler_context.handler;
    let package_name = "app.test.dup_respawn";
    let (_temp, _server, remote_manifest) =
        setup_signed_duplicate_remote_extension(handler, package_name).await;
    handler.find_new_extensions().await.unwrap();
    let updated_count = Arc::new(AtomicUsize::new(0));
    let updated_count_clone = Arc::clone(&updated_count);
    let _cancel = handler.on_extensions_updated.listen(move |_| {
        updated_count_clone.fetch_add(1, Ordering::SeqCst);
    });

    let result = handler
        .install_extension(ExtensionInfo::Remote(remote_manifest))
        .await;

    assert!(matches!(
        result,
        Err(ExtensionError::DuplicateExtension(ref name)) if name == package_name
    ));
    assert!(handler.get_extension(package_name).is_ok());
    assert_eq!(updated_count.load(Ordering::SeqCst), 0);
    assert!(fs::read_dir(&handler.tmp_dir).unwrap().next().is_none());
}

#[tracing::instrument(level = "debug", skip_all)]
fn wasi_start_sync_wasm_bytes() -> Vec<u8> {
    let mut bytes = vec![
        0x00, 0x61, 0x73, 0x6d, 0x01, 0x00, 0x00, 0x00, 0x01, 0x09, 0x02, 0x60, 0x01, 0x7f, 0x01,
        0x7f, 0x60, 0x00, 0x00, 0x02, 0x22, 0x01, 0x16,
    ];
    bytes.extend_from_slice(b"wasi_snapshot_preview1");
    bytes.push(0x07);
    bytes.extend_from_slice(b"fd_sync");
    bytes.extend_from_slice(&[
        0x00, 0x00, 0x03, 0x02, 0x01, 0x01, 0x05, 0x03, 0x01, 0x00, 0x01, 0x07, 0x0a, 0x01, 0x06,
    ]);
    bytes.extend_from_slice(b"memory");
    bytes.extend_from_slice(&[
        0x02, 0x00, 0x08, 0x01, 0x01, 0x0a, 0x09, 0x01, 0x07, 0x00, 0x41, 0x01, 0x10, 0x00, 0x1a,
        0x0b,
    ]);
    bytes
}

#[tracing::instrument(level = "debug", skip_all)]
fn setup_signed_extension_dir(
    handler: &ExtensionHandler,
    package_name: &str,
    wasm_bytes: &[u8],
) -> TempDir {
    let temp = TempDir::new("signed_ext_setup").unwrap();
    let gnupg = temp.path().join("gpg");
    fs::create_dir_all(&gnupg).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&gnupg, fs::Permissions::from_mode(0o700)).unwrap();
    }
    let key_cfg = temp.path().join("gpg.cfg");
    fs::write(
        &key_cfg,
        "%no-protection\nKey-Type: eddsa\nKey-Curve: ed25519\nName-Real: Test\nName-Email: test@moosync.app\n%commit\n",
    )
    .unwrap();
    assert!(
        Command::new("gpg")
            .env("GNUPGHOME", &gnupg)
            .args(["--batch", "--gen-key", key_cfg.to_str().unwrap()])
            .output()
            .unwrap()
            .status
            .success()
    );
    let public_key = Command::new("gpg")
        .env("GNUPGHOME", &gnupg)
        .args(["--batch", "--armor", "--export"])
        .output()
        .unwrap()
        .stdout;

    let key_store = Arc::new(MemoryRegistryKeyStorage::default());
    key_store
        .set_registry_key("https://reg.example/manifest.pb", &public_key)
        .unwrap();
    handler.set_registry_key_storage(key_store);

    let ext_dir = handler.extensions_dir.join(package_name);
    fs::create_dir_all(&ext_dir).unwrap();
    fs::write(ext_dir.join("main.wasm"), wasm_bytes).unwrap();
    let mut file_hashes = HashMap::new();
    file_hashes.insert("main.wasm".to_string(), compute_sha256_hex(wasm_bytes));
    let manifest = ExtensionManifest {
        moosync_extension: true,
        package_name: package_name.to_string(),
        display_name: package_name.to_string(),
        version: "1.0.0".to_string(),
        extension_entry: "main.wasm".to_string(),
        builds: vec![ExtensionBuild {
            file_hashes,
            ..Default::default()
        }],
        ..Default::default()
    };
    let manifest_path = ext_dir.join(MANIFEST_FILE);
    fs::write(&manifest_path, manifest.encode_to_vec()).unwrap();
    let sig_path = ext_dir.join(MANIFEST_SIGNATURE_FILE);
    assert!(
        Command::new("gpg")
            .env("GNUPGHOME", &gnupg)
            .args([
                "--batch",
                "--yes",
                "--detach-sign",
                "--armor",
                "-o",
                sig_path.to_str().unwrap(),
                manifest_path.to_str().unwrap(),
            ])
            .output()
            .unwrap()
            .status
            .success()
    );
    temp
}

#[rstest]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_start_discovery_spawns_wasi_extension_and_delivers_unsigned_prompts(
    handler_context: TestHandlerContext,
) {
    let handler = &handler_context.handler;
    let _temp = setup_signed_extension_dir(
        handler,
        "app.test.wasi_start",
        &wasi_start_sync_wasm_bytes(),
    );
    let unsigned_dir = handler.extensions_dir.join("app.test.unsigned_sibling");
    fs::create_dir_all(&unsigned_dir).unwrap();
    let unsigned_manifest = ExtensionManifest {
        moosync_extension: true,
        package_name: "app.test.unsigned_sibling".to_string(),
        display_name: "Unsigned Sibling".to_string(),
        version: "1.0.0".to_string(),
        extension_entry: "main.wasm".to_string(),
        ..Default::default()
    };
    fs::write(
        unsigned_dir.join(MANIFEST_FILE),
        unsigned_manifest.encode_to_vec(),
    )
    .unwrap();
    fs::write(unsigned_dir.join("main.wasm"), b"wasm bytes").unwrap();

    let emitted_unsigned = Arc::new(Mutex::new(Vec::new()));
    let emitted_unsigned_clone = Arc::clone(&emitted_unsigned);
    let _cancel_unsigned = handler.on_unsigned_extension.listen(move |unsigned| {
        emitted_unsigned_clone
            .lock()
            .unwrap()
            .push(unsigned.manifest.package_name);
    });

    let updated_count = Arc::new(AtomicUsize::new(0));
    let updated_count_clone = Arc::clone(&updated_count);
    let updated_notify = Arc::new(Notify::new());
    let updated_notify_clone = Arc::clone(&updated_notify);
    let _cancel_updated = handler.on_extensions_updated.listen(move |_| {
        updated_count_clone.fetch_add(1, Ordering::SeqCst);
        updated_notify_clone.notify_waiters();
    });

    handler.start_discovery();
    let notified_result = timeout(Duration::from_secs(10), updated_notify.notified()).await;
    let wasi_ext = handler.get_extension("app.test.wasi_start");
    let wasi_ctx = match &wasi_ext {
        Ok(ext) => Some(ext.wait_context().await),
        Err(_) => None,
    };

    assert!(notified_result.is_ok());
    assert!(updated_count.load(Ordering::SeqCst) >= 1);
    let wasi_ext = wasi_ext.unwrap();
    assert!(wasi_ctx.unwrap().is_ok());
    assert!(wasi_ext.get_extension_detail().error.is_none());
    assert!(
        handler
            .get_pending_unsigned_extensions()
            .iter()
            .any(|ext| ext.manifest.package_name == "app.test.unsigned_sibling")
    );
    assert!(
        emitted_unsigned
            .lock()
            .unwrap()
            .iter()
            .any(|name| name == "app.test.unsigned_sibling")
    );
}

#[rstest]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_load_extension_wasi_from_tokio_worker(handler_context: TestHandlerContext) {
    let handler = Arc::new(handler_context.handler);
    let ext_dir = handler.extensions_dir.join("app.test.wasi_approve");
    fs::create_dir_all(&ext_dir).unwrap();
    let manifest_path = ext_dir.join(MANIFEST_FILE);
    let manifest = ExtensionManifest {
        moosync_extension: true,
        package_name: "app.test.wasi_approve".to_string(),
        display_name: "WASI Approve".to_string(),
        version: "1.0.0".to_string(),
        extension_entry: "main.wasm".to_string(),
        ..Default::default()
    };
    fs::write(&manifest_path, manifest.encode_to_vec()).unwrap();
    fs::write(ext_dir.join("main.wasm"), wasi_start_sync_wasm_bytes()).unwrap();
    let handler_clone = Arc::clone(&handler);
    let manifest_path_clone = manifest_path.clone();

    let join_result = tokio::spawn(async move {
        handler_clone
            .load_extension(&manifest_path_clone, true)
            .await
    })
    .await;
    let wasi_ext = handler.get_extension("app.test.wasi_approve");
    let wasi_ctx = match &wasi_ext {
        Ok(ext) => Some(ext.wait_context().await),
        Err(_) => None,
    };

    assert!(matches!(join_result, Ok(Ok(()))));
    let wasi_ext = wasi_ext.unwrap();
    assert!(wasi_ctx.unwrap().is_ok());
    assert!(wasi_ext.get_extension_detail().error.is_none());
}

#[rstest]
#[case(Box::new("str panic") as Box<dyn Any + Send>, "str panic")]
#[case(
    Box::new("string panic".to_string()) as Box<dyn Any + Send>,
    "string panic"
)]
#[case(Box::new(42_i32) as Box<dyn Any + Send>, "unknown panic payload")]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
fn test_panic_payload_message(#[case] payload: Box<dyn Any + Send>, #[case] expected: &str) {
    let message = panic_payload_message(payload);

    assert_eq!(message, expected);
}

#[rstest]
#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_reject_unsigned_extension_uninstalls_and_prevents_rediscovery(
    handler_context: TestHandlerContext,
) {
    let handler = &handler_context.handler;
    let ext_dir = handler.extensions_dir.join("app.test.unsigned_reject");
    fs::create_dir_all(&ext_dir).unwrap();
    let manifest_path = ext_dir.join("manifest.pb");
    let manifest = extensions_proto::moosync::types::ExtensionManifest {
        moosync_extension: true,
        package_name: "app.test.unsigned_reject".to_string(),
        display_name: "Rejected Unsigned Ext".to_string(),
        version: "1.0.0".to_string(),
        extension_entry: "main.wasm".to_string(),
        ..Default::default()
    };
    fs::write(&manifest_path, prost::Message::encode_to_vec(&manifest)).unwrap();
    fs::write(ext_dir.join("main.wasm"), b"wasm bytes").unwrap();
    handler.find_new_extensions().await.unwrap();

    handler.reject_unsigned_extension("app.test.unsigned_reject");
    handler.find_new_extensions().await.unwrap();

    assert!(!ext_dir.exists());
    assert!(handler.get_pending_unsigned_extensions().is_empty());
}

#[rstest]
#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_fetch_remote_manifests_emits_fetching_state_and_resets_on_completion(
    handler_context: TestHandlerContext,
) {
    let _temp_dir = handler_context._temp_dir;
    let handler = Arc::new(handler_context.handler);
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .respond_with(
            ResponseTemplate::new(200)
                .set_delay(Duration::from_millis(150))
                .set_body_bytes(Vec::<u8>::new()),
        )
        .mount(&server)
        .await;
    let events = Arc::new(Mutex::new(Vec::new()));
    let events_clone = Arc::clone(&events);
    let _cancel = handler
        .on_remote_manifests_fetching
        .listen(move |fetching| {
            events_clone.lock().unwrap().push(fetching);
        });
    let registries = HashSet::from([format!("{}/manifest.pb", server.uri())]);

    let fetch_task = tokio::spawn({
        let handler = Arc::clone(&handler);
        async move { handler.fetch_remote_manifests(registries).await }
    });
    let saw_fetching = timeout(Duration::from_secs(2), async {
        while !handler.is_fetching_remote_manifests() {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await;
    let result = fetch_task.await.unwrap();

    assert!(saw_fetching.is_ok());
    assert!(result.is_ok());
    assert!(!handler.is_fetching_remote_manifests());
    assert_eq!(*events.lock().unwrap(), vec![true, false]);
}

#[rstest]
#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_fetch_remote_manifests_resets_fetching_state_on_error(
    handler_context: TestHandlerContext,
) {
    let handler = &handler_context.handler;
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .respond_with(ResponseTemplate::new(500))
        .mount(&server)
        .await;
    let events = Arc::new(Mutex::new(Vec::new()));
    let events_clone = Arc::clone(&events);
    let _cancel = handler
        .on_remote_manifests_fetching
        .listen(move |fetching| {
            events_clone.lock().unwrap().push(fetching);
        });
    let registries = HashSet::from([format!("{}/manifest.pb", server.uri())]);

    let result = handler.fetch_remote_manifests(registries).await;

    assert!(result.is_ok());
    assert!(!handler.is_fetching_remote_manifests());
    assert_eq!(*events.lock().unwrap(), vec![true, false]);
}
