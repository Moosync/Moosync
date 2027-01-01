use std::{
    collections::HashSet,
    rc::Rc,
    sync::Arc,
    time::{SystemTime, UNIX_EPOCH},
};

use database::Database;
use extensions::{Extension, ExtensionError, ExtensionGroupExt};
use extensions_proto::moosync::types::{
    ContextMenuActionRequest, ContextMenuReturnType, ExtensionProviderScope,
    RequestedAlbumSongsRequest, RequestedArtistSongsRequest, RequestedPlaylistContextMenuRequest,
    RequestedSongContextMenuRequest,
};
use futures::StreamExt;
use slint::{ComponentHandle, Image, Model, ModelRc, SharedString, VecModel, Weak};
use songs_proto::moosync::types::{
    Album, Artist, Genre, GetSongOptions, PlaybackSource, Playlist, Song, SongType,
};
use state_manager::StateManager;
use tracing::{Instrument, error};
use types::{prelude::SongsExt, recommendations::song_title_artist_key};

use super::{
    image::load_or_fetch_image,
    lazy_model::make_lazy_song_model,
    models::IntoVec,
    navigation::{goto_album, goto_artist},
    queue::record_playlist_adds,
};
use crate::{
    AlbumContentPageProps, AlbumModel, AlbumsPageProps, AppCallbacks, AppProps,
    ArtistContentPageProps, ArtistModel, ArtistsPageProps, ContextMenuItem, ContextMenuItems,
    ContextSubMenuItem, ExtensionProviderItem, GenreModel, MainWindow, Pages,
    PlaylistContentPageProps, PlaylistModel, PlaylistsPageProps, SavePlaylistState, SongModel,
    main_content::{explore_feed::remove_matching_songs, playlists::PlaylistsPageHandler},
};

pub const ACTION_ADD_TO_LIBRARY: &str = "add_to_library";

pub const ACTION_ADD_TO_PLAYLIST_NEW: &str = "add_to_playlist:__new__";
pub const PREFIX_ADD_TO_PLAYLIST: &str = "add_to_playlist:";
pub const ACTION_ADD_TO_PLAYLIST: &str = "add_to_playlist";
pub const ACTION_REMOVE_FROM_PLAYLIST: &str = "remove_from_playlist";
/// Context menu action ID that permanently dismisses a recommended track.
pub const ACTION_NOT_INTERESTED: &str = "not_interested";
pub const PREFIX_GOTO_ALBUM: &str = "goto_album:";
pub const PREFIX_GOTO_ARTIST: &str = "goto_artist:";
pub const PREFIX_GOTO_NAME: &str = "name:";
pub const ACTION_GOTO_ARTIST: &str = "goto_artist";
pub const PREFIX_GOTO: &str = "goto_";
pub const PREFIX_EXTENSION: &str = "extension:";
pub const ACTION_EXTENSIONS: &str = "extensions";
pub const PREFIX_TOGGLE_EXTENSION: &str = "toggle_extension:";
pub const ACTION_PLAY_NOW: &str = "play_now";
pub const ACTION_PLAY_NEXT: &str = "play_next";
pub const ACTION_CLEAR_QUEUE_AND_PLAY: &str = "clear_queue_and_play";
pub const ACTION_ADD_TO_QUEUE: &str = "add_to_queue";
pub const ACTION_CREATE_SMART_PLAYLIST: &str = "create_smart_playlist";

/// Maps the currently active UI page to its analytics `PlaybackSource`.
#[tracing::instrument(level = "trace", skip_all)]
pub fn playback_source_for_page(page: Pages) -> PlaybackSource {
    match page {
        Pages::Explore => PlaybackSource::Explore,
        Pages::Search => PlaybackSource::Search,
        Pages::Playlists | Pages::PlaylistContent => PlaybackSource::Playlist,
        Pages::Albums | Pages::AlbumContent => PlaybackSource::Album,
        Pages::Artists | Pages::ArtistContent => PlaybackSource::Artist,
        Pages::AllSongs | Pages::Genres | Pages::GenreContent => PlaybackSource::Manual,
    }
}

#[derive(Clone)]
enum ExtensionMenuRequest {
    Songs(Vec<Song>),
    Playlist(Playlist),
}

/// Creates a top-level context menu item without a submenu.
#[tracing::instrument(level = "debug", skip_all)]
fn make_context_menu_item(
    action_id: impl Into<SharedString>,
    title: impl Into<SharedString>,
    icon: Image,
) -> ContextMenuItem {
    ContextMenuItem {
        action_id: action_id.into(),
        title: title.into(),
        icon,
        extension_package: SharedString::default(),
        has_sub_menu: false,
        sub_items: ModelRc::default(),
    }
}

/// Creates a top-level context menu item owned by an extension.
#[tracing::instrument(level = "debug", skip_all)]
fn make_extension_context_menu_item(
    action_id: impl Into<SharedString>,
    title: impl Into<SharedString>,
    extension_package: impl Into<SharedString>,
) -> ContextMenuItem {
    ContextMenuItem {
        action_id: action_id.into(),
        title: title.into(),
        icon: Image::default(),
        extension_package: extension_package.into(),
        has_sub_menu: false,
        sub_items: ModelRc::default(),
    }
}

/// Creates a nested context submenu item.
#[tracing::instrument(level = "debug", skip_all)]
fn make_context_sub_item(
    action_id: impl Into<SharedString>,
    title: impl Into<SharedString>,
    icon: Image,
) -> ContextSubMenuItem {
    ContextSubMenuItem {
        action_id: action_id.into(),
        title: title.into(),
        icon,
        extension_package: SharedString::default(),
        checkable: false,
        checked: false,
    }
}

/// Appends a checkable "Extensions" submenu when extension providers exist.
#[tracing::instrument(level = "debug", skip_all)]
fn attach_extensions_submenu(
    items: &mut Vec<ContextMenuItem>,
    main_window: &MainWindow,
    providers: &ModelRc<ExtensionProviderItem>,
) {
    if providers.row_count() == 0 {
        return;
    }

    let menu_items = main_window.global::<ContextMenuItems>();
    let sub_items: Vec<ContextSubMenuItem> = (0..providers.row_count())
        .filter_map(|i| providers.row_data(i))
        .map(|provider| ContextSubMenuItem {
            action_id: format!("{PREFIX_TOGGLE_EXTENSION}{}", provider.id).into(),
            title: provider.name,
            icon: Image::default(),
            extension_package: provider.id,
            checkable: true,
            checked: provider.enabled,
        })
        .collect();

    if sub_items.is_empty() {
        return;
    }

    let title = menu_items.invoke_get_extensions_title();
    let icon = menu_items.invoke_get_extensions_icon();
    items.push(make_context_submenu_item(
        ACTION_EXTENSIONS,
        title,
        icon,
        sub_items,
    ));
}

