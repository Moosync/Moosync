use std::{sync::Arc, time::Duration};

use i_slint_backend_testing::ElementHandle;
use slint::{
    ComponentHandle, LogicalPosition, LogicalSize, Model, ModelRc, VecModel,
    platform::{PointerEventButton, WindowEvent},
};
use slint_app::{
    AccountsProps, AllSongsPageProps, AppCallbacks, AppProps, ColorPickerModalState,
    ExtensionDetailsState, ExtensionPreferenceGroup, ExtensionsPageProps,
    ExtensionsPreferenceProps, LogoutConfirmState, LyricLineModel, MainWindow, OAuthState, Pages,
    PlayerProps, PlaylistContentPageProps, PlaylistModel, PlaylistsPageProps, PreferenceItem,
    PreferenceType, QueuePageProps, RgbaColor, SavePlaylistState, SaveThemeState, SearchPageProps,
    SearchResult, SettingsPages, SettingsState, SongModel, SongSelectionState, StatusDotColor,
    StatusDotItem, Theme, ThemeConstant, ThemesPageProps, TopBarProps,
    test_utils::integration::{
        ExtensionFixture, click_element, create_test_song, integration_test, parameterized_test,
        wait_until, wait_until_async, wait_until_timeout,
    },
};
use songs_proto::moosync::types::{GetSongOptions, Playlist, SearchableSong};
use state_manager::StateManager;
use types::{
    player::{AudioCacheContext, AudioCacheStatus, CachedStream},
    subscription::SubscriberList,
};

#[tracing::instrument(level = "debug", skip_all)]
async fn do_mobile_bottom_nav_target(
    main_window: MainWindow,
    _state_manager: StateManager,
    label: &'static str,
    target_page: Pages,
) {
    if main_window.global::<AppProps>().get_active_page() == target_page {
        main_window
            .global::<AppCallbacks>()
            .invoke_active_page_changed(Pages::Search);
        let _ = wait_until(|| main_window.global::<AppProps>().get_active_page() == Pages::Search)
            .await;
    }

    let handles: Vec<ElementHandle> =
        ElementHandle::find_by_accessible_label(&main_window, label).collect();
    assert_eq!(handles.len(), 1);
    assert!(handles[0].is_valid());

    click_element(&handles[0]).await;

    let navigated =
        wait_until(|| main_window.global::<AppProps>().get_active_page() == target_page).await;
    assert!(navigated);
    assert_eq!(
        main_window.global::<AppProps>().get_active_page(),
        target_page
    );
}

#[tracing::instrument(level = "debug", skip_all)]
async fn do_mobile_topbar_search_toggle(main_window: MainWindow, _state_manager: StateManager) {
    let search_handles: Vec<ElementHandle> =
        ElementHandle::find_by_accessible_label(&main_window, "Search").collect();
    assert_eq!(search_handles.len(), 1);
    assert!(search_handles[0].is_valid());

    click_element(&search_handles[0]).await;

    let opened = wait_until(|| {
        ElementHandle::find_by_accessible_label(&main_window, "Close Search").count() > 0
    })
    .await;
    assert!(opened);
    tokio::time::sleep(std::time::Duration::from_millis(400)).await;

    let close_handles: Vec<ElementHandle> =
        ElementHandle::find_by_accessible_label(&main_window, "Close Search").collect();
    assert_eq!(close_handles.len(), 1);
    assert!(close_handles[0].is_valid());

    click_element(&close_handles[0]).await;

    let closed = wait_until_timeout(Duration::from_secs(5), || {
        ElementHandle::find_by_accessible_label(&main_window, "Close Search").count() == 0
    })
    .await;
    assert!(closed);
    assert_eq!(
        ElementHandle::find_by_accessible_label(&main_window, "Search").count(),
        1
    );
}

#[tracing::instrument(level = "debug", skip_all)]
async fn do_mobile_topbar_accounts_toggle(main_window: MainWindow, _state_manager: StateManager) {
    let accounts_handles: Vec<ElementHandle> =
        ElementHandle::find_by_accessible_label(&main_window, "Accounts").collect();
    assert_eq!(accounts_handles.len(), 1);
    assert!(accounts_handles[0].is_valid());

    click_element(&accounts_handles[0]).await;

    let opened = wait_until(|| main_window.global::<AccountsProps>().get_show_accounts()).await;
    assert!(opened);
    tokio::time::sleep(std::time::Duration::from_millis(300)).await;

    let card_handles: Vec<ElementHandle> =
        ElementHandle::find_by_accessible_label(&main_window, "Accounts Card").collect();
    assert_eq!(card_handles.len(), 1);
    let opacity_val: f32 = card_handles[0]
        .accessible_value()
        .expect("Accounts Card should have accessible value for opacity")
        .parse()
        .expect("opacity should be a valid float");
    assert!(
        opacity_val > 0.0,
        "Accounts card opacity must be greater than 0"
    );

    let close_handles: Vec<ElementHandle> =
        ElementHandle::find_by_accessible_label(&main_window, "Close").collect();
    assert_eq!(close_handles.len(), 1);
    assert!(close_handles[0].is_valid());

    click_element(&close_handles[0]).await;

    let closed = wait_until(|| !main_window.global::<AccountsProps>().get_show_accounts()).await;
    assert!(closed);
    assert!(!main_window.global::<AccountsProps>().get_show_accounts());
}

#[tracing::instrument(level = "debug", skip_all)]
async fn do_mobile_accounts_popup_settings_click(
    main_window: MainWindow,
    _state_manager: StateManager,
) {
    main_window
        .global::<AccountsProps>()
        .set_show_accounts(true);
    let opened = wait_until(|| main_window.global::<AccountsProps>().get_show_accounts()).await;
    assert!(opened);

    let settings_handles: Vec<ElementHandle> =
        ElementHandle::find_by_accessible_label(&main_window, "Settings").collect();
    assert_eq!(settings_handles.len(), 1);
    assert!(settings_handles[0].is_valid());

    let start_time = std::time::Instant::now();
    click_element(&settings_handles[0]).await;

    assert!(main_window.global::<SettingsState>().get_show_settings());
    assert!(main_window.global::<AccountsProps>().get_show_accounts());

    let settings_opened = wait_until(|| {
        main_window.global::<SettingsState>().get_show_settings()
            && !main_window.global::<AccountsProps>().get_show_accounts()
            && ElementHandle::find_by_accessible_label(&main_window, "Paths Settings").count() > 0
    })
    .await;
    assert!(settings_opened);
    assert!(
        start_time.elapsed() >= std::time::Duration::from_millis(200),
        "accounts popup must close after settings animation completes (took {:?})",
        start_time.elapsed()
    );
    assert!(main_window.global::<SettingsState>().get_show_settings());
    assert!(!main_window.global::<AccountsProps>().get_show_accounts());

    main_window
        .global::<SettingsState>()
        .set_show_settings(false);
    let closed = wait_until(|| !main_window.global::<SettingsState>().get_show_settings()).await;
    assert!(closed);
}

#[tracing::instrument(level = "debug", skip_all)]
async fn do_mobile_bottombar_play_pause(main_window: MainWindow, state_manager: StateManager) {
    let database = state_manager.get_database();
    let song = create_test_song(
        "mob_pp",
        "Mobile Play Song",
        "Mobile Album",
        "Mobile Artist",
    );
    database.insert_songs(vec![song.clone()]).await.unwrap();

    if main_window.global::<AppProps>().get_active_page() == Pages::AllSongs {
        main_window
            .global::<AppCallbacks>()
            .invoke_active_page_changed(Pages::Search);
        let _ = wait_until(|| main_window.global::<AppProps>().get_active_page() == Pages::Search)
            .await;
    }

    main_window
        .global::<AppCallbacks>()
        .invoke_active_page_changed(Pages::AllSongs);

    let songs_loaded = wait_until(|| {
        main_window
            .global::<AllSongsPageProps>()
            .get_songs()
            .row_count()
            > 0
    })
    .await;
    assert!(songs_loaded);
    let _ = wait_until(|| {
        main_window
            .global::<AllSongsPageProps>()
            .get_songs()
            .row_count()
            > 0
    })
    .await;

    main_window
        .global::<AppCallbacks>()
        .invoke_play_song(SongModel::from(song));
    let playing = wait_until(|| main_window.global::<PlayerProps>().get_playing()).await;
    assert!(playing);

    let pause_handles: Vec<ElementHandle> =
        ElementHandle::find_by_accessible_label(&main_window, "Pause").collect();
    assert_eq!(pause_handles.len(), 1);
    assert!(pause_handles[0].is_valid());

    click_element(&pause_handles[0]).await;

    let paused = wait_until(|| !main_window.global::<PlayerProps>().get_playing()).await;
    assert!(paused);

    let play_handles: Vec<ElementHandle> =
        ElementHandle::find_by_accessible_label(&main_window, "Play").collect();
    assert_eq!(play_handles.len(), 1);
    assert!(play_handles[0].is_valid());
}

#[tracing::instrument(level = "debug", skip_all)]
async fn do_mobile_now_playing_controls(main_window: MainWindow, state_manager: StateManager) {
    let s1 = create_test_song("mob_c1", "Track One", "Alb", "Art");
    let s2 = create_test_song("mob_c2", "Track Two", "Alb", "Art");
    let database = state_manager.get_database();
    database
        .insert_songs(vec![s1.clone(), s2.clone()])
        .await
        .unwrap();

    let ph = state_manager.get_player_handler();
    ph.add_to_queue(vec![s1.clone(), s2.clone()]).await;

    main_window.global::<QueuePageProps>().set_show_queue(true);
    main_window.global::<QueuePageProps>().set_active_tab(0);
    main_window
        .global::<AppCallbacks>()
        .invoke_queue_toggled(true);
    tokio::time::sleep(std::time::Duration::from_millis(300)).await;

    let found_shuffle =
        wait_until(|| ElementHandle::find_by_accessible_label(&main_window, "Shuffle").count() > 0)
            .await;
    assert!(found_shuffle);

    let shuffle_handles: Vec<ElementHandle> =
        ElementHandle::find_by_accessible_label(&main_window, "Shuffle").collect();
    assert_eq!(shuffle_handles.len(), 1);
    assert!(shuffle_handles[0].is_valid());

    let repeat_handles: Vec<ElementHandle> =
        ElementHandle::find_by_accessible_label(&main_window, "Repeat").collect();
    assert_eq!(repeat_handles.len(), 1);
    assert!(repeat_handles[0].is_valid());

    let next_handles: Vec<ElementHandle> =
        ElementHandle::find_by_accessible_label(&main_window, "Next").collect();
    assert_eq!(next_handles.len(), 1);
    assert!(next_handles[0].is_valid());

    let prev_handles: Vec<ElementHandle> =
        ElementHandle::find_by_accessible_label(&main_window, "Previous").collect();
    assert_eq!(prev_handles.len(), 1);
    assert!(prev_handles[0].is_valid());

    click_element(&repeat_handles[0]).await;

    let repeated = wait_until(|| main_window.global::<PlayerProps>().get_repeat_mode() != 0).await;
    assert!(repeated);
}

#[tracing::instrument(level = "debug", skip_all)]
async fn do_mobile_queue_sheet_toggle(main_window: MainWindow, state_manager: StateManager) {
    let s1 = create_test_song("mob_q1", "Queue Song 1", "Alb", "Art");
    let s2 = create_test_song("mob_q2", "Queue Song 2", "Alb", "Art");
    let ph = state_manager.get_player_handler();
    ph.add_to_queue(vec![s1.clone(), s2.clone()]).await;

    main_window
        .global::<QueuePageProps>()
        .set_queue(ModelRc::new(VecModel::from(vec![
            SongModel::from(s1),
            SongModel::from(s2),
        ])));
    main_window.global::<QueuePageProps>().set_show_queue(true);
    main_window.global::<QueuePageProps>().set_active_tab(1);
    main_window
        .global::<AppCallbacks>()
        .invoke_queue_toggled(true);

    let loaded = wait_until(|| {
        ElementHandle::find_by_accessible_label(&main_window, "Queue Song 1").count() == 1
            && ElementHandle::find_by_accessible_label(&main_window, "Queue Song 2").count() == 1
    })
    .await;
    assert!(loaded);

    let row_handles: Vec<ElementHandle> =
        ElementHandle::find_by_accessible_label(&main_window, "Queue Song 1").collect();
    assert_eq!(row_handles.len(), 1);
    assert!(row_handles[0].is_valid());

    main_window.global::<QueuePageProps>().set_show_queue(false);
    main_window
        .global::<AppCallbacks>()
        .invoke_queue_toggled(false);

    let closed = wait_until(|| !main_window.global::<QueuePageProps>().get_show_queue()).await;
    assert!(closed);
    assert!(!main_window.global::<QueuePageProps>().get_show_queue());
}

#[tracing::instrument(level = "debug", skip_all)]
async fn do_mobile_settings_modal_navigation_and_close(
    main_window: MainWindow,
    _state_manager: StateManager,
) {
    main_window
        .global::<SettingsState>()
        .set_show_settings(true);
    main_window
        .global::<AppCallbacks>()
        .invoke_settings_toggled(true);

    let opened = wait_until(|| {
        ElementHandle::find_by_accessible_label(&main_window, "Paths Settings").count() > 0
    })
    .await;
    assert!(opened);

    let paths_handles: Vec<ElementHandle> =
        ElementHandle::find_by_accessible_label(&main_window, "Paths Settings").collect();
    assert_eq!(paths_handles.len(), 1);
    assert!(paths_handles[0].is_valid());

    let system_handles: Vec<ElementHandle> =
        ElementHandle::find_by_accessible_label(&main_window, "System Settings").collect();
    assert_eq!(system_handles.len(), 1);
    assert!(system_handles[0].is_valid());

    let extensions_handles: Vec<ElementHandle> =
        ElementHandle::find_by_accessible_label(&main_window, "Extensions Settings").collect();
    assert_eq!(extensions_handles.len(), 1);
    assert!(extensions_handles[0].is_valid());

    let themes_handles: Vec<ElementHandle> =
        ElementHandle::find_by_accessible_label(&main_window, "Themes Settings").collect();
    assert_eq!(themes_handles.len(), 1);
    assert!(themes_handles[0].is_valid());

    click_element(&system_handles[0]).await;
    let system_selected = wait_until(|| {
        main_window.global::<SettingsState>().get_active_page() == SettingsPages::System
    })
    .await;
    assert!(system_selected);

    click_element(&extensions_handles[0]).await;
    let extensions_selected = wait_until(|| {
        main_window.global::<SettingsState>().get_active_page() == SettingsPages::Extensions
    })
    .await;
    assert!(extensions_selected);

    let back_handles: Vec<ElementHandle> =
        ElementHandle::find_by_accessible_label(&main_window, "Back").collect();
    assert_eq!(back_handles.len(), 1);
    assert!(back_handles[0].is_valid());

    click_element(&back_handles[0]).await;

    let closed = wait_until(|| !main_window.global::<SettingsState>().get_show_settings()).await;
    assert!(closed);
    assert!(!main_window.global::<SettingsState>().get_show_settings());
}

#[tracing::instrument(level = "debug", skip_all)]
async fn do_mobile_save_playlist_modal_close(
    main_window: MainWindow,
    _state_manager: StateManager,
) {
    main_window
        .global::<SavePlaylistState>()
        .set_show_modal(true);

    let opened =
        wait_until(|| ElementHandle::find_by_accessible_label(&main_window, "Back").count() > 0)
            .await;
    assert!(opened);

    let back_handles: Vec<ElementHandle> =
        ElementHandle::find_by_accessible_label(&main_window, "Back").collect();
    assert_eq!(back_handles.len(), 1);
    assert!(back_handles[0].is_valid());

    click_element(&back_handles[0]).await;

    let closed = wait_until(|| !main_window.global::<SavePlaylistState>().get_show_modal()).await;
    assert!(closed);
    assert!(!main_window.global::<SavePlaylistState>().get_show_modal());
}

#[tracing::instrument(level = "debug", skip_all)]
async fn do_mobile_topbar_new_playlist(main_window: MainWindow, _state_manager: StateManager) {
    assert_eq!(
        ElementHandle::find_by_accessible_label(&main_window, "New Playlist").count(),
        0
    );

    main_window
        .global::<AppCallbacks>()
        .invoke_active_page_changed(Pages::Playlists);
    let shown = wait_until(|| {
        ElementHandle::find_by_accessible_label(&main_window, "New Playlist").count() > 0
    })
    .await;
    assert!(shown);

    let handles: Vec<ElementHandle> =
        ElementHandle::find_by_accessible_label(&main_window, "New Playlist").collect();
    assert_eq!(handles.len(), 1);
    click_element(&handles[0]).await;

    let opened = wait_until(|| main_window.global::<SavePlaylistState>().get_show_modal()).await;
    assert!(opened);
    assert_eq!(
        main_window
            .global::<SavePlaylistState>()
            .get_songs()
            .row_count(),
        0
    );
}

#[tracing::instrument(level = "debug", skip_all)]
async fn do_mobile_save_theme_modal_close(main_window: MainWindow, _state_manager: StateManager) {
    main_window.global::<SaveThemeState>().set_show_modal(true);

    let opened =
        wait_until(|| ElementHandle::find_by_accessible_label(&main_window, "Back").count() > 0)
            .await;
    assert!(opened);

    let back_handles: Vec<ElementHandle> =
        ElementHandle::find_by_accessible_label(&main_window, "Back").collect();
    assert_eq!(back_handles.len(), 1);
    assert!(back_handles[0].is_valid());

    click_element(&back_handles[0]).await;

    let closed = wait_until(|| !main_window.global::<SaveThemeState>().get_show_modal()).await;
    assert!(closed);
    assert!(!main_window.global::<SaveThemeState>().get_show_modal());
}

#[tracing::instrument(level = "debug", skip_all)]
async fn do_mobile_oauth_modal_close(main_window: MainWindow, _state_manager: StateManager) {
    main_window
        .global::<OAuthState>()
        .set_show_oauth_modal(true);

    let opened =
        wait_until(|| ElementHandle::find_by_accessible_label(&main_window, "Back").count() > 0)
            .await;
    assert!(opened);

    let back_handles: Vec<ElementHandle> =
        ElementHandle::find_by_accessible_label(&main_window, "Back").collect();
    assert_eq!(back_handles.len(), 1);
    assert!(back_handles[0].is_valid());

    click_element(&back_handles[0]).await;

    let closed = wait_until(|| !main_window.global::<OAuthState>().get_show_oauth_modal()).await;
    assert!(closed);
    assert!(!main_window.global::<OAuthState>().get_show_oauth_modal());
}

#[tracing::instrument(level = "debug", skip_all)]
async fn do_mobile_extension_details_modal_close(
    main_window: MainWindow,
    _state_manager: StateManager,
) {
    main_window
        .global::<ExtensionDetailsState>()
        .set_show_modal(true);

    let opened =
        wait_until(|| ElementHandle::find_by_accessible_label(&main_window, "Back").count() > 0)
            .await;
    assert!(opened);

    let back_handles: Vec<ElementHandle> =
        ElementHandle::find_by_accessible_label(&main_window, "Back").collect();
    assert_eq!(back_handles.len(), 1);
    assert!(back_handles[0].is_valid());

    click_element(&back_handles[0]).await;

    let closed = wait_until(|| {
        !main_window
            .global::<ExtensionDetailsState>()
            .get_show_modal()
    })
    .await;
    assert!(closed);
    assert!(
        !main_window
            .global::<ExtensionDetailsState>()
            .get_show_modal()
    );
}

