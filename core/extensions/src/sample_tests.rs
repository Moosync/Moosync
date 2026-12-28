#[cfg(unix)]
use std::os::unix::fs::PermissionsExt;
use std::{
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
};

use extensions_proto::moosync::types::{
    ContextMenuActionRequest, CustomRequest, MainCommand, PerformAccountLoginRequest, PlayerState,
    PlayerStateChangedRequest, PreferenceArgs, PreferenceChangedRequest, RequestedPlaylistsRequest,
    RequestedSearchResultRequest, SeekedRequest, SongChangedRequest, SongQueueChangedRequest,
    VolumeChangedRequest, main_command,
};
use preferences_proto::moosync::types::PreferenceItem;
use prost::Message;
use songs_proto::moosync::types::{Album, Artist, Genre, GetSongOptions, Playlist, Song};
use tokio::fs::create_dir_all as async_create_dir_all;

use crate::{context::ReplyHandler, errors::ExtensionError, ext_runner::ExtensionHandlerInner};

struct TempDir {
    path: PathBuf,
}

impl TempDir {
    #[tracing::instrument(level = "debug", skip_all)]
    fn new() -> Self {
        let mut path = std::env::temp_dir();
        path.push(uuid::Uuid::new_v4().to_string());
        std::fs::create_dir_all(&path).unwrap();
        Self { path }
    }

    #[tracing::instrument(level = "debug", skip_all)]
    fn path(&self) -> &PathBuf { &self.path }
}

impl Drop for TempDir {
    fn drop(&mut self) { let _ = std::fs::remove_dir_all(&self.path); }
}

struct TestReplyRouter {
    handlers: Mutex<std::collections::HashMap<String, Arc<Mutex<Vec<MainCommand>>>>>,
    handlers_inner:
        Mutex<std::collections::HashMap<String, std::sync::Weak<ExtensionHandlerInner>>>,
    pending_accounts: Mutex<
        std::collections::HashMap<
            String,
            Vec<extensions_proto::moosync::types::ExtensionAccountDetail>,
        >,
    >,
}

#[tracing::instrument(level = "debug", skip_all)]
fn get_global_router() -> Arc<TestReplyRouter> {
    static ROUTER: std::sync::OnceLock<Arc<TestReplyRouter>> = std::sync::OnceLock::new();
    ROUTER
        .get_or_init(|| {
            Arc::new(TestReplyRouter {
                handlers: Mutex::new(std::collections::HashMap::new()),
                handlers_inner: Mutex::new(std::collections::HashMap::new()),
                pending_accounts: Mutex::new(std::collections::HashMap::new()),
            })
        })
        .clone()
}

impl TestReplyRouter {
    #[tracing::instrument(level = "debug", skip_all)]
    fn register(
        &self,
        pkg: String,
        captured_commands: Arc<Mutex<Vec<MainCommand>>>,
        handler: std::sync::Weak<ExtensionHandlerInner>,
    ) {
        self.handlers
            .lock()
            .unwrap()
            .insert(pkg.clone(), captured_commands);
        self.handlers_inner.lock().unwrap().insert(pkg, handler);
    }

    #[tracing::instrument(level = "debug", skip_all)]
    fn remove(&self, pkg: &str) {
        self.handlers.lock().unwrap().remove(pkg);
        self.handlers_inner.lock().unwrap().remove(pkg);
        self.pending_accounts.lock().unwrap().remove(pkg);
    }

    #[tracing::instrument(level = "debug", skip_all)]
    fn get_captured_commands(&self, package_name: &str) -> Option<Arc<Mutex<Vec<MainCommand>>>> {
        self.handlers.lock().unwrap().get(package_name).cloned()
    }

    #[tracing::instrument(level = "debug", skip_all)]
    fn drain_pending_accounts(
        &self,
        package_name: &str,
    ) -> Option<Vec<extensions_proto::moosync::types::ExtensionAccountDetail>> {
        self.pending_accounts.lock().unwrap().remove(package_name)
    }
}