/// Looks up whether an extension provider is currently enabled in a model.
#[tracing::instrument(level = "debug", skip_all)]
fn find_provider_enabled(providers: &ModelRc<ExtensionProviderItem>, pkg: &str) -> Option<bool> {
    (0..providers.row_count())
        .filter_map(|i| providers.row_data(i))
        .find(|p| p.id == pkg)
        .map(|p| p.enabled)
}

/// Handles a `toggle_extension:<pkg>` action for the active content page.
#[tracing::instrument(level = "debug", skip_all)]
pub fn handle_toggle_extension_context_action(
    main_window_weak: &Weak<MainWindow>,
    action: &str,
) -> bool {
    let Some(pkg) = action.strip_prefix(PREFIX_TOGGLE_EXTENSION) else {
        return false;
    };
    let Some(main_window) = main_window_weak.upgrade() else {
        return true;
    };

    let callbacks = main_window.global::<AppCallbacks>();
    match main_window.global::<AppProps>().get_active_page() {
        Pages::ArtistContent => {
            let providers = main_window
                .global::<ArtistContentPageProps>()
                .get_extension_providers();
            if let Some(enabled) = find_provider_enabled(&providers, pkg) {
                callbacks.invoke_toggle_artist_content_extension(pkg.into(), !enabled);
            }
        }
        Pages::AlbumContent => {
            let providers = main_window
                .global::<AlbumContentPageProps>()
                .get_extension_providers();
            if let Some(enabled) = find_provider_enabled(&providers, pkg) {
                callbacks.invoke_toggle_album_content_extension(pkg.into(), !enabled);
            }
        }
        Pages::PlaylistContent => {
            let providers = main_window
                .global::<PlaylistContentPageProps>()
                .get_extension_providers();
            if let Some(enabled) = find_provider_enabled(&providers, pkg) {
                callbacks.invoke_toggle_playlist_content_extension(pkg.into(), !enabled);
            }
        }
        other => {
            tracing::debug!(
                "Ignoring toggle_extension action for '{}' on non-content page {:?}",
                pkg,
                other
            );
        }
    }
    true
}

/// Creates a top-level context menu item with a populated submenu.
#[tracing::instrument(level = "debug", skip_all)]
fn make_context_submenu_item(
    action_id: impl Into<SharedString>,
    title: impl Into<SharedString>,
    icon: Image,
    sub_items: Vec<ContextSubMenuItem>,
) -> ContextMenuItem {
    ContextMenuItem {
        action_id: action_id.into(),
        title: title.into(),
        icon,
        extension_package: SharedString::default(),
        has_sub_menu: true,
        sub_items: ModelRc::new(VecModel::from(sub_items)),
    }
}

/// Appends "Go to album" and "Go to artist" items based on the first selected
/// song.
#[tracing::instrument(level = "debug", skip_all)]
fn populate_navigation_items(
    items: &mut Vec<ContextMenuItem>,
    main_window: &MainWindow,
    song_models: &ModelRc<SongModel>,
) {
    let Some(first_song) = song_models.row_data(0) else {
        return;
    };
    let menu_items = main_window.global::<ContextMenuItems>();

    if !first_song.album_name.is_empty() {
        let title = menu_items.invoke_get_goto_album_title(first_song.album_name.clone());
        let icon = menu_items.invoke_get_album_icon();
        let target = if !first_song.album_id.is_empty() {
            format!("{PREFIX_GOTO_ALBUM}{}", first_song.album_id)
        } else {
            format!(
                "{PREFIX_GOTO_ALBUM}{PREFIX_GOTO_NAME}{}",
                first_song.album_name
            )
        };
        items.push(make_context_menu_item(target, title, icon));
    }

    let artist_icon = menu_items.invoke_get_artist_icon();
    let artist_sub_items: Vec<ContextSubMenuItem> = (0..first_song.artists.row_count())
        .filter_map(|i| first_song.artists.row_data(i))
        .filter(|a| !a.id.is_empty() || !a.title.is_empty())
        .map(|a| {
            let target = if !a.id.is_empty() {
                format!("{PREFIX_GOTO_ARTIST}{}", a.id)
            } else {
                format!("{PREFIX_GOTO_ARTIST}{PREFIX_GOTO_NAME}{}", a.title)
            };
            make_context_sub_item(target, a.title, artist_icon.clone())
        })
        .collect();

    if !artist_sub_items.is_empty() {
        let title = menu_items.invoke_get_goto_artists_title();
        items.push(make_context_submenu_item(
            ACTION_GOTO_ARTIST,
            title,
            artist_icon,
            artist_sub_items,
        ));
    }
}

/// Fetches all playlists from the database.
#[tracing::instrument(level = "debug", skip_all)]
async fn fetch_playlists(db: &Database) -> Vec<Playlist> {
    match db.get_playlists(Playlist::default(), false).await {
        Ok(playlists) => playlists,
        Err(e) => {
            tracing::error!("Failed to fetch playlists for context menu: {:?}", e);
            Vec::new()
        }
    }
}

/// Asynchronously populates and inserts the "Add to playlist" submenu.
#[tracing::instrument(level = "debug", skip_all)]
fn attach_playlist_submenu(
    vec_model: Rc<VecModel<ContextMenuItem>>,
    main_window_weak: Weak<MainWindow>,
    state_manager: StateManager,
) {
    let _ = slint::spawn_local(
        async move {
            let playlists = fetch_playlists(&state_manager.get_database()).await;
            let Some(window) = main_window_weak.upgrade() else {
                return;
            };

            let menu_items = window.global::<ContextMenuItems>();
            let playlist_icon = menu_items.invoke_get_playlist_icon();
            let plus_icon = menu_items.invoke_get_plus_icon();

            let mut sub_items = Vec::with_capacity(playlists.len() + 1);
            sub_items.push(make_context_sub_item(
                ACTION_ADD_TO_PLAYLIST_NEW,
                menu_items.invoke_get_new_playlist_title(),
                plus_icon,
            ));

            for p in playlists {
                let pid = p.playlist_id.unwrap_or_default();
                sub_items.push(make_context_sub_item(
                    format!("{PREFIX_ADD_TO_PLAYLIST}{pid}"),
                    p.playlist_name,
                    playlist_icon.clone(),
                ));
            }

            let title = menu_items.invoke_get_add_to_playlist_title();
            let item =
                make_context_submenu_item(ACTION_ADD_TO_PLAYLIST, title, playlist_icon, sub_items);
            let insert_idx = (0..vec_model.row_count())
                .position(|i| {
                    vec_model
                        .row_data(i)
                        .is_some_and(|existing| existing.action_id.starts_with(PREFIX_GOTO))
                })
                .unwrap_or_else(|| vec_model.row_count());
            vec_model.insert(insert_idx, item);
        }
        .in_current_span(),
    );
}