#[tracing::instrument(level = "debug", skip_all)]
async fn do_mobile_song_selection_toggle(main_window: MainWindow, state_manager: StateManager) {
    let song = create_test_song("mob_sel", "Selection Track", "Sel Album", "Sel Artist");
    let database = state_manager.get_database();
    database.insert_songs(vec![song]).await.unwrap();

    if main_window.global::<AppProps>().get_active_page() == Pages::AllSongs {
        main_window
            .global::<AppCallbacks>()
            .invoke_active_page_changed(Pages::Search);
        let _ = wait_until(|| main_window.global::<AppProps>().get_active_page() == Pages::Search)
            .await;
    }

    main_window
        .global::<AppCallbacks>()
        .invoke_active_page_changed(Pages::AllSongs);

    let songs_loaded = wait_until(|| {
        main_window
            .global::<AllSongsPageProps>()
            .get_songs()
            .row_count()
            > 0
    })
    .await;
    assert!(songs_loaded);

    // 1. Verify "Select songs" button no longer exists beside sort button
    assert_eq!(
        ElementHandle::find_by_accessible_label(&main_window, "Select songs").count(),
        0
    );

    // Initial selection mode is false
    assert!(
        !main_window
            .global::<SongSelectionState>()
            .get_selection_mode()
    );

    // 2. Long press / right-click on song item toggles selection mode
    let song_loaded = wait_until(|| {
        ElementHandle::find_by_accessible_label(&main_window, "Selection Track").count() > 0
    })
    .await;
    assert!(song_loaded);

    let song_handles: Vec<ElementHandle> =
        ElementHandle::find_by_accessible_label(&main_window, "Selection Track").collect();
    assert_eq!(song_handles.len(), 1);

    song_handles[0]
        .single_click(slint::platform::PointerEventButton::Right)
        .await;

    let selection_active = wait_until(|| {
        main_window
            .global::<SongSelectionState>()
            .get_selection_mode()
    })
    .await;
    assert!(selection_active);
    assert_eq!(
        main_window
            .global::<SongSelectionState>()
            .get_selected_count(),
        1
    );

    // 4. Top bar replaced by selection count text and select all icon
    let count_text_loaded = wait_until(|| {
        ElementHandle::find_by_accessible_label(&main_window, "Selection Count").count() > 0
    })
    .await;
    assert!(count_text_loaded);

    let select_all_handles: Vec<ElementHandle> =
        ElementHandle::find_by_accessible_label(&main_window, "Select all").collect();
    assert_eq!(select_all_handles.len(), 1);

    // Single click while in selection mode deselects song
    song_handles[0]
        .single_click(slint::platform::PointerEventButton::Left)
        .await;

    // 3. Selection mode cancelled by deselecting all songs
    let selection_cancelled = wait_until(|| {
        !main_window
            .global::<SongSelectionState>()
            .get_selection_mode()
    })
    .await;
    assert!(selection_cancelled);

    // Test "Select all" in top bar:
    // Re-enable selection mode
    song_handles[0]
        .single_click(slint::platform::PointerEventButton::Right)
        .await;
    let selection_active_again = wait_until(|| {
        main_window
            .global::<SongSelectionState>()
            .get_selection_mode()
    })
    .await;
    assert!(selection_active_again);

    let select_all_btn: Vec<ElementHandle> =
        ElementHandle::find_by_accessible_label(&main_window, "Select all").collect();
    assert_eq!(select_all_btn.len(), 1);

    // Clicking "Select all" when all songs are selected toggles / deselects all
    select_all_btn[0]
        .single_click(slint::platform::PointerEventButton::Left)
        .await;
    let selection_cleared_by_all = wait_until(|| {
        !main_window
            .global::<SongSelectionState>()
            .get_selection_mode()
    })
    .await;
    assert!(selection_cleared_by_all);

    // 3. Test back cancels selection mode
    song_handles[0]
        .single_click(slint::platform::PointerEventButton::Right)
        .await;
    let selection_for_back = wait_until(|| {
        main_window
            .global::<SongSelectionState>()
            .get_selection_mode()
    })
    .await;
    assert!(selection_for_back);

    let closed = main_window.invoke_close_all_modals();
    assert!(closed);
    assert!(
        !main_window
            .global::<SongSelectionState>()
            .get_selection_mode()
    );
}

#[tracing::instrument(level = "debug", skip_all)]
async fn do_mobile_close_all_modals(main_window: MainWindow, _state_manager: StateManager) {
    main_window
        .global::<AccountsProps>()
        .set_show_accounts(true);
    main_window
        .global::<SettingsState>()
        .set_show_settings(true);
    main_window.global::<QueuePageProps>().set_show_queue(true);
    main_window
        .global::<SongSelectionState>()
        .set_selection_mode(true);

    let all_open = wait_until(|| {
        main_window.global::<AccountsProps>().get_show_accounts()
            && main_window.global::<SettingsState>().get_show_settings()
            && main_window.global::<QueuePageProps>().get_show_queue()
            && main_window
                .global::<SongSelectionState>()
                .get_selection_mode()
    })
    .await;
    assert!(all_open);

    let closed_any = main_window.invoke_close_all_modals();
    assert!(closed_any);

    let all_closed = wait_until(|| {
        !main_window.global::<AccountsProps>().get_show_accounts()
            && !main_window.global::<SettingsState>().get_show_settings()
            && !main_window.global::<QueuePageProps>().get_show_queue()
            && !main_window
                .global::<SongSelectionState>()
                .get_selection_mode()
    })
    .await;
    assert!(all_closed);
    assert!(!main_window.global::<AccountsProps>().get_show_accounts());
    assert!(!main_window.global::<SettingsState>().get_show_settings());
    assert!(!main_window.global::<QueuePageProps>().get_show_queue());
    assert!(
        !main_window
            .global::<SongSelectionState>()
            .get_selection_mode()
    );
}

#[tracing::instrument(level = "debug", skip_all)]
async fn do_mobile_context_menu_drag_handle_click(
    main_window: MainWindow,
    state_manager: StateManager,
) {
    let song = create_test_song("mob_ctx", "Context Track", "Ctx Album", "Ctx Artist");
    let database = state_manager.get_database();
    database.insert_songs(vec![song]).await.unwrap();

    if main_window.global::<AppProps>().get_active_page() == Pages::AllSongs {
        main_window
            .global::<AppCallbacks>()
            .invoke_active_page_changed(Pages::Search);
        let _ = wait_until(|| main_window.global::<AppProps>().get_active_page() == Pages::Search)
            .await;
    }

    main_window
        .global::<AppCallbacks>()
        .invoke_active_page_changed(Pages::AllSongs);

    let songs_loaded = wait_until(|| {
        main_window
            .global::<AllSongsPageProps>()
            .get_songs()
            .row_count()
            > 0
    })
    .await;
    assert!(songs_loaded);

    let song_handles: Vec<ElementHandle> =
        ElementHandle::find_by_accessible_label(&main_window, "Context Track").collect();
    assert_eq!(song_handles.len(), 1);
    song_handles[0]
        .single_click(slint::platform::PointerEventButton::Right)
        .await;

    let loaded = wait_until(|| {
        ElementHandle::find_by_accessible_label(&main_window, "More options").count() > 0
    })
    .await;
    assert!(loaded);

    let more_handles: Vec<ElementHandle> =
        ElementHandle::find_by_accessible_label(&main_window, "More options").collect();
    assert!(!more_handles.is_empty());

    click_element(&more_handles[0]).await;

    let menu_opened = wait_until(|| {
        ElementHandle::find_by_accessible_label(&main_window, "Context Menu Drag Handle").count()
            > 0
    })
    .await;
    assert!(menu_opened);
    tokio::time::sleep(std::time::Duration::from_millis(400)).await;

    let handle: Vec<ElementHandle> =
        ElementHandle::find_by_accessible_label(&main_window, "Context Menu Drag Handle").collect();
    assert_eq!(handle.len(), 1);

    click_element(&handle[0]).await;
    tokio::time::sleep(std::time::Duration::from_millis(300)).await;

    assert_eq!(
        ElementHandle::find_by_accessible_label(&main_window, "Context Menu Drag Handle").count(),
        1
    );
    main_window
        .global::<SongSelectionState>()
        .invoke_trigger_clear_selection();
}

#[tracing::instrument(level = "debug", skip_all)]
async fn do_mobile_context_menu_drag_fills_bottom(
    main_window: MainWindow,
    state_manager: StateManager,
) {
    let song = create_test_song("mob_ctx2", "Context Track 2", "Ctx Album 2", "Ctx Artist 2");
    let database = state_manager.get_database();
    database.insert_songs(vec![song]).await.unwrap();

    if main_window.global::<AppProps>().get_active_page() == Pages::AllSongs {
        main_window
            .global::<AppCallbacks>()
            .invoke_active_page_changed(Pages::Search);
        let _ = wait_until(|| main_window.global::<AppProps>().get_active_page() == Pages::Search)
            .await;
    }

    main_window
        .global::<AppCallbacks>()
        .invoke_active_page_changed(Pages::AllSongs);

    let songs_loaded = wait_until(|| {
        main_window
            .global::<AllSongsPageProps>()
            .get_songs()
            .row_count()
            > 0
    })
    .await;
    assert!(songs_loaded);

    let song_handles: Vec<ElementHandle> =
        ElementHandle::find_by_accessible_label(&main_window, "Context Track 2").collect();
    assert_eq!(song_handles.len(), 1);
    song_handles[0]
        .single_click(slint::platform::PointerEventButton::Right)
        .await;

    let more_loaded = wait_until(|| {
        ElementHandle::find_by_accessible_label(&main_window, "More options").count() > 0
    })
    .await;
    assert!(more_loaded);

    let more_handles: Vec<ElementHandle> =
        ElementHandle::find_by_accessible_label(&main_window, "More options").collect();
    assert!(!more_handles.is_empty());

    click_element(&more_handles[0]).await;

    let menu_opened = wait_until(|| {
        ElementHandle::find_by_accessible_label(&main_window, "Context Menu Drag Handle").count()
            > 0
    })
    .await;
    assert!(menu_opened);
    tokio::time::sleep(std::time::Duration::from_millis(400)).await;

    let handle: Vec<ElementHandle> =
        ElementHandle::find_by_accessible_label(&main_window, "Context Menu Drag Handle").collect();
    assert_eq!(handle.len(), 1);

    let initial_y = handle[0].absolute_position().y;
    assert!(initial_y > 0.0);

    let initial_val: f32 = handle[0]
        .accessible_value()
        .expect("Drag handle should have accessible value for current_y")
        .parse()
        .expect("current_y should be a valid float");
    assert!(initial_val > 0.0);

    let handle_pos = handle[0].absolute_position();
    let handle_size = handle[0].size();
    let center_x = handle_pos.x + handle_size.width / 2.0;
    let center_y = handle_pos.y + handle_size.height / 2.0;

    let window = main_window.window();
    window.dispatch_event(slint::platform::WindowEvent::PointerPressed {
        position: slint::LogicalPosition::new(center_x, center_y),
        button: slint::platform::PointerEventButton::Left,
    });
    window.dispatch_event(slint::platform::WindowEvent::PointerMoved {
        position: slint::LogicalPosition::new(center_x, center_y - 150.0),
    });
    window.dispatch_event(slint::platform::WindowEvent::PointerReleased {
        position: slint::LogicalPosition::new(center_x, center_y - 150.0),
        button: slint::platform::PointerEventButton::Left,
    });

    let expanded = wait_until(|| {
        let h: Vec<ElementHandle> =
            ElementHandle::find_by_accessible_label(&main_window, "Context Menu Drag Handle")
                .collect();
        if h.is_empty() {
            return false;
        }
        h[0].absolute_position().y < initial_y - 50.0
    })
    .await;
    assert!(expanded);

    tokio::time::sleep(std::time::Duration::from_millis(300)).await;

    let expanded_handles: Vec<ElementHandle> =
        ElementHandle::find_by_accessible_label(&main_window, "Context Menu Drag Handle").collect();
    assert_eq!(expanded_handles.len(), 1);

    let exp_pos = expanded_handles[0].absolute_position();
    let exp_size = expanded_handles[0].size();
    let exp_center_x = exp_pos.x + exp_size.width / 2.0;
    let exp_center_y = exp_pos.y + exp_size.height / 2.0;

    window.dispatch_event(slint::platform::WindowEvent::PointerPressed {
        position: slint::LogicalPosition::new(exp_center_x, exp_center_y),
        button: slint::platform::PointerEventButton::Left,
    });
    window.dispatch_event(slint::platform::WindowEvent::PointerMoved {
        position: slint::LogicalPosition::new(exp_center_x, 0.0),
    });

    let dragged_val: f32 = expanded_handles[0]
        .accessible_value()
        .expect("Drag handle should have accessible value for current_y")
        .parse()
        .expect("current_y should be a valid float");
    assert_eq!(
        dragged_val, 0.0,
        "Context menu should be draggable to fill entire screen (current_y = 0)"
    );

    window.dispatch_event(slint::platform::WindowEvent::PointerReleased {
        position: slint::LogicalPosition::new(exp_center_x, 0.0),
        button: slint::platform::PointerEventButton::Left,
    });

    tokio::time::sleep(std::time::Duration::from_millis(300)).await;

    main_window
        .global::<SongSelectionState>()
        .invoke_trigger_clear_selection();
}

#[tracing::instrument(level = "debug", skip_all)]
async fn do_mobile_context_menu_submenu_navigation(
    main_window: MainWindow,
    state_manager: StateManager,
) {
    let song = create_test_song("mob_ctx_sub", "Submenu Track", "Sub Album", "Sub Artist");
    let database = state_manager.get_database();
    database.insert_songs(vec![song]).await.unwrap();

    if main_window.global::<AppProps>().get_active_page() == Pages::AllSongs {
        main_window
            .global::<AppCallbacks>()
            .invoke_active_page_changed(Pages::Search);
        let _ = wait_until(|| main_window.global::<AppProps>().get_active_page() == Pages::Search)
            .await;
    }

    main_window
        .global::<AppCallbacks>()
        .invoke_active_page_changed(Pages::AllSongs);

    let songs_loaded = wait_until(|| {
        main_window
            .global::<AllSongsPageProps>()
            .get_songs()
            .row_count()
            > 0
    })
    .await;
    assert!(songs_loaded);

    let song_handles: Vec<ElementHandle> =
        ElementHandle::find_by_accessible_label(&main_window, "Submenu Track").collect();
    assert_eq!(song_handles.len(), 1);
    song_handles[0]
        .single_click(slint::platform::PointerEventButton::Right)
        .await;

    let more_loaded = wait_until(|| {
        ElementHandle::find_by_accessible_label(&main_window, "More options").count() > 0
    })
    .await;
    assert!(more_loaded);

    let more_handles: Vec<ElementHandle> =
        ElementHandle::find_by_accessible_label(&main_window, "More options").collect();
    assert!(!more_handles.is_empty());

    click_element(&more_handles[0]).await;

    let submenu_item_ready = wait_until(|| {
        ElementHandle::find_by_accessible_label(&main_window, "Go to artists").count() > 0
    })
    .await;
    assert!(submenu_item_ready);
    tokio::time::sleep(std::time::Duration::from_millis(400)).await;

    let goto_artists_handles: Vec<ElementHandle> =
        ElementHandle::find_by_accessible_label(&main_window, "Go to artists").collect();
    click_element(&goto_artists_handles[0]).await;

    let back_button_ready =
        wait_until(|| ElementHandle::find_by_accessible_label(&main_window, "Back").count() > 0)
            .await;
    assert!(back_button_ready);
    tokio::time::sleep(std::time::Duration::from_millis(250)).await;
    assert!(ElementHandle::find_by_accessible_label(&main_window, "Sub Artist").count() > 0);

    let back_handles: Vec<ElementHandle> =
        ElementHandle::find_by_accessible_label(&main_window, "Back").collect();
    click_element(&back_handles[0]).await;

    let returned_to_main = wait_until(|| {
        ElementHandle::find_by_accessible_label(&main_window, "Add to Queue").count() > 0
    })
    .await;
    assert!(returned_to_main);
    main_window
        .global::<SongSelectionState>()
        .invoke_trigger_clear_selection();
}

#[tracing::instrument(level = "debug", skip_all)]
async fn do_mobile_progress_bar_tap_bounds(main_window: MainWindow, state_manager: StateManager) {
    let s1 = create_test_song("mob_seek1", "Seek Track", "Seek Album", "Seek Artist");
    let database = state_manager.get_database();
    database.insert_songs(vec![s1.clone()]).await.unwrap();

    main_window
        .global::<AppCallbacks>()
        .invoke_play_song(SongModel::from(s1));
    let playing = wait_until(|| main_window.global::<PlayerProps>().get_playing()).await;
    assert!(playing);

    main_window.global::<QueuePageProps>().set_show_queue(true);
    main_window.global::<QueuePageProps>().set_active_tab(0);
    main_window
        .global::<AppCallbacks>()
        .invoke_queue_toggled(true);

    tokio::time::sleep(std::time::Duration::from_millis(500)).await;

    let found_slider = wait_until(|| {
        ElementHandle::find_by_accessible_label(&main_window, "Playback Progress").count() > 0
    })
    .await;
    assert!(found_slider);

    let slider_handles: Vec<ElementHandle> =
        ElementHandle::find_by_accessible_label(&main_window, "Playback Progress").collect();
    assert_eq!(slider_handles.len(), 1);

    slider_handles[0]
        .single_click(slint::platform::PointerEventButton::Left)
        .await;
    tokio::time::sleep(std::time::Duration::from_millis(200)).await;

    let pos = state_manager
        .get_player_handler()
        .get_current_pos()
        .unwrap()
        .as_secs();
    assert!(pos > 0);
}

