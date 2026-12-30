use extensions::Extension;
use extensions_proto::moosync::types::{
    ExtensionProviderScope, RequestedAlbumSongsRequest, RequestedSearchResultRequest,
};
use slint::{ComponentHandle, ModelRc};
use songs_proto::moosync::types::{Album, GetSongOptions, Song};
use state_manager::StateManager;
use types::prelude::ScopeListExt;

use crate::{
    AlbumContentPageProps, AlbumsPageProps, AppCallbacks, ExtensionProviderItem, MainWindow,
    SongDetailAction, SongModel,
    error::UiError,
    pages::PageHandler,
    utils::{
        EntityContentCoordinator, EntitySongProvider, IntoVec, is_usable_cover_path,
        load_or_fetch_image,
    },
};

/// Picks the best matching remote album for `(target_name, target_artist)` by
/// preferring exact case-insensitive title matches and matching artist names.
#[tracing::instrument(level = "debug", skip_all)]
pub(crate) fn pick_best_matching_album(
    candidates: &[Album],
    target_name: &str,
    target_artist: Option<&str>,
) -> Option<Album> {
    let target_lower = target_name.trim().to_ascii_lowercase();
    if target_lower.is_empty() {
        return None;
    }
    let artist_lower = target_artist
        .map(str::trim)
        .filter(|artist| !artist.is_empty())
        .map(str::to_ascii_lowercase);

    candidates
        .iter()
        .filter_map(|album| {
            let name = album.album_name.as_deref()?.trim().to_ascii_lowercase();
            let mut score = if name == target_lower {
                100i32
            } else if name.contains(&target_lower) || target_lower.contains(&name) {
                50i32
            } else {
                0i32
            };
            if score == 0 {
                return None;
            }
            if let Some(ref wanted_artist) = artist_lower {
                if let Some(cand_artist) = album
                    .album_artist
                    .as_deref()
                    .map(|text| text.trim().to_ascii_lowercase())
                {
                    if cand_artist == *wanted_artist {
                        score += 40;
                    } else if cand_artist.contains(wanted_artist)
                        || wanted_artist.contains(&cand_artist)
                    {
                        score += 20;
                    }
                }
            }
            Some((score, album.clone()))
        })
        .max_by_key(|(score, _)| *score)
        .map(|(_, album)| album)
}

#[derive(Clone)]
pub struct AlbumSongProvider;

#[async_trait::async_trait]
impl EntitySongProvider for AlbumSongProvider {
    type Entity = Album;

    #[tracing::instrument(level = "debug", skip_all)]
    fn extension_scope() -> Option<ExtensionProviderScope> {
        Some(ExtensionProviderScope::AlbumSongs)
    }

    #[tracing::instrument(level = "debug", skip_all)]
    fn auto_enable_extensions_when_unmatched() -> bool { true }

    #[tracing::instrument(level = "debug", skip_all)]
    fn get_entity(main_window: &MainWindow) -> (Album, String) {
        let album: Album = main_window
            .global::<AlbumsPageProps>()
            .get_selected_album()
            .into();
        let extension = album.extension.clone().unwrap_or_default();
        (album, extension)
    }

    #[tracing::instrument(level = "debug", skip_all)]
    fn get_songs(main_window: &MainWindow) -> Vec<SongModel> {
        main_window
            .global::<AlbumContentPageProps>()
            .get_songs()
            .into_vec()
    }

    #[tracing::instrument(level = "debug", skip_all)]
    fn set_songs(main_window: &MainWindow, model: ModelRc<SongModel>) {
        main_window
            .global::<AlbumContentPageProps>()
            .set_songs(model);
    }

    #[tracing::instrument(level = "debug", skip_all)]
    fn get_extensions(main_window: &MainWindow) -> ModelRc<ExtensionProviderItem> {
        main_window
            .global::<AlbumContentPageProps>()
            .get_extension_providers()
    }

    #[tracing::instrument(level = "debug", skip_all)]
    fn set_extensions(main_window: &MainWindow, extensions: ModelRc<ExtensionProviderItem>) {
        main_window
            .global::<AlbumContentPageProps>()
            .set_extension_providers(extensions);
    }

    #[tracing::instrument(level = "debug", skip_all)]
    fn set_loading(main_window: &MainWindow, loading: bool) {
        main_window
            .global::<AlbumContentPageProps>()
            .set_is_loading(loading);
    }

    #[tracing::instrument(level = "debug", skip_all)]
    fn update_entity_cover_if_missing(
        main_window: &MainWindow,
        state_manager: &StateManager,
        resolved: &Album,
    ) {
        let props = main_window.global::<AlbumsPageProps>();
        let mut selected = props.get_selected_album();
        if is_usable_cover_path(selected.coverPathUrl.as_str()) {
            return;
        }
        let cover_url = resolved
            .album_coverpath_high
            .as_deref()
            .filter(|path| !path.trim().is_empty())
            .or_else(|| {
                resolved
                    .album_coverpath_low
                    .as_deref()
                    .filter(|path| !path.trim().is_empty())
            });
        let Some(cover_url) = cover_url else {
            return;
        };
        selected.coverPathUrl = cover_url.into();
        let expected_id = selected.id.clone();
        let expected_title = selected.title.clone();
        let weak = main_window.as_weak();
        selected.coverPath =
            load_or_fetch_image(cover_url, &state_manager.get_cache_dir(), move |img| {
                if let Some(window) = weak.upgrade() {
                    let props = window.global::<AlbumsPageProps>();
                    let mut current = props.get_selected_album();
                    if current.id == expected_id && current.title == expected_title {
                        current.coverPath = img;
                        props.set_selected_album(current);
                    }
                }
            });
        props.set_selected_album(selected);
    }