/// Requests a context menu item from a single extension for the given target.
#[tracing::instrument(level = "debug", skip_all)]
async fn fetch_extension_menu(
    ext: Arc<Extension>,
    request: ExtensionMenuRequest,
) -> (
    Arc<Extension>,
    Result<Option<ContextMenuReturnType>, ExtensionError>,
) {
    let res = match request {
        ExtensionMenuRequest::Songs(songs) => ext
            .get_song_context_menu(RequestedSongContextMenuRequest { songs })
            .await
            .map(|r| r.menu),
        ExtensionMenuRequest::Playlist(playlist) => ext
            .get_playlist_context_menu(RequestedPlaylistContextMenuRequest {
                playlist: Some(playlist),
            })
            .await
            .map(|r| r.menu),
    };
    (ext, res)
}

/// Asynchronously fetches context menu items from matching extensions and
/// appends them to the UI model.
#[tracing::instrument(level = "debug", skip_all)]
fn attach_extension_menu_items(
    vec_model: Rc<VecModel<ContextMenuItem>>,
    state_manager: StateManager,
    request: ExtensionMenuRequest,
) {
    let scope = match request {
        ExtensionMenuRequest::Songs(_) => ExtensionProviderScope::SongContextMenu,
        ExtensionMenuRequest::Playlist(_) => ExtensionProviderScope::PlaylistContextMenu,
    };

    let _ = slint::spawn_local(
        async move {
            let Ok(extensions) = tokio::spawn(
                async move {
                    state_manager
                        .get_extension_handler()
                        .get_extensions_with_scope(scope)
                        .await
                }
                .in_current_span(),
            )
            .await
            else {
                return;
            };

            let mut tasks = extensions.with(|ext| {
                let req = request.clone();
                tokio::spawn(fetch_extension_menu(ext, req).in_current_span())
            });

            while let Some(Ok((ext, res))) = tasks.next().await {
                match res {
                    Ok(Some(menu)) if !menu.action_id.is_empty() && !menu.name.is_empty() => {
                        vec_model.push(make_extension_context_menu_item(
                            menu.action_id,
                            menu.name,
                            ext.get_package_name(),
                        ));
                    }
                    Ok(_) => {}
                    Err(e) => {
                        tracing::error!(
                            "Failed to get context menu from extension '{}': {:?}",
                            ext.get_package_name(),
                            e
                        );
                    }
                }
            }
        }
        .in_current_span(),
    );
}

/// Attaches navigation items, the playlist submenu, and extension items to a
/// song context menu.
#[tracing::instrument(level = "debug", skip_all)]
fn finalize_song_context_menu(
    main_window: &MainWindow,
    state_manager: &StateManager,
    song_models: &ModelRc<SongModel>,
    mut items: Vec<ContextMenuItem>,
) -> ModelRc<ContextMenuItem> {
    populate_navigation_items(&mut items, main_window, song_models);

    let vec_model = Rc::new(VecModel::from(items));
    let model_rc = ModelRc::new(vec_model.clone());

    attach_playlist_submenu(
        vec_model.clone(),
        main_window.as_weak(),
        state_manager.clone(),
    );

    let songs: Vec<Song> = song_models.into_vec().into_iter().map(Song::from).collect();
    if !songs.is_empty() {
        attach_extension_menu_items(
            vec_model,
            state_manager.clone(),
            ExtensionMenuRequest::Songs(songs),
        );
    }

    model_rc
}

/// Builds the context menu item model for a playlist.
#[tracing::instrument(level = "debug", skip_all)]
pub fn build_playlist_context_menu_items(
    main_window: &MainWindow,
    state_manager: StateManager,
    playlist_models: &ModelRc<PlaylistModel>,
) -> ModelRc<ContextMenuItem> {
    let menu_items = main_window.global::<ContextMenuItems>();
    let mut all_items = menu_items.invoke_get_playlists_items().into_vec();
    if main_window.global::<AppProps>().get_active_page() == Pages::PlaylistContent {
        let providers = main_window
            .global::<PlaylistContentPageProps>()
            .get_extension_providers();
        attach_extensions_submenu(&mut all_items, main_window, &providers);
    }

    let vec_model = Rc::new(VecModel::from(all_items));
    let model_rc = ModelRc::new(vec_model.clone());

    if let Some(first_playlist) = playlist_models.row_data(0) {
        attach_extension_menu_items(
            vec_model,
            state_manager,
            ExtensionMenuRequest::Playlist(Playlist::from(first_playlist)),
        );
    }

    model_rc
}