#[tracing::instrument(level = "debug", skip_all)]
async fn do_mobile_multi_song_selection_and_context_menu(
    main_window: MainWindow,
    state_manager: StateManager,
) {
    let s1 = create_test_song("mob_msel1", "Multi Track 1", "Sel Alb", "Sel Art");
    let s2 = create_test_song("mob_msel2", "Multi Track 2", "Sel Alb", "Sel Art");
    let database = state_manager.get_database();
    database.insert_songs(vec![s1, s2]).await.unwrap();

    if main_window.global::<AppProps>().get_active_page() == Pages::AllSongs {
        main_window
            .global::<AppCallbacks>()
            .invoke_active_page_changed(Pages::Search);
        let _ = wait_until(|| main_window.global::<AppProps>().get_active_page() == Pages::Search)
            .await;
    }

    main_window
        .global::<AppCallbacks>()
        .invoke_active_page_changed(Pages::AllSongs);

    let songs_loaded = wait_until(|| {
        main_window
            .global::<AllSongsPageProps>()
            .get_songs()
            .row_count()
            >= 2
    })
    .await;
    assert!(songs_loaded);

    let s1_handles: Vec<ElementHandle> =
        ElementHandle::find_by_accessible_label(&main_window, "Multi Track 1").collect();
    assert_eq!(s1_handles.len(), 1);

    let s2_handles: Vec<ElementHandle> =
        ElementHandle::find_by_accessible_label(&main_window, "Multi Track 2").collect();
    assert_eq!(s2_handles.len(), 1);

    s1_handles[0]
        .single_click(slint::platform::PointerEventButton::Right)
        .await;

    let selection_active = wait_until(|| {
        main_window
            .global::<SongSelectionState>()
            .get_selection_mode()
    })
    .await;
    assert!(selection_active);
    assert_eq!(
        main_window
            .global::<SongSelectionState>()
            .get_selected_count(),
        1
    );

    s2_handles[0]
        .single_click(slint::platform::PointerEventButton::Left)
        .await;

    let two_selected = wait_until(|| {
        main_window
            .global::<SongSelectionState>()
            .get_selected_count()
            == 2
    })
    .await;
    assert!(two_selected);

    let more_handles: Vec<ElementHandle> =
        ElementHandle::find_by_accessible_label(&main_window, "More options").collect();
    assert_eq!(more_handles.len(), 1);

    s2_handles[0]
        .single_click(slint::platform::PointerEventButton::Left)
        .await;

    let one_selected = wait_until(|| {
        main_window
            .global::<SongSelectionState>()
            .get_selected_count()
            == 1
    })
    .await;
    assert!(one_selected);
    assert!(
        main_window
            .global::<SongSelectionState>()
            .get_selection_mode()
    );

    let select_all_handles: Vec<ElementHandle> =
        ElementHandle::find_by_accessible_label(&main_window, "Select all").collect();
    assert_eq!(select_all_handles.len(), 1);

    click_element(&select_all_handles[0]).await;

    let all_selected = wait_until(|| {
        main_window
            .global::<SongSelectionState>()
            .get_selected_count()
            == 2
    })
    .await;
    assert!(all_selected);

    s1_handles[0]
        .single_click(slint::platform::PointerEventButton::Left)
        .await;

    let deselected_one = wait_until(|| {
        main_window
            .global::<SongSelectionState>()
            .get_selected_count()
            == 1
    })
    .await;
    assert!(deselected_one);
    assert!(
        main_window
            .global::<SongSelectionState>()
            .get_selection_mode()
    );

    let select_all_again: Vec<ElementHandle> =
        ElementHandle::find_by_accessible_label(&main_window, "Select all").collect();
    assert_eq!(select_all_again.len(), 1);
    click_element(&select_all_again[0]).await;

    let all_selected_again = wait_until(|| {
        main_window
            .global::<SongSelectionState>()
            .get_selected_count()
            == 2
    })
    .await;
    assert!(all_selected_again);

    let deselect_all_btn: Vec<ElementHandle> =
        ElementHandle::find_by_accessible_label(&main_window, "Select all").collect();
    assert_eq!(deselect_all_btn.len(), 1);
    click_element(&deselect_all_btn[0]).await;

    let all_deselected = wait_until(|| {
        !main_window
            .global::<SongSelectionState>()
            .get_selection_mode()
    })
    .await;
    assert!(all_deselected);
}

#[tracing::instrument(level = "debug", skip_all)]
async fn do_mobile_context_menu_close_animation_and_on_hide(
    main_window: MainWindow,
    state_manager: StateManager,
) {
    let song = create_test_song("mob_ctx_anim", "Anim Track", "Anim Album", "Anim Artist");
    let database = state_manager.get_database();
    database.insert_songs(vec![song]).await.unwrap();

    if main_window.global::<AppProps>().get_active_page() == Pages::AllSongs {
        main_window
            .global::<AppCallbacks>()
            .invoke_active_page_changed(Pages::Search);
        let _ = wait_until(|| main_window.global::<AppProps>().get_active_page() == Pages::Search)
            .await;
    }

    main_window
        .global::<AppCallbacks>()
        .invoke_active_page_changed(Pages::AllSongs);

    let songs_loaded = wait_until(|| {
        main_window
            .global::<AllSongsPageProps>()
            .get_songs()
            .row_count()
            > 0
    })
    .await;
    assert!(songs_loaded);

    let song_handles: Vec<ElementHandle> =
        ElementHandle::find_by_accessible_label(&main_window, "Anim Track").collect();
    assert_eq!(song_handles.len(), 1);
    song_handles[0]
        .single_click(slint::platform::PointerEventButton::Right)
        .await;

    let more_loaded = wait_until(|| {
        ElementHandle::find_by_accessible_label(&main_window, "More options").count() > 0
    })
    .await;
    assert!(more_loaded);

    let more_handles: Vec<ElementHandle> =
        ElementHandle::find_by_accessible_label(&main_window, "More options").collect();
    assert!(!more_handles.is_empty());

    click_element(&more_handles[0]).await;

    let menu_opened = wait_until(|| {
        ElementHandle::find_by_accessible_label(&main_window, "Context Menu Drag Handle").count()
            > 0
    })
    .await;
    assert!(menu_opened);
    tokio::time::sleep(std::time::Duration::from_millis(300)).await;

    let add_queue_handles: Vec<ElementHandle> =
        ElementHandle::find_by_accessible_label(&main_window, "Add to Queue").collect();
    assert!(!add_queue_handles.is_empty());

    let start_time = std::time::Instant::now();
    click_element(&add_queue_handles[0]).await;

    assert!(
        main_window
            .global::<SongSelectionState>()
            .get_selection_mode(),
        "selection_mode must remain true while close animation is running"
    );

    let closed = wait_until(|| {
        !main_window
            .global::<SongSelectionState>()
            .get_selection_mode()
    })
    .await;
    assert!(closed);

    let elapsed = start_time.elapsed();
    assert!(
        elapsed >= std::time::Duration::from_millis(130),
        "on_hide must not be called before animation completes (took {:?})",
        elapsed
    );

    let handle_count =
        ElementHandle::find_by_accessible_label(&main_window, "Context Menu Drag Handle").count();
    assert_eq!(handle_count, 0);

    main_window
        .global::<SongSelectionState>()
        .invoke_trigger_clear_selection();
}

#[tracing::instrument(level = "debug", skip_all)]
async fn do_mobile_topbar_context_menu_extensions(
    main_window: MainWindow,
    state_manager: StateManager,
) {
    let _ext = ExtensionFixture::new(&state_manager).await;

    let song = create_test_song(
        "pl_ext_song",
        "PL Ext Song",
        "PL Ext Album",
        "PL Ext Artist",
    );
    let database = state_manager.get_database();
    database.insert_songs(vec![song.clone()]).await.unwrap();

    let playlist = Playlist {
        playlist_name: "Mobile Ext Playlist".into(),
        ..Default::default()
    };
    let playlist_id = database.create_playlist(playlist).await.unwrap();
    database
        .add_to_playlist(&playlist_id, std::slice::from_ref(&song))
        .await
        .unwrap();

    main_window
        .global::<AppCallbacks>()
        .invoke_active_page_changed(Pages::Playlists);
    let _ =
        wait_until(|| main_window.global::<AppProps>().get_active_page() == Pages::Playlists).await;

    main_window
        .global::<PlaylistsPageProps>()
        .set_selected_playlist(PlaylistModel {
            id: playlist_id.into(),
            title: "Mobile Ext Playlist".into(),
            ..Default::default()
        });
    main_window
        .global::<AppCallbacks>()
        .invoke_active_page_changed(Pages::PlaylistContent);
    let _ =
        wait_until(|| main_window.global::<AppProps>().get_active_page() == Pages::PlaylistContent)
            .await;

    let providers_loaded = wait_until(|| {
        main_window
            .global::<PlaylistContentPageProps>()
            .get_extension_providers()
            .row_count()
            >= 1
    })
    .await;
    assert!(providers_loaded);

    let more_loaded = wait_until(|| {
        ElementHandle::find_by_accessible_label(&main_window, "More options").count() > 0
    })
    .await;
    assert!(more_loaded);

    let more_handles: Vec<ElementHandle> =
        ElementHandle::find_by_accessible_label(&main_window, "More options").collect();
    assert_eq!(more_handles.len(), 1);
    click_element(&more_handles[0]).await;

    let dynamic_pl_item_loaded = wait_until(|| {
        ElementHandle::find_by_accessible_label(&main_window, "Sample Playlist Action").count() > 0
    })
    .await;
    assert!(dynamic_pl_item_loaded);
    tokio::time::sleep(std::time::Duration::from_millis(400)).await;

    let pl_action_button =
        ElementHandle::find_by_accessible_label(&main_window, "Sample Playlist Action")
            .find(|h| h.accessible_role() == Some(i_slint_backend_testing::AccessibleRole::Button))
            .expect("Sample Playlist Action button found");
    click_element(&pl_action_button).await;

    let playlist_action_executed = wait_until_async(|| async {
        database
            .get_playlists(
                Playlist {
                    playlist_id: Some("app.moosync.sample:ctx_action_playlist".into()),
                    ..Default::default()
                },
                false,
            )
            .await
            .is_ok_and(|playlists| {
                playlists.len() == 1 && playlists[0].playlist_name == "Context Action Playlist"
            })
    })
    .await;
    assert!(playlist_action_executed);
    tokio::time::sleep(std::time::Duration::from_millis(300)).await;

    let more_handles: Vec<ElementHandle> =
        ElementHandle::find_by_accessible_label(&main_window, "More options").collect();
    assert_eq!(more_handles.len(), 1);
    click_element(&more_handles[0]).await;

    let ext_item_loaded = wait_until(|| {
        ElementHandle::find_by_accessible_label(&main_window, "Extensions")
            .any(|h| h.accessible_role() == Some(i_slint_backend_testing::AccessibleRole::Button))
    })
    .await;
    assert!(ext_item_loaded);
    tokio::time::sleep(std::time::Duration::from_millis(400)).await;

    let ext_button = ElementHandle::find_by_accessible_label(&main_window, "Extensions")
        .find(|h| h.accessible_role() == Some(i_slint_backend_testing::AccessibleRole::Button))
        .expect("Extensions button found");
    click_element(&ext_button).await;

    let provider_item = wait_until(|| {
        ElementHandle::find_by_accessible_label(&main_window, "Sample Extension")
            .any(|h| h.accessible_role() == Some(i_slint_backend_testing::AccessibleRole::Button))
    })
    .await;
    assert!(provider_item);
    tokio::time::sleep(std::time::Duration::from_millis(400)).await;

    let provider_button = ElementHandle::find_by_accessible_label(&main_window, "Sample Extension")
        .find(|h| h.accessible_role() == Some(i_slint_backend_testing::AccessibleRole::Button))
        .expect("Sample Extension button found");
    click_element(&provider_button).await;

    let toggled = wait_until(|| {
        if let Some(p) = main_window
            .global::<PlaylistContentPageProps>()
            .get_extension_providers()
            .row_data(0)
        {
            p.enabled
        } else {
            false
        }
    })
    .await;
    assert!(toggled);
}
parameterized_test!(
    do_mobile_bottom_nav_target,
    (
        test_mobile_bottom_nav_songs,
        "Bottom Bar Songs",
        Pages::AllSongs
    ),
    (
        test_mobile_bottom_nav_playlists,
        "Bottom Bar Playlists",
        Pages::Playlists
    ),
    (
        test_mobile_bottom_nav_artists,
        "Bottom Bar Artists",
        Pages::Artists
    ),
    (
        test_mobile_bottom_nav_albums,
        "Bottom Bar Albums",
        Pages::Albums
    ),
    (
        test_mobile_bottom_nav_explore,
        "Bottom Bar Explore",
        Pages::Explore
    ),
);

#[tracing::instrument(level = "debug", skip_all)]
async fn do_mobile_synced_lyrics_scroll_with_timestamp(
    main_window: MainWindow,
    _state_manager: StateManager,
) {
    let lines: Vec<slint_app::LyricLineModel> = (0..50)
        .map(|i| slint_app::LyricLineModel {
            text: format!("Mobile lyric line {i}").into(),
            time_ms: i * 1000,
        })
        .collect();

    let props = main_window.global::<QueuePageProps>();
    props.set_show_queue(true);
    props.set_active_tab(2);
    tokio::time::sleep(Duration::from_millis(50)).await;
    props.set_lyrics_lines(ModelRc::new(VecModel::from(lines)));
    props.set_is_synced(true);
    props.set_has_lyrics(true);
    props.set_lyrics_loading(false);
    props.set_active_lyric_index(0);

    let loaded = wait_until_timeout(Duration::from_secs(2), || {
        ElementHandle::find_by_accessible_label(&main_window, "Mobile lyric line 0").count() > 0
    })
    .await;
    assert!(loaded);

    let line30_initial_y =
        ElementHandle::find_by_accessible_label(&main_window, "Mobile lyric line 30")
            .next()
            .map(|h| h.absolute_position().y);

    props.set_active_lyric_index(30);
    i_slint_backend_testing::mock_elapsed_time(Duration::from_millis(50));
    i_slint_backend_testing::mock_elapsed_time(Duration::from_millis(500));

    let line30_after: Vec<ElementHandle> =
        ElementHandle::find_by_accessible_label(&main_window, "Mobile lyric line 30").collect();
    assert!(
        !line30_after.is_empty(),
        "Mobile lyric line 30 should be visible in viewport after scrolling"
    );
    let after_y = line30_after[0].absolute_position().y;
    let win_height = main_window.window().size().height as f32;
    assert!(
        (0.0..win_height).contains(&after_y),
        "Mobile lyric line 30 should be within window viewport (after_y={after_y}, win_height={win_height})"
    );
    if let Some(init_y) = line30_initial_y {
        assert!(
            after_y < init_y - 50.0,
            "Mobile synced lyrics should scroll upward when timestamp advances (init_y={init_y}, after_y={after_y})"
        );
    }
}

#[tracing::instrument(level = "debug", skip_all)]
async fn do_mobile_settings_long_text_wraps_without_horizontal_overflow(
    main_window: MainWindow,
    _state_manager: StateManager,
) {
    let long_title = "VeryLongSettingsPreferenceTitle ".repeat(12);
    let item = slint_app::PreferenceItem {
        id: "long_toggle".into(),
        title: long_title.clone().into(),
        subtitle: long_title.clone().into(),
        pref_type: slint_app::PreferenceType::ToggleGroup,
        ..Default::default()
    };
    main_window
        .global::<slint_app::AppPreferences>()
        .set_system_items(ModelRc::new(VecModel::from(vec![item])));
    main_window
        .global::<SettingsState>()
        .set_active_page(SettingsPages::System);
    main_window
        .global::<SettingsState>()
        .set_show_settings(true);

    let opened = wait_until_timeout(Duration::from_secs(2), || {
        ElementHandle::find_by_accessible_label(&main_window, &long_title).count() > 0
    })
    .await;
    assert!(opened);

    let handles: Vec<ElementHandle> =
        ElementHandle::find_by_accessible_label(&main_window, &long_title).collect();
    let win_width = main_window.window().size().width as f32;
    assert!(!handles.is_empty());
    for handle in handles {
        assert!(
            handle.size().width <= win_width,
            "Settings text should wrap within window width (width={}, win_width={win_width})",
            handle.size().width
        );
    }
}

#[tracing::instrument(level = "debug", skip_all)]
async fn do_mobile_now_playing_extension_icon_beside_title(
    main_window: MainWindow,
    _state_manager: StateManager,
) {
    let mut song = create_test_song("mob_ext", "Short", "Alb", "Art");
    if let Some(ref mut inner) = song.song {
        inner.extension = Some("test.ext".to_string());
    }
    main_window
        .global::<PlayerProps>()
        .set_current_song(SongModel::from(song));

    let found = wait_until_timeout(Duration::from_secs(2), || {
        ElementHandle::find_by_accessible_label(&main_window, "Extension Icon").count() > 0
    })
    .await;
    assert!(found);

    let title_handles: Vec<ElementHandle> =
        ElementHandle::find_by_accessible_label(&main_window, "Short").collect();
    let ext_icons: Vec<ElementHandle> =
        ElementHandle::find_by_accessible_label(&main_window, "Extension Icon").collect();
    assert_eq!(title_handles.len(), 1);
    assert_eq!(ext_icons.len(), 1);

    let title_right = title_handles[0].absolute_position().x + title_handles[0].size().width;
    let icon_x = ext_icons[0].absolute_position().x;
    assert!(
        (icon_x - title_right).abs() < 20.0,
        "Extension icon should sit next to title on mobile (title_right={title_right}, icon_x={icon_x})"
    );
}

#[tracing::instrument(level = "debug", skip_all)]
async fn do_mobile_pill_button_shape(main_window: MainWindow, _state_manager: StateManager) {
    main_window
        .global::<SettingsState>()
        .set_active_page(SettingsPages::Extensions);
    main_window
        .global::<SettingsState>()
        .set_show_settings(true);

    let opened = wait_until_timeout(Duration::from_secs(2), || {
        ElementHandle::find_by_accessible_label(&main_window, "Add Extension").count() > 0
    })
    .await;
    assert!(opened);

    let add_btn: Vec<ElementHandle> =
        ElementHandle::find_by_accessible_label(&main_window, "Add Extension").collect();
    assert_eq!(add_btn.len(), 1);
    let size = add_btn[0].size();
    assert!(
        size.height <= 36.0 && size.width > size.height,
        "Mobile PillButton should be compact and pill-shaped (width={}, height={})",
        size.width,
        size.height
    );
}

#[tracing::instrument(level = "debug", skip_all)]
async fn do_mobile_accounts_popup_google_layout(
    main_window: MainWindow,
    _state_manager: StateManager,
) {
    let accounts: Vec<slint_app::AccountItem> = (1..=30)
        .map(|i| slint_app::AccountItem {
            id: format!("acc_{i}").into(),
            name: format!("Account {i}").into(),
            username: format!("user_{i}").into(),
            logged_in: i % 2 == 0,
            package_name: "ext.many_accounts".into(),
            ..Default::default()
        })
        .collect();
    main_window
        .global::<AccountsProps>()
        .set_accounts(ModelRc::new(VecModel::from(accounts)));
    main_window
        .global::<AccountsProps>()
        .set_show_accounts(true);

    let opened = wait_until_timeout(Duration::from_secs(2), || {
        ElementHandle::find_by_accessible_label(&main_window, "Accounts Card").count() > 0
            && ElementHandle::find_by_accessible_label(&main_window, "Close").count() > 0
    })
    .await;
    assert!(opened);

    let close_btns: Vec<ElementHandle> =
        ElementHandle::find_by_accessible_label(&main_window, "Close").collect();
    let card_handles: Vec<ElementHandle> =
        ElementHandle::find_by_accessible_label(&main_window, "Accounts Card").collect();
    assert_eq!(close_btns.len(), 1);
    assert_eq!(card_handles.len(), 1);
    let card_center_x = card_handles[0].absolute_position().x + card_handles[0].size().width / 2.0;
    assert!(
        close_btns[0].absolute_position().x > card_center_x,
        "Close button should be on the right side of the Google-style accounts card"
    );

    let win_height = main_window.window().size().height as f32;
    let card_bottom = card_handles[0].absolute_position().y + card_handles[0].size().height;
    assert!(
        card_bottom <= win_height,
        "Accounts Card must not expand beyond screen (bottom={card_bottom}, win_height={win_height})"
    );
    assert_eq!(
        ElementHandle::find_by_accessible_label(&main_window, "Hide more accounts").count(),
        0
    );

    main_window
        .global::<AccountsProps>()
        .set_show_accounts(false);
}