impl ReplyHandler for TestReplyRouter {
    #[tracing::instrument(level = "debug", skip_all)]
    fn get_song(
        &self,
        package_name: &str,
        options: GetSongOptions,
    ) -> Result<Vec<Song>, ExtensionError> {
        if let Some(cmds) = self.get_captured_commands(package_name) {
            let mut cmds = cmds.lock().unwrap();
            cmds.push(MainCommand {
                command: Some(main_command::Command::GetSong(
                    extensions_proto::moosync::types::GetSongRequest {
                        options: Some(options),
                    },
                )),
            });
        }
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
    fn get_current_song(&self, package_name: &str) -> Result<Option<Song>, ExtensionError> {
        if let Some(cmds) = self.get_captured_commands(package_name) {
            let mut cmds = cmds.lock().unwrap();
            cmds.push(MainCommand {
                command: Some(main_command::Command::GetCurrentSong(
                    extensions_proto::moosync::types::GetCurrentSongRequest {},
                )),
            });
        }
        Ok(None)
    }

    #[tracing::instrument(level = "debug", skip_all)]
    fn get_player_state(&self, package_name: &str) -> Result<i32, ExtensionError> {
        if let Some(cmds) = self.get_captured_commands(package_name) {
            let mut cmds = cmds.lock().unwrap();
            cmds.push(MainCommand {
                command: Some(main_command::Command::GetPlayerState(
                    extensions_proto::moosync::types::GetPlayerStateRequest {},
                )),
            });
        }
        Ok(0)
    }

    #[tracing::instrument(level = "debug", skip_all)]
    fn get_volume(&self, package_name: &str) -> Result<f64, ExtensionError> {
        if let Some(cmds) = self.get_captured_commands(package_name) {
            let mut cmds = cmds.lock().unwrap();
            cmds.push(MainCommand {
                command: Some(main_command::Command::GetVolume(
                    extensions_proto::moosync::types::GetVolumeRequest {},
                )),
            });
        }
        Ok(1.0)
    }

    #[tracing::instrument(level = "debug", skip_all)]
    fn get_time(&self, package_name: &str) -> Result<f64, ExtensionError> {
        if let Some(cmds) = self.get_captured_commands(package_name) {
            let mut cmds = cmds.lock().unwrap();
            cmds.push(MainCommand {
                command: Some(main_command::Command::GetTime(
                    extensions_proto::moosync::types::GetTimeRequest {},
                )),
            });
        }
        Ok(0.0)
    }

    #[tracing::instrument(level = "debug", skip_all)]
    fn get_queue(&self, package_name: &str) -> Result<(Vec<Song>, usize), ExtensionError> {
        if let Some(cmds) = self.get_captured_commands(package_name) {
            let mut cmds = cmds.lock().unwrap();
            cmds.push(MainCommand {
                command: Some(main_command::Command::GetQueue(
                    extensions_proto::moosync::types::GetQueueRequest {},
                )),
            });
        }
        Ok((vec![], 0))
    }

    #[tracing::instrument(level = "debug", skip_all)]
    fn get_preference(
        &self,
        package_name: &str,
        key: &str,
    ) -> Result<Option<extensions_proto::struct_proto::google::protobuf::Value>, ExtensionError>
    {
        if let Some(cmds) = self.get_captured_commands(package_name) {
            let mut cmds = cmds.lock().unwrap();
            cmds.push(MainCommand {
                command: Some(main_command::Command::GetPreference(
                    extensions_proto::moosync::types::GetPreferenceRequest {
                        data: Some(extensions_proto::moosync::types::PreferenceData {
                            key: key.to_string(),
                            value: None,
                        }),
                    },
                )),
            });
        }
        Ok(None)
    }

    #[tracing::instrument(level = "debug", skip_all)]
    fn set_preference(
        &self,
        package_name: &str,
        key: &str,
        value: extensions_proto::struct_proto::google::protobuf::Value,
    ) -> Result<bool, ExtensionError> {
        if let Some(cmds) = self.get_captured_commands(package_name) {
            let mut cmds = cmds.lock().unwrap();
            cmds.push(MainCommand {
                command: Some(main_command::Command::SetPreference(
                    extensions_proto::moosync::types::SetPreferenceRequest {
                        data: Some(extensions_proto::moosync::types::PreferenceData {
                            key: key.to_string(),
                            value: Some(value),
                        }),
                    },
                )),
            });
        }
        Ok(true)
    }

    #[tracing::instrument(level = "debug", skip_all)]
    fn get_secure(
        &self,
        package_name: &str,
        key: &str,
    ) -> Result<Option<extensions_proto::struct_proto::google::protobuf::Value>, ExtensionError>
    {
        if let Some(cmds) = self.get_captured_commands(package_name) {
            let mut cmds = cmds.lock().unwrap();
            cmds.push(MainCommand {
                command: Some(main_command::Command::GetSecure(
                    extensions_proto::moosync::types::GetSecureRequest {
                        data: Some(extensions_proto::moosync::types::PreferenceData {
                            key: key.to_string(),
                            value: None,
                        }),
                    },
                )),
            });
        }
        Ok(None)
    }

    #[tracing::instrument(level = "debug", skip_all)]
    fn set_secure(
        &self,
        package_name: &str,
        key: &str,
        value: extensions_proto::struct_proto::google::protobuf::Value,
    ) -> Result<bool, ExtensionError> {
        if let Some(cmds) = self.get_captured_commands(package_name) {
            let mut cmds = cmds.lock().unwrap();
            cmds.push(MainCommand {
                command: Some(main_command::Command::SetSecure(
                    extensions_proto::moosync::types::SetSecureRequest {
                        data: Some(extensions_proto::moosync::types::PreferenceData {
                            key: key.to_string(),
                            value: Some(value),
                        }),
                    },
                )),
            });
        }
        Ok(true)
    }

    #[tracing::instrument(level = "debug", skip_all)]
    fn add_songs(&self, package_name: &str, songs: Vec<Song>) -> Result<Vec<Song>, ExtensionError> {
        if let Some(cmds) = self.get_captured_commands(package_name) {
            let mut cmds = cmds.lock().unwrap();
            cmds.push(MainCommand {
                command: Some(main_command::Command::AddSongs(
                    extensions_proto::moosync::types::AddSongsRequest { songs },
                )),
            });
        }
        Ok(vec![])
    }

    #[tracing::instrument(level = "debug", skip_all)]
    fn remove_song(&self, package_name: &str, song: Song) -> Result<bool, ExtensionError> {
        if let Some(cmds) = self.get_captured_commands(package_name) {
            let mut cmds = cmds.lock().unwrap();
            cmds.push(MainCommand {
                command: Some(main_command::Command::RemoveSong(
                    extensions_proto::moosync::types::RemoveSongRequest { song: Some(song) },
                )),
            });
        }
        Ok(true)
    }

    #[tracing::instrument(level = "debug", skip_all)]
    fn update_song(&self, package_name: &str, song: Song) -> Result<Song, ExtensionError> {
        if let Some(cmds) = self.get_captured_commands(package_name) {
            let mut cmds = cmds.lock().unwrap();
            cmds.push(MainCommand {
                command: Some(main_command::Command::UpdateSong(
                    extensions_proto::moosync::types::UpdateSongRequest {
                        song: Some(song.clone()),
                    },
                )),
            });
        }
        Ok(song)
    }

    #[tracing::instrument(level = "debug", skip_all)]
    fn add_playlist(
        &self,
        package_name: &str,
        playlist: Playlist,
    ) -> Result<String, ExtensionError> {
        if let Some(cmds) = self.get_captured_commands(package_name) {
            let mut cmds = cmds.lock().unwrap();
            cmds.push(MainCommand {
                command: Some(main_command::Command::AddPlaylist(
                    extensions_proto::moosync::types::AddPlaylistRequest {
                        playlist: Some(playlist),
                    },
                )),
            });
        }
        Ok("test".to_string())
    }

    #[tracing::instrument(level = "debug", skip_all)]
    fn add_to_playlist(
        &self,
        package_name: &str,
        playlist_id: String,
        songs: Vec<Song>,
    ) -> Result<bool, ExtensionError> {
        if let Some(cmds) = self.get_captured_commands(package_name) {
            let mut cmds = cmds.lock().unwrap();
            cmds.push(MainCommand {
                command: Some(main_command::Command::AddToPlaylist(
                    extensions_proto::moosync::types::AddToPlaylistRequest { playlist_id, songs },
                )),
            });
        }
        Ok(true)
    }

    #[tracing::instrument(level = "debug", skip_all)]
    fn register_oauth(&self, package_name: &str, url: String) -> Result<bool, ExtensionError> {
        if let Some(cmds) = self.get_captured_commands(package_name) {
            let mut cmds = cmds.lock().unwrap();
            cmds.push(MainCommand {
                command: Some(main_command::Command::RegisterOauth(
                    extensions_proto::moosync::types::RegisterOauthRequest { url },
                )),
            });
        }
        Ok(true)
    }

    #[tracing::instrument(level = "debug", skip_all)]
    fn open_external_url(&self, package_name: &str, url: String) -> Result<bool, ExtensionError> {
        if let Some(cmds) = self.get_captured_commands(package_name) {
            let mut cmds = cmds.lock().unwrap();
            cmds.push(MainCommand {
                command: Some(main_command::Command::OpenExternalUrl(
                    extensions_proto::moosync::types::OpenExternalUrlRequest { url },
                )),
            });
        }
        Ok(true)
    }

    #[tracing::instrument(level = "debug", skip_all)]
    fn set_account(
        &self,
        package_name: &str,
        account: extensions_proto::moosync::types::ExtensionAccountDetail,
    ) -> Result<bool, ExtensionError> {
        let mut applied = false;
        if let Some(weak_handler) = self.handlers_inner.lock().unwrap().get(package_name)
            && let Some(handler) = weak_handler.upgrade()
            && let Some(ext) = handler.extensions_map.read().unwrap().get(package_name)
        {
            ext.set_account(account.clone());
            applied = true;
        }
        if !applied {
            self.pending_accounts
                .lock()
                .unwrap()
                .entry(package_name.to_string())
                .or_default()
                .push(account.clone());
        }

        if let Some(cmds) = self.get_captured_commands(package_name) {
            let mut cmds = cmds.lock().unwrap();
            cmds.push(MainCommand {
                command: Some(main_command::Command::SetAccount(
                    extensions_proto::moosync::types::SetAccountRequest {
                        account: Some(account),
                    },
                )),
            });
        }
        Ok(true)
    }

    #[tracing::instrument(level = "debug", skip_all)]
    fn register_user_preference(
        &self,
        package_name: &str,
        prefs: Vec<PreferenceItem>,
    ) -> Result<bool, ExtensionError> {
        if let Some(cmds) = self.get_captured_commands(package_name) {
            let mut cmds = cmds.lock().unwrap();
            cmds.push(MainCommand {
                command: Some(main_command::Command::RegisterUserPreference(
                    extensions_proto::moosync::types::RegisterUserPreferenceRequest { prefs },
                )),
            });
        }
        Ok(true)
    }

    #[tracing::instrument(level = "debug", skip_all)]
    fn unregister_user_preference(
        &self,
        package_name: &str,
        keys: Vec<String>,
    ) -> Result<bool, ExtensionError> {
        if let Some(cmds) = self.get_captured_commands(package_name) {
            let mut cmds = cmds.lock().unwrap();
            cmds.push(MainCommand {
                command: Some(main_command::Command::UnregisterUserPreference(
                    extensions_proto::moosync::types::UnregisterUserPreferenceRequest { keys },
                )),
            });
        }
        Ok(true)
    }

    #[tracing::instrument(level = "debug", skip_all)]
    fn extensions_updated(&self, package_name: &str) -> Result<(), ExtensionError> {
        if let Some(cmds) = self.get_captured_commands(package_name) {
            let mut cmds = cmds.lock().unwrap();
            cmds.push(MainCommand {
                command: Some(main_command::Command::ExtensionsUpdated(
                    extensions_proto::moosync::types::ExtensionsUpdatedRequest {},
                )),
            });
        }
        Ok(())
    }

    #[tracing::instrument(level = "debug", skip_all)]
    fn get_app_version(&self, package_name: &str) -> Result<String, ExtensionError> {
        if let Some(cmds) = self.get_captured_commands(package_name) {
            let mut cmds = cmds.lock().unwrap();
            cmds.push(MainCommand {
                command: Some(main_command::Command::GetAppVersion(
                    extensions_proto::moosync::types::GetAppVersionRequest {},
                )),
            });
        }
        Ok("1.17.0".to_string())
    }

    #[tracing::instrument(level = "debug", skip_all)]
    fn get_cache(
        &self,
        _package_name: &str,
        _key: &str,
    ) -> Result<Option<Vec<u8>>, ExtensionError> {
        Ok(None)
    }

    #[tracing::instrument(level = "debug", skip_all)]
    fn set_cache(
        &self,
        _package_name: &str,
        _key: &str,
        _data: Vec<u8>,
        _ttl_seconds: Option<u64>,
    ) -> Result<bool, ExtensionError> {
        Ok(true)
    }
}

struct TestCleanupGuard {
    package_name: String,
    dest_ext_path: PathBuf,
    handler: Arc<ExtensionHandlerInner>,
    _temp_dir: TempDir,
}

impl Drop for TestCleanupGuard {
    fn drop(&mut self) {
        self.handler.remove_extension(&self.package_name);
        let _ = std::fs::remove_dir_all(&self.dest_ext_path);
        get_global_router().remove(&self.package_name);
    }
}

#[tracing::instrument(level = "debug", skip_all)]
fn resolve_source_extension_path(subdir: &str, runfiles_dir: &str) -> PathBuf {
    let subdir_or_default = if subdir.is_empty() { "default" } else { subdir };
    let candidates = [
        PathBuf::from(runfiles_dir)
            .join("_main/sample_extensions")
            .join(subdir_or_default),
        PathBuf::from(runfiles_dir)
            .join("moosync/sample_extensions")
            .join(subdir_or_default),
        PathBuf::from(runfiles_dir)
            .join("moosync_ext+/sample_extensions")
            .join(subdir_or_default),
        PathBuf::from(runfiles_dir)
            .join("moosync_ext/sample_extensions")
            .join(subdir_or_default),
    ];
    let path = candidates
        .iter()
        .find(|p| p.exists())
        .cloned()
        .unwrap_or_else(|| candidates[0].clone());
    if !path.exists() {
        panic!("Source extensions path not found: {:?}", path);
    }
    path
}

#[tracing::instrument(level = "debug", skip_all)]
fn copy_extension_files(src_path: &Path, dest_path: &Path) {
    for entry in std::fs::read_dir(src_path).unwrap() {
        let entry = entry.unwrap();
        let path = entry.path();
        if path.is_file() {
            if path.extension().and_then(|e| e.to_str()) == Some("msxt") {
                continue;
            }
            let dest = dest_path.join(path.file_name().unwrap());
            std::fs::copy(&path, &dest).unwrap();
            #[cfg(unix)]
            {
                let perms = std::fs::Permissions::from_mode(0o600);
                std::fs::set_permissions(&dest, perms).unwrap();
            }
        } else if path.is_dir() {
            let nested_manifest = path.join("manifest.pb");
            if nested_manifest.is_file() {
                let dest = dest_path.join("manifest.pb");
                std::fs::copy(&nested_manifest, &dest).unwrap();
                #[cfg(unix)]
                {
                    let perms = std::fs::Permissions::from_mode(0o600);
                    std::fs::set_permissions(&dest, perms).unwrap();
                }
            }
        }
    }
}

#[tracing::instrument(level = "debug", skip_all)]
fn write_test_manifest(dest_ext_path: &Path, actual_pkg: &str) {
    let manifest_pb_path = dest_ext_path.join("manifest.pb");
    if manifest_pb_path.exists() {
        let contents = std::fs::read(&manifest_pb_path).unwrap();
        let mut manifest =
            extensions_proto::moosync::types::ExtensionManifest::decode(&contents[..]).unwrap();
        manifest.package_name = actual_pkg.to_string();
        if manifest.icon.is_empty() {
            manifest.icon = "icon.png".to_string();
        }
        std::fs::write(&manifest_pb_path, prost::Message::encode_to_vec(&manifest)).unwrap();
    } else {
        let manifest = extensions_proto::moosync::types::ExtensionManifest {
            package_name: actual_pkg.to_string(),
            display_name: "Sample Extension".to_string(),
            version: "1.0.0".to_string(),
            extension_entry: "sample_extension.wasm".to_string(),
            icon: "icon.png".to_string(),
            author: Some("Moosync".to_string()),
            ..Default::default()
        };
        std::fs::write(&manifest_pb_path, prost::Message::encode_to_vec(&manifest)).unwrap();
    }
}

async fn setup_extension_at(
    subdir: &str,
    pkg: &str,
) -> (
    Arc<ExtensionHandlerInner>,
    String,
    Arc<Mutex<Vec<MainCommand>>>,
    TestCleanupGuard,
) {
    let temp_dir = TempDir::new();
    let cache_path = temp_dir.path().join("cache");
    let extensions_path = temp_dir.path().join("extensions");
    async_create_dir_all(&extensions_path).await.unwrap();
    let handler = Arc::new(ExtensionHandlerInner::new(extensions_path, cache_path));

    let runfiles_dir = std::env::var("TEST_SRCDIR").unwrap_or_else(|_| ".".to_string());
    let src_ext_path = resolve_source_extension_path(subdir, &runfiles_dir);

    let uuid_str = uuid::Uuid::new_v4().simple().to_string();
    let actual_pkg = format!("{}.t{}", pkg, uuid_str);
    let dest_ext_path = temp_dir.path().join("extensions").join(&actual_pkg);
    async_create_dir_all(&dest_ext_path).await.unwrap();

    copy_extension_files(&src_ext_path, &dest_ext_path);
    write_test_manifest(&dest_ext_path, &actual_pkg);

    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| {
        let _ = tracing_subscriber::fmt()
            .with_env_filter("debug,extism=debug,extism_pdk=debug,cranelift_codegen=warn,wasmtime_cranelift=warn,wasmtime_internal_cranelift=warn,wasmtime=warn")
            .try_init();
    });