/// Returns `true` when `song` represents a non-local / remote track.
#[tracing::instrument(level = "trace", skip_all)]
pub(crate) fn is_remote_song(song: &Song) -> bool {
    song.song.as_ref().is_some_and(|inner| {
        let has_local_path = inner
            .path
            .as_deref()
            .is_some_and(|path| !path.trim().is_empty());
        let has_extension = inner
            .extension
            .as_deref()
            .is_some_and(|ext| !ext.trim().is_empty());
        !has_local_path && (inner.r#type != SongType::Local as i32 || has_extension)
    })
}

#[tracing::instrument(level = "trace", skip_all)]
fn has_remote_song_model(song_models: &ModelRc<SongModel>) -> bool {
    (0..song_models.row_count()).any(|idx| {
        song_models
            .row_data(idx)
            .is_some_and(|model| is_remote_song(&Song::from(model)))
    })
}

/// Builds the context menu item model for songs in library or content views.
#[tracing::instrument(level = "debug", skip_all)]
pub fn build_song_context_menu_items(
    main_window: &MainWindow,
    state_manager: StateManager,
    song_models: &ModelRc<SongModel>,
) -> ModelRc<ContextMenuItem> {
    let menu_items = main_window.global::<ContextMenuItems>();
    let mut all_items = menu_items.invoke_get_all_songs_items().into_vec();
    let active_page = main_window.global::<AppProps>().get_active_page();

    if active_page != Pages::AllSongs && has_remote_song_model(song_models) {
        let title = menu_items.invoke_get_add_to_library_title();
        let icon = menu_items.invoke_get_plus_icon();
        all_items.push(make_context_menu_item(ACTION_ADD_TO_LIBRARY, title, icon));
    }

    match active_page {
        Pages::PlaylistContent => {
            let title = menu_items.invoke_get_remove_from_playlist_title();
            let icon = menu_items.invoke_get_remove_icon();
            all_items.push(make_context_menu_item(
                ACTION_REMOVE_FROM_PLAYLIST,
                title,
                icon,
            ));
        }
        Pages::Explore => {
            let title = menu_items.invoke_get_not_interested_title();
            let icon = menu_items.invoke_get_remove_icon();
            all_items.push(make_context_menu_item(ACTION_NOT_INTERESTED, title, icon));
        }
        _ => {}
    }

    finalize_song_context_menu(main_window, &state_manager, song_models, all_items)
}

/// Builds the context menu item model for songs in the playback or autoplay
/// queue.
#[tracing::instrument(level = "debug", skip_all)]
pub fn build_queue_context_menu_items(
    main_window: &MainWindow,
    state_manager: StateManager,
    song_models: &ModelRc<SongModel>,
    _idx: i32,
    is_autoplay: bool,
) -> ModelRc<ContextMenuItem> {
    let menu_items = main_window.global::<ContextMenuItems>();
    let mut all_items = menu_items.invoke_get_queue_items().into_vec();
    if is_autoplay {
        let title = menu_items.invoke_get_not_interested_title();
        let icon = menu_items.invoke_get_remove_icon();
        all_items.push(make_context_menu_item(ACTION_NOT_INTERESTED, title, icon));
    }

    finalize_song_context_menu(main_window, &state_manager, song_models, all_items)
}

/// Executes a player queue action on the selected songs tagged with `origin`.
#[tracing::instrument(level = "debug", skip_all)]
async fn handle_playback_action(
    weak: &Weak<MainWindow>,
    state_manager: &StateManager,
    songs: Vec<Song>,
    action: &str,
    origin: PlaybackSource,
) {
    let player = state_manager.get_player_handler();
    let count = songs.len();
    let first_title = songs
        .first()
        .and_then(|song| song.get_title())
        .map(|title| title.into_owned())
        .unwrap_or_default();
    match action {
        ACTION_PLAY_NOW => {
            player.play_now_with_origin(songs, origin).await;
        }
        ACTION_PLAY_NEXT => {
            player.play_next_with_origin(songs, origin).await;
            if count > 0 {
                let msg = if count == 1 && !first_title.is_empty() {
                    format!("Playing \"{first_title}\" next")
                } else {
                    format!("Queued {count} song(s) to play next")
                };
                crate::show_toast(weak, msg);
            }
        }
        ACTION_CLEAR_QUEUE_AND_PLAY => {
            player.clear_and_play_with_origin(songs, origin).await;
        }
        ACTION_ADD_TO_QUEUE => {
            player.add_to_queue_with_origin(songs, origin).await;
            if count > 0 {
                let msg = if count == 1 && !first_title.is_empty() {
                    format!("Added \"{first_title}\" to queue")
                } else {
                    format!("Added {count} songs to queue")
                };
                crate::show_toast(weak, msg);
            }
        }
        _ => {}
    }
}

/// Permanently suppresses dismissed songs and removes them immediately from
/// Autoplay and visible Explore tabs.
#[tracing::instrument(level = "debug", skip_all)]
async fn handle_not_interested(
    weak: Weak<MainWindow>,
    state_manager: &StateManager,
    songs: &[Song],
) {
    if songs.is_empty() {
        return;
    }
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|dur| dur.as_secs() as i64)
        .unwrap_or(0);
    let database = state_manager.get_database();
    let mut dismissed_ids = HashSet::new();
    let mut dismissed_keys = HashSet::new();

    for song in songs {
        if let Err(err) = database.set_song_feedback(song, -1, now).await {
            error!("Failed to persist not_interested feedback: {:?}", err);
        }
        if let Some(id) = song.get_id().filter(|id| !id.is_empty()) {
            dismissed_ids.insert(id.into_owned());
        }
        if let Some(key) = song_title_artist_key(song) {
            dismissed_keys.insert(key);
        }
    }

    let player_handler = state_manager.get_player_handler();
    let removed = player_handler
        .autoplay
        .remove_matching(&dismissed_ids, &dismissed_keys);
    if removed > 0 {
        player_handler
            .autoplay
            .maybe_fetch(player_handler.player_data.queue_song_ids());
    }

    let _ = weak.upgrade_in_event_loop(move |window| {
        remove_matching_songs(&window, &dismissed_ids, &dismissed_keys);
    });
}

/// Removes the selected songs from the active playlist and refreshes the
/// playlist view.
#[tracing::instrument(level = "debug", skip_all)]
async fn handle_remove_from_playlist(
    weak: Weak<MainWindow>,
    state_manager: StateManager,
    songs: &[Song],
) {
    let Some(selected_pid) = weak
        .upgrade()
        .map(|w| {
            w.global::<PlaylistsPageProps>()
                .get_selected_playlist()
                .id
                .to_string()
        })
        .filter(|id| !id.is_empty())
    else {
        return;
    };

    let song_ids: Vec<String> = songs
        .iter()
        .filter_map(|s| s.get_id().map(|id| id.to_string()))
        .collect();

    let db = state_manager.get_database();
    if let Err(e) = db.remove_from_playlist(&selected_pid, &song_ids).await {
        tracing::error!(
            "Failed to remove songs from playlist '{}': {:?}",
            selected_pid,
            e
        );
    }

    let updated_songs = match db
        .get_songs_by_options(GetSongOptions {
            playlist: Some(Playlist {
                playlist_id: Some(selected_pid),
                ..Default::default()
            }),
            ..Default::default()
        })
        .await
    {
        Ok(songs) => songs,
        Err(e) => {
            tracing::error!("Failed to fetch updated songs for playlist: {:?}", e);
            return;
        }
    };

    let _ = weak.upgrade_in_event_loop(move |window| {
        let songs_view: Vec<SongModel> = updated_songs.into_iter().map(Into::into).collect();
        let model = make_lazy_song_model(&window, &state_manager, songs_view);
        window.global::<PlaylistContentPageProps>().set_songs(model);
    });
}

/// Permanently adds remote songs to the local library, and when triggered from
/// a playlist view also persists the playlist (if remote/missing) and links the
/// added songs to it.
#[tracing::instrument(level = "debug", skip_all)]
async fn handle_add_to_library(
    weak: Weak<MainWindow>,
    state_manager: &StateManager,
    songs: &[Song],
) {
    let remote_songs: Vec<Song> = songs
        .iter()
        .filter(|song| is_remote_song(song))
        .cloned()
        .collect();
    if remote_songs.is_empty() {
        return;
    }

    let database = state_manager.get_database();
    let inserted = match database.insert_songs(remote_songs).await {
        Ok(songs) => songs,
        Err(err) => {
            error!("Failed to insert remote songs into library: {:?}", err);
            return;
        }
    };

    let active_playlist = weak.upgrade().and_then(|window| {
        if window.global::<AppProps>().get_active_page() != Pages::PlaylistContent {
            return None;
        }
        let selected = window
            .global::<PlaylistsPageProps>()
            .get_selected_playlist();
        let playlist = Playlist::from(selected);
        let has_identity = playlist
            .playlist_id
            .as_deref()
            .is_some_and(|id| !id.trim().is_empty())
            || !playlist.playlist_name.trim().is_empty();
        has_identity.then_some(playlist)
    });

    if let Some(playlist) = active_playlist {
        let playlist_id = match playlist
            .playlist_id
            .as_deref()
            .filter(|id| !id.trim().is_empty())
        {
            Some(id) => {
                let exists = match database
                    .get_playlists(
                        Playlist {
                            playlist_id: Some(id.to_string()),
                            ..Default::default()
                        },
                        true,
                    )
                    .await
                {
                    Ok(rows) => !rows.is_empty(),
                    Err(err) => {
                        error!("Failed to check existing playlist '{}': {:?}", id, err);
                        false
                    }
                };
                if exists {
                    Some(id.to_string())
                } else {
                    match database.create_playlist(playlist).await {
                        Ok(created_id) => Some(created_id),
                        Err(err) => {
                            error!("Failed to persist playlist '{}': {:?}", id, err);
                            None
                        }
                    }
                }
            }
            None => match database.create_playlist(playlist).await {
                Ok(created_id) => Some(created_id),
                Err(err) => {
                    error!("Failed to persist playlist for added songs: {:?}", err);
                    None
                }
            },
        };

        if let Some(pid) = playlist_id {
            match database.add_to_playlist(&pid, &inserted).await {
                Ok(added_songs) => {
                    record_playlist_adds(&database, &added_songs).await;
                }
                Err(err) => {
                    error!(
                        "Failed to link library songs to playlist '{}': {:?}",
                        pid, err
                    );
                }
            }
            PlaylistsPageHandler::invalidate_cache_for(&state_manager.get_cache_dir());
        }
    }

    let count = inserted.len();
    let message = if count == 1 {
        "Added 1 song to library".to_string()
    } else {
        format!("Added {count} songs to library")
    };
    crate::show_toast(&weak, message);
}