#[tracing::instrument(level = "debug", skip_all)]
async fn do_mobile_settings_cache_and_logs_navigation(
    main_window: MainWindow,
    _state_manager: StateManager,
) {
    main_window
        .global::<SettingsState>()
        .set_show_settings(true);

    let opened = wait_until_timeout(Duration::from_secs(2), || {
        ElementHandle::find_by_accessible_label(&main_window, "Cache Settings").count() > 0
    })
    .await;
    assert!(opened);

    let cache_btn = ElementHandle::find_by_accessible_label(&main_window, "Cache Settings")
        .next()
        .unwrap();
    click_element(&cache_btn).await;
    let on_cache = wait_until_timeout(Duration::from_secs(2), || {
        main_window.global::<SettingsState>().get_active_page() == SettingsPages::Cache
    })
    .await;
    assert!(on_cache);

    let logs_btn = ElementHandle::find_by_accessible_label(&main_window, "Logs Settings")
        .next()
        .unwrap();
    click_element(&logs_btn).await;
    let on_logs = wait_until_timeout(Duration::from_secs(2), || {
        main_window.global::<SettingsState>().get_active_page() == SettingsPages::Logs
    })
    .await;
    assert!(on_logs);
}

#[tracing::instrument(level = "debug", skip_all)]
async fn do_mobile_action_group_no_horizontal_overflow(
    main_window: MainWindow,
    _state_manager: StateManager,
) {
    let item = slint_app::PreferenceItem {
        id: "action_test".into(),
        title: "Action Group With Very Long Title That Should Wrap Cleanly".into(),
        subtitle: "Detailed description that should wrap inside mobile card".into(),
        value_string: "123.45 MB".into(),
        pref_type: slint_app::PreferenceType::ActionGroup,
        options: ModelRc::new(VecModel::from(vec![
            slint_app::PreferenceOption {
                id: "opt1".into(),
                label: "First Long Action Button".into(),
            },
            slint_app::PreferenceOption {
                id: "opt2".into(),
                label: "Second Long Action Button".into(),
            },
            slint_app::PreferenceOption {
                id: "opt3".into(),
                label: "Third Action".into(),
            },
        ])),
        ..Default::default()
    };
    main_window
        .global::<slint_app::AppPreferences>()
        .set_system_items(ModelRc::new(VecModel::from(vec![item])));
    main_window
        .global::<SettingsState>()
        .set_active_page(SettingsPages::System);
    main_window
        .global::<SettingsState>()
        .set_show_settings(true);

    let opened = wait_until_timeout(Duration::from_secs(2), || {
        ElementHandle::find_by_accessible_label(&main_window, "First Long Action Button").count()
            > 0
    })
    .await;
    assert!(opened);

    let win_width = main_window.window().size().width as f32;
    for label in [
        "First Long Action Button",
        "Second Long Action Button",
        "Third Action",
    ] {
        let btn = ElementHandle::find_by_accessible_label(&main_window, label)
            .next()
            .unwrap();
        let right = btn.absolute_position().x + btn.size().width;
        assert!(
            right <= win_width,
            "Action button '{label}' overflows mobile viewport (right={right}, win_width={win_width})"
        );
    }
}

#[tracing::instrument(level = "debug", skip_all)]
async fn do_mobile_dropdown_uses_context_menu_sheet(
    main_window: MainWindow,
    _state_manager: StateManager,
) {
    let item = slint_app::PreferenceItem {
        id: "dropdown_test".into(),
        title: "Audio Quality".into(),
        pref_type: slint_app::PreferenceType::DropdownGroup,
        value_string: "low".into(),
        options: ModelRc::new(VecModel::from(vec![
            slint_app::PreferenceOption {
                id: "low".into(),
                label: "Low".into(),
            },
            slint_app::PreferenceOption {
                id: "high".into(),
                label: "High".into(),
            },
        ])),
        ..Default::default()
    };
    main_window
        .global::<SettingsState>()
        .set_active_page(SettingsPages::System);
    main_window
        .global::<SettingsState>()
        .set_show_settings(true);
    tokio::time::sleep(Duration::from_millis(50)).await;
    main_window
        .global::<slint_app::AppPreferences>()
        .set_system_items(ModelRc::new(VecModel::from(vec![item])));

    let opened = wait_until_timeout(Duration::from_secs(2), || {
        ElementHandle::find_by_accessible_label(&main_window, "Audio Quality").count() > 0
    })
    .await;
    assert!(opened);
    tokio::time::sleep(Duration::from_millis(350)).await;

    let combobox = ElementHandle::find_by_accessible_label(&main_window, "Audio Quality")
        .last()
        .expect("combobox not found");
    click_element(&combobox).await;

    let sheet_open = wait_until_timeout(Duration::from_secs(2), || {
        ElementHandle::find_by_accessible_label(&main_window, "Context Menu Drag Handle").count()
            > 0
            && ElementHandle::find_by_accessible_label(&main_window, "High").count() > 0
    })
    .await;
    assert!(
        sheet_open,
        "Dropdown on mobile should open ContextMenuMobile with Context Menu Drag Handle"
    );

    let high_opt = ElementHandle::find_by_accessible_label(&main_window, "High")
        .next()
        .unwrap();
    click_element(&high_opt).await;

    let closed = wait_until_timeout(Duration::from_secs(2), || {
        ElementHandle::find_by_accessible_label(&main_window, "Context Menu Drag Handle").count()
            == 0
    })
    .await;
    assert!(closed);
}

#[tracing::instrument(level = "debug", skip_all)]
async fn do_mobile_content_page_scrollable_entity_header(
    main_window: MainWindow,
    _state_manager: StateManager,
) {
    let album = slint_app::AlbumModel {
        id: "alb_hdr_1".into(),
        title: "Midnight Album Header".into(),
        ..Default::default()
    };
    let songs: Vec<SongModel> = (0..15)
        .map(|i| {
            SongModel::from(create_test_song(
                &format!("hdr_s_{i}"),
                &format!("Header Song {i}"),
                "Midnight Album Header",
                "Artist",
            ))
        })
        .collect();
    main_window
        .global::<slint_app::AlbumsPageProps>()
        .set_selected_album(album);
    main_window
        .global::<AppCallbacks>()
        .invoke_active_page_changed(Pages::AlbumContent);
    tokio::time::sleep(Duration::from_millis(50)).await;
    main_window
        .global::<slint_app::AlbumContentPageProps>()
        .set_songs(ModelRc::new(VecModel::from(songs)));

    let loaded = wait_until_timeout(Duration::from_secs(2), || {
        ElementHandle::find_by_accessible_label(&main_window, "Midnight Album Header").count() > 0
    })
    .await;
    assert!(loaded);

    let header_title =
        ElementHandle::find_by_accessible_label(&main_window, "Midnight Album Header")
            .next()
            .unwrap();
    let play_all = ElementHandle::find_by_accessible_label(&main_window, "Play All")
        .next()
        .unwrap();
    assert!(header_title.is_valid());
    assert!(play_all.is_valid());
}

#[tracing::instrument(level = "debug", skip_all)]
async fn do_mobile_topbar_context_menu_visibility(
    main_window: MainWindow,
    _state_manager: StateManager,
    page: Pages,
    expected_count: usize,
) {
    main_window
        .global::<AppCallbacks>()
        .invoke_active_page_changed(page);

    let matched = wait_until_timeout(Duration::from_secs(2), || {
        ElementHandle::find_by_accessible_label(&main_window, "More options").count()
            == expected_count
    })
    .await;
    assert!(
        matched,
        "Expected {expected_count} 'More options' button(s) on page {page:?}"
    );
}

parameterized_test!(
    do_mobile_topbar_context_menu_visibility,
    (test_mobile_topbar_ctx_hidden_albums, Pages::Albums, 0),
    (test_mobile_topbar_ctx_hidden_artists, Pages::Artists, 0),
    (test_mobile_topbar_ctx_hidden_genres, Pages::Genres, 0),
    (test_mobile_topbar_ctx_visible_all_songs, Pages::AllSongs, 1),
    (
        test_mobile_topbar_ctx_visible_playlists,
        Pages::Playlists,
        1
    ),
);

#[tracing::instrument(level = "debug", skip_all)]
async fn do_mobile_oauth_modal_input_bounds(main_window: MainWindow, _state_manager: StateManager) {
    let long_url = format!(
        "https://example.com/oauth/authorize?code={}",
        "a".repeat(250)
    );
    let long_code = "oauth_redirect_code_".to_string() + &"b".repeat(250);

    let oauth = main_window.global::<OAuthState>();
    oauth.set_modal_title("Login".into());
    oauth.set_oauth_url(long_url.into());
    oauth.set_oauth_code(long_code.into());
    oauth.set_show_oauth_modal(true);

    let opened = wait_until_timeout(Duration::from_secs(2), || {
        ElementHandle::find_by_accessible_label(&main_window, "Authorization code input").count()
            > 0
    })
    .await;
    assert!(opened);

    let win_width = main_window.window().size().width as f32;
    let code_input =
        ElementHandle::find_by_accessible_label(&main_window, "Authorization code input")
            .next()
            .unwrap();
    let right = code_input.absolute_position().x + code_input.size().width;
    assert!(
        right <= win_width,
        "OAuth input must not overflow mobile viewport (right={right}, win_width={win_width})"
    );
}

#[tracing::instrument(level = "debug", skip_all)]
async fn do_mobile_sort_indicator(main_window: MainWindow, _state_manager: StateManager) {
    main_window
        .global::<AppCallbacks>()
        .invoke_active_page_changed(Pages::AllSongs);

    let ready = wait_until_timeout(Duration::from_secs(2), || {
        ElementHandle::find_by_accessible_label(&main_window, "More options").count() > 0
    })
    .await;
    assert!(ready);

    let more_btn = ElementHandle::find_by_accessible_label(&main_window, "More options")
        .next()
        .unwrap();
    click_element(&more_btn).await;

    let sort_ready = wait_until_timeout(Duration::from_secs(2), || {
        ElementHandle::find_by_accessible_label(&main_window, "Sort").count() > 0
    })
    .await;
    assert!(sort_ready);
    tokio::time::sleep(Duration::from_millis(300)).await;

    let sort_btn = ElementHandle::find_by_accessible_label(&main_window, "Sort")
        .next()
        .unwrap();
    click_element(&sort_btn).await;

    let sub_ready = wait_until_timeout(Duration::from_secs(2), || {
        ElementHandle::find_by_accessible_label(&main_window, "Title").count() > 0
    })
    .await;
    assert!(sub_ready);
    tokio::time::sleep(Duration::from_millis(300)).await;

    let title_item = ElementHandle::find_by_accessible_label(&main_window, "Title")
        .next()
        .unwrap();
    assert_eq!(title_item.accessible_value().as_deref(), Some("asc"));

    let date_item = ElementHandle::find_by_accessible_label(&main_window, "Date")
        .next()
        .unwrap();
    assert_eq!(date_item.accessible_value().as_deref(), Some(""));

    click_element(&title_item).await;
    let closed = wait_until_timeout(Duration::from_secs(2), || {
        ElementHandle::find_by_accessible_label(&main_window, "Context Menu Drag Handle").count()
            == 0
    })
    .await;
    assert!(closed);
}

#[tracing::instrument(level = "debug", skip_all)]
async fn do_mobile_oauth_modal_submitting_shows_spinner(
    main_window: MainWindow,
    _state_manager: StateManager,
) {
    let oauth = main_window.global::<OAuthState>();
    oauth.set_modal_title("Login".into());
    oauth.set_oauth_url("https://example.com/oauth".into());
    oauth.set_device_code("".into());
    oauth.set_has_extra_content(false);
    oauth.set_is_submitting(false);
    oauth.set_show_oauth_modal(true);

    let opened = wait_until_timeout(Duration::from_secs(2), || {
        ElementHandle::find_by_accessible_label(&main_window, "Submit").count() == 1
    })
    .await;
    assert!(opened);
    assert_eq!(
        ElementHandle::find_by_accessible_label(&main_window, "Submitting").count(),
        0
    );

    oauth.set_is_submitting(true);

    let spinning = wait_until_timeout(Duration::from_secs(2), || {
        ElementHandle::find_by_accessible_label(&main_window, "Submitting").count() == 1
    })
    .await;
    assert!(spinning);
    assert_eq!(
        ElementHandle::find_by_accessible_label(&main_window, "Submit").count(),
        0
    );

    oauth.set_is_submitting(false);
    oauth.set_show_oauth_modal(false);
}

#[tracing::instrument(level = "debug", skip_all)]
async fn do_mobile_lyrics_consistent_line_margin_across_multiline_text(
    main_window: MainWindow,
    _state_manager: StateManager,
) {
    let wrapped_first = "This is a very long mobile lyric line that wraps across multiple visual text lines inside the mobile lyrics view ".repeat(4);
    let wrapped_second = "Another very long mobile lyric line that also wraps across multiple visual text lines below the previous line ".repeat(4);
    let texts = [
        "Mobile short A",
        "Mobile short B",
        wrapped_first.as_str(),
        wrapped_second.as_str(),
        "Mobile short C",
    ];
    let lines: Vec<LyricLineModel> = texts
        .iter()
        .enumerate()
        .map(|(index, text)| LyricLineModel {
            text: (*text).into(),
            time_ms: index as i32 * 1000,
        })
        .collect();
    let props = main_window.global::<QueuePageProps>();
    props.set_show_queue(true);
    props.set_active_tab(2);
    tokio::time::sleep(Duration::from_millis(50)).await;
    props.set_lyrics_lines(ModelRc::new(VecModel::from(lines)));
    props.set_is_synced(true);
    props.set_has_lyrics(true);
    props.set_lyrics_loading(false);
    props.set_active_lyric_index(-1);

    let loaded = wait_until_timeout(Duration::from_secs(2), || {
        ElementHandle::find_by_accessible_label(&main_window, "Mobile short C").count() == 1
    })
    .await;
    let rects: Vec<(f32, f32)> = texts
        .iter()
        .map(|text| {
            let handles: Vec<ElementHandle> =
                ElementHandle::find_by_accessible_label(&main_window, text).collect();
            assert_eq!(handles.len(), 1);
            (handles[0].absolute_position().y, handles[0].size().height)
        })
        .collect();
    let gaps: Vec<f32> = rects
        .windows(2)
        .map(|pair| pair[1].0 - (pair[0].0 + pair[0].1))
        .collect();

    assert!(loaded);
    assert!(rects[2].1 > rects[0].1 * 1.5);
    assert!(rects[3].1 > rects[0].1 * 1.5);
    assert!(gaps.iter().all(|gap| *gap >= 16.0));
    assert!((gaps[0] - gaps[1]).abs() <= 1.0);
    assert!((gaps[1] - gaps[2]).abs() <= 1.0);
    assert!((gaps[2] - gaps[3]).abs() <= 1.0);
}

#[tracing::instrument(level = "debug", skip_all)]
async fn do_mobile_playlist_long_press_context_menu(
    main_window: MainWindow,
    state_manager: StateManager,
) {
    let db = state_manager.get_database();
    let song = create_test_song("pl_ctx_s1", "Playlist Context Song", "Alb", "Art");
    db.insert_songs(vec![song.clone()]).await.unwrap();
    let playlist = Playlist {
        playlist_id: Some("pl_ctx_1".to_string()),
        playlist_name: "Long Press Playlist".to_string(),
        ..Default::default()
    };
    let pid = db.create_playlist(playlist).await.unwrap();
    db.add_to_playlist(&pid, &[song]).await.unwrap();

    main_window
        .global::<AppCallbacks>()
        .invoke_active_page_changed(Pages::Playlists);

    let loaded = wait_until_timeout(Duration::from_secs(3), || {
        ElementHandle::find_by_accessible_label(&main_window, "Long Press Playlist").count() > 0
    })
    .await;
    assert!(loaded);

    let card = ElementHandle::find_by_accessible_label(&main_window, "Long Press Playlist")
        .next()
        .unwrap();
    let pos = card.absolute_position();
    let size = card.size();
    let center = slint::LogicalPosition::new(pos.x + size.width / 2.0, pos.y + size.height / 2.0);
    let window = main_window.window();
    window.dispatch_event(slint::platform::WindowEvent::PointerPressed {
        position: center,
        button: slint::platform::PointerEventButton::Left,
    });
    tokio::time::sleep(Duration::from_millis(500)).await;
    window.dispatch_event(slint::platform::WindowEvent::PointerReleased {
        position: center,
        button: slint::platform::PointerEventButton::Left,
    });

    let menu_opened = wait_until_timeout(Duration::from_secs(2), || {
        ElementHandle::find_by_accessible_label(&main_window, "Delete Playlist").count() > 0
    })
    .await;
    assert!(menu_opened);
    assert_eq!(
        main_window.global::<AppProps>().get_active_page(),
        Pages::Playlists
    );
}

#[tracing::instrument(level = "debug", skip_all)]
async fn do_mobile_extension_details_modal_floating_and_pill_buttons(
    main_window: MainWindow,
    _state_manager: StateManager,
) {
    let item = slint_app::ExtensionItem {
        package_name: "app.test.floating".into(),
        name: "Floating Extension".into(),
        version: "1.0.0".into(),
        author: "Moosync".into(),
        description: "Floating modal layout check".into(),
        ..Default::default()
    };
    main_window.global::<ExtensionDetailsState>().set_item(item);
    main_window
        .global::<ExtensionDetailsState>()
        .set_show_install_prompt(true);
    main_window
        .global::<ExtensionDetailsState>()
        .set_show_modal(true);

    let opened = wait_until(|| {
        ElementHandle::find_by_accessible_label(&main_window, "Reject Extension Installation")
            .count()
            > 0
            && ElementHandle::find_by_accessible_label(
                &main_window,
                "Approve Extension Installation",
            )
            .count()
                > 0
    })
    .await;
    assert!(opened);

    let win_size = main_window.window().size();
    let scale = main_window.window().scale_factor();
    let win_logical_w = win_size.width as f32 / scale;
    let win_logical_h = win_size.height as f32 / scale;

    let reject_btn =
        ElementHandle::find_by_accessible_label(&main_window, "Reject Extension Installation")
            .next()
            .unwrap();
    let approve_btn =
        ElementHandle::find_by_accessible_label(&main_window, "Approve Extension Installation")
            .next()
            .unwrap();
    let reject_size = reject_btn.size();
    let approve_size = approve_btn.size();
    let approve_pos = approve_btn.absolute_position();

    assert!(approve_size.width > reject_size.width);
    assert!(approve_size.width < win_logical_w * 0.7);
    assert!(approve_pos.y > 0.0 && approve_pos.y + approve_size.height < win_logical_h);
    assert!(approve_pos.x + approve_size.width < win_logical_w);
}

