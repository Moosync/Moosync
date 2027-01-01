use std::{
    collections::{HashMap, HashSet},
    sync::{Arc, Mutex},
};

use extensions::ExtensionGroupExt;
use extensions_proto::moosync::types::ExtensionProviderScope;
use futures::StreamExt;
use slint::{ComponentHandle, ModelRc, VecModel, Weak};
use songs_proto::moosync::types::{
    GetSongOptions, Playlist, SearchableSong, SmartPlaylistConfig, Song,
};
use state_manager::StateManager;
use tracing::{Instrument, error};

use crate::{
    AppCallbacks, ExtensionProviderItem, MainWindow, SmartPlaylistSeedItem, SmartPlaylistState,
    main_content::playlists::PlaylistsPageHandler,
    show_toast,
    utils::IntoVec,
};

#[derive(Clone)]
struct ProviderChoice {
    id: String,
    name: String,
    enabled: bool,
}

#[derive(Default)]
struct SmartPlaylistPickerState {
    all_songs: Vec<(String, String, String)>,
    songs_by_id: HashMap<String, Song>,
    selected_ids: HashSet<String>,
    providers: Vec<ProviderChoice>,
    filter: String,
}

#[tracing::instrument(level = "trace", skip_all)]
pub(crate) fn parse_csv_tokens(raw: &str) -> Vec<String> {
    raw.split([',', ';', '\n'])
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_string)
        .collect()
}

#[tracing::instrument(level = "trace", skip_all)]
pub(crate) fn default_smart_playlist_name(
    raw_name: &str,
    mood: &str,
    genres: &[String],
    languages: &[String],
) -> String {
    let trimmed = raw_name.trim();
    if !trimmed.is_empty() {
        return trimmed.to_string();
    }
    if let Some(first_genre) = genres.first() {
        return format!("{first_genre} Smart Mix");
    }
    if let Some(first_lang) = languages.first() {
        return format!("{first_lang} Smart Mix");
    }
    let mood_clean = mood.trim();
    if !mood_clean.is_empty() && !mood_clean.eq_ignore_ascii_case("auto") {
        let mut chars = mood_clean.chars();
        if let Some(first) = chars.next() {
            let titled = format!("{}{}", first.to_uppercase(), chars.as_str());
            return format!("{titled} Smart Mix");
        }
    }
    "Smart Mix".to_string()
}

#[tracing::instrument(level = "debug", skip_all)]
fn format_seed_song_entry(song: &Song) -> Option<(String, String, String)> {
    let inner = song.song.as_ref()?;
    let id = inner
        .id
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())?
        .to_string();
    let title = inner
        .title
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())?
        .to_string();
    let artists = song
        .artists
        .iter()
        .filter_map(|artist| artist.artist_name.as_deref())
        .map(str::trim)
        .filter(|name| !name.is_empty())
        .collect::<Vec<_>>()
        .join(", ");
    Some((id, title, artists))
}

#[tracing::instrument(level = "debug", skip_all)]
fn sync_picker_ui(window: &MainWindow, picker: &SmartPlaylistPickerState) {
    let query = picker.filter.trim().to_ascii_lowercase();
    let items: Vec<SmartPlaylistSeedItem> = picker
        .all_songs
        .iter()
        .filter(|(_, title, artists)| {
            if query.is_empty() {
                return true;
            }
            title.to_ascii_lowercase().contains(&query)
                || artists.to_ascii_lowercase().contains(&query)
        })
        .map(|(id, title, artists)| SmartPlaylistSeedItem {
            id: id.clone().into(),
            title: title.clone().into(),
            artists: artists.clone().into(),
            selected: picker.selected_ids.contains(id),
        })
        .collect();
    let provider_items: Vec<ExtensionProviderItem> = picker
        .providers
        .iter()
        .map(|provider| ExtensionProviderItem {
            id: provider.id.clone().into(),
            name: provider.name.clone().into(),
            enabled: provider.enabled,
        })
        .collect();
    let selected_provider_count = picker.providers.iter().filter(|p| p.enabled).count() as i32;

    let state = window.global::<SmartPlaylistState>();
    state.set_library_songs(ModelRc::new(VecModel::from(items)));
    state.set_selected_count(picker.selected_ids.len() as i32);
    state.set_providers(ModelRc::new(VecModel::from(provider_items)));
    state.set_selected_provider_count(selected_provider_count);
    state.set_is_loading_songs(false);
}