    let captured_commands = Arc::new(Mutex::new(Vec::<MainCommand>::new()));
    get_global_router().register(
        actual_pkg.clone(),
        captured_commands.clone(),
        Arc::downgrade(&handler),
    );

    let reply_handler = get_global_router() as Arc<dyn ReplyHandler>;
    handler
        .spawn_single_extension(&dest_ext_path.join("manifest.pb"), reply_handler, &[], true)
        .unwrap();

    if let Some(pending) = get_global_router().drain_pending_accounts(&actual_pkg)
        && let Some(ext) = handler.extensions_map.read().unwrap().get(&actual_pkg)
    {
        for acc in pending {
            ext.set_account(acc);
        }
    }

    let list = handler.get_installed_extensions();
    if !list.iter().any(|e| e.package_name == actual_pkg) {
        panic!("Setup failed: {} not found in {:?}", actual_pkg, list);
    }

    let start = std::time::Instant::now();
    loop {
        {
            let cmds = captured_commands.lock().unwrap();
            if cmds
                .iter()
                .any(|c| matches!(c.command, Some(main_command::Command::ExtensionsUpdated(_))))
            {
                break;
            }
        }
        if start.elapsed() > std::time::Duration::from_secs(5) {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }

    captured_commands.lock().unwrap().clear();

    let cleanup_guard = TestCleanupGuard {
        package_name: actual_pkg.clone(),
        dest_ext_path,
        handler: handler.clone(),
        _temp_dir: temp_dir,
    };

    (handler, actual_pkg, captured_commands, cleanup_guard)
}

// ---------------------------------------------------------------------------
// Macro: generate the full test suite for any fixture subdirectory + package
// ---------------------------------------------------------------------------

/// Generates the complete sample-extension test suite inside a module.
/// `$mod_name` – Rust module name (e.g. `sample_rs`)
/// `$subdir`   – fixture sub-directory name (e.g. `"rs"`)
/// `$pkg`      – expected package_name in the extension manifest (e.g.
/// `"app.moosync.sample"`)
macro_rules! generate_sample_tests {
    ($mod_name:ident, $subdir:expr, $pkg:expr, $expected_scopes:expr) => {
        mod $mod_name {
            use super::*;

            async fn setup() -> (
                Arc<ExtensionHandlerInner>,
                String,
                Arc<Mutex<Vec<MainCommand>>>,
                TestCleanupGuard,
            ) {
                setup_extension_at($subdir, $pkg).await
            }

            #[tokio::test]
            #[tracing::instrument(level = "debug", skip_all)]
            async fn test_get_provider_scopes() {
                let (handler, pkg, _, _guard) = setup().await;
                let ext = {
                    let map = handler.extensions_map.read().unwrap();
                    map.get(&pkg).unwrap().clone()
                };
                let actual_scopes: Vec<i32> = ext.manifest.scopes.iter().map(|s| s.scope).collect();
                assert_eq!(actual_scopes, $expected_scopes);
            }

            #[tokio::test]
            #[tracing::instrument(level = "debug", skip_all)]
            async fn test_accounts() {
                let (handler, pkg, _captured_commands, _guard) = setup().await;
                let ext = {
                    let map = handler.extensions_map.read().unwrap();
                    map.get(&pkg).unwrap().clone()
                };

                // Allow a small window for initial sync_account call if needed
                let start = std::time::Instant::now();
                loop {
                    if let Some(pending) = get_global_router().drain_pending_accounts(&pkg) {
                        for acc in pending {
                            ext.set_account(acc);
                        }
                    }
                    if !ext.get_accounts().is_empty()
                        || start.elapsed() > std::time::Duration::from_secs(2)
                    {
                        break;
                    }
                    tokio::time::sleep(std::time::Duration::from_millis(50)).await;
                }

                let accounts = ext.get_accounts();
                assert_eq!(accounts.len(), 1);
                assert!(!accounts[0].id.is_empty());
                assert!(!accounts[0].name.is_empty());
            }

            #[tokio::test]
            #[tracing::instrument(level = "debug", skip_all)]
            async fn test_perform_account_login() {
                let (handler, pkg, captured_commands, _guard) = setup().await;
                let ext = {
                    let map = handler.extensions_map.read().unwrap();
                    map.get(&pkg).unwrap().clone()
                };
                let res = ext
                    .perform_account_login(PerformAccountLoginRequest {
                        account_id: "id".to_string(),
                        login_status: true,
                    })
                    .await
                    .unwrap();
                assert!(res.url == "success" || res.url == "https://example.com/oauth/authorize");

                let cmds = captured_commands.lock().unwrap();
                if let Some(main_command::Command::RegisterOauth(req)) = &cmds[0].command {
                    assert!(
                        req.url == "https://example.com/callback" || req.url == "sample_callback"
                    );
                } else {
                    panic!("Expected RegisterOauth");
                }
            }

            #[tokio::test]
            #[tracing::instrument(level = "debug", skip_all)]
            async fn test_custom_request_preferences() {
                let (handler, pkg, captured_commands, _guard) = setup().await;
                let ext = {
                    let map = handler.extensions_map.read().unwrap();
                    map.get(&pkg).unwrap().clone()
                };
                let res = ext
                    .custom_request(CustomRequest {
                        request_id: "preferences_test".to_string(),
                        payload: None,
                    })
                    .await
                    .unwrap();
                assert!(res.data.is_none());

                let cmds = captured_commands.lock().unwrap();
                assert_eq!(cmds.len(), 2);
                assert!(matches!(
                    cmds[0].command,
                    Some(main_command::Command::RegisterUserPreference(_))
                ));
                assert!(matches!(
                    cmds[1].command,
                    Some(main_command::Command::UnregisterUserPreference(_))
                ));
            }

            #[tokio::test]
            #[tracing::instrument(level = "debug", skip_all)]
            async fn test_custom_request_http_get() {
                let (handler, pkg, _, _guard) = setup().await;
                let ext = {
                    let map = handler.extensions_map.read().unwrap();
                    map.get(&pkg).unwrap().clone()
                };
                let res = ext
                    .custom_request(CustomRequest {
                        request_id: "http_get_test".to_string(),
                        payload: None,
                    })
                    .await
                    .unwrap();
                assert!(res.data.is_none());
            }

            #[tokio::test]
            #[tracing::instrument(level = "debug", skip_all)]
            async fn test_custom_request_http_request() {
                let (handler, pkg, _, _guard) = setup().await;
                let ext = {
                    let map = handler.extensions_map.read().unwrap();
                    map.get(&pkg).unwrap().clone()
                };
                let res = ext
                    .custom_request(CustomRequest {
                        request_id: "http_request_test".to_string(),
                        payload: None,
                    })
                    .await
                    .unwrap();
                assert!(res.data.is_none());
            }

            #[tokio::test]
            #[tracing::instrument(level = "debug", skip_all)]
            async fn test_custom_request_http_batch_get() {
                let (handler, pkg, _, _guard) = setup().await;
                let ext = {
                    let map = handler.extensions_map.read().unwrap();
                    map.get(&pkg).unwrap().clone()
                };
                let res = ext
                    .custom_request(CustomRequest {
                        request_id: "http_batch_get_test".to_string(),
                        payload: None,
                    })
                    .await
                    .unwrap();
                assert!(res.data.is_none());
            }

            #[tokio::test]
            #[tracing::instrument(level = "debug", skip_all)]
            async fn test_custom_request_http_batch_request() {
                let (handler, pkg, _, _guard) = setup().await;
                let ext = {
                    let map = handler.extensions_map.read().unwrap();
                    map.get(&pkg).unwrap().clone()
                };
                let res = ext
                    .custom_request(CustomRequest {
                        request_id: "http_batch_request_test".to_string(),
                        payload: None,
                    })
                    .await
                    .unwrap();
                assert!(res.data.is_none());
            }

            #[tokio::test]
            #[tracing::instrument(level = "debug", skip_all)]
            async fn test_search() {
                let (handler, pkg, captured_commands, _guard) = setup().await;
                let ext = {
                    let map = handler.extensions_map.read().unwrap();
                    map.get(&pkg).unwrap().clone()
                };
                let res = ext
                    .get_search_result(RequestedSearchResultRequest {
                        query: "test".to_string(),
                    })
                    .await
                    .unwrap();
                assert_eq!(res.songs.len(), 2);

                let cmds = captured_commands.lock().unwrap();
                assert!(matches!(
                    cmds[0].command,
                    Some(main_command::Command::OpenExternalUrl(_))
                ));
            }

            #[tokio::test]
            #[tracing::instrument(level = "debug", skip_all)]
            async fn test_context_menu_action() {
                let (handler, pkg, captured_commands, _guard) = setup().await;
                let ext = {
                    let map = handler.extensions_map.read().unwrap();
                    map.get(&pkg).unwrap().clone()
                };
                let _res = ext
                    .context_menu_action(ContextMenuActionRequest {
                        action_id: "add_test".to_string(),
                    })
                    .await
                    .unwrap();

                let cmds = captured_commands.lock().unwrap();
                assert_eq!(cmds.len(), 3);
                assert!(matches!(
                    cmds[0].command,
                    Some(main_command::Command::AddPlaylist(_))
                ));
                assert!(matches!(
                    cmds[1].command,
                    Some(main_command::Command::AddSongs(_))
                ));
                assert!(matches!(
                    cmds[2].command,
                    Some(main_command::Command::AddToPlaylist(_))
                ));
            }

            #[tokio::test]
            #[tracing::instrument(level = "debug", skip_all)]
            async fn test_context_menu_action_prefixed() {
                let (handler, pkg, captured_commands, _guard) = setup().await;
                let ext = {
                    let map = handler.extensions_map.read().unwrap();
                    map.get(&pkg).unwrap().clone()
                };
                let _res = ext
                    .context_menu_action(ContextMenuActionRequest {
                        action_id: format!("extension:{}:add_test", pkg),
                    })
                    .await
                    .unwrap();

                let cmds = captured_commands.lock().unwrap();
                assert_eq!(cmds.len(), 3);
                assert!(matches!(
                    cmds[0].command,
                    Some(main_command::Command::AddPlaylist(_))
                ));
                assert!(matches!(
                    cmds[1].command,
                    Some(main_command::Command::AddSongs(_))
                ));
                assert!(matches!(
                    cmds[2].command,
                    Some(main_command::Command::AddToPlaylist(_))
                ));
            }

            #[tokio::test]
            #[tracing::instrument(level = "debug", skip_all)]
            async fn test_preference_changed() {
                let (handler, pkg, captured_commands, _guard) = setup().await;
                let ext = {
                    let map = handler.extensions_map.read().unwrap();
                    map.get(&pkg).unwrap().clone()
                };
                let _res = ext
                    .preference_changed(PreferenceChangedRequest {
                        preference: Some(PreferenceArgs {
                            key: "test_key".to_string(),
                            value: Default::default(),
                        }),
                    })
                    .await
                    .unwrap();

                let cmds = captured_commands.lock().unwrap();
                assert_eq!(cmds.len(), 2);
                assert!(matches!(
                    cmds[0].command,
                    Some(main_command::Command::GetPreference(_))
                ));
                assert!(matches!(
                    cmds[1].command,
                    Some(main_command::Command::GetSecure(_))
                ));
            }

            #[tokio::test]
            #[tracing::instrument(level = "debug", skip_all)]
            async fn test_queue_changed() {
                let (handler, pkg, captured_commands, _guard) = setup().await;
                let ext = {
                    let map = handler.extensions_map.read().unwrap();
                    map.get(&pkg).unwrap().clone()
                };
                let _res = ext
                    .song_queue_changed(SongQueueChangedRequest {
                        queue_state: Some(Default::default()),
                    })
                    .await
                    .unwrap();

                let cmds = captured_commands.lock().unwrap();
                assert!(matches!(
                    cmds[0].command,
                    Some(main_command::Command::GetQueue(_))
                ));
            }

            #[tokio::test]
            #[tracing::instrument(level = "debug", skip_all)]
            async fn test_volume_changed() {
                let (handler, pkg, captured_commands, _guard) = setup().await;
                let ext = {
                    let map = handler.extensions_map.read().unwrap();
                    map.get(&pkg).unwrap().clone()
                };
                let _res = ext
                    .volume_changed(VolumeChangedRequest { volume: 1.0 })
                    .await
                    .unwrap();

                let cmds = captured_commands.lock().unwrap();
                assert!(matches!(
                    cmds[0].command,
                    Some(main_command::Command::GetVolume(_))
                ));
            }

            #[tokio::test]
            #[tracing::instrument(level = "debug", skip_all)]
            async fn test_player_state_changed() {
                let (handler, pkg, captured_commands, _guard) = setup().await;
                let ext = {
                    let map = handler.extensions_map.read().unwrap();
                    map.get(&pkg).unwrap().clone()
                };
                let _res = ext
                    .player_state_changed(PlayerStateChangedRequest {
                        state: PlayerState::Playing.into(),
                    })
                    .await
                    .unwrap();

                let cmds = captured_commands.lock().unwrap();
                assert!(matches!(
                    cmds[0].command,
                    Some(main_command::Command::GetPlayerState(_))
                ));
            }

            #[tokio::test]
            #[tracing::instrument(level = "debug", skip_all)]
            async fn test_song_changed() {
                let (handler, pkg, captured_commands, _guard) = setup().await;
                let ext = {
                    let map = handler.extensions_map.read().unwrap();
                    map.get(&pkg).unwrap().clone()
                };
                let _res = ext
                    .song_changed(SongChangedRequest { song: None })
                    .await
                    .unwrap();

                let cmds = captured_commands.lock().unwrap();
                assert!(matches!(
                    cmds[0].command,
                    Some(main_command::Command::GetCurrentSong(_))
                ));
            }

            #[tokio::test]
            #[tracing::instrument(level = "debug", skip_all)]
            async fn test_seeked() {
                let (handler, pkg, captured_commands, _guard) = setup().await;
                let ext = {
                    let map = handler.extensions_map.read().unwrap();
                    map.get(&pkg).unwrap().clone()
                };
                let _res = ext.seeked(SeekedRequest { position: 10.0 }).await.unwrap();

                let cmds = captured_commands.lock().unwrap();
                assert!(matches!(
                    cmds[0].command,
                    Some(main_command::Command::GetTime(_))
                ));
            }
        }
    };
}

generate_sample_tests!(
    sample_rs,
    "default",
    "app.moosync.sample",
    vec![0, 9, 11, 12, 18]
);

mod sample_empty {
    use super::*;