#[tracing::instrument(level = "debug", skip_all)]
async fn do_mobile_queue_fast_swipe_right_removes_without_scroll(
    main_window: MainWindow,
    state_manager: StateManager,
) {
    let songs: Vec<_> = (0..20)
        .map(|i| {
            create_test_song(
                &format!("sr_{i}"),
                &format!("Swipe Right {i}"),
                "Alb",
                "Art",
            )
        })
        .collect();
    let song_models: Vec<SongModel> = songs.iter().cloned().map(SongModel::from).collect();
    let ph = state_manager.get_player_handler();
    ph.add_to_queue(songs).await;
    main_window
        .global::<QueuePageProps>()
        .set_queue(ModelRc::new(VecModel::from(song_models)));
    main_window.global::<QueuePageProps>().set_active_tab(1);
    main_window.global::<QueuePageProps>().set_show_queue(true);
    let ready = wait_until(|| {
        ElementHandle::find_by_accessible_label(&main_window, "Swipe Right 0").count() == 1
            && ElementHandle::find_by_accessible_label(&main_window, "Swipe Right 2").count() == 1
    })
    .await;
    assert!(ready);
    tokio::time::sleep(Duration::from_millis(350)).await;
    let row0 = ElementHandle::find_by_accessible_label(&main_window, "Swipe Right 0")
        .next()
        .unwrap();
    let row2 = ElementHandle::find_by_accessible_label(&main_window, "Swipe Right 2")
        .next()
        .unwrap();
    let pos = row0.absolute_position();
    let size = row0.size();
    let init_row2_y = row2.absolute_position().y;
    let start_x = pos.x + 80.0;
    let start_y = pos.y + size.height / 2.0;
    let window = main_window.window();

    window.dispatch_event(slint::platform::WindowEvent::PointerPressed {
        position: slint::LogicalPosition::new(start_x, start_y),
        button: slint::platform::PointerEventButton::Left,
    });
    for step in 1..=6 {
        let t = step as f32 / 6.0;
        window.dispatch_event(slint::platform::WindowEvent::PointerMoved {
            position: slint::LogicalPosition::new(start_x + 180.0 * t, start_y + 16.0 * t),
        });
    }
    let mid_drag_x: f32 = ElementHandle::find_by_accessible_label(&main_window, "Swipe Right 0")
        .next()
        .and_then(|h| h.accessible_value())
        .and_then(|v| v.parse().ok())
        .unwrap_or(0.0);
    window.dispatch_event(slint::platform::WindowEvent::PointerReleased {
        position: slint::LogicalPosition::new(start_x + 180.0, start_y + 16.0),
        button: slint::platform::PointerEventButton::Left,
    });
    let removed = wait_until_timeout(Duration::from_secs(3), || {
        main_window
            .global::<QueuePageProps>()
            .get_queue()
            .row_count()
            == 19
            && ElementHandle::find_by_accessible_label(&main_window, "Swipe Right 0").count() == 0
    })
    .await;

    assert!(
        mid_drag_x > 100.0,
        "expected mid_drag_x > 100.0, got {mid_drag_x}"
    );
    assert!(removed);
    assert_eq!(
        ElementHandle::find_by_accessible_label(&main_window, "Swipe Right 0").count(),
        0
    );
    assert_eq!(
        main_window
            .global::<QueuePageProps>()
            .get_queue()
            .row_data(0)
            .map(|s| s.title.to_string()),
        Some("Swipe Right 1".to_string())
    );
    assert_eq!(ph.player_data.get_queue().len(), 19);
    let after_row2_y = ElementHandle::find_by_accessible_label(&main_window, "Swipe Right 2")
        .next()
        .map(|h| h.absolute_position().y)
        .expect("Swipe Right 2 must stay visible without vertical scroll");
    assert!(
        (after_row2_y - init_row2_y).abs() < 80.0,
        "queue list unexpectedly scrolled (init_row2_y={init_row2_y}, after_row2_y={after_row2_y})"
    );
}

#[tracing::instrument(level = "debug", skip_all)]
async fn do_mobile_queue_fast_swipe_left_removes_across_children(
    main_window: MainWindow,
    state_manager: StateManager,
) {
    let songs: Vec<_> = (0..20)
        .map(|i| create_test_song(&format!("sl_{i}"), &format!("Swipe Left {i}"), "Alb", "Art"))
        .collect();
    let song_models: Vec<SongModel> = songs.iter().cloned().map(SongModel::from).collect();
    let ph = state_manager.get_player_handler();
    ph.add_to_queue(songs).await;
    main_window
        .global::<QueuePageProps>()
        .set_queue(ModelRc::new(VecModel::from(song_models)));
    main_window.global::<QueuePageProps>().set_active_tab(1);
    main_window.global::<QueuePageProps>().set_show_queue(true);
    let ready = wait_until(|| {
        ElementHandle::find_by_accessible_label(&main_window, "Swipe Left 0").count() == 1
    })
    .await;
    assert!(ready);
    tokio::time::sleep(Duration::from_millis(350)).await;
    let row0 = ElementHandle::find_by_accessible_label(&main_window, "Swipe Left 0")
        .next()
        .unwrap();
    let pos = row0.absolute_position();
    let size = row0.size();
    let start_x = pos.x + size.width - 24.0;
    let start_y = pos.y + size.height / 2.0;
    let window = main_window.window();

    window.dispatch_event(slint::platform::WindowEvent::PointerPressed {
        position: slint::LogicalPosition::new(start_x, start_y),
        button: slint::platform::PointerEventButton::Left,
    });
    for step in 1..=6 {
        let t = step as f32 / 6.0;
        window.dispatch_event(slint::platform::WindowEvent::PointerMoved {
            position: slint::LogicalPosition::new(start_x - 200.0 * t, start_y + 16.0 * t),
        });
    }
    let mid_drag_x: f32 = ElementHandle::find_by_accessible_label(&main_window, "Swipe Left 0")
        .next()
        .and_then(|h| h.accessible_value())
        .and_then(|v| v.parse().ok())
        .unwrap_or(0.0);
    window.dispatch_event(slint::platform::WindowEvent::PointerReleased {
        position: slint::LogicalPosition::new(start_x - 200.0, start_y + 16.0),
        button: slint::platform::PointerEventButton::Left,
    });
    let removed = wait_until_timeout(Duration::from_secs(3), || {
        main_window
            .global::<QueuePageProps>()
            .get_queue()
            .row_count()
            == 19
            && ElementHandle::find_by_accessible_label(&main_window, "Swipe Left 0").count() == 0
    })
    .await;

    assert!(
        mid_drag_x < -100.0,
        "expected mid_drag_x < -100.0, got {mid_drag_x}"
    );
    assert!(removed);
    assert_eq!(
        ElementHandle::find_by_accessible_label(&main_window, "Swipe Left 0").count(),
        0
    );
    assert_eq!(
        main_window
            .global::<QueuePageProps>()
            .get_queue()
            .row_count(),
        19
    );
    assert_eq!(ph.player_data.get_queue().len(), 19);
}

#[tracing::instrument(level = "debug", skip_all)]
async fn do_mobile_queue_swipe_below_threshold_snaps_back(
    main_window: MainWindow,
    state_manager: StateManager,
) {
    let songs: Vec<_> = (0..20)
        .map(|i| create_test_song(&format!("sb_{i}"), &format!("Snap Song {i}"), "Alb", "Art"))
        .collect();
    let song_models: Vec<SongModel> = songs.iter().cloned().map(SongModel::from).collect();
    let ph = state_manager.get_player_handler();
    ph.add_to_queue(songs).await;
    main_window
        .global::<QueuePageProps>()
        .set_queue(ModelRc::new(VecModel::from(song_models)));
    main_window.global::<QueuePageProps>().set_active_tab(1);
    main_window.global::<QueuePageProps>().set_show_queue(true);
    let ready = wait_until(|| {
        ElementHandle::find_by_accessible_label(&main_window, "Snap Song 0").count() == 1
    })
    .await;
    assert!(ready);
    tokio::time::sleep(Duration::from_millis(350)).await;
    let row0 = ElementHandle::find_by_accessible_label(&main_window, "Snap Song 0")
        .next()
        .unwrap();
    let pos = row0.absolute_position();
    let size = row0.size();
    let center_x = pos.x + size.width / 2.0;
    let center_y = pos.y + size.height / 2.0;
    let window = main_window.window();

    window.dispatch_event(slint::platform::WindowEvent::PointerPressed {
        position: slint::LogicalPosition::new(center_x, center_y),
        button: slint::platform::PointerEventButton::Left,
    });
    for step in 1..=4 {
        let t = step as f32 / 4.0;
        window.dispatch_event(slint::platform::WindowEvent::PointerMoved {
            position: slint::LogicalPosition::new(center_x + 48.0 * t, center_y),
        });
    }
    window.dispatch_event(slint::platform::WindowEvent::PointerReleased {
        position: slint::LogicalPosition::new(center_x + 48.0, center_y),
        button: slint::platform::PointerEventButton::Left,
    });
    tokio::time::sleep(Duration::from_millis(250)).await;
    window.dispatch_event(slint::platform::WindowEvent::PointerPressed {
        position: slint::LogicalPosition::new(center_x, center_y),
        button: slint::platform::PointerEventButton::Left,
    });
    for step in 1..=4 {
        let t = step as f32 / 4.0;
        window.dispatch_event(slint::platform::WindowEvent::PointerMoved {
            position: slint::LogicalPosition::new(center_x - 48.0 * t, center_y),
        });
    }
    window.dispatch_event(slint::platform::WindowEvent::PointerReleased {
        position: slint::LogicalPosition::new(center_x - 48.0, center_y),
        button: slint::platform::PointerEventButton::Left,
    });
    let snapped_back = wait_until_timeout(Duration::from_secs(2), || {
        ElementHandle::find_by_accessible_label(&main_window, "Snap Song 0")
            .next()
            .and_then(|h| h.accessible_value())
            .and_then(|v| v.parse::<f32>().ok())
            .is_some_and(|x| x.abs() < 1.0)
    })
    .await;

    assert!(snapped_back);
    assert_eq!(
        ElementHandle::find_by_accessible_label(&main_window, "Snap Song 0").count(),
        1
    );
    assert_eq!(
        main_window
            .global::<QueuePageProps>()
            .get_queue()
            .row_count(),
        20
    );
    assert_eq!(ph.player_data.get_queue().len(), 20);
}

#[tracing::instrument(level = "debug", skip_all)]
async fn do_mobile_queue_slanted_vertical_drag_does_not_swipe(
    main_window: MainWindow,
    state_manager: StateManager,
) {
    let songs: Vec<_> = (0..20)
        .map(|i| create_test_song(&format!("sv_{i}"), &format!("Slant Song {i}"), "Alb", "Art"))
        .collect();
    let song_models: Vec<SongModel> = songs.iter().cloned().map(SongModel::from).collect();
    let ph = state_manager.get_player_handler();
    ph.add_to_queue(songs).await;
    main_window
        .global::<QueuePageProps>()
        .set_queue(ModelRc::new(VecModel::from(song_models)));
    main_window.global::<QueuePageProps>().set_active_tab(1);
    main_window.global::<QueuePageProps>().set_show_queue(true);
    let ready = wait_until(|| {
        ElementHandle::find_by_accessible_label(&main_window, "Slant Song 1").count() == 1
    })
    .await;
    assert!(ready);
    tokio::time::sleep(Duration::from_millis(350)).await;
    let row1 = ElementHandle::find_by_accessible_label(&main_window, "Slant Song 1")
        .next()
        .unwrap();
    let pos = row1.absolute_position();
    let size = row1.size();
    let start_x = pos.x + size.width / 2.0;
    let start_y = pos.y + size.height / 2.0;
    let window = main_window.window();

    window.dispatch_event(slint::platform::WindowEvent::PointerPressed {
        position: slint::LogicalPosition::new(start_x, start_y),
        button: slint::platform::PointerEventButton::Left,
    });
    for step in 1..=4 {
        let t = step as f32 / 4.0;
        window.dispatch_event(slint::platform::WindowEvent::PointerMoved {
            position: slint::LogicalPosition::new(start_x + 14.0 * t, start_y - 36.0 * t),
        });
    }
    let mid_drag_x: f32 = ElementHandle::find_by_accessible_label(&main_window, "Slant Song 1")
        .next()
        .and_then(|h| h.accessible_value())
        .and_then(|v| v.parse().ok())
        .unwrap_or(999.0);
    window.dispatch_event(slint::platform::WindowEvent::PointerReleased {
        position: slint::LogicalPosition::new(start_x + 14.0, start_y - 36.0),
        button: slint::platform::PointerEventButton::Left,
    });
    tokio::time::sleep(Duration::from_millis(250)).await;

    assert!(
        mid_drag_x.abs() < 1.0,
        "expected mid_drag_x ~ 0.0, got {mid_drag_x}"
    );
    assert_eq!(
        ElementHandle::find_by_accessible_label(&main_window, "Slant Song 1").count(),
        1
    );
    assert_eq!(
        main_window
            .global::<QueuePageProps>()
            .get_queue()
            .row_count(),
        20
    );
    assert_eq!(ph.player_data.get_queue().len(), 20);
}

#[tracing::instrument(level = "debug", skip_all)]
async fn do_mobile_queue_vertical_drag_scrolls_without_swipe(
    main_window: MainWindow,
    state_manager: StateManager,
) {
    let songs: Vec<_> = (0..20)
        .map(|i| {
            create_test_song(
                &format!("vd_{i}"),
                &format!("Scroll Song {i}"),
                "Alb",
                "Art",
            )
        })
        .collect();
    let song_models: Vec<SongModel> = songs.iter().cloned().map(SongModel::from).collect();
    let ph = state_manager.get_player_handler();
    ph.add_to_queue(songs).await;
    main_window
        .global::<QueuePageProps>()
        .set_queue(ModelRc::new(VecModel::from(song_models)));
    main_window.global::<QueuePageProps>().set_active_tab(1);
    main_window.global::<QueuePageProps>().set_show_queue(true);
    let ready = wait_until(|| {
        ElementHandle::find_by_accessible_label(&main_window, "Scroll Song 3").count() == 1
    })
    .await;
    assert!(ready);
    tokio::time::sleep(Duration::from_millis(350)).await;
    let row3 = ElementHandle::find_by_accessible_label(&main_window, "Scroll Song 3")
        .next()
        .unwrap();
    let pos = row3.absolute_position();
    let size = row3.size();
    let initial_y = pos.y;
    let start_x = pos.x + 200.0;
    let start_y = pos.y + size.height / 2.0;
    let window = main_window.window();

    window.dispatch_event(slint::platform::WindowEvent::PointerPressed {
        position: slint::LogicalPosition::new(start_x, start_y),
        button: slint::platform::PointerEventButton::Left,
    });
    tokio::time::sleep(Duration::from_millis(130)).await;
    for step in 1..=6 {
        let t = step as f32 / 6.0;
        window.dispatch_event(slint::platform::WindowEvent::PointerMoved {
            position: slint::LogicalPosition::new(start_x + 12.0 * t, start_y - 160.0 * t),
        });
    }
    let mid_drag_x: f32 = ElementHandle::find_by_accessible_label(&main_window, "Scroll Song 3")
        .next()
        .and_then(|h| h.accessible_value())
        .and_then(|v| v.parse().ok())
        .unwrap_or(0.0);
    window.dispatch_event(slint::platform::WindowEvent::PointerReleased {
        position: slint::LogicalPosition::new(start_x + 12.0, start_y - 160.0),
        button: slint::platform::PointerEventButton::Left,
    });
    let scrolled = wait_until_timeout(Duration::from_secs(2), || {
        let row3_moved = ElementHandle::find_by_accessible_label(&main_window, "Scroll Song 3")
            .next()
            .is_none_or(|h| h.absolute_position().y < initial_y - 40.0);
        let row14_visible =
            ElementHandle::find_by_accessible_label(&main_window, "Scroll Song 14").count() > 0;
        row3_moved || row14_visible
    })
    .await;

    assert!(
        mid_drag_x.abs() < 1.0,
        "expected mid_drag_x ~ 0.0, got {mid_drag_x}"
    );
    assert!(scrolled, "expected list to scroll vertically upward");
    assert_eq!(
        main_window
            .global::<QueuePageProps>()
            .get_queue()
            .row_count(),
        20
    );
    assert_eq!(ph.player_data.get_queue().len(), 20);
}

#[tracing::instrument(level = "debug", skip_all)]
async fn do_mobile_queue_tap_plays_and_more_options_opens_menu(
    main_window: MainWindow,
    state_manager: StateManager,
) {
    let songs: Vec<_> = (0..3)
        .map(|i| create_test_song(&format!("tap_{i}"), &format!("Tap Song {i}"), "Alb", "Art"))
        .collect();
    let song_models: Vec<SongModel> = songs.iter().cloned().map(SongModel::from).collect();
    let ph = state_manager.get_player_handler();
    ph.add_to_queue(songs).await;
    main_window
        .global::<QueuePageProps>()
        .set_queue(ModelRc::new(VecModel::from(song_models)));
    main_window.global::<QueuePageProps>().set_active_tab(1);
    main_window.global::<QueuePageProps>().set_show_queue(true);
    let ready = wait_until(|| {
        ElementHandle::find_by_accessible_label(&main_window, "Tap Song 1").count() == 1
            && ElementHandle::find_by_accessible_label(&main_window, "More options").count() >= 1
    })
    .await;
    assert!(ready);
    tokio::time::sleep(Duration::from_millis(350)).await;

    let tap_row = ElementHandle::find_by_accessible_label(&main_window, "Tap Song 1")
        .next()
        .unwrap();
    let tap_row_pos = tap_row.absolute_position();
    let tap_row_size = tap_row.size();
    click_element(&tap_row).await;
    let played = wait_until(|| main_window.global::<QueuePageProps>().get_active_idx() == 1).await;
    assert!(played);
    let more_btn = ElementHandle::find_by_accessible_label(&main_window, "More options")
        .find(|h| {
            let p = h.absolute_position();
            p.y >= tap_row_pos.y && p.y <= tap_row_pos.y + tap_row_size.height
        })
        .unwrap();
    click_element(&more_btn).await;
    let menu_opened = wait_until_timeout(Duration::from_secs(2), || {
        ElementHandle::find_by_accessible_label(&main_window, "Context Menu Drag Handle").count()
            == 1
    })
    .await;
    let window = main_window.window();
    window.dispatch_event(slint::platform::WindowEvent::PointerPressed {
        position: slint::LogicalPosition::new(10.0, 10.0),
        button: slint::platform::PointerEventButton::Left,
    });
    window.dispatch_event(slint::platform::WindowEvent::PointerReleased {
        position: slint::LogicalPosition::new(10.0, 10.0),
        button: slint::platform::PointerEventButton::Left,
    });
    let menu_closed = wait_until_timeout(Duration::from_secs(2), || {
        ElementHandle::find_by_accessible_label(&main_window, "Context Menu Drag Handle").count()
            == 0
    })
    .await;

    assert!(menu_opened);
    assert!(menu_closed);
    assert_eq!(main_window.global::<QueuePageProps>().get_active_idx(), 1);
    assert_eq!(ph.player_data.get_queue().len(), 3);
}