/// Adds the selected songs to the specified playlist and records playlist-add
/// analytics for newly inserted tracks.
#[tracing::instrument(level = "debug", skip_all)]
async fn handle_add_to_playlist(state_manager: &StateManager, songs: &[Song], playlist_id: &str) {
    let database = state_manager.get_database();
    match database.add_to_playlist(playlist_id, songs).await {
        Ok(added_songs) => {
            record_playlist_adds(&database, &added_songs).await;
        }
        Err(e) => {
            error!("Failed to add songs to playlist '{}': {:?}", playlist_id, e);
        }
    }
}

/// Returns `Some(s)` if `s` is non-empty after trimming.
#[tracing::instrument(level = "trace", skip_all)]
fn non_empty(value: Option<String>) -> Option<String> {
    value.filter(|text| !text.trim().is_empty())
}

/// Resolves an album for "Go to album" by merging local DB metadata with the
/// selected song's album/artist/cover/extension metadata so remote or
/// Taste Explorer albums open cleanly even when not stored locally.
#[tracing::instrument(level = "debug", skip_all)]
pub(crate) async fn resolve_goto_album(db: &Database, target: &str, songs: &[Song]) -> Album {
    let mut from_song = songs
        .first()
        .and_then(|song| song.album.clone())
        .unwrap_or_default();
    if let Some(song) = songs.first() {
        if non_empty(from_song.album_artist.clone()).is_none() {
            from_song.album_artist = song
                .artists
                .iter()
                .find_map(|artist| non_empty(artist.artist_name.clone()));
        }
        if let Some(inner) = song.song.as_ref() {
            if non_empty(from_song.album_coverpath_high.clone()).is_none() {
                from_song.album_coverpath_high = non_empty(inner.song_cover_path_high.clone());
            }
            if non_empty(from_song.album_coverpath_low.clone()).is_none() {
                from_song.album_coverpath_low = non_empty(inner.song_cover_path_low.clone());
            }
            if non_empty(from_song.extension.clone()).is_none() {
                from_song.extension = non_empty(inner.extension.clone());
            }
        }
    }

    let query = if let Some(name) = target.strip_prefix(PREFIX_GOTO_NAME) {
        let trimmed = name.trim();
        if non_empty(from_song.album_name.clone()).is_none() && !trimmed.is_empty() {
            from_song.album_name = Some(trimmed.to_string());
        }
        (!trimmed.is_empty()).then(|| Album {
            album_name: Some(trimmed.to_string()),
            ..Default::default()
        })
    } else if !target.trim().is_empty() {
        if non_empty(from_song.album_id.clone()).is_none() {
            from_song.album_id = Some(target.to_string());
        }
        Some(Album {
            album_id: Some(target.to_string()),
            ..Default::default()
        })
    } else {
        None
    };

    let db_album = match query {
        Some(filter) => match db.get_albums(filter, false).await {
            Ok(albums) => albums.into_iter().next(),
            Err(e) => {
                tracing::error!("Failed to fetch album for target '{}': {:?}", target, e);
                None
            }
        },
        None => None,
    };

    let Some(mut merged) = db_album else {
        return from_song;
    };
    if non_empty(merged.album_id.clone()).is_none() {
        merged.album_id = from_song.album_id;
    }
    if non_empty(merged.album_name.clone()).is_none() {
        merged.album_name = from_song.album_name;
    }
    if non_empty(merged.album_artist.clone()).is_none() {
        merged.album_artist = from_song.album_artist;
    }
    if non_empty(merged.album_coverpath_high.clone()).is_none() {
        merged.album_coverpath_high = from_song.album_coverpath_high;
    }
    if non_empty(merged.album_coverpath_low.clone()).is_none() {
        merged.album_coverpath_low = from_song.album_coverpath_low;
    }
    if non_empty(merged.extension.clone()).is_none() {
        merged.extension = from_song.extension;
    }
    merged
}

/// Resolves an artist for "Go to artist" by merging local DB metadata with the
/// matching artist entry on the selected song so remote or Taste Explorer
/// artists open cleanly even when not stored locally.
#[tracing::instrument(level = "debug", skip_all)]
pub(crate) async fn resolve_goto_artist(db: &Database, target: &str, songs: &[Song]) -> Artist {
    let song_ext = songs
        .first()
        .and_then(|song| song.song.as_ref())
        .and_then(|inner| non_empty(inner.extension.clone()));

    let name_target = target.strip_prefix(PREFIX_GOTO_NAME).map(str::trim);
    let mut from_song = songs
        .first()
        .and_then(|song| {
            song.artists.iter().find(|artist| {
                if let Some(name) = name_target {
                    artist
                        .artist_name
                        .as_deref()
                        .is_some_and(|a| a.eq_ignore_ascii_case(name))
                } else {
                    !target.is_empty() && artist.artist_id.as_deref() == Some(target)
                }
            })
        })
        .cloned()
        .unwrap_or_default();

    if non_empty(from_song.extension.clone()).is_none() {
        from_song.extension = song_ext;
    }

    let query = if let Some(name) = name_target {
        if non_empty(from_song.artist_name.clone()).is_none() && !name.is_empty() {
            from_song.artist_name = Some(name.to_string());
        }
        (!name.is_empty()).then(|| Artist {
            artist_name: Some(name.to_string()),
            ..Default::default()
        })
    } else if !target.trim().is_empty() {
        if non_empty(from_song.artist_id.clone()).is_none() {
            from_song.artist_id = Some(target.to_string());
        }
        Some(Artist {
            artist_id: Some(target.to_string()),
            ..Default::default()
        })
    } else {
        None
    };

    let db_artist = match query {
        Some(filter) => match db.get_artists(filter, false).await {
            Ok(artists) => artists.into_iter().next(),
            Err(e) => {
                tracing::error!("Failed to fetch artist for target '{}': {:?}", target, e);
                None
            }
        },
        None => None,
    };

    let Some(mut merged) = db_artist else {
        return from_song;
    };
    if non_empty(merged.artist_id.clone()).is_none() {
        merged.artist_id = from_song.artist_id;
    }
    if non_empty(merged.artist_name.clone()).is_none() {
        merged.artist_name = from_song.artist_name;
    }
    if non_empty(merged.artist_mbid.clone()).is_none() {
        merged.artist_mbid = from_song.artist_mbid;
    }
    if non_empty(merged.artist_coverpath.clone()).is_none() {
        merged.artist_coverpath = from_song.artist_coverpath;
    }
    if non_empty(merged.extension.clone()).is_none() {
        merged.extension = from_song.extension;
    }
    merged
}

