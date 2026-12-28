use std::{
    fs,
    path::Path,
    sync::{Arc, atomic::AtomicBool},
    time::Duration,
};

use extensions_proto::moosync::types::{
    ExtensionManifest, ExtensionProviderScope, ScopePermission,
};
use futures::StreamExt;
use preferences_proto::moosync::types::PreferenceItem;
use songs_proto::moosync::types::{Album, Artist, Genre, GetSongOptions, Playlist, Song};
use tempdir::TempDir;
use tracing::Instrument;
use tracing_test::traced_test;

use crate::{
    ReplyHandler,
    errors::ExtensionError,
    ext_runner::{ExtensionHandlerInner, UnsignedExtension},
    extension::{Extension, ExtensionGroupExt},
    extension_group::ExtensionGroup,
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
    #[tracing::instrument(level = "debug", skip_all)]
    fn get_artists(&self, _: &str, _: Artist, _: bool) -> Result<Vec<Artist>, ExtensionError> {
        Ok(vec![])
    }
    #[tracing::instrument(level = "debug", skip_all)]
    fn get_genres(&self, _: &str, _: Genre, _: bool) -> Result<Vec<Genre>, ExtensionError> {
        Ok(vec![])
    }
    #[tracing::instrument(level = "debug", skip_all)]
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
        Ok(String::new())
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
    fn set_account(
        &self,
        _: &str,
        _: extensions_proto::moosync::types::ExtensionAccountDetail,
    ) -> Result<bool, ExtensionError> {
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
    fn get_app_version(&self, _: &str) -> Result<String, ExtensionError> { Ok("0.0.0".into()) }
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

#[tracing::instrument(level = "debug", skip_all)]
fn write_test_extension_files(
    dir: &Path,
    package_name: &str,
    scope: ExtensionProviderScope,
    wasm_bytes: &[u8],
) -> (ExtensionManifest, std::path::PathBuf) {
    fs::create_dir_all(dir).unwrap();
    let manifest = ExtensionManifest {
        moosync_extension: true,
        package_name: package_name.to_string(),
        display_name: package_name.to_string(),
        version: "1.0.0".to_string(),
        extension_entry: "main.wasm".to_string(),
        scopes: vec![ScopePermission {
            scope: scope as i32,
            justification: "test".to_string(),
        }],
        ..Default::default()
    };
    let manifest_path = dir.join("manifest.pb");
    fs::write(&manifest_path, prost::Message::encode_to_vec(&manifest)).unwrap();
    fs::write(dir.join("main.wasm"), wasm_bytes).unwrap();
    (manifest, manifest_path)
}

#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_extension_group_streams_extensions_as_they_load_without_blocking() {
    let tmp = TempDir::new("ext_group_loading").unwrap();
    let reply: Arc<dyn ReplyHandler> = Arc::new(DummyReply);
    let inner = Arc::new(ExtensionHandlerInner::new(
        tmp.path().join("exts"),
        tmp.path().join("cache"),
    ));
    let (_, fast_manifest_path) = write_test_extension_files(
        &tmp.path().join("exts/ext.fast"),
        "ext.fast",
        ExtensionProviderScope::Search,
        b"wasm bytes",
    );
    let (pending_manifest, pending_manifest_path) = write_test_extension_files(
        &tmp.path().join("exts/ext.pending"),
        "ext.pending",
        ExtensionProviderScope::Search,
        b"wasm bytes",
    );
    let fast_ext = Arc::new(
        Extension::new(
            &fast_manifest_path,
            Arc::clone(&reply),
            tmp.path().join("cache"),
            Arc::new(AtomicBool::new(false)),
        )
        .unwrap(),
    );
    inner.add_pending_unsigned(&[UnsignedExtension {
        manifest: pending_manifest,
        manifest_path: pending_manifest_path.clone(),
    }]);
    let group = ExtensionGroup {
        extensions: vec![fast_ext],
        scope: ExtensionProviderScope::Search,
        inner: Arc::clone(&inner),
    };

    let mut stream = group.with(|ext| async move { ext.get_package_name().to_string() });
    let first = tokio::time::timeout(Duration::from_millis(100), stream.next())
        .await
        .expect("fast extension should resolve without waiting for pending extension");
    assert_eq!(first.as_deref(), Some("ext.fast"));

    let still_pending = tokio::time::timeout(Duration::from_millis(30), stream.next()).await;
    assert!(still_pending.is_err());

    inner
        .spawn_single_extension(&pending_manifest_path, reply, &[], true)
        .unwrap();
    inner.remove_pending_by_manifest_path(&pending_manifest_path);
    let second = tokio::time::timeout(Duration::from_millis(100), stream.next())
        .await
        .expect("approved extension should resolve");
    assert_eq!(second.as_deref(), Some("ext.pending"));
    assert_eq!(stream.next().await, None);
}

#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_extension_group_get_waits_for_pending_and_skips_missing() {
    let tmp = TempDir::new("ext_group_get").unwrap();
    let reply: Arc<dyn ReplyHandler> = Arc::new(DummyReply);
    let inner = Arc::new(ExtensionHandlerInner::new(
        tmp.path().join("exts"),
        tmp.path().join("cache"),
    ));
    let (_, loaded_manifest_path) = write_test_extension_files(
        &tmp.path().join("exts/ext.loaded"),
        "ext.loaded",
        ExtensionProviderScope::PlaybackDetails,
        b"wasm bytes",
    );
    let (pending_manifest, pending_manifest_path) = write_test_extension_files(
        &tmp.path().join("exts/ext.pending"),
        "ext.pending",
        ExtensionProviderScope::PlaybackDetails,
        b"wasm bytes",
    );
    let loaded_ext = Arc::new(
        Extension::new(
            &loaded_manifest_path,
            Arc::clone(&reply),
            tmp.path().join("cache"),
            Arc::new(AtomicBool::new(false)),
        )
        .unwrap(),
    );
    inner.add_pending_unsigned(&[UnsignedExtension {
        manifest: pending_manifest,
        manifest_path: pending_manifest_path.clone(),
    }]);
    let group = ExtensionGroup {
        extensions: vec![loaded_ext],
        scope: ExtensionProviderScope::PlaybackDetails,
        inner: Arc::clone(&inner),
    };

    let missing = tokio::time::timeout(Duration::from_millis(30), group.get("ext.missing"))
        .await
        .expect("missing package should return immediately");
    assert!(missing.is_none());

    let resolved_loaded = tokio::time::timeout(Duration::from_millis(50), group.get("ext.loaded"))
        .await
        .expect("loaded extension should resolve immediately");
    assert_eq!(
        resolved_loaded.as_ref().map(|e| e.get_package_name()),
        Some("ext.loaded")
    );

    let inner_approve = Arc::clone(&inner);
    let approve_path = pending_manifest_path.clone();
    tokio::spawn(
        async move {
            tokio::time::sleep(Duration::from_millis(20)).await;
            inner_approve
                .spawn_single_extension(&approve_path, reply, &[], true)
                .unwrap();
            inner_approve.remove_pending_by_manifest_path(&approve_path);
        }
        .in_current_span(),
    );
    let resolved_pending =
        tokio::time::timeout(Duration::from_millis(150), group.get("ext.pending"))
            .await
            .expect("pending extension should resolve once approved");
    assert_eq!(
        resolved_pending.as_ref().map(|e| e.get_package_name()),
        Some("ext.pending")
    );
}
