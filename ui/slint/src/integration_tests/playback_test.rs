use std::time::Duration;

use i_slint_backend_testing::{AccessibleRole, ElementHandle};
use slint::{ComponentHandle, Model};
use slint_app::{
    AllSongsPageProps, AppCallbacks, BottomBarCallbacks, MainWindow, Pages, PlayerProps, SongModel,
    test_utils::integration::{click_element, create_test_song, integration_test, wait_until},
};
use state_manager::StateManager;

#[tracing::instrument(level = "debug", skip_all)]
async fn do_playback_play_song(main_window: MainWindow, state_manager: StateManager) {
    let database = state_manager.get_database();
    let song = create_test_song("s_play", "Playback Track", "Album", "Artist");
    database.insert_songs(vec![song.clone()]).await.unwrap();

    main_window
        .global::<AppCallbacks>()
        .invoke_active_page_changed(Pages::AllSongs);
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
    assert_eq!(
        main_window.global::<PlayerProps>().get_current_song().title,
        "Playback Track"
    );

    let song_handles: Vec<ElementHandle> =
        ElementHandle::find_by_accessible_label(&main_window, "Playback Track")
            .filter(|h| h.accessible_role() == Some(AccessibleRole::Text))
            .collect();
    assert_eq!(song_handles.len(), 1);
    assert!(song_handles[0].is_valid());
}

#[tracing::instrument(level = "debug", skip_all)]
async fn do_playback_pause_song(main_window: MainWindow, state_manager: StateManager) {
    let database = state_manager.get_database();
    let song = create_test_song("s_pause", "Playback Track", "Album", "Artist");
    database.insert_songs(vec![song.clone()]).await.unwrap();

    main_window
        .global::<AppCallbacks>()
        .invoke_active_page_changed(Pages::AllSongs);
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
    let _ = wait_until(|| main_window.global::<PlayerProps>().get_playing()).await;

    let pause_handles: Vec<ElementHandle> =
        ElementHandle::find_by_accessible_label(&main_window, "Pause").collect();
    assert_eq!(pause_handles.len(), 1);
    assert!(pause_handles[0].is_valid());
    click_element(&pause_handles[0]).await;

    let paused = wait_until(|| !main_window.global::<PlayerProps>().get_playing()).await;
    assert!(paused);
}

#[tracing::instrument(level = "debug", skip_all)]
async fn do_playback_resume_song(main_window: MainWindow, state_manager: StateManager) {
    let database = state_manager.get_database();
    let song = create_test_song("s_resume", "Playback Track", "Album", "Artist");
    database.insert_songs(vec![song.clone()]).await.unwrap();

    main_window
        .global::<AppCallbacks>()
        .invoke_active_page_changed(Pages::AllSongs);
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
    let _ = wait_until(|| main_window.global::<PlayerProps>().get_playing()).await;

    main_window
        .global::<BottomBarCallbacks>()
        .invoke_play_pause_clicked();
    let _ = wait_until(|| !main_window.global::<PlayerProps>().get_playing()).await;

    let play_handles: Vec<ElementHandle> =
        ElementHandle::find_by_accessible_label(&main_window, "Play").collect();
    assert_eq!(play_handles.len(), 1);
    assert!(play_handles[0].is_valid());
    click_element(&play_handles[0]).await;

    let resumed = wait_until(|| main_window.global::<PlayerProps>().get_playing()).await;
    assert!(resumed);
}

#[tracing::instrument(level = "debug", skip_all)]
async fn do_playback_skip_next(main_window: MainWindow, state_manager: StateManager) {
    let database = state_manager.get_database();
    let song1 = create_test_song("s_next1", "Track 1", "Album", "Artist");
    let song2 = create_test_song("s_next2", "Track 2", "Album", "Artist");
    database
        .insert_songs(vec![song1.clone(), song2.clone()])
        .await
        .unwrap();

    {
        let ph = state_manager.get_player_handler();
        ph.play_now(vec![song1.clone(), song2.clone()]).await;
    }

    let _ =
        wait_until(|| main_window.global::<PlayerProps>().get_current_song().title == "Track 1")
            .await;

    let next_handles: Vec<ElementHandle> =
        ElementHandle::find_by_accessible_label(&main_window, "Next").collect();
    assert_eq!(next_handles.len(), 1);
    assert!(next_handles[0].is_valid());
    click_element(&next_handles[0]).await;

    let skipped =
        wait_until(|| main_window.global::<PlayerProps>().get_current_song().title == "Track 2")
            .await;
    assert!(skipped);
}

#[tracing::instrument(level = "debug", skip_all)]
async fn do_playback_skip_previous(main_window: MainWindow, state_manager: StateManager) {
    let database = state_manager.get_database();
    let song1 = create_test_song("s_prev1", "Track 1", "Album", "Artist");
    let song2 = create_test_song("s_prev2", "Track 2", "Album", "Artist");
    database
        .insert_songs(vec![song1.clone(), song2.clone()])
        .await
        .unwrap();

    {
        let ph = state_manager.get_player_handler();
        ph.play_now(vec![song1.clone(), song2.clone()]).await;
        ph.next().await;
    }

    let _ =
        wait_until(|| main_window.global::<PlayerProps>().get_current_song().title == "Track 2")
            .await;

    let prev_handles: Vec<ElementHandle> =
        ElementHandle::find_by_accessible_label(&main_window, "Previous").collect();
    assert_eq!(prev_handles.len(), 1);
    assert!(prev_handles[0].is_valid());
    click_element(&prev_handles[0]).await;

    let skipped =
        wait_until(|| main_window.global::<PlayerProps>().get_current_song().title == "Track 1")
            .await;
    assert!(skipped);
}