#[tracing::instrument(level = "debug", skip_all)]
async fn fetch_smart_playlist_providers(state_manager: &StateManager) -> Vec<ProviderChoice> {
    let mut providers: Vec<ProviderChoice> = state_manager
        .get_extension_handler()
        .get_extensions_with_scope(ExtensionProviderScope::SmartPlaylist)
        .await
        .with(|ext| {
            async move {
                let detail = ext.get_extension_detail();
                let name = if detail.name.trim().is_empty() {
                    detail.package_name.clone()
                } else {
                    detail.name
                };
                ProviderChoice {
                    id: detail.package_name,
                    name,
                    enabled: false,
                }
            }
            .in_current_span()
        })
        .collect()
        .await;
    providers.sort_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase()));
    if let Some(first) = providers.first_mut() {
        first.enabled = true;
    }
    providers
}

#[tracing::instrument(level = "debug", skip_all)]
fn open_modal(
    weak: Weak<MainWindow>,
    state_manager: StateManager,
    picker_lock: Arc<Mutex<SmartPlaylistPickerState>>,
    preselected_songs: Vec<Song>,
) {
    let mut preselected_entries = Vec::new();
    let mut preselected_ids = HashSet::new();
    let mut songs_by_id = HashMap::new();
    for song in preselected_songs {
        if let Some((id, title, artists)) = format_seed_song_entry(&song) {
            if preselected_ids.insert(id.clone()) {
                songs_by_id.insert(id.clone(), song);
                preselected_entries.push((id, title, artists));
            }
        }
    }
    let selected_count = preselected_ids.len() as i32;
    {
        let mut picker = picker_lock.lock().unwrap();
        picker.all_songs = preselected_entries.clone();
        picker.songs_by_id = songs_by_id;
        picker.selected_ids = preselected_ids.clone();
        picker.providers.clear();
        picker.filter.clear();
    }
    if let Some(window) = weak.upgrade() {
        let state = window.global::<SmartPlaylistState>();
        state.set_error_message("".into());
        state.set_generation_status("".into());
        state.set_song_filter("".into());
        state.set_selected_count(selected_count);
        state.set_library_songs(ModelRc::default());
        state.set_providers(ModelRc::default());
        state.set_selected_provider_count(0);
        state.set_is_loading_songs(true);
        state.set_show_modal(true);
    }

    tokio::spawn(
        async move {
            let providers = fetch_smart_playlist_providers(&state_manager).await;
            let fetched = match state_manager
                .get_database()
                .get_songs_by_options(GetSongOptions {
                    song: Some(SearchableSong {
                        show_in_library: Some(true),
                        ..Default::default()
                    }),
                    ..Default::default()
                })
                .await
            {
                Ok(songs) => songs,
                Err(err) => {
                    error!("Failed to fetch library songs for smart playlist modal: {:?}", err);
                    Vec::new()
                }
            };

            let mut seen_ids = HashSet::new();
            let mut entries = Vec::new();
            let mut extra_songs = HashMap::new();
            for entry in preselected_entries {
                if seen_ids.insert(entry.0.clone()) {
                    entries.push(entry);
                }
            }
            for song in fetched {
                if let Some((id, title, artists)) = format_seed_song_entry(&song) {
                    if seen_ids.insert(id.clone()) {
                        extra_songs.insert(id.clone(), song);
                        entries.push((id, title, artists));
                    }
                }
            }
            entries.sort_by(|a, b| {
                let a_sel = preselected_ids.contains(&a.0);
                let b_sel = preselected_ids.contains(&b.0);
                b_sel
                    .cmp(&a_sel)
                    .then_with(|| a.1.to_ascii_lowercase().cmp(&b.1.to_ascii_lowercase()))
                    .then_with(|| a.2.to_ascii_lowercase().cmp(&b.2.to_ascii_lowercase()))
            });

            let _ = weak.upgrade_in_event_loop(move |window| {
                let mut picker = picker_lock.lock().unwrap();
                picker.all_songs = entries;
                picker.songs_by_id.extend(extra_songs);
                picker.providers = providers;
                sync_picker_ui(&window, &picker);
            });
        }
        .in_current_span(),
    );
}