/// Navigates to the album or artist content page for the given target and
/// selected songs, preserving remote metadata and loading cover art if present.
#[tracing::instrument(level = "debug", skip_all)]
async fn handle_goto_entity(
    weak: Weak<MainWindow>,
    state_manager: &StateManager,
    target_page: Pages,
    target: &str,
    songs: &[Song],
) {
    let db = state_manager.get_database();
    let cache_dir = state_manager.get_cache_dir();
    match target_page {
        Pages::AlbumContent => {
            let album = resolve_goto_album(&db, target, songs).await;
            let weak_img = weak.clone();
            let _ = weak.upgrade_in_event_loop(move |window| {
                let mut model = AlbumModel::from(album);
                if !model.coverPathUrl.is_empty() {
                    let cover_url = model.coverPathUrl.to_string();
                    let expected_id = model.id.clone();
                    let expected_title = model.title.clone();
                    model.coverPath = load_or_fetch_image(&cover_url, &cache_dir, move |img| {
                        if let Some(window) = weak_img.upgrade() {
                            let props = window.global::<AlbumsPageProps>();
                            let mut selected = props.get_selected_album();
                            if selected.id == expected_id && selected.title == expected_title {
                                selected.coverPath = img;
                                props.set_selected_album(selected);
                            }
                        }
                    });
                }
                goto_album(&window, model);
            });
        }
        Pages::ArtistContent => {
            let artist = resolve_goto_artist(&db, target, songs).await;
            let weak_img = weak.clone();
            let _ = weak.upgrade_in_event_loop(move |window| {
                let mut model = ArtistModel::from(artist);
                if !model.coverPathUrl.is_empty() {
                    let cover_url = model.coverPathUrl.to_string();
                    let expected_id = model.id.clone();
                    let expected_title = model.title.clone();
                    model.coverPath = load_or_fetch_image(&cover_url, &cache_dir, move |img| {
                        if let Some(window) = weak_img.upgrade() {
                            let props = window.global::<ArtistsPageProps>();
                            let mut selected = props.get_selected_artist();
                            if selected.id == expected_id && selected.title == expected_title {
                                selected.coverPath = img;
                                props.set_selected_artist(selected);
                            }
                        }
                    });
                }
                goto_artist(&window, model);
            });
        }
        other => {
            tracing::error!("Unsupported goto entity target: {:?}", other);
        }
    }
}

/// Forwards an `extension:<pkg>:<id>` context menu action to its target
/// extension.
#[tracing::instrument(level = "debug", skip_all)]
pub async fn handle_extension_context_action(state_manager: &StateManager, action: &str) -> bool {
    let Some(rest) = action.strip_prefix(PREFIX_EXTENSION) else {
        return false;
    };
    let Some((pkg, _)) = rest.split_once(':') else {
        return false;
    };

    let ext = match state_manager.get_extension_handler().get_extension(pkg) {
        Ok(ext) => ext,
        Err(e) => {
            tracing::error!(
                "Extension '{}' not found for context menu action '{}': {:?}",
                pkg,
                action,
                e
            );
            return true;
        }
    };

    if let Err(e) = ext
        .context_menu_action(ContextMenuActionRequest {
            action_id: action.to_string(),
        })
        .await
    {
        tracing::error!(
            "Extension '{}' failed to handle context menu action '{}': {:?}",
            pkg,
            action,
            e
        );
    }
    true
}

/// Executes a song-related action asynchronously with an explicit
/// `PlaybackSource`.
#[tracing::instrument(level = "debug", skip_all)]
pub async fn execute_song_context_action_with_origin(
    weak: Weak<MainWindow>,
    state_manager: StateManager,
    songs: Vec<Song>,
    action: &str,
    origin: PlaybackSource,
) {
    if handle_extension_context_action(&state_manager, action).await {
        return;
    }
    if action == ACTION_ADD_TO_PLAYLIST_NEW {
        let _ = weak.upgrade_in_event_loop(move |window| {
            let song_models: Vec<SongModel> = songs.into_iter().map(SongModel::from).collect();
            let state = window.global::<SavePlaylistState>();
            state.set_songs(ModelRc::new(VecModel::from(song_models)));
            state.set_show_modal(true);
        });
        return;
    }
    if let Some(playlist_id) = action.strip_prefix(PREFIX_ADD_TO_PLAYLIST) {
        handle_add_to_playlist(&state_manager, &songs, playlist_id).await;
        return;
    }
    if let Some(album_target) = action.strip_prefix(PREFIX_GOTO_ALBUM) {
        handle_goto_entity(
            weak,
            &state_manager,
            Pages::AlbumContent,
            album_target,
            &songs,
        )
        .await;
        return;
    }
    if let Some(artist_target) = action.strip_prefix(PREFIX_GOTO_ARTIST) {
        handle_goto_entity(
            weak,
            &state_manager,
            Pages::ArtistContent,
            artist_target,
            &songs,
        )
        .await;
        return;
    }

    match action {
        ACTION_PLAY_NOW | ACTION_PLAY_NEXT | ACTION_CLEAR_QUEUE_AND_PLAY | ACTION_ADD_TO_QUEUE => {
            handle_playback_action(&weak, &state_manager, songs, action, origin).await;
        }
        ACTION_ADD_TO_LIBRARY => {
            handle_add_to_library(weak, &state_manager, &songs).await;
        }
        ACTION_CREATE_SMART_PLAYLIST => {
            let _ = weak.upgrade_in_event_loop(move |window| {
                let song_models: Vec<SongModel> = songs.into_iter().map(SongModel::from).collect();
                window
                    .global::<AppCallbacks>()
                    .invoke_open_smart_playlist_modal_with_songs(ModelRc::new(VecModel::from(
                        song_models,
                    )));
            });
        }
        ACTION_REMOVE_FROM_PLAYLIST => {
            handle_remove_from_playlist(weak, state_manager, &songs).await;
        }
        ACTION_NOT_INTERESTED => {
            handle_not_interested(weak, &state_manager, &songs).await;
        }
        _ => {}
    }
}