    #[tracing::instrument(level = "debug", skip_all)]
    async fn setup() -> (
        Arc<ExtensionHandlerInner>,
        String,
        Arc<Mutex<Vec<MainCommand>>>,
        TestCleanupGuard,
    ) {
        setup_extension_at("empty", "app.moosync.sample.empty").await
    }

    #[tokio::test]
    #[tracing::instrument(level = "debug", skip_all)]
    async fn test_empty_search() {
        let (handler, pkg, _captured_commands, _guard) = setup().await;
        let ext = {
            let map = handler.extensions_map.read().unwrap();
            map.get(&pkg).unwrap().clone()
        };
        let res = ext
            .get_search_result(RequestedSearchResultRequest {
                query: "anything".to_string(),
            })
            .await
            .unwrap();
        assert_eq!(res.songs.len(), 0);
        assert_eq!(res.playlists.len(), 0);
    }

    #[tokio::test]
    #[tracing::instrument(level = "debug", skip_all)]
    async fn test_empty_playlists() {
        let (handler, pkg, _captured_commands, _guard) = setup().await;
        let ext = {
            let map = handler.extensions_map.read().unwrap();
            map.get(&pkg).unwrap().clone()
        };
        let res = ext
            .get_playlists(RequestedPlaylistsRequest { refresh: false })
            .await
            .unwrap();
        assert_eq!(res.playlists.len(), 0);
    }
}

mod sample_trap_test {
    use std::time::Duration;