#[tracing::instrument(level = "debug", skip_all)]
pub(crate) async fn persist_smart_playlist(
    state_manager: &StateManager,
    name: &str,
    mood: &str,
    languages_raw: &str,
    genres_raw: &str,
    mut seed_songs: Vec<Song>,
    providers: Vec<String>,
) -> Result<(String, String), String> {
    if providers.is_empty() {
        return Err("Select at least one Smart Playlist provider".to_string());
    }

    let database = state_manager.get_database();
    if !seed_songs.is_empty() {
        database
            .ensure_songs_exist_hidden(&mut seed_songs)
            .await
            .map_err(|err| format!("Failed to store seed songs: {err}"))?;
    }

    let seed_song_ids: Vec<String> = seed_songs
        .iter()
        .filter_map(|song| {
            song.song
                .as_ref()
                .and_then(|inner| inner.id.clone())
                .filter(|id| !id.is_empty())
        })
        .collect();
    let languages = parse_csv_tokens(languages_raw);
    let genres = parse_csv_tokens(genres_raw);
    let playlist_name = default_smart_playlist_name(name, mood, &genres, &languages);
    let config = SmartPlaylistConfig {
        mood: mood.trim().to_string(),
        languages,
        genres,
        seed_song_ids,
        providers,
    };

    let playlist = Playlist {
        playlist_name: playlist_name.clone(),
        library_item: Some(true),
        smart_playlist_config: Some(config),
        ..Default::default()
    };
    let playlist_id = database
        .create_playlist(playlist)
        .await
        .map_err(|err| format!("Failed to save smart playlist: {err}"))?;
    Ok((playlist_id, playlist_name))
}