/// Dispatches a song context menu action using the active UI page's
/// `PlaybackSource`.
#[tracing::instrument(level = "debug", skip_all)]
pub fn dispatch_song_context_action(
    main_window_weak: &Weak<MainWindow>,
    state_manager: &StateManager,
    song_models: &ModelRc<SongModel>,
    action_id: &str,
) {
    let origin = main_window_weak
        .upgrade()
        .map(|window| playback_source_for_page(window.global::<AppProps>().get_active_page()))
        .unwrap_or(PlaybackSource::Manual);
    dispatch_song_context_action_with_origin(
        main_window_weak,
        state_manager,
        song_models,
        action_id,
        origin,
    );
}

/// Dispatches a song context menu action tagged with an explicit
/// `PlaybackSource`.
#[tracing::instrument(level = "debug", skip_all)]
pub fn dispatch_song_context_action_with_origin(
    main_window_weak: &Weak<MainWindow>,
    state_manager: &StateManager,
    song_models: &ModelRc<SongModel>,
    action_id: &str,
    origin: PlaybackSource,
) {
    let songs: Vec<Song> = song_models.into_vec().into_iter().map(Song::from).collect();
    let action = action_id.to_string();
    let weak = main_window_weak.clone();
    let state_manager = state_manager.clone();

    tokio::spawn(
        async move {
            execute_song_context_action_with_origin(weak, state_manager, songs, &action, origin)
                .await;
        }
        .instrument(tracing::debug_span!(
            "slint_cb_dispatch_song_context_action"
        )),
    );
}

#[tracing::instrument(level = "debug", skip_all)]
async fn dispatch_paginated_songs<F, Fut>(
    weak: Weak<MainWindow>,
    state_manager: StateManager,
    action: &str,
    origin: PlaybackSource,
    mut fetch_page: F,
) where
    F: FnMut(Option<String>) -> Fut,
    Fut: std::future::Future<Output = Option<(Vec<Song>, Option<String>)>>,
{
    let mut visited_tokens = HashSet::new();
    let mut page_token: Option<String> = None;

    if action == ACTION_PLAY_NOW || action == ACTION_ADD_TO_QUEUE {
        let mut started = false;
        while let Some((songs, next_token)) = fetch_page(page_token.clone()).await {
            if !songs.is_empty() {
                if !started && action == ACTION_PLAY_NOW {
                    state_manager
                        .get_player_handler()
                        .play_now_with_origin(songs, origin)
                        .await;
                    started = true;
                } else {
                    state_manager
                        .get_player_handler()
                        .add_to_queue_with_origin(songs, origin)
                        .await;
                    started = true;
                }
            }
            let Some(next) = next_token.filter(|t| !t.is_empty()) else {
                break;
            };
            if !visited_tokens.insert(next.clone()) {
                break;
            }
            page_token = Some(next);
        }
        return;
    }

    let mut all_songs = Vec::new();
    while let Some((songs, next_token)) = fetch_page(page_token.clone()).await {
        all_songs.extend(songs);
        let Some(next) = next_token.filter(|t| !t.is_empty()) else {
            break;
        };
        if !visited_tokens.insert(next.clone()) {
            break;
        }
        page_token = Some(next);
    }
    execute_song_context_action_with_origin(weak, state_manager, all_songs, action, origin).await;
}

#[tracing::instrument(level = "debug", skip_all)]
async fn fetch_album_page(
    state_manager: &StateManager,
    album: &Album,
    page_token: Option<String>,
) -> Option<(Vec<Song>, Option<String>)> {
    if let Some(extension_id) = album.extension.as_ref() {
        if let Ok(extension) = state_manager
            .get_extension_handler()
            .get_extension(extension_id)
        {
            match extension
                .get_album_songs(RequestedAlbumSongsRequest {
                    album: Some(album.clone()),
                    page_token,
                })
                .await
            {
                Ok(response) => return Some((response.songs, response.next_page_token)),
                Err(error) => {
                    tracing::error!("Failed to fetch album songs from extension: {:?}", error);
                    return None;
                }
            }
        }
    }
    if page_token.is_some() {
        return None;
    }
    match state_manager
        .get_database()
        .get_songs_by_options(GetSongOptions {
            album: Some(album.clone()),
            ..Default::default()
        })
        .await
    {
        Ok(songs) => Some((songs, None)),
        Err(error) => {
            tracing::error!("Failed to fetch songs for album: {:?}", error);
            None
        }
    }
}

#[tracing::instrument(level = "debug", skip_all)]
async fn fetch_artist_page(
    state_manager: &StateManager,
    artist: &Artist,
    page_token: Option<String>,
) -> Option<(Vec<Song>, Option<String>)> {
    if let Some(extension_id) = artist.extension.as_ref() {
        if let Ok(extension) = state_manager
            .get_extension_handler()
            .get_extension(extension_id)
        {
            match extension
                .get_artist_songs(RequestedArtistSongsRequest {
                    artist: Some(artist.clone()),
                    page_token,
                })
                .await
            {
                Ok(response) => return Some((response.songs, response.next_page_token)),
                Err(error) => {
                    tracing::error!("Failed to fetch artist songs from extension: {:?}", error);
                    return None;
                }
            }
        }
    }
    if page_token.is_some() {
        return None;
    }
    match state_manager
        .get_database()
        .get_songs_by_options(GetSongOptions {
            artist: Some(artist.clone()),
            ..Default::default()
        })
        .await
    {
        Ok(songs) => Some((songs, None)),
        Err(error) => {
            tracing::error!("Failed to fetch songs for artist: {:?}", error);
            None
        }
    }
}

#[tracing::instrument(level = "debug", skip_all)]
async fn fetch_songs_for_genre(state_manager: &StateManager, genre: Genre) -> Vec<Song> {
    match state_manager
        .get_database()
        .get_songs_by_options(GetSongOptions {
            genre: Some(genre),
            ..Default::default()
        })
        .await
    {
        Ok(songs) => songs,
        Err(error) => {
            tracing::error!("Failed to fetch songs for genre: {:?}", error);
            Vec::new()
        }
    }
}

/// Builds the context menu item model for an album.
#[tracing::instrument(level = "debug", skip_all)]
pub fn build_album_context_menu_items(
    main_window: &MainWindow,
    state_manager: &StateManager,
    _album_models: &ModelRc<AlbumModel>,
) -> ModelRc<ContextMenuItem> {
    let menu_items = main_window.global::<ContextMenuItems>();
    let mut items = menu_items.invoke_get_all_songs_items().into_vec();
    if main_window.global::<AppProps>().get_active_page() == Pages::AlbumContent {
        let providers = main_window
            .global::<AlbumContentPageProps>()
            .get_extension_providers();
        attach_extensions_submenu(&mut items, main_window, &providers);
    }
    let vec_model = Rc::new(VecModel::from(items));
    let model_rc = ModelRc::new(vec_model.clone());
    attach_playlist_submenu(vec_model, main_window.as_weak(), state_manager.clone());
    model_rc
}