#[tracing::instrument(level = "debug", skip_all)]
async fn do_mobile_extension_details_modal_scrolls_long_permissions(
    main_window: MainWindow,
    _state_manager: StateManager,
) {
    let binaries = vec![
        slint_app::ExtensionBinaryPermission {
            name: "/bin/soloist".into(),
            hashes: "".into(),
            justification: "Spotify Soloist playback daemon".into(),
        },
        slint_app::ExtensionBinaryPermission {
            name: "/bin/aaudio_sink".into(),
            hashes: "".into(),
            justification: "AAudio shared-memory audio sink".into(),
        },
    ];
    let network = vec![slint_app::ExtensionHostPermission {
        host: "*".into(),
        justification: "".into(),
    }];
    let filesystem = vec![
        slint_app::ExtensionPathPermission {
            source: "".into(),
            target: "/ext".into(),
            justification: "".into(),
        },
        slint_app::ExtensionPathPermission {
            source: "/bin".into(),
            target: "/cache/bin".into(),
            justification: "".into(),
        },
        slint_app::ExtensionPathPermission {
            source: "/glibc".into(),
            target: "/cache/glibc".into(),
            justification: "".into(),
        },
        slint_app::ExtensionPathPermission {
            source: "/soloist_data".into(),
            target: "/cache/soloist_data".into(),
            justification: "".into(),
        },
    ];
    let scopes = vec![
        slint_app::ExtensionScopePermission {
            scope: slint_app::ProviderScope::Accounts,
            justification: "".into(),
        },
        slint_app::ExtensionScopePermission {
            scope: slint_app::ProviderScope::Search,
            justification: "".into(),
        },
        slint_app::ExtensionScopePermission {
            scope: slint_app::ProviderScope::PlaylistSongs,
            justification: "".into(),
        },
        slint_app::ExtensionScopePermission {
            scope: slint_app::ProviderScope::Playlists,
            justification: "".into(),
        },
        slint_app::ExtensionScopePermission {
            scope: slint_app::ProviderScope::ArtistSongs,
            justification: "".into(),
        },
        slint_app::ExtensionScopePermission {
            scope: slint_app::ProviderScope::AlbumSongs,
            justification: "".into(),
        },
        slint_app::ExtensionScopePermission {
            scope: slint_app::ProviderScope::Recommendations,
            justification: "".into(),
        },
        slint_app::ExtensionScopePermission {
            scope: slint_app::ProviderScope::PlaybackDetails,
            justification: "".into(),
        },
        slint_app::ExtensionScopePermission {
            scope: slint_app::ProviderScope::PlayerUiEvents,
            justification: "".into(),
        },
        slint_app::ExtensionScopePermission {
            scope: slint_app::ProviderScope::PlayerDataEvents,
            justification: "".into(),
        },
        slint_app::ExtensionScopePermission {
            scope: slint_app::ProviderScope::Analytics,
            justification: "".into(),
        },
    ];
    let item = slint_app::ExtensionItem {
        package_name: "app.moosync.spotify".into(),
        name: "Spotify".into(),
        version: "0.0.3".into(),
        binaries_permissions: ModelRc::new(VecModel::from(binaries)),
        network_permissions: ModelRc::new(VecModel::from(network)),
        filesystem_permissions: ModelRc::new(VecModel::from(filesystem)),
        scopes: ModelRc::new(VecModel::from(scopes)),
        ..Default::default()
    };
    main_window
        .window()
        .set_size(slint::LogicalSize::new(400.0, 760.0));
    main_window.global::<ExtensionDetailsState>().set_item(item);
    main_window
        .global::<ExtensionDetailsState>()
        .set_show_install_prompt(true);
    main_window
        .global::<ExtensionDetailsState>()
        .set_show_modal(true);

    let opened = wait_until(|| {
        ElementHandle::find_by_accessible_label(&main_window, "Back").count() > 0
            && ElementHandle::find_by_accessible_label(
                &main_window,
                "Approve Extension Installation",
            )
            .count()
                > 0
            && ElementHandle::find_by_accessible_label(
                &main_window,
                "SECURITY WARNING: NATIVE BINARIES",
            )
            .count()
                > 0
            && ElementHandle::find_by_accessible_label(&main_window, "Network Permissions").count()
                > 0
    })
    .await;
    assert!(opened);

    let win_size = main_window.window().size();
    let scale = main_window.window().scale_factor();
    let win_logical_w = win_size.width as f32 / scale;

    let back_btn = ElementHandle::find_by_accessible_label(&main_window, "Back")
        .next()
        .unwrap();
    let approve_btn =
        ElementHandle::find_by_accessible_label(&main_window, "Approve Extension Installation")
            .next()
            .unwrap();
    let warning_el =
        ElementHandle::find_by_accessible_label(&main_window, "SECURITY WARNING: NATIVE BINARIES")
            .next()
            .unwrap();
    let net_el = ElementHandle::find_by_accessible_label(&main_window, "Network Permissions")
        .next()
        .unwrap();

    let back_pos = back_btn.absolute_position();
    let back_size = back_btn.size();
    assert!(
        back_pos.x > win_logical_w * 0.6,
        "expected close button near right edge, got x={} (win_w={})",
        back_pos.x,
        win_logical_w
    );

    let warning_y = warning_el.absolute_position().y;
    let header_bottom = back_pos.y + back_size.height;
    assert!(
        warning_y > header_bottom,
        "expected scroll content top below header ({header_bottom}), got warning_y={warning_y}"
    );

    let initial_net_y = net_el.absolute_position().y;
    let start_x = win_logical_w * 0.5;
    let start_y = approve_btn.absolute_position().y - 80.0;
    let window = main_window.window();
    window.dispatch_event(slint::platform::WindowEvent::PointerPressed {
        position: slint::LogicalPosition::new(start_x, start_y),
        button: slint::platform::PointerEventButton::Left,
    });
    for step in 1..=8 {
        let t = step as f32 / 8.0;
        window.dispatch_event(slint::platform::WindowEvent::PointerMoved {
            position: slint::LogicalPosition::new(start_x, start_y - 180.0 * t),
        });
    }
    window.dispatch_event(slint::platform::WindowEvent::PointerReleased {
        position: slint::LogicalPosition::new(start_x, start_y - 180.0),
        button: slint::platform::PointerEventButton::Left,
    });

    let scrolled = wait_until(|| {
        let after_y = ElementHandle::find_by_accessible_label(&main_window, "Network Permissions")
            .next()
            .unwrap()
            .absolute_position()
            .y;
        after_y < initial_net_y - 30.0
    })
    .await;
    assert!(
        scrolled,
        "expected modal permissions ScrollView to scroll upward"
    );
}

#[tracing::instrument(level = "debug", skip_all)]
async fn do_mobile_now_playing_playback_source_subtitle(
    main_window: MainWindow,
    state_manager: StateManager,
) {
    let mut song = create_test_song("ps_mobile_1", "Mobile Source Track", "Album", "Artist");
    song.song.as_mut().unwrap().extension = Some("app.moosync.test.mobile".to_string());
    let player_handler = state_manager.get_player_handler();
    player_handler.play_now(vec![song]).await;
    main_window.global::<QueuePageProps>().set_show_queue(true);
    main_window.global::<QueuePageProps>().set_active_tab(0);

    let expected_text = player_handler.get_playback_source();
    let prop_updated = wait_until(|| {
        main_window.global::<QueuePageProps>().get_playback_source() == expected_text
    })
    .await;
    let element_visible = wait_until(|| {
        ElementHandle::find_by_accessible_label(&main_window, &expected_text).count() == 1
    })
    .await;

    assert!(expected_text.starts_with("Resolved by: app.moosync.test.mobile • Player: "));
    assert!(prop_updated);
    assert!(element_visible);
    let handles: Vec<ElementHandle> =
        ElementHandle::find_by_accessible_label(&main_window, &expected_text).collect();
    assert_eq!(handles.len(), 1);
    assert!(handles[0].is_valid());
}

#[tracing::instrument(level = "debug", skip_all)]
async fn do_mobile_now_playing_cache_status_subtitle(
    main_window: MainWindow,
    state_manager: StateManager,
) {
    struct MockCacheContext {
        notifier: SubscriberList<(String, AudioCacheStatus)>,
    }

    impl AudioCacheContext for MockCacheContext {
        #[tracing::instrument(level = "debug", skip_all)]
        fn register_key(&self, _url: &str, _cache_key: &str) {}
        #[tracing::instrument(level = "debug", skip_all)]
        fn open_stream(
            &self,
            _url: &str,
            _decryption_key: Option<&str>,
        ) -> std::io::Result<Box<dyn CachedStream>> {
            Err(std::io::Error::other("unused"))
        }
        #[tracing::instrument(level = "debug", skip_all)]
        fn cache_status(
            &self,
            _url: &str,
            _cache_key: Option<&str>,
            _decryption_key: Option<&str>,
        ) -> AudioCacheStatus {
            AudioCacheStatus::Downloading
        }
        #[tracing::instrument(level = "debug", skip_all)]
        fn on_cache_status_changed(&self) -> Option<&SubscriberList<(String, AudioCacheStatus)>> {
            Some(&self.notifier)
        }
    }

    let notifier = SubscriberList::new();
    let player_handler = state_manager.get_player_handler();
    player_handler.set_audio_cache_context(Arc::new(MockCacheContext {
        notifier: notifier.clone(),
    }));
    let mut song = create_test_song("cs_mobile_1", "Mobile Cache Track", "Album", "Artist");
    song.song.as_mut().unwrap().path = None;
    player_handler.play_now(vec![song]).await;
    main_window.global::<QueuePageProps>().set_show_queue(true);
    main_window.global::<QueuePageProps>().set_active_tab(0);

    let downloading_visible = wait_until(|| {
        ElementHandle::find_by_accessible_label(&main_window, "Cache: Downloading").count() == 1
    })
    .await;
    notifier.emit((
        "https://example.com/cs_mobile_1".to_string(),
        AudioCacheStatus::Cached,
    ));
    let cached_visible = wait_until(|| {
        ElementHandle::find_by_accessible_label(&main_window, "Cache: Cached").count() == 1
    })
    .await;

    assert!(downloading_visible);
    assert!(cached_visible);
    assert_eq!(
        main_window.global::<QueuePageProps>().get_cache_status(),
        "Cache: Cached"
    );
    assert_eq!(player_handler.get_cache_status(), "Cache: Cached");
}

#[tracing::instrument(level = "debug", skip_all)]
async fn do_mobile_extension_settings_status_group_no_overflow(
    main_window: MainWindow,
    _state_manager: StateManager,
) {
    main_window
        .window()
        .set_size(slint::LogicalSize::new(400.0, 760.0));

    let long_sentence =
        "Soloist pairing failed because binary hash verification did not match the expected manifest value. "
            .repeat(3);
    let long_token = format!(
        "https://github.com/Moosync/moosync-exts/actions/workflows/update_spotify_hashes.yaml?sha256={}",
        "a".repeat(96)
    );

    let group = ExtensionPreferenceGroup {
        package_name: "app.moosync.spotify".into(),
        display_name: "Spotify".into(),
        preferences: ModelRc::new(VecModel::from(vec![PreferenceItem {
            id: "soloist_status".into(),
            pref_type: PreferenceType::StatusGroup,
            title: "Soloist Status".into(),
            subtitle: "Current state of the Spotify Soloist playback daemon".into(),
            status_dots: ModelRc::new(VecModel::from(vec![
                StatusDotItem {
                    title: "Error".into(),
                    subtitle: long_sentence.clone().into(),
                    color: StatusDotColor::Error,
                },
                StatusDotItem {
                    title: "Mismatch".into(),
                    subtitle: long_token.clone().into(),
                    color: StatusDotColor::Warn,
                },
            ])),
            ..Default::default()
        }])),
    };

    main_window
        .global::<ExtensionsPreferenceProps>()
        .set_extension_preferences(ModelRc::new(VecModel::from(vec![group])));
    main_window
        .global::<SettingsState>()
        .set_active_page(SettingsPages::Extensions);
    main_window
        .global::<SettingsState>()
        .set_show_settings(true);

    let rendered = wait_until_timeout(Duration::from_secs(2), || {
        ElementHandle::find_by_accessible_label(&main_window, &long_sentence).count() > 0
            && ElementHandle::find_by_accessible_label(&main_window, &long_token).count() > 0
    })
    .await;
    assert!(rendered);

    let win_size = main_window.window().size();
    let scale = main_window.window().scale_factor();
    let win_logical_w = win_size.width as f32 / scale;
    let sentence_handles: Vec<ElementHandle> =
        ElementHandle::find_by_accessible_label(&main_window, &long_sentence).collect();
    let token_handles: Vec<ElementHandle> =
        ElementHandle::find_by_accessible_label(&main_window, &long_token).collect();

    assert_eq!(sentence_handles.len(), 1);
    assert_eq!(token_handles.len(), 1);

    let sentence_size = sentence_handles[0].size();
    let token_size = token_handles[0].size();
    assert!(sentence_size.width > 0.0);
    assert!(token_size.width > 0.0);

    let sentence_right = sentence_handles[0].absolute_position().x + sentence_size.width;
    let token_right = token_handles[0].absolute_position().x + token_size.width;
    assert!(
        sentence_right <= win_logical_w,
        "Mobile status sentence overflows viewport (right={sentence_right}, win_logical_w={win_logical_w})"
    );
    assert!(
        token_right <= win_logical_w,
        "Mobile unbreakable status token overflows viewport (right={token_right}, win_logical_w={win_logical_w})"
    );
}