/// Registers all Slint callbacks for opening, configuring, and saving Smart
/// Playlists.
#[tracing::instrument(level = "debug", skip_all)]
pub(crate) fn register_callbacks(main_window: &MainWindow, state_manager: &StateManager) {
    let picker_state = Arc::new(Mutex::new(SmartPlaylistPickerState::default()));

    let state_manager_open = state_manager.clone();
    let weak_open = main_window.as_weak();
    let picker_open = Arc::clone(&picker_state);
    crate::slint_cb!(
        main_window.global::<AppCallbacks>(),
        on_open_smart_playlist_modal,
        move || {
            open_modal(
                weak_open.clone(),
                state_manager_open.clone(),
                Arc::clone(&picker_open),
                Vec::new(),
            );
        }
    );

    let state_manager_songs = state_manager.clone();
    let weak_songs = main_window.as_weak();
    let picker_songs = Arc::clone(&picker_state);
    crate::slint_cb!(
        main_window.global::<AppCallbacks>(),
        on_open_smart_playlist_modal_with_songs,
        move |song_models| {
            let songs: Vec<Song> = song_models.into_vec().into_iter().map(Song::from).collect();
            open_modal(
                weak_songs.clone(),
                state_manager_songs.clone(),
                Arc::clone(&picker_songs),
                songs,
            );
        }
    );

    let weak_filter = main_window.as_weak();
    let picker_filter = Arc::clone(&picker_state);
    crate::slint_cb!(
        main_window.global::<AppCallbacks>(),
        on_filter_smart_playlist_songs,
        move |query| {
            let mut picker = picker_filter.lock().unwrap();
            picker.filter = query.to_string();
            if let Some(window) = weak_filter.upgrade() {
                sync_picker_ui(&window, &picker);
            }
        }
    );

    let weak_seed = main_window.as_weak();
    let picker_seed = Arc::clone(&picker_state);
    crate::slint_cb!(
        main_window.global::<AppCallbacks>(),
        on_toggle_smart_playlist_seed_song,
        move |song_id| {
            let id = song_id.to_string();
            let mut picker = picker_seed.lock().unwrap();
            if !picker.selected_ids.remove(&id) {
                picker.selected_ids.insert(id);
            }
            if let Some(window) = weak_seed.upgrade() {
                sync_picker_ui(&window, &picker);
            }
        }
    );

    let weak_provider = main_window.as_weak();
    let picker_provider = Arc::clone(&picker_state);
    crate::slint_cb!(
        main_window.global::<AppCallbacks>(),
        on_toggle_smart_playlist_provider,
        move |provider_id| {
            let id = provider_id.to_string();
            let mut picker = picker_provider.lock().unwrap();
            if let Some(provider) = picker.providers.iter_mut().find(|p| p.id == id) {
                provider.enabled = !provider.enabled;
            }
            if let Some(window) = weak_provider.upgrade() {
                sync_picker_ui(&window, &picker);
            }
        }
    );

    let state_manager_submit = state_manager.clone();
    let weak_submit = main_window.as_weak();
    let picker_submit = Arc::clone(&picker_state);
    crate::slint_cb!(
        main_window.global::<AppCallbacks>(),
        on_create_smart_playlist,
        move |name, mood, languages, genres, _seed_songs| {
            let (seed_songs, selected_providers): (Vec<Song>, Vec<String>) = {
                let picker = picker_submit.lock().unwrap();
                let songs = picker
                    .selected_ids
                    .iter()
                    .filter_map(|id| picker.songs_by_id.get(id).cloned())
                    .collect();
                let providers = picker
                    .providers
                    .iter()
                    .filter(|p| p.enabled)
                    .map(|p| p.id.clone())
                    .collect();
                (songs, providers)
            };
            if let Some(window) = weak_submit.upgrade() {
                let state = window.global::<SmartPlaylistState>();
                state.set_is_generating(true);
                state.set_error_message("".into());
            }

            let name_str = name.to_string();
            let mood_str = mood.to_string();
            let languages_str = languages.to_string();
            let genres_str = genres.to_string();
            let state_manager_async = state_manager_submit.clone();
            let weak_async = weak_submit.clone();
            tokio::spawn(
                async move {
                    match persist_smart_playlist(
                        &state_manager_async,
                        &name_str,
                        &mood_str,
                        &languages_str,
                        &genres_str,
                        seed_songs,
                        selected_providers,
                    )
                    .await
                    {
                        Ok((_, playlist_name)) => {
                            let _ = weak_async.upgrade_in_event_loop(move |window| {
                                let state = window.global::<SmartPlaylistState>();
                                state.set_is_generating(false);
                                state.set_show_modal(false);
                                state.set_error_message("".into());
                            });
                            PlaylistsPageHandler::invalidate_cache_for(
                                &state_manager_async.get_cache_dir(),
                            );
                            PlaylistsPageHandler::refresh_playlists(
                                weak_async.clone(),
                                state_manager_async,
                            )
                            .await;
                            show_toast(
                                &weak_async,
                                format!("Created smart playlist '{playlist_name}'"),
                            );
                        }
                        Err(error_text) => {
                            error!("Failed to create smart playlist: {}", error_text);
                            let _ = weak_async.upgrade_in_event_loop(move |window| {
                                let state = window.global::<SmartPlaylistState>();
                                state.set_is_generating(false);
                                state.set_error_message(error_text.into());
                            });
                        }
                    }
                }
                .in_current_span(),
            );
        }
    );
}