/// Dispatches an album context menu action to the appropriate handler.
#[tracing::instrument(level = "debug", skip_all)]
pub fn dispatch_album_context_action(
    main_window_weak: &Weak<MainWindow>,
    state_manager: &StateManager,
    album_models: &ModelRc<AlbumModel>,
    action_id: &str,
) {
    if handle_toggle_extension_context_action(main_window_weak, action_id) {
        return;
    }
    let albums: Vec<Album> = album_models
        .into_vec()
        .into_iter()
        .map(Album::from)
        .collect();
    let action = action_id.to_string();
    let weak = main_window_weak.clone();
    let state_manager = state_manager.clone();

    tokio::spawn(
        async move {
            if albums.len() == 1 {
                let album = albums.into_iter().next().unwrap();
                let state_manager_fetch = state_manager.clone();
                dispatch_paginated_songs(
                    weak,
                    state_manager,
                    &action,
                    PlaybackSource::Album,
                    move |token| {
                        let state_manager_page = state_manager_fetch.clone();
                        let album = album.clone();
                        async move { fetch_album_page(&state_manager_page, &album, token).await }
                    },
                )
                .await;
                return;
            }
            let mut all_songs = Vec::new();
            for album in albums {
                let mut page_token = None;
                let mut visited = HashSet::new();
                while let Some((songs, next)) =
                    fetch_album_page(&state_manager, &album, page_token).await
                {
                    all_songs.extend(songs);
                    let Some(next) = next.filter(|t| !t.is_empty()) else {
                        break;
                    };
                    if !visited.insert(next.clone()) {
                        break;
                    }
                    page_token = Some(next);
                }
            }
            execute_song_context_action_with_origin(
                weak,
                state_manager,
                all_songs,
                &action,
                PlaybackSource::Album,
            )
            .await;
        }
        .instrument(tracing::debug_span!(
            "slint_cb_dispatch_album_context_action"
        )),
    );
}

/// Builds the context menu item model for an artist.
#[tracing::instrument(level = "debug", skip_all)]
pub fn build_artist_context_menu_items(
    main_window: &MainWindow,
    state_manager: &StateManager,
    _artist_models: &ModelRc<ArtistModel>,
) -> ModelRc<ContextMenuItem> {
    let menu_items = main_window.global::<ContextMenuItems>();
    let mut items = menu_items.invoke_get_all_songs_items().into_vec();
    if main_window.global::<AppProps>().get_active_page() == Pages::ArtistContent {
        let providers = main_window
            .global::<ArtistContentPageProps>()
            .get_extension_providers();
        attach_extensions_submenu(&mut items, main_window, &providers);
    }
    let vec_model = Rc::new(VecModel::from(items));
    let model_rc = ModelRc::new(vec_model.clone());
    attach_playlist_submenu(vec_model, main_window.as_weak(), state_manager.clone());
    model_rc
}

/// Dispatches an artist context menu action to the appropriate handler.
#[tracing::instrument(level = "debug", skip_all)]
pub fn dispatch_artist_context_action(
    main_window_weak: &Weak<MainWindow>,
    state_manager: &StateManager,
    artist_models: &ModelRc<ArtistModel>,
    action_id: &str,
) {
    if handle_toggle_extension_context_action(main_window_weak, action_id) {
        return;
    }
    let artists: Vec<Artist> = artist_models
        .into_vec()
        .into_iter()
        .map(Artist::from)
        .collect();
    let action = action_id.to_string();
    let weak = main_window_weak.clone();
    let state_manager = state_manager.clone();

    tokio::spawn(
        async move {
            if artists.len() == 1 {
                let artist = artists.into_iter().next().unwrap();
                let state_manager_fetch = state_manager.clone();
                dispatch_paginated_songs(
                    weak,
                    state_manager,
                    &action,
                    PlaybackSource::Artist,
                    move |token| {
                        let state_manager_page = state_manager_fetch.clone();
                        let artist = artist.clone();
                        async move { fetch_artist_page(&state_manager_page, &artist, token).await }
                    },
                )
                .await;
                return;
            }
            let mut all_songs = Vec::new();
            for artist in artists {
                let mut page_token = None;
                let mut visited = HashSet::new();
                while let Some((songs, next)) =
                    fetch_artist_page(&state_manager, &artist, page_token).await
                {
                    all_songs.extend(songs);
                    let Some(next) = next.filter(|t| !t.is_empty()) else {
                        break;
                    };
                    if !visited.insert(next.clone()) {
                        break;
                    }
                    page_token = Some(next);
                }
            }
            execute_song_context_action_with_origin(
                weak,
                state_manager,
                all_songs,
                &action,
                PlaybackSource::Artist,
            )
            .await;
        }
        .instrument(tracing::debug_span!(
            "slint_cb_dispatch_artist_context_action"
        )),
    );
}

/// Builds the context menu item model for a genre.
#[tracing::instrument(level = "debug", skip_all)]
pub fn build_genre_context_menu_items(
    main_window: &MainWindow,
    state_manager: &StateManager,
    _genre_models: &ModelRc<GenreModel>,
) -> ModelRc<ContextMenuItem> {
    let menu_items = main_window.global::<ContextMenuItems>();
    let items = menu_items.invoke_get_all_songs_items().into_vec();
    let vec_model = Rc::new(VecModel::from(items));
    let model_rc = ModelRc::new(vec_model.clone());
    attach_playlist_submenu(vec_model, main_window.as_weak(), state_manager.clone());
    model_rc
}

/// Dispatches a genre context menu action to the appropriate handler.
#[tracing::instrument(level = "debug", skip_all)]
pub fn dispatch_genre_context_action(
    main_window_weak: &Weak<MainWindow>,
    state_manager: &StateManager,
    genre_models: &ModelRc<GenreModel>,
    action_id: &str,
) {
    let genres: Vec<Genre> = genre_models
        .into_vec()
        .into_iter()
        .map(Genre::from)
        .collect();
    let action = action_id.to_string();
    let weak = main_window_weak.clone();
    let state_manager = state_manager.clone();

    tokio::spawn(
        async move {
            let mut all_songs = Vec::new();
            for genre in genres {
                all_songs.extend(fetch_songs_for_genre(&state_manager, genre).await);
            }
            execute_song_context_action_with_origin(
                weak,
                state_manager,
                all_songs,
                &action,
                PlaybackSource::Manual,
            )
            .await;
        }
        .instrument(tracing::debug_span!(
            "slint_cb_dispatch_genre_context_action"
        )),
    );
}