    use super::*;

    #[tracing::instrument(level = "debug", skip_all)]
    async fn setup() -> (
        Arc<ExtensionHandlerInner>,
        String,
        Arc<Mutex<Vec<MainCommand>>>,
        TestCleanupGuard,
    ) {
        setup_extension_at("trap_test", "app.moosync.sample.trap_test").await
    }

    #[tracing::instrument(level = "debug", skip_all)]
    fn count_init_calls(captured_commands: &Arc<Mutex<Vec<MainCommand>>>) -> usize {
        captured_commands
            .lock()
            .unwrap()
            .iter()
            .filter(|cmd| matches!(cmd.command, Some(main_command::Command::GetTime(_))))
            .count()
    }

    #[tokio::test]
    #[tracing::instrument(level = "debug", skip_all)]
    async fn test_trap_once_recovers_and_retries_transparently() {
        let (handler, pkg, captured_commands, _guard) = setup().await;
        let ext = {
            let map = handler.extensions_map.read().unwrap();
            map.get(&pkg).unwrap().clone()
        };

        let res = ext
            .custom_request(CustomRequest {
                request_id: "trap_once".to_string(),
                ..Default::default()
            })
            .await;

        assert!(res.is_ok(), "expected transparent recovery, got {:?}", res);
        assert_eq!(res.unwrap().data, Some(b"recovered".to_vec()));
        assert_eq!(count_init_calls(&captured_commands), 1);
    }