#[tracing::instrument(level = "debug", skip_all)]
async fn do_playback_toggle_shuffle(main_window: MainWindow, _state_manager: StateManager) {
    let shuffle_handles: Vec<ElementHandle> =
        ElementHandle::find_by_accessible_label(&main_window, "Shuffle").collect();
    assert_eq!(shuffle_handles.len(), 1);
    assert!(shuffle_handles[0].is_valid());
    click_element(&shuffle_handles[0]).await;
}

#[tracing::instrument(level = "debug", skip_all)]
async fn do_playback_toggle_repeat(main_window: MainWindow, _state_manager: StateManager) {
    let initial_mode = main_window.global::<PlayerProps>().get_repeat_mode();

    let repeat_handles: Vec<ElementHandle> =
        ElementHandle::find_by_accessible_label(&main_window, "Repeat").collect();
    assert_eq!(repeat_handles.len(), 1);
    assert!(repeat_handles[0].is_valid());
    click_element(&repeat_handles[0]).await;

    let toggled =
        wait_until(|| main_window.global::<PlayerProps>().get_repeat_mode() != initial_mode).await;
    assert!(toggled);
}

#[tracing::instrument(level = "debug", skip_all)]
async fn do_playback_volume_and_mute(main_window: MainWindow, state_manager: StateManager) {
    let _initial_volume = {
        let player_handler = state_manager.get_player_handler();
        player_handler.get_volume().await
    };

    main_window
        .global::<BottomBarCallbacks>()
        .invoke_set_volume(42);

    let start = std::time::Instant::now();
    let mut changed = false;
    while start.elapsed() < Duration::from_secs(5) {
        let ph = state_manager.get_player_handler();
        if ph.get_volume().await == 42 {
            changed = true;
            break;
        }
        drop(ph);
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert!(changed);

    let mute_handles: Vec<ElementHandle> =
        ElementHandle::find_by_accessible_label(&main_window, "Mute").collect();
    assert_eq!(mute_handles.len(), 1);
    assert!(mute_handles[0].is_valid());
    click_element(&mute_handles[0]).await;

    let start = std::time::Instant::now();
    let mut muted = false;
    while start.elapsed() < Duration::from_secs(5) {
        let ph = state_manager.get_player_handler();
        if ph.get_volume().await == 0 {
            muted = true;
            break;
        }
        drop(ph);
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert!(muted);

    let unmute_handles: Vec<ElementHandle> =
        ElementHandle::find_by_accessible_label(&main_window, "Unmute").collect();
    assert_eq!(unmute_handles.len(), 1);
    assert!(unmute_handles[0].is_valid());
}

#[tracing::instrument(level = "debug", skip_all)]
async fn do_playback_seek_debounced(main_window: MainWindow, state_manager: StateManager) {
    let database = state_manager.get_database();
    let song = create_test_song("s_seek_deb", "Seek Debounce Track", "Album", "Artist");
    database.insert_songs(vec![song.clone()]).await.unwrap();

    main_window
        .global::<AppCallbacks>()
        .invoke_active_page_changed(Pages::AllSongs);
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

    let player_handler = state_manager.get_player_handler();
    let seeks = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    let seeks_clone = seeks.clone();
    player_handler.player_data.on_seeked.listen(move |pos| {
        seeks_clone.lock().unwrap().push(pos);
    });

    main_window
        .global::<BottomBarCallbacks>()
        .invoke_seek(10_000);
    main_window
        .global::<BottomBarCallbacks>()
        .invoke_seek(20_000);
    main_window
        .global::<BottomBarCallbacks>()
        .invoke_seek(30_000);

    assert!(seeks.lock().unwrap().is_empty());

    let seeked = wait_until(|| !seeks.lock().unwrap().is_empty()).await;
    assert!(seeked);

    let recorded = seeks.lock().unwrap().clone();
    assert_eq!(recorded, vec![Duration::from_secs(30)]);
}

#[tracing::instrument(level = "debug", skip_all)]
async fn do_now_playing_extension_icon_adjacent_to_title(
    main_window: MainWindow,
    _state_manager: StateManager,
) {
    main_window
        .window()
        .set_size(slint::LogicalSize::new(1200.0, 800.0));
    let mut song = create_test_song("s_ext", "Short", "Album", "Artist");
    if let Some(ref mut inner) = song.song {
        inner.extension = Some("test.ext".to_string());
    }
    main_window
        .global::<PlayerProps>()
        .set_current_song(SongModel::from(song));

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
        "Extension icon should sit next to title (title_right={title_right}, icon_x={icon_x})"
    );
}

integration_test!(
    test_playback_play_song => do_playback_play_song,
    test_playback_pause_song => do_playback_pause_song,
    test_playback_resume_song => do_playback_resume_song,
    test_playback_skip_next => do_playback_skip_next,
    test_playback_skip_previous => do_playback_skip_previous,
    test_playback_toggle_shuffle => do_playback_toggle_shuffle,
    test_playback_toggle_repeat => do_playback_toggle_repeat,
    test_playback_volume_and_mute => do_playback_volume_and_mute,
    test_playback_seek_debounced => do_playback_seek_debounced,
    test_now_playing_extension_icon_adjacent_to_title => do_now_playing_extension_icon_adjacent_to_title,
);