    #[tracing::instrument(level = "debug", skip_all)]
    async fn fetch_local_songs(
        state_manager: &StateManager,
        album: Album,
    ) -> Result<Vec<Song>, UiError> {
        let has_id = album
            .album_id
            .as_deref()
            .is_some_and(|id| !id.trim().is_empty());
        let has_name = album
            .album_name
            .as_deref()
            .is_some_and(|name| !name.trim().is_empty());
        if !has_id && !has_name {
            return Ok(Vec::new());
        }
        let database = state_manager.get_database();
        let options = GetSongOptions {
            album: Some(album),
            ..Default::default()
        };
        database
            .get_songs_by_options(options)
            .await
            .map_err(|e| e.into())
    }

    #[tracing::instrument(level = "debug", skip_all)]
    async fn resolve_entity_for_extension(
        ext: &Extension,
        album: Album,
    ) -> Result<Option<Album>, UiError> {
        let pkg = ext.get_package_name();
        let has_native_id = album.extension.as_deref() == Some(pkg)
            && album
                .album_id
                .as_deref()
                .is_some_and(|id| !id.trim().is_empty());
        if has_native_id {
            return Ok(Some(album));
        }
        let album_name = album.album_name.as_deref().unwrap_or_default().trim();
        if album_name.is_empty() {
            return Ok(None);
        }
        let album_artist = album
            .album_artist
            .as_deref()
            .map(str::trim)
            .filter(|artist| !artist.is_empty());
        let query = match album_artist {
            Some(artist) => format!("{album_name} {artist}"),
            None => album_name.to_string(),
        };

        if ext
            .get_extension_detail()
            .contains_scope(ExtensionProviderScope::Search)
        {
            let resp = ext
                .get_search_result(RequestedSearchResultRequest { query })
                .await?;
            if let Some(matched) = pick_best_matching_album(&resp.albums, album_name, album_artist)
            {
                return Ok(Some(matched));
            }
        }

        Ok(Some(Album {
            album_id: None,
            album_name: album.album_name,
            album_artist: album.album_artist,
            extension: Some(pkg.to_string()),
            ..Default::default()
        }))
    }

    #[tracing::instrument(level = "debug", skip_all)]
    async fn fetch_extension_songs(
        ext: &Extension,
        album: Album,
        page_token: Option<String>,
    ) -> Result<(Vec<Song>, Option<String>), UiError> {
        let resp = ext
            .get_album_songs(RequestedAlbumSongsRequest {
                album: Some(album),
                page_token,
            })
            .await?;
        Ok((resp.songs, resp.next_page_token))
    }
}

pub struct AlbumContentPageHandler {
    main_window: MainWindow,
    state_manager: StateManager,
    coordinator: EntityContentCoordinator<AlbumSongProvider>,
}

impl AlbumContentPageHandler {
    #[tracing::instrument(level = "debug", skip_all)]
    pub fn new(main_window: &MainWindow, state_manager: &StateManager) -> Self {
        Self {
            main_window: main_window.clone_strong(),
            state_manager: state_manager.clone(),
            coordinator: EntityContentCoordinator::new(main_window, state_manager),
        }
    }

    #[tracing::instrument(level = "debug", skip_all)]
    fn ensure_selected_cover_loaded(&self) {
        let props = self.main_window.global::<AlbumsPageProps>();
        let mut selected = props.get_selected_album();
        if !selected.coverPath.size().is_empty() {
            return;
        }
        let cover_url = selected.coverPathUrl.to_string();
        if !is_usable_cover_path(&cover_url) {
            return;
        }
        let expected_id = selected.id.clone();
        let expected_title = selected.title.clone();
        let weak = self.main_window.as_weak();
        let image = load_or_fetch_image(
            &cover_url,
            &self.state_manager.get_cache_dir(),
            move |img| {
                if let Some(window) = weak.upgrade() {
                    let props = window.global::<AlbumsPageProps>();
                    let mut current = props.get_selected_album();
                    if current.id == expected_id && current.title == expected_title {
                        current.coverPath = img;
                        props.set_selected_album(current);
                    }
                }
            },
        );
        if !image.size().is_empty() {
            selected.coverPath = image;
            props.set_selected_album(selected);
        }
    }
}

impl PageHandler for AlbumContentPageHandler {
    #[tracing::instrument(level = "debug", skip_all)]
    fn initialize(&self) {
        let coordinator = self.coordinator.clone();
        crate::slint_cb!(
            self.main_window.global::<AppCallbacks>(),
            on_toggle_album_content_extension,
            move |pkg, enabled| {
                coordinator.on_toggle_extension(pkg.to_string(), enabled);
            }
        );

        let coordinator = self.coordinator.clone();
        crate::slint_cb!(
            self.main_window.global::<AppCallbacks>(),
            on_load_more_album_content,
            move || {
                coordinator.on_load_more_songs();
            }
        );
    }

    #[tracing::instrument(level = "debug", skip_all)]
    fn on_show(&self) {
        self.ensure_selected_cover_loaded();
        self.coordinator.on_show();
    }

    #[tracing::instrument(level = "debug", skip_all)]
    fn on_hide(&self) { self.coordinator.on_hide(); }

    #[tracing::instrument(level = "debug", skip_all)]
    fn on_song_detail_action(&self, action: SongDetailAction, songs: &[Song]) -> bool {
        self.coordinator.play_or_queue_all(action, songs.to_vec())
    }
}