    #[tokio::test]
    #[tracing::instrument(level = "debug", skip_all)]
    async fn test_cancel_interrupt_recreates_plugin_in_background() {
        let (handler, pkg, captured_commands, _guard) = setup().await;
        let ext = {
            let map = handler.extensions_map.read().unwrap();
            map.get(&pkg).unwrap().clone()
        };

        let cancelled = tokio::time::timeout(
            Duration::from_millis(150),
            ext.custom_request(CustomRequest {
                request_id: "spin".to_string(),
                ..Default::default()
            }),
        )
        .await;
        let ping_res = ext
            .custom_request(CustomRequest {
                request_id: "ping".to_string(),
                ..Default::default()
            })
            .await;

        assert!(cancelled.is_err());
        assert!(
            ping_res.is_ok(),
            "expected ping to succeed after cancel recovery, got {:?}",
            ping_res
        );
        assert_eq!(ping_res.unwrap().data, Some(b"pong".to_vec()));
        assert_eq!(count_init_calls(&captured_commands), 1);
    }

    #[tokio::test]
    #[tracing::instrument(level = "debug", skip_all)]
    async fn test_repeated_traps_trip_circuit_breaker() {
        let (handler, pkg, _captured_commands, _guard) = setup().await;
        let ext = {
            let map = handler.extensions_map.read().unwrap();
            map.get(&pkg).unwrap().clone()
        };

        for _ in 0..5 {
            let _ = ext
                .custom_request(CustomRequest {
                    request_id: "trap".to_string(),
                    ..Default::default()
                })
                .await;
        }
        let after_breaker = ext
            .custom_request(CustomRequest {
                request_id: "ping".to_string(),
                ..Default::default()
            })
            .await;

        assert!(
            matches!(after_breaker, Err(ExtensionError::PluginTrapped { .. })),
            "expected PluginTrapped after repeated traps, got {:?}",
            after_breaker
        );
    }