#[tracing::instrument(level = "debug", skip_all)]
async fn do_mobile_queue_rapid_consecutive_vertical_scrolls(
    main_window: MainWindow,
    state_manager: StateManager,
) {
    let songs: Vec<_> = (0..30)
        .map(|i| {
            create_test_song(
                &format!("rs_{i}"),
                &format!("Rapid Scroll {i}"),
                "Alb",
                "Art",
            )
        })
        .collect();
    let song_models: Vec<SongModel> = songs.iter().cloned().map(SongModel::from).collect();
    let ph = state_manager.get_player_handler();
    ph.add_to_queue(songs).await;
    main_window
        .global::<QueuePageProps>()
        .set_queue(ModelRc::new(VecModel::from(song_models)));
    main_window.global::<QueuePageProps>().set_active_tab(1);
    main_window.global::<QueuePageProps>().set_show_queue(true);
    let ready = wait_until(|| {
        ElementHandle::find_by_accessible_label(&main_window, "Rapid Scroll 3").count() == 1
    })
    .await;
    assert!(ready);
    tokio::time::sleep(Duration::from_millis(350)).await;
    let row3 = ElementHandle::find_by_accessible_label(&main_window, "Rapid Scroll 3")
        .next()
        .unwrap();
    let pos = row3.absolute_position();
    let size = row3.size();
    let init_row3_y = pos.y;
    let start_x = pos.x + 200.0;
    let start_y = pos.y + size.height / 2.0;
    let window = main_window.window();

    window.dispatch_event(slint::platform::WindowEvent::PointerPressed {
        position: slint::LogicalPosition::new(start_x, start_y),
        button: slint::platform::PointerEventButton::Left,
    });
    for step in 1..=5 {
        let t = step as f32 / 5.0;
        window.dispatch_event(slint::platform::WindowEvent::PointerMoved {
            position: slint::LogicalPosition::new(start_x, start_y - 160.0 * t),
        });
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    window.dispatch_event(slint::platform::WindowEvent::PointerReleased {
        position: slint::LogicalPosition::new(start_x, start_y - 160.0),
        button: slint::platform::PointerEventButton::Left,
    });
    tokio::time::sleep(Duration::from_millis(25)).await;
    let after_first_y = ElementHandle::find_by_accessible_label(&main_window, "Rapid Scroll 3")
        .next()
        .map(|h| h.absolute_position().y);

    window.dispatch_event(slint::platform::WindowEvent::PointerPressed {
        position: slint::LogicalPosition::new(start_x, start_y),
        button: slint::platform::PointerEventButton::Left,
    });
    for step in 1..=5 {
        let t = step as f32 / 5.0;
        window.dispatch_event(slint::platform::WindowEvent::PointerMoved {
            position: slint::LogicalPosition::new(start_x, start_y - 180.0 * t),
        });
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    window.dispatch_event(slint::platform::WindowEvent::PointerReleased {
        position: slint::LogicalPosition::new(start_x, start_y - 180.0),
        button: slint::platform::PointerEventButton::Left,
    });
    let second_progressed =
        wait_until_timeout(
            Duration::from_secs(2),
            || match ElementHandle::find_by_accessible_label(&main_window, "Rapid Scroll 3").next()
            {
                None => true,
                Some(h) => {
                    let first_y = after_first_y.unwrap_or(init_row3_y);
                    h.absolute_position().y < first_y - 80.0
                }
            },
        )
        .await;

    assert!(
        after_first_y.is_none_or(|y| y < init_row3_y - 40.0),
        "first fast flick should scroll upward (init={init_row3_y}, after_first={after_first_y:?})"
    );
    assert!(second_progressed);
}

#[tracing::instrument(level = "debug", skip_all)]
async fn do_mobile_queue_drag_handle_reorders_without_scrolling(
    main_window: MainWindow,
    state_manager: StateManager,
) {
    let songs: Vec<_> = (0..15)
        .map(|i| create_test_song(&format!("dr_{i}"), &format!("Drag Song {i}"), "Alb", "Art"))
        .collect();
    let song_models: Vec<SongModel> = songs.iter().cloned().map(SongModel::from).collect();
    let ph = state_manager.get_player_handler();
    ph.add_to_queue(songs).await;
    main_window
        .global::<QueuePageProps>()
        .set_queue(ModelRc::new(VecModel::from(song_models)));
    main_window.global::<QueuePageProps>().set_active_tab(1);
    main_window.global::<QueuePageProps>().set_show_queue(true);
    let ready = wait_until(|| {
        ElementHandle::find_by_accessible_label(&main_window, "Drag Song 0").count() == 1
            && ElementHandle::find_by_accessible_label(&main_window, "Drag Song 2").count() == 1
    })
    .await;
    assert!(ready);
    tokio::time::sleep(Duration::from_millis(350)).await;
    let row0 = ElementHandle::find_by_accessible_label(&main_window, "Drag Song 0")
        .next()
        .unwrap();
    let row2 = ElementHandle::find_by_accessible_label(&main_window, "Drag Song 2")
        .next()
        .unwrap();
    let start_x = row0.absolute_position().x + 16.0;
    let start_y = row0.absolute_position().y + row0.size().height / 2.0;
    let init_row0_y = row0.absolute_position().y;
    let target_y = row2.absolute_position().y + row2.size().height / 2.0;
    let window = main_window.window();

    window.dispatch_event(slint::platform::WindowEvent::PointerPressed {
        position: slint::LogicalPosition::new(start_x, start_y),
        button: slint::platform::PointerEventButton::Left,
    });
    for step in 1..=6 {
        let t = step as f32 / 6.0;
        window.dispatch_event(slint::platform::WindowEvent::PointerMoved {
            position: slint::LogicalPosition::new(start_x, start_y + (target_y - start_y) * t),
        });
    }
    window.dispatch_event(slint::platform::WindowEvent::PointerReleased {
        position: slint::LogicalPosition::new(start_x, target_y),
        button: slint::platform::PointerEventButton::Left,
    });
    let reordered = wait_until_timeout(Duration::from_secs(2), || {
        main_window
            .global::<QueuePageProps>()
            .get_queue()
            .row_data(2)
            .is_some_and(|s| s.title == "Drag Song 0")
    })
    .await;

    assert!(reordered);
    let backend_queue = ph.player_data.get_queue();
    assert_eq!(
        backend_queue[2]
            .song
            .as_ref()
            .and_then(|s| s.title.as_deref()),
        Some("Drag Song 0")
    );
    let after_row0_y = ElementHandle::find_by_accessible_label(&main_window, "Drag Song 1")
        .next()
        .map(|h| h.absolute_position().y)
        .unwrap_or(0.0);
    assert!((after_row0_y - init_row0_y).abs() < 8.0);
}

#[tracing::instrument(level = "debug", skip_all)]
async fn do_mobile_song_extension_icon_vertically_centered(
    main_window: MainWindow,
    _state_manager: StateManager,
) {
    let mut song = create_test_song("mob_vc", "Centered Track", "Alb", "Art");
    song.song.as_mut().unwrap().extension = Some("test.ext".to_string());
    main_window
        .global::<PlayerProps>()
        .set_current_song(SongModel::from(song));
    let found = wait_until_timeout(Duration::from_secs(2), || {
        ElementHandle::find_by_accessible_label(&main_window, "Extension Icon").count() == 1
            && ElementHandle::find_by_accessible_label(&main_window, "Centered Track").count() == 1
    })
    .await;
    assert!(found);

    let title = ElementHandle::find_by_accessible_label(&main_window, "Centered Track")
        .next()
        .unwrap();
    let icon = ElementHandle::find_by_accessible_label(&main_window, "Extension Icon")
        .next()
        .unwrap();
    let title_mid_y = title.absolute_position().y + title.size().height / 2.0;
    let icon_mid_y = icon.absolute_position().y + icon.size().height / 2.0;

    assert!(
        (icon_mid_y - title_mid_y).abs() <= 2.5,
        "extension icon mid_y ({icon_mid_y}) should align with title mid_y ({title_mid_y})"
    );
}

#[tracing::instrument(level = "debug", skip_all)]
async fn do_mobile_playlist_extension_icon_size(
    main_window: MainWindow,
    _state_manager: StateManager,
) {
    let playlist = PlaylistModel {
        id: "pl_ext_1".into(),
        title: "Ext Playlist".into(),
        extension: "app.moosync.sample".into(),
        ..Default::default()
    };
    main_window
        .global::<AppCallbacks>()
        .invoke_active_page_changed(Pages::Playlists);
    let page_ready =
        wait_until(|| main_window.global::<AppProps>().get_active_page() == Pages::Playlists).await;
    assert!(page_ready);
    tokio::time::sleep(Duration::from_millis(50)).await;
    main_window
        .global::<PlaylistsPageProps>()
        .set_playlists(ModelRc::new(VecModel::from(vec![playlist])));
    let found = wait_until_timeout(Duration::from_secs(2), || {
        ElementHandle::find_by_accessible_label(&main_window, "Playlist Extension Icon").count()
            == 1
    })
    .await;
    assert!(found);

    let icon = ElementHandle::find_by_accessible_label(&main_window, "Playlist Extension Icon")
        .next()
        .unwrap();
    let size = icon.size();

    assert!(
        size.width >= 18.0 && size.height >= 18.0,
        "playlist extension icon should be >= 18px (got {}x{})",
        size.width,
        size.height
    );
}

#[tracing::instrument(level = "debug", skip_all)]
async fn do_mobile_account_extension_icon_fills_circle(
    main_window: MainWindow,
    state_manager: StateManager,
) {
    let _ext = ExtensionFixture::new(&state_manager).await;
    let account = slint_app::AccountItem {
        id: "acc_fill".into(),
        name: "Sample".into(),
        package_name: "app.moosync.sample".into(),
        ..Default::default()
    };
    main_window
        .global::<AccountsProps>()
        .set_accounts(ModelRc::new(VecModel::from(vec![account])));
    main_window
        .global::<AccountsProps>()
        .set_show_accounts(true);
    let opened = wait_until_timeout(Duration::from_secs(2), || {
        ElementHandle::find_by_accessible_label(&main_window, "Account Extension Icon").count() == 1
    })
    .await;
    assert!(opened);

    let icon = ElementHandle::find_by_accessible_label(&main_window, "Account Extension Icon")
        .next()
        .unwrap();
    let size = icon.size();

    assert!(
        size.width >= 20.0 && size.height >= 20.0,
        "account extension icon should be >= 20px fallback or 40px custom (got {}x{})",
        size.width,
        size.height
    );
}

#[tracing::instrument(level = "debug", skip_all)]
async fn do_mobile_search_bar_close_animates_reverse(
    main_window: MainWindow,
    _state_manager: StateManager,
) {
    let search_btn = ElementHandle::find_by_accessible_label(&main_window, "Search")
        .next()
        .unwrap();
    click_element(&search_btn).await;
    let opened = wait_until(|| {
        ElementHandle::find_by_accessible_label(&main_window, "Close Search").count() == 1
    })
    .await;
    assert!(opened);
    tokio::time::sleep(Duration::from_millis(350)).await;
    let close_btn = ElementHandle::find_by_accessible_label(&main_window, "Close Search")
        .next()
        .unwrap();
    let settled_x = close_btn.absolute_position().x;

    click_element(&close_btn).await;
    tokio::time::sleep(Duration::from_millis(60)).await;
    let mid_close_x = ElementHandle::find_by_accessible_label(&main_window, "Close Search")
        .next()
        .map(|h| h.absolute_position().x);
    let fully_closed = wait_until_timeout(Duration::from_secs(2), || {
        ElementHandle::find_by_accessible_label(&main_window, "Close Search").count() == 0
    })
    .await;

    assert!(
        mid_close_x.is_some_and(|x| x > settled_x),
        "expected reverse slide animation (settled_x={settled_x}, mid_close_x={mid_close_x:?})"
    );
    assert!(fully_closed);
}

#[tracing::instrument(level = "debug", skip_all)]
async fn do_mobile_back_closes_search_bar_before_page_navigation(
    main_window: MainWindow,
    _state_manager: StateManager,
) {
    main_window
        .global::<AppCallbacks>()
        .invoke_active_page_changed(Pages::AllSongs);
    let _ =
        wait_until(|| main_window.global::<AppProps>().get_active_page() == Pages::AllSongs).await;
    main_window
        .global::<AppCallbacks>()
        .invoke_active_page_changed(Pages::Albums);
    let _ =
        wait_until(|| main_window.global::<AppProps>().get_active_page() == Pages::Albums).await;
    let search_btn = ElementHandle::find_by_accessible_label(&main_window, "Search")
        .next()
        .unwrap();
    click_element(&search_btn).await;
    let opened = wait_until(|| main_window.global::<TopBarProps>().get_is_search_open()).await;
    assert!(opened);

    main_window.global::<AppCallbacks>().invoke_navigate_back();
    let search_closed =
        wait_until(|| !main_window.global::<TopBarProps>().get_is_search_open()).await;
    let page_after_first = main_window.global::<AppProps>().get_active_page();
    main_window.global::<AppCallbacks>().invoke_navigate_back();
    let navigated_back =
        wait_until(|| main_window.global::<AppProps>().get_active_page() == Pages::AllSongs).await;

    assert!(search_closed);
    assert_eq!(page_after_first, Pages::Albums);
    assert!(navigated_back);
}

#[tracing::instrument(level = "debug", skip_all)]
async fn do_mobile_accounts_logout_confirmation_cancel_and_confirm(
    main_window: MainWindow,
    state_manager: StateManager,
) {
    let _ext = ExtensionFixture::new(&state_manager).await;
    let account = slint_app::AccountItem {
        id: "sample_spotify".into(),
        name: "Spotify".into(),
        username: "SampleUser".into(),
        package_name: "app.moosync.sample".into(),
        logged_in: true,
        ..Default::default()
    };
    main_window
        .global::<AccountsProps>()
        .set_accounts(ModelRc::new(VecModel::from(vec![account])));
    main_window
        .global::<AccountsProps>()
        .set_show_accounts(true);
    let row_ready = wait_until_timeout(Duration::from_secs(2), || {
        ElementHandle::find_by_accessible_label(&main_window, "Logout").count() == 1
    })
    .await;
    assert!(row_ready);

    let logout_row = ElementHandle::find_by_accessible_label(&main_window, "Logout")
        .next()
        .unwrap();
    click_element(&logout_row).await;
    let modal_shown = wait_until(|| {
        main_window.global::<LogoutConfirmState>().get_show_modal()
            && ElementHandle::find_by_accessible_label(&main_window, "Cancel Logout").count() == 1
    })
    .await;
    assert!(modal_shown);
    let cancel_btn = ElementHandle::find_by_accessible_label(&main_window, "Cancel Logout")
        .next()
        .unwrap();
    click_element(&cancel_btn).await;
    let dismissed =
        wait_until(|| !main_window.global::<LogoutConfirmState>().get_show_modal()).await;
    assert!(dismissed);

    main_window
        .global::<AccountsProps>()
        .set_show_accounts(true);
    let row_ready_again = wait_until_timeout(Duration::from_secs(2), || {
        ElementHandle::find_by_accessible_label(&main_window, "Logout").count() == 1
    })
    .await;
    assert!(row_ready_again);
    let logout_row_again = ElementHandle::find_by_accessible_label(&main_window, "Logout")
        .next()
        .unwrap();
    click_element(&logout_row_again).await;
    let modal_shown_again = wait_until(|| {
        ElementHandle::find_by_accessible_label(&main_window, "Confirm Logout").count() == 1
    })
    .await;
    assert!(modal_shown_again);
    let confirm_btn = ElementHandle::find_by_accessible_label(&main_window, "Confirm Logout")
        .next()
        .unwrap();
    click_element(&confirm_btn).await;
    let confirmed_closed = wait_until(|| {
        !main_window.global::<LogoutConfirmState>().get_show_modal()
            && ElementHandle::find_by_accessible_label(&main_window, "Confirm Logout").count() == 0
    })
    .await;

    assert!(confirmed_closed);
}

#[tracing::instrument(level = "debug", skip_all)]
async fn do_mobile_advanced_styling_no_horizontal_overflow_and_left_aligned(
    main_window: MainWindow,
    _state_manager: StateManager,
) {
    main_window
        .window()
        .set_size(slint::LogicalSize::new(400.0, 760.0));
    let long_color_name = "veryLongMobileThemeColorConstantName";
    let long_size_name = "mobileBottomNavButtonPaddingBottomExtraLong";
    main_window
        .global::<SettingsState>()
        .set_active_page(SettingsPages::Themes);
    main_window
        .global::<SettingsState>()
        .set_show_settings(true);
    let adv_ready = wait_until_timeout(Duration::from_secs(2), || {
        ElementHandle::find_by_accessible_label(&main_window, "Advanced Styling").count() == 1
    })
    .await;
    assert!(adv_ready);
    tokio::time::sleep(Duration::from_millis(350)).await;
    main_window
        .global::<ThemesPageProps>()
        .set_theme_constants(ModelRc::new(VecModel::from(vec![
            ThemeConstant {
                name: long_color_name.into(),
                value: "rgba(101,203,136,1)".into(),
                is_color: true,
                color_value: RgbaColor {
                    r: 101.0,
                    g: 203.0,
                    b: 136.0,
                    a: 1.0,
                },
            },
            ThemeConstant {
                name: long_size_name.into(),
                value: "12px".into(),
                is_color: false,
                color_value: RgbaColor::default(),
            },
        ])));
    tokio::time::sleep(Duration::from_millis(20)).await;

    let adv_header = ElementHandle::find_by_accessible_label(&main_window, "Advanced Styling")
        .next()
        .unwrap();
    click_element(&adv_header).await;
    let expanded = wait_until_timeout(Duration::from_secs(2), || {
        ElementHandle::find_by_accessible_label(&main_window, &format!("{long_color_name} label"))
            .count()
            == 1
            && ElementHandle::find_by_accessible_label(&main_window, long_size_name).count() == 1
    })
    .await;
    assert!(expanded);

    let win_w = main_window.window().size().width as f32 / main_window.window().scale_factor();
    let color_label =
        ElementHandle::find_by_accessible_label(&main_window, &format!("{long_color_name} label"))
            .next()
            .unwrap();
    let color_swatch =
        ElementHandle::find_by_accessible_label(&main_window, &format!("{long_color_name} swatch"))
            .next()
            .unwrap();
    let num_label = ElementHandle::find_by_accessible_label(&main_window, long_size_name)
        .next()
        .unwrap();
    let num_input =
        ElementHandle::find_by_accessible_label(&main_window, &format!("{long_size_name} input"))
            .next()
            .unwrap();

    assert!(color_swatch.absolute_position().x + color_swatch.size().width <= win_w);
    assert!(num_input.absolute_position().x + num_input.size().width <= win_w);
    assert!(color_label.absolute_position().x < color_swatch.absolute_position().x);
    assert!(num_label.absolute_position().x < num_input.absolute_position().x);
    assert!(color_label.absolute_position().x < win_w * 0.2);
    assert!(num_label.absolute_position().x < win_w * 0.2);
}

#[tracing::instrument(level = "debug", skip_all)]
async fn do_mobile_color_picker_modal_drag_updates_color_without_scrolling(
    main_window: MainWindow,
    _state_manager: StateManager,
) {
    main_window
        .window()
        .set_size(slint::LogicalSize::new(400.0, 760.0));
    main_window
        .global::<SettingsState>()
        .set_active_page(SettingsPages::Themes);
    main_window
        .global::<SettingsState>()
        .set_show_settings(true);
    let adv_ready = wait_until_timeout(Duration::from_secs(2), || {
        ElementHandle::find_by_accessible_label(&main_window, "Advanced Styling").count() == 1
    })
    .await;
    assert!(adv_ready);
    tokio::time::sleep(Duration::from_millis(350)).await;
    main_window
        .global::<ThemesPageProps>()
        .set_theme_constants(ModelRc::new(VecModel::from(vec![ThemeConstant {
            name: "accent".into(),
            value: "rgba(101,203,136,1)".into(),
            is_color: true,
            color_value: RgbaColor {
                r: 101.0,
                g: 203.0,
                b: 136.0,
                a: 1.0,
            },
        }])));
    tokio::time::sleep(Duration::from_millis(20)).await;
    let adv_header = ElementHandle::find_by_accessible_label(&main_window, "Advanced Styling")
        .next()
        .unwrap();
    click_element(&adv_header).await;
    let row_ready = wait_until_timeout(Duration::from_secs(2), || {
        ElementHandle::find_by_accessible_label(&main_window, "accent").count() == 1
    })
    .await;
    assert!(row_ready);
    let row = ElementHandle::find_by_accessible_label(&main_window, "accent")
        .next()
        .unwrap();
    click_element(&row).await;
    let modal_ready = wait_until_timeout(Duration::from_secs(2), || {
        ElementHandle::find_by_accessible_label(&main_window, "Color Saturation and Value").count()
            == 1
            && ElementHandle::find_by_accessible_label(&main_window, "Color Hue").count() == 1
    })
    .await;
    assert!(modal_ready);
    let initial_color = main_window
        .global::<ColorPickerModalState>()
        .get_color_value();
    let sv = ElementHandle::find_by_accessible_label(&main_window, "Color Saturation and Value")
        .next()
        .unwrap();
    let init_sv_y = sv.absolute_position().y;
    let start_x = sv.absolute_position().x + sv.size().width * 0.25;
    let start_y = sv.absolute_position().y + sv.size().height * 0.25;
    let end_x = sv.absolute_position().x + sv.size().width * 0.85;
    let end_y = sv.absolute_position().y + sv.size().height * 0.85;
    let window = main_window.window();

    window.dispatch_event(slint::platform::WindowEvent::PointerPressed {
        position: slint::LogicalPosition::new(start_x, start_y),
        button: slint::platform::PointerEventButton::Left,
    });
    for step in 1..=4 {
        let t = step as f32 / 4.0;
        window.dispatch_event(slint::platform::WindowEvent::PointerMoved {
            position: slint::LogicalPosition::new(
                start_x + (end_x - start_x) * t,
                start_y + (end_y - start_y) * t,
            ),
        });
    }
    window.dispatch_event(slint::platform::WindowEvent::PointerReleased {
        position: slint::LogicalPosition::new(end_x, end_y),
        button: slint::platform::PointerEventButton::Left,
    });
    let updated = wait_until_timeout(Duration::from_secs(2), || {
        let c = main_window
            .global::<ColorPickerModalState>()
            .get_color_value();
        (c.r - initial_color.r).abs() > 1.0
            || (c.g - initial_color.g).abs() > 1.0
            || (c.b - initial_color.b).abs() > 1.0
    })
    .await;
    let after_sv_y =
        ElementHandle::find_by_accessible_label(&main_window, "Color Saturation and Value")
            .next()
            .unwrap()
            .absolute_position()
            .y;
    let done_btn = ElementHandle::find_by_accessible_label(&main_window, "Close Color Picker")
        .next()
        .unwrap();
    click_element(&done_btn).await;
    let closed = wait_until(|| {
        !main_window
            .global::<ColorPickerModalState>()
            .get_show_modal()
            && ElementHandle::find_by_accessible_label(&main_window, "Color Saturation and Value")
                .count()
                == 0
    })
    .await;

    assert!(updated);
    assert!((after_sv_y - init_sv_y).abs() < 1.0);
    assert!(closed);
    let _ = main_window.global::<Theme>().get_accent();
}

#[tracing::instrument(level = "debug", skip_all)]
async fn do_mobile_content_page_extensions_submenu(
    main_window: MainWindow,
    state_manager: StateManager,
    page: Pages,
) {
    let _ext = ExtensionFixture::new(&state_manager).await;
    let song = create_test_song(
        "submenu_ext_song",
        "Submenu Ext Song",
        "Submenu Ext Album",
        "Submenu Ext Artist",
    );
    let database = state_manager.get_database();
    database.insert_songs(vec![song.clone()]).await.unwrap();
    let stored = database
        .get_songs_by_options(songs_proto::moosync::types::GetSongOptions {
            song: Some(songs_proto::moosync::types::SearchableSong {
                id: Some("submenu_ext_song".into()),
                ..Default::default()
            }),
            ..Default::default()
        })
        .await
        .unwrap();
    match page {
        Pages::ArtistContent => {
            let artist_id = stored[0].artists[0].artist_id.clone().unwrap();
            main_window
                .global::<slint_app::ArtistsPageProps>()
                .set_selected_artist(slint_app::ArtistModel {
                    id: artist_id.into(),
                    title: "Submenu Ext Artist".into(),
                    ..Default::default()
                });
        }
        Pages::AlbumContent => {
            let album_id = stored[0].album.as_ref().unwrap().album_id.clone().unwrap();
            main_window
                .global::<slint_app::AlbumsPageProps>()
                .set_selected_album(slint_app::AlbumModel {
                    id: album_id.into(),
                    title: "Submenu Ext Album".into(),
                    ..Default::default()
                });
        }
        _ => unreachable!(),
    }
    main_window
        .global::<AppCallbacks>()
        .invoke_active_page_changed(page);
    let providers_loaded = wait_until(|| match page {
        Pages::ArtistContent => {
            main_window
                .global::<slint_app::ArtistContentPageProps>()
                .get_extension_providers()
                .row_count()
                >= 1
        }
        Pages::AlbumContent => {
            main_window
                .global::<slint_app::AlbumContentPageProps>()
                .get_extension_providers()
                .row_count()
                >= 1
        }
        _ => false,
    })
    .await;
    assert!(providers_loaded);
    let more_loaded = wait_until(|| {
        ElementHandle::find_by_accessible_label(&main_window, "More options").count() == 1
    })
    .await;
    assert!(more_loaded);

    let more_btn = ElementHandle::find_by_accessible_label(&main_window, "More options")
        .next()
        .unwrap();
    click_element(&more_btn).await;
    let ext_item_loaded = wait_until(|| {
        ElementHandle::find_by_accessible_label(&main_window, "Extensions")
            .any(|h| h.accessible_role() == Some(i_slint_backend_testing::AccessibleRole::Button))
    })
    .await;
    assert!(ext_item_loaded);
    tokio::time::sleep(Duration::from_millis(300)).await;
    let ext_btn = ElementHandle::find_by_accessible_label(&main_window, "Extensions")
        .find(|h| h.accessible_role() == Some(i_slint_backend_testing::AccessibleRole::Button))
        .unwrap();
    click_element(&ext_btn).await;
    let provider_loaded = wait_until(|| {
        ElementHandle::find_by_accessible_label(&main_window, "Sample Extension")
            .any(|h| h.accessible_role() == Some(i_slint_backend_testing::AccessibleRole::Button))
    })
    .await;
    assert!(provider_loaded);
    tokio::time::sleep(Duration::from_millis(300)).await;

    let back_count_before = ElementHandle::find_by_accessible_label(&main_window, "Back")
        .filter(|h| h.accessible_role() == Some(i_slint_backend_testing::AccessibleRole::Button))
        .count();
    let old_popup_count =
        ElementHandle::find_by_accessible_label(&main_window, "Filter by Extension").count();
    let provider_before = ElementHandle::find_by_accessible_label(&main_window, "Sample Extension")
        .find(|h| h.accessible_role() == Some(i_slint_backend_testing::AccessibleRole::Button))
        .unwrap();
    let value_before = provider_before.accessible_value();
    click_element(&provider_before).await;
    let toggled = wait_until(|| match page {
        Pages::ArtistContent => main_window
            .global::<slint_app::ArtistContentPageProps>()
            .get_extension_providers()
            .row_data(0)
            .is_some_and(|p| p.enabled),
        Pages::AlbumContent => main_window
            .global::<slint_app::AlbumContentPageProps>()
            .get_extension_providers()
            .row_data(0)
            .is_some_and(|p| p.enabled),
        _ => false,
    })
    .await;
    let ext_songs_loaded = wait_until(|| match page {
        Pages::ArtistContent => {
            main_window
                .global::<slint_app::ArtistContentPageProps>()
                .get_songs()
                .row_count()
                > 1
        }
        Pages::AlbumContent => {
            main_window
                .global::<slint_app::AlbumContentPageProps>()
                .get_songs()
                .row_count()
                > 1
        }
        _ => false,
    })
    .await;
    let provider_after = ElementHandle::find_by_accessible_label(&main_window, "Sample Extension")
        .find(|h| h.accessible_role() == Some(i_slint_backend_testing::AccessibleRole::Button))
        .unwrap();
    let back_count_after = ElementHandle::find_by_accessible_label(&main_window, "Back")
        .filter(|h| h.accessible_role() == Some(i_slint_backend_testing::AccessibleRole::Button))
        .count();

    assert_eq!(back_count_before, 1);
    assert_eq!(old_popup_count, 0);
    assert_eq!(value_before.as_deref(), Some("unchecked"));
    assert!(toggled);
    assert!(ext_songs_loaded);
    assert_eq!(back_count_after, 1);
    assert_eq!(
        provider_after.accessible_value().as_deref(),
        Some("checked")
    );
}

parameterized_test!(
    do_mobile_content_page_extensions_submenu,
    (
        test_mobile_artist_content_extensions_submenu,
        Pages::ArtistContent
    ),
    (
        test_mobile_album_content_extensions_submenu,
        Pages::AlbumContent
    ),
);

integration_test!(
    test_mobile_queue_rapid_consecutive_vertical_scrolls => do_mobile_queue_rapid_consecutive_vertical_scrolls,
    test_mobile_queue_drag_handle_reorders_without_scrolling => do_mobile_queue_drag_handle_reorders_without_scrolling,
    test_mobile_song_extension_icon_vertically_centered => do_mobile_song_extension_icon_vertically_centered,
    test_mobile_playlist_extension_icon_size => do_mobile_playlist_extension_icon_size,
    test_mobile_account_extension_icon_fills_circle => do_mobile_account_extension_icon_fills_circle,
    test_mobile_search_bar_close_animates_reverse => do_mobile_search_bar_close_animates_reverse,
    test_mobile_back_closes_search_bar_before_page_navigation => do_mobile_back_closes_search_bar_before_page_navigation,
    test_mobile_accounts_logout_confirmation_cancel_and_confirm => do_mobile_accounts_logout_confirmation_cancel_and_confirm,
    test_mobile_advanced_styling_no_horizontal_overflow_and_left_aligned => do_mobile_advanced_styling_no_horizontal_overflow_and_left_aligned,
    test_mobile_color_picker_modal_drag_updates_color_without_scrolling => do_mobile_color_picker_modal_drag_updates_color_without_scrolling,
    test_mobile_topbar_search_toggle => do_mobile_topbar_search_toggle,
    test_mobile_topbar_accounts_toggle => do_mobile_topbar_accounts_toggle,
    test_mobile_accounts_popup_settings_click => do_mobile_accounts_popup_settings_click,
    test_mobile_bottombar_play_pause => do_mobile_bottombar_play_pause,
    test_mobile_now_playing_controls => do_mobile_now_playing_controls,
    test_mobile_queue_sheet_toggle => do_mobile_queue_sheet_toggle,
    test_mobile_settings_modal_navigation_and_close => do_mobile_settings_modal_navigation_and_close,
    test_mobile_save_playlist_modal_close => do_mobile_save_playlist_modal_close,
    test_mobile_topbar_new_playlist => do_mobile_topbar_new_playlist,
    test_mobile_save_theme_modal_close => do_mobile_save_theme_modal_close,
    test_mobile_oauth_modal_close => do_mobile_oauth_modal_close,
    test_mobile_extension_details_modal_close => do_mobile_extension_details_modal_close,
    test_mobile_song_selection_toggle => do_mobile_song_selection_toggle,
    test_mobile_multi_song_selection_and_context_menu => do_mobile_multi_song_selection_and_context_menu,
    test_mobile_close_all_modals => do_mobile_close_all_modals,
    test_mobile_context_menu_drag_handle_click => do_mobile_context_menu_drag_handle_click,
    test_mobile_context_menu_drag_fills_bottom => do_mobile_context_menu_drag_fills_bottom,
    test_mobile_context_menu_submenu_navigation => do_mobile_context_menu_submenu_navigation,
    test_mobile_context_menu_close_animation_and_on_hide => do_mobile_context_menu_close_animation_and_on_hide,
    test_mobile_progress_bar_tap_bounds => do_mobile_progress_bar_tap_bounds,
    test_mobile_topbar_context_menu_extensions => do_mobile_topbar_context_menu_extensions,
    test_mobile_synced_lyrics_scroll_with_timestamp => do_mobile_synced_lyrics_scroll_with_timestamp,
    test_mobile_lyrics_consistent_line_margin_across_multiline_text => do_mobile_lyrics_consistent_line_margin_across_multiline_text,
    test_mobile_settings_long_text_wraps_without_horizontal_overflow => do_mobile_settings_long_text_wraps_without_horizontal_overflow,
    test_mobile_now_playing_extension_icon_beside_title => do_mobile_now_playing_extension_icon_beside_title,
    test_mobile_pill_button_shape => do_mobile_pill_button_shape,
    test_mobile_accounts_popup_google_layout => do_mobile_accounts_popup_google_layout,
    test_mobile_settings_cache_and_logs_navigation => do_mobile_settings_cache_and_logs_navigation,
    test_mobile_action_group_no_horizontal_overflow => do_mobile_action_group_no_horizontal_overflow,
    test_mobile_dropdown_uses_context_menu_sheet => do_mobile_dropdown_uses_context_menu_sheet,
    test_mobile_content_page_scrollable_entity_header => do_mobile_content_page_scrollable_entity_header,
    test_mobile_oauth_modal_input_bounds => do_mobile_oauth_modal_input_bounds,
    test_mobile_sort_indicator => do_mobile_sort_indicator,
    test_mobile_oauth_modal_submitting_shows_spinner => do_mobile_oauth_modal_submitting_shows_spinner,
    test_mobile_playlist_long_press_context_menu => do_mobile_playlist_long_press_context_menu,
    test_mobile_extension_details_modal_floating_and_pill_buttons => do_mobile_extension_details_modal_floating_and_pill_buttons,
    test_mobile_queue_fast_swipe_right_removes_without_scroll => do_mobile_queue_fast_swipe_right_removes_without_scroll,
    test_mobile_queue_fast_swipe_left_removes_across_children => do_mobile_queue_fast_swipe_left_removes_across_children,
    test_mobile_queue_swipe_below_threshold_snaps_back => do_mobile_queue_swipe_below_threshold_snaps_back,
    test_mobile_queue_slanted_vertical_drag_does_not_swipe => do_mobile_queue_slanted_vertical_drag_does_not_swipe,
    test_mobile_queue_vertical_drag_scrolls_without_swipe => do_mobile_queue_vertical_drag_scrolls_without_swipe,
    test_mobile_queue_tap_plays_and_more_options_opens_menu => do_mobile_queue_tap_plays_and_more_options_opens_menu,
    test_mobile_extension_details_modal_scrolls_long_permissions => do_mobile_extension_details_modal_scrolls_long_permissions,
    test_mobile_now_playing_playback_source_subtitle => do_mobile_now_playing_playback_source_subtitle,
    test_mobile_now_playing_cache_status_subtitle => do_mobile_now_playing_cache_status_subtitle,
    test_mobile_extension_settings_status_group_no_overflow => do_mobile_extension_settings_status_group_no_overflow,
    test_mobile_has_no_custom_titlebar => do_mobile_has_no_custom_titlebar,
    test_mobile_search_extensions_horizontal_scroll => do_mobile_search_extensions_horizontal_scroll,
    test_mobile_all_songs_refreshes_on_song_removal => do_mobile_all_songs_refreshes_on_song_removal,
    test_mobile_extension_registries_refresh_button_shows_spinner => do_mobile_extension_registries_refresh_button_shows_spinner,
);

#[tracing::instrument(level = "debug", skip_all)]
async fn do_mobile_extension_registries_refresh_button_shows_spinner(
    main_window: MainWindow,
    state_manager: StateManager,
) {
    let ext_props = main_window.global::<ExtensionsPageProps>();
    ext_props.set_is_refreshing_registries(false);
    main_window
        .global::<SettingsState>()
        .set_active_page(SettingsPages::Extensions);
    main_window
        .global::<SettingsState>()
        .set_show_settings(true);
    main_window
        .global::<AppCallbacks>()
        .invoke_settings_toggled(true);
    main_window
        .global::<AppCallbacks>()
        .invoke_settings_active_page_changed(SettingsPages::Extensions);
    let opened = wait_until_timeout(Duration::from_secs(2), || {
        ElementHandle::find_by_accessible_label(&main_window, "Refresh").count() == 1
    })
    .await;
    assert!(opened);
    assert_eq!(
        ElementHandle::find_by_accessible_label(&main_window, "Refreshing extension registries")
            .count(),
        0
    );

    ext_props.set_is_refreshing_registries(true);
    let spinning = wait_until_timeout(Duration::from_secs(2), || {
        ElementHandle::find_by_accessible_label(&main_window, "Refreshing extension registries")
            .count()
            == 1
    })
    .await;
    let refresh_count_during =
        ElementHandle::find_by_accessible_label(&main_window, "Refresh").count();
    let spinner_handles: Vec<ElementHandle> =
        ElementHandle::find_by_accessible_label(&main_window, "Refreshing extension registries")
            .collect();
    assert_eq!(spinner_handles.len(), 1);
    spinner_handles[0]
        .single_click(PointerEventButton::Left)
        .await;
    let fetching_after_click = state_manager
        .get_extension_handler()
        .is_fetching_remote_manifests();
    let still_spinning_before_reset = ext_props.get_is_refreshing_registries();
    ext_props.set_is_refreshing_registries(false);
    let restored = wait_until_timeout(Duration::from_secs(2), || {
        ElementHandle::find_by_accessible_label(&main_window, "Refresh").count() == 1
    })
    .await;

    assert!(spinning);
    assert!(!fetching_after_click);
    assert!(still_spinning_before_reset);
    assert_eq!(refresh_count_during, 0);
    assert!(restored);
    assert_eq!(
        ElementHandle::find_by_accessible_label(&main_window, "Refreshing extension registries")
            .count(),
        0
    );
}

#[tracing::instrument(level = "debug", skip_all)]
async fn do_mobile_search_extensions_horizontal_scroll(
    main_window: MainWindow,
    _state_manager: StateManager,
) {
    let window = main_window.window();
    window.set_size(LogicalSize::new(400.0, 760.0));
    main_window
        .global::<AppCallbacks>()
        .invoke_active_page_changed(Pages::Search);
    let navigated = wait_until(|| {
        main_window.global::<AppProps>().get_active_page() == Pages::Search
            && main_window
                .global::<SearchPageProps>()
                .get_provider_results()
                .row_count()
                >= 1
    })
    .await;
    assert!(navigated);
    let mut providers = vec![SearchResult::default()];
    for i in 1..=4 {
        providers.push(SearchResult {
            extension: format!("app.moosync.service.{i}").into(),
            extension_name: format!("Music Service {i}").into(),
            ..Default::default()
        });
    }
    main_window
        .global::<SearchPageProps>()
        .set_provider_results(ModelRc::new(VecModel::from(providers)));
    let settled = wait_until_timeout(Duration::from_secs(2), || {
        let first_handles: Vec<ElementHandle> =
            ElementHandle::find_by_accessible_label(&main_window, "Local").collect();
        let last_handles: Vec<ElementHandle> =
            ElementHandle::find_by_accessible_label(&main_window, "Music Service 4").collect();
        first_handles.len() == 1
            && last_handles.is_empty()
            && (0.0..80.0).contains(&first_handles[0].absolute_position().x)
    })
    .await;
    assert!(settled);
    let win_logical_w = window.size().width as f32 / window.scale_factor();
    let first_chip = ElementHandle::find_by_accessible_label(&main_window, "Local")
        .next()
        .unwrap();
    let initial_first_x = first_chip.absolute_position().x;
    let drag_y = first_chip.absolute_position().y + first_chip.size().height * 0.5;
    let start_x = win_logical_w - 40.0;
    let end_x = 40.0;

    for _ in 0..2 {
        window.dispatch_event(WindowEvent::PointerPressed {
            position: LogicalPosition::new(start_x, drag_y),
            button: PointerEventButton::Left,
        });
        for step in 1..=10 {
            let t = step as f32 / 10.0;
            let x = start_x + (end_x - start_x) * t;
            window.dispatch_event(WindowEvent::PointerMoved {
                position: LogicalPosition::new(x, drag_y),
            });
        }
        window.dispatch_event(WindowEvent::PointerReleased {
            position: LogicalPosition::new(end_x, drag_y),
            button: PointerEventButton::Left,
        });
    }
    let scrolled = wait_until_timeout(Duration::from_secs(2), || {
        let Some(handle) =
            ElementHandle::find_by_accessible_label(&main_window, "Music Service 4").next()
        else {
            return false;
        };
        let pos = handle.absolute_position();
        let size = handle.size();
        pos.x >= 0.0 && pos.x + size.width <= win_logical_w
    })
    .await;
    let selected_before_click = main_window
        .global::<SearchPageProps>()
        .get_selected_provider();
    let local_scrolled_away = ElementHandle::find_by_accessible_label(&main_window, "Local")
        .next()
        .is_none_or(|h| h.absolute_position().x < initial_first_x - 100.0);
    let after_last =
        ElementHandle::find_by_accessible_label(&main_window, "Music Service 4").next();
    let selected_after_click = if scrolled {
        if let Some(last_handle) = after_last.as_ref() {
            click_element(last_handle).await;
            wait_until_timeout(Duration::from_secs(2), || {
                main_window
                    .global::<SearchPageProps>()
                    .get_selected_provider()
                    == 4
            })
            .await
        } else {
            false
        }
    } else {
        false
    };

    assert!(scrolled);
    assert!(local_scrolled_away);
    assert!(after_last.is_some());
    let after_last = after_last.unwrap();
    let after_last_pos = after_last.absolute_position();
    let after_last_size = after_last.size();
    assert!(after_last_pos.x >= 0.0 && after_last_pos.x + after_last_size.width <= win_logical_w);
    assert_eq!(selected_before_click, 0);
    assert!(selected_after_click);
    assert_eq!(
        main_window
            .global::<SearchPageProps>()
            .get_selected_provider(),
        4
    );
}

#[tracing::instrument(level = "debug", skip_all)]
async fn do_mobile_has_no_custom_titlebar(main_window: MainWindow, _state_manager: StateManager) {
    let logo_count = ElementHandle::find_by_accessible_label(&main_window, "Moosync Logo").count();
    let minimize_count =
        ElementHandle::find_by_accessible_label(&main_window, "Minimize Window").count();
    let maximize_count =
        ElementHandle::find_by_accessible_label(&main_window, "Maximize Window").count();
    let close_count = ElementHandle::find_by_accessible_label(&main_window, "Close Window").count();

    main_window
        .global::<SettingsState>()
        .set_show_settings(true);
    main_window
        .global::<SettingsState>()
        .set_active_page(SettingsPages::Themes);
    main_window
        .global::<AppCallbacks>()
        .invoke_settings_toggled(true);
    main_window
        .global::<AppCallbacks>()
        .invoke_settings_active_page_changed(SettingsPages::Themes);

    let themes_visible =
        wait_until(|| ElementHandle::find_by_accessible_label(&main_window, "Themes").count() > 0)
            .await;
    assert!(themes_visible);
    let toggle_count =
        ElementHandle::find_by_accessible_label(&main_window, "Custom Titlebar").count();

    assert_eq!(logo_count, 0);
    assert_eq!(minimize_count, 0);
    assert_eq!(maximize_count, 0);
    assert_eq!(close_count, 0);
    assert_eq!(toggle_count, 0);
}

#[tracing::instrument(level = "debug", skip_all)]
async fn do_mobile_all_songs_refreshes_on_song_removal(
    main_window: MainWindow,
    state_manager: StateManager,
) {
    let database = state_manager.get_database();
    let keep_song = create_test_song("mob_keep", "Keep Mobile Song", "Album", "Artist");
    let deleted_song = create_test_song("mob_del", "Deleted Mobile Song", "Album", "Artist");
    database
        .insert_songs(vec![keep_song, deleted_song])
        .await
        .unwrap();
    if main_window.global::<AppProps>().get_active_page() == Pages::AllSongs {
        main_window
            .global::<AppCallbacks>()
            .invoke_active_page_changed(Pages::Search);
        let _ = wait_until(|| main_window.global::<AppProps>().get_active_page() == Pages::Search)
            .await;
    }
    main_window
        .global::<AppCallbacks>()
        .invoke_active_page_changed(Pages::AllSongs);
    let loaded = wait_until(|| {
        main_window
            .global::<AllSongsPageProps>()
            .get_songs()
            .row_count()
            == 2
            && ElementHandle::find_by_accessible_label(&main_window, "Deleted Mobile Song").count()
                > 0
    })
    .await;
    assert!(loaded);

    database.remove_songs(&["mob_del"]).await.unwrap();
    let refreshed = wait_until(|| {
        main_window
            .global::<AllSongsPageProps>()
            .get_songs()
            .row_count()
            == 1
            && ElementHandle::find_by_accessible_label(&main_window, "Deleted Mobile Song").count()
                == 0
    })
    .await;

    assert!(refreshed);
    assert_eq!(
        ElementHandle::find_by_accessible_label(&main_window, "Deleted Mobile Song").count(),
        0
    );
    assert!(ElementHandle::find_by_accessible_label(&main_window, "Keep Mobile Song").count() > 0);
    let props_songs = main_window.global::<AllSongsPageProps>().get_songs();
    assert_eq!(props_songs.row_count(), 1);
    assert_eq!(
        props_songs.row_data(0).unwrap().title.as_str(),
        "Keep Mobile Song"
    );
    let db_songs = database
        .get_songs_by_options(GetSongOptions {
            song: Some(SearchableSong::default()),
            ..Default::default()
        })
        .await
        .unwrap();
    assert_eq!(db_songs.len(), 1);
    assert_eq!(
        db_songs[0].song.as_ref().and_then(|s| s.id.as_deref()),
        Some("mob_keep")
    );
}