    #[tokio::test]
    #[tracing::instrument(level = "debug", skip_all)]
    async fn test_application_error_does_not_reset_plugin() {
        let (handler, pkg, captured_commands, _guard) = setup().await;
        let ext = {
            let map = handler.extensions_map.read().unwrap();
            map.get(&pkg).unwrap().clone()
        };

        let err_res = ext
            .custom_request(CustomRequest {
                request_id: "app_error".to_string(),
                ..Default::default()
            })
            .await;
        let ping_res = ext
            .custom_request(CustomRequest {
                request_id: "ping".to_string(),
                ..Default::default()
            })
            .await;

        assert!(matches!(err_res, Err(ExtensionError::Extism(_))));
        assert!(ping_res.is_ok());
        assert_eq!(ping_res.unwrap().data, Some(b"pong".to_vec()));
        assert_eq!(count_init_calls(&captured_commands), 0);
    }

    #[tokio::test]
    #[tracing::instrument(level = "debug", skip_all)]
    async fn test_cancelling_queued_call_does_not_interrupt_running_call() {
        let (handler, pkg, captured_commands, _guard) = setup().await;
        let ext = {
            let map = handler.extensions_map.read().unwrap();
            map.get(&pkg).unwrap().clone()
        };
        let ext_for_slow = ext.clone();
        let slow_task = tokio::spawn(async move {
            ext_for_slow
                .custom_request(CustomRequest {
                    request_id: "slow".to_string(),
                    ..Default::default()
                })
                .await
        });
        tokio::time::sleep(Duration::from_millis(30)).await;

        let cancelled = tokio::time::timeout(
            Duration::from_millis(30),
            ext.custom_request(CustomRequest {
                request_id: "ping".to_string(),
                ..Default::default()
            }),
        )
        .await;
        let slow_res = slow_task.await.unwrap();

        assert!(cancelled.is_err());
        assert!(
            slow_res.is_ok(),
            "expected slow call to complete uninterrupted, got {:?}",
            slow_res
        );
        assert_eq!(slow_res.unwrap().data, Some(b"done".to_vec()));
        assert_eq!(count_init_calls(&captured_commands), 0);
    }
}
