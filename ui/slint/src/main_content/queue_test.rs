use std::{sync::Arc, time::Duration};

use assertables::{assert_len_eq_x, assert_ok};
use i_slint_backend_testing::ElementHandle;
use rstest::rstest;
use slint::{ComponentHandle, Model, ModelRc, VecModel};
use songs_proto::moosync::types::{
    AnalyticsQueryOptions, InnerSong, LyricLine, Lyrics, PlaybackSource, PlaybackUrl, Playlist,
    Song,
};
use state_manager::StateManager;
use tracing_test::traced_test;
#[cfg(target_os = "android")]
use types::android::AndroidJNIContext;
use types::{
    player::{AudioCacheContext, AudioCacheStatus, CachedStream},
    plugin::PluginContext,
    subscription::SubscriberList,
};

use crate::{
    AppCallbacks, ContextMenuCallbacks, MainWindow, QueuePageProps, SongModel, WindowInfo,
    main_content::{lyrics_timeline::PreparedLyrics, queue::QueuePageHandler},
    pages::PageHandler,
    test_utils::{TestSlintSmContext, main_window, state_manager_fixture},
    utils::save_queue,
};

#[rstest]
#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_queue_page_handler_initialize(
    main_window: MainWindow,
    state_manager_fixture: TestSlintSmContext,
) {
    let TestSlintSmContext { sm, .. } = state_manager_fixture;
    let song1 = Song {
        song: Some(InnerSong {
            id: Some("q_song_1".into()),
            title: Some("Queue Song 1".into()),
            path: Some("/music/q1.mp3".into()),
            ..Default::default()
        }),
        ..Default::default()
    };
    let song2 = Song {
        song: Some(InnerSong {
            id: Some("q_song_2".into()),
            title: Some("Queue Song 2".into()),
            path: Some("/music/q2.mp3".into()),
            ..Default::default()
        }),
        ..Default::default()
    };
    {
        let ph = sm.get_player_handler();
        ph.add_to_queue(vec![song1, song2]).await;
    }

    let main_window = main_window;
    let state_manager = sm.clone();
    let handler = QueuePageHandler::new(&main_window, &state_manager);
    handler.initialize();

    main_window
        .global::<AppCallbacks>()
        .invoke_play_queue_index(1);
    tokio::time::sleep(Duration::from_millis(50)).await;
    {
        let ph = sm.get_player_handler();
        assert_eq!(ph.player_data.get_current_idx(), 1);
    }

    main_window
        .global::<AppCallbacks>()
        .invoke_remove_from_queue(0);
    tokio::time::sleep(Duration::from_millis(50)).await;
    {
        let ph = sm.get_player_handler();
        assert_eq!(ph.player_data.get_queue().len(), 1);
    }

    main_window.global::<AppCallbacks>().invoke_clear_queue();
    tokio::time::sleep(Duration::from_millis(50)).await;
    {
        let ph = sm.get_player_handler();
        assert_eq!(ph.player_data.get_queue().len(), 0);
    }
}

#[rstest]
#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_queue_save_queue_as_playlist(state_manager_fixture: TestSlintSmContext) {
    let TestSlintSmContext { sm, .. } = state_manager_fixture;
    let song = Song {
        song: Some(InnerSong {
            id: Some("song_queue_1".into()),
            title: Some("Queue Song 1".into()),
            path: Some("/music/test1.mp3".into()),
            ..Default::default()
        }),
        ..Default::default()
    };
    {
        let ph = sm.get_player_handler();
        ph.add_to_queue(vec![song]).await;
    }

    let queue = sm.get_player_handler().player_data.get_queue().to_vec();
    save_queue(
        &sm,
        "My Saved Queue".into(),
        "My Description".into(),
        String::new(),
        queue,
    )
    .await;

    let db = sm.get_database();
    let playlists_res = db.get_playlists(Playlist::default(), false).await;

    assert_ok!(playlists_res.as_ref());
    let playlists = playlists_res.unwrap();
    assert_len_eq_x!(&playlists, 1);
    assert_eq!(playlists[0].playlist_name, "My Saved Queue");
    assert_eq!(
        playlists[0].playlist_desc,
        Some("My Description".to_string())
    );
}

#[rstest]
#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_queue_remove_currently_playing_song(
    main_window: MainWindow,
    state_manager_fixture: TestSlintSmContext,
) {
    let TestSlintSmContext { sm, .. } = state_manager_fixture;
    let song1 = Song {
        song: Some(InnerSong {
            id: Some("q_song_1".into()),
            title: Some("Queue Song 1".into()),
            path: Some("/music/q1.mp3".into()),
            playback_url: Some(PlaybackUrl {
                url: "https://example.com/q1.mp3".into(),
                ..Default::default()
            }),
            ..Default::default()
        }),
        ..Default::default()
    };
    let song2 = Song {
        song: Some(InnerSong {
            id: Some("q_song_2".into()),
            title: Some("Queue Song 2".into()),
            path: Some("/music/q2.mp3".into()),
            playback_url: Some(PlaybackUrl {
                url: "https://example.com/q2.mp3".into(),
                ..Default::default()
            }),
            ..Default::default()
        }),
        ..Default::default()
    };
    let player_handler = sm.get_player_handler();
    player_handler.add_to_queue(vec![song1, song2]).await;

    let main_window = main_window;
    let state_manager = sm.clone();
    let handler = QueuePageHandler::new(&main_window, &state_manager);
    handler.initialize();

    player_handler.play_index(0).await;
    tokio::time::sleep(Duration::from_millis(50)).await;
    assert_eq!(
        player_handler
            .player_data
            .current_song()
            .and_then(|s| s.song)
            .and_then(|s| s.id),
        Some("q_song_1".to_string())
    );

    main_window
        .global::<AppCallbacks>()
        .invoke_remove_from_queue(0);
    tokio::time::sleep(Duration::from_millis(100)).await;

    assert_eq!(player_handler.player_data.get_queue().len(), 1);
    assert_eq!(
        player_handler
            .player_data
            .current_song()
            .and_then(|s| s.song)
            .and_then(|s| s.id),
        Some("q_song_2".to_string())
    );
}

#[rstest]
#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_queue_page_handler_move_item_and_save_queue(
    main_window: MainWindow,
    state_manager_fixture: TestSlintSmContext,
) {
    let TestSlintSmContext { sm, .. } = state_manager_fixture;
    let song1 = Song {
        song: Some(InnerSong {
            id: Some("q_move_1".into()),
            title: Some("Move 1".into()),
            path: Some("/music/m1.mp3".into()),
            ..Default::default()
        }),
        ..Default::default()
    };
    let song2 = Song {
        song: Some(InnerSong {
            id: Some("q_move_2".into()),
            title: Some("Move 2".into()),
            path: Some("/music/m2.mp3".into()),
            ..Default::default()
        }),
        ..Default::default()
    };
    let player_handler = sm.get_player_handler();
    player_handler.add_to_queue(vec![song1, song2]).await;

    let main_window = main_window;
    let state_manager = sm.clone();
    let handler = QueuePageHandler::new(&main_window, &state_manager);
    handler.initialize();

    main_window
        .global::<AppCallbacks>()
        .invoke_move_queue_item("0".into(), 1);
    tokio::time::sleep(Duration::from_millis(50)).await;

    let queue = player_handler.player_data.get_queue();
    assert_eq!(queue.len(), 2);
    assert_eq!(
        queue[0].song.as_ref().and_then(|s| s.id.as_deref()),
        Some("q_move_2")
    );

    main_window
        .global::<AppCallbacks>()
        .invoke_save_queue_as_playlist(
            "Saved Q".into(),
            "Q Desc".into(),
            "".into(),
            slint::ModelRc::default(),
        );
    tokio::time::sleep(Duration::from_millis(50)).await;
}

#[rstest]
#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_queue_page_handler_data_transfer(
    main_window: MainWindow,
    state_manager_fixture: TestSlintSmContext,
) {
    let TestSlintSmContext { sm, .. } = state_manager_fixture;
    let main_window = main_window;
    let state_manager = sm;
    let handler = QueuePageHandler::new(&main_window, &state_manager);
    handler.initialize();

    let callbacks = main_window.global::<AppCallbacks>();
    let transfer = callbacks.invoke_string_to_transfer("dragged_song".into());
    let extracted = callbacks.invoke_transfer_to_string(transfer);

    assert_eq!(extracted.as_str(), "dragged_song");
}

#[rstest]
#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_queue_page_handler_context_menu(
    main_window: MainWindow,
    state_manager_fixture: TestSlintSmContext,
) {
    let TestSlintSmContext { sm, .. } = state_manager_fixture;
    let song = Song {
        song: Some(InnerSong {
            id: Some("ctx_q_1".into()),
            title: Some("Ctx Queue 1".into()),
            ..Default::default()
        }),
        ..Default::default()
    };
    let player_handler = sm.get_player_handler();
    player_handler.add_to_queue(vec![song]).await;

    let main_window = main_window;
    let state_manager = sm;
    let handler = QueuePageHandler::new(&main_window, &state_manager);
    handler.initialize();

    let song_model = SongModel {
        id: "ctx_q_1".into(),
        title: "Ctx Queue 1".into(),
        ..Default::default()
    };
    let song_models = slint::ModelRc::new(slint::VecModel::from(vec![song_model]));

    let menu_callbacks = main_window.global::<ContextMenuCallbacks>();
    let items = menu_callbacks.invoke_get_queue_menu_items(song_models.clone(), 0, false);
    assert!(items.row_count() > 0);

    menu_callbacks.invoke_queue_action(song_models.clone(), 0, false, "play_now".into());
    tokio::time::sleep(Duration::from_millis(50)).await;
    assert_eq!(player_handler.player_data.get_current_idx(), 0);

    menu_callbacks.invoke_queue_action(song_models.clone(), 0, false, "remove_from_queue".into());
    tokio::time::sleep(Duration::from_millis(50)).await;
    assert_eq!(player_handler.player_data.get_queue().len(), 0);
}

#[rstest]
#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_queue_autoplay_context_menu_actions(
    main_window: MainWindow,
    state_manager_fixture: TestSlintSmContext,
) {
    let TestSlintSmContext {
        _temp_dir,
        sm: state_manager,
    } = state_manager_fixture;
    let autoplay_song_1 = Song {
        song: Some(InnerSong {
            id: Some("ap_ctx_1".to_string()),
            title: Some("Autoplay Track 1".to_string()),
            ..Default::default()
        }),
        ..Default::default()
    };
    let autoplay_song_2 = Song {
        song: Some(InnerSong {
            id: Some("ap_ctx_2".to_string()),
            title: Some("Autoplay Track 2".to_string()),
            ..Default::default()
        }),
        ..Default::default()
    };
    let autoplay_song_3 = Song {
        song: Some(InnerSong {
            id: Some("ap_ctx_3".to_string()),
            title: Some("Autoplay Track 3".to_string()),
            ..Default::default()
        }),
        ..Default::default()
    };
    state_manager
        .get_player_handler()
        .player_data
        .set_autoplay_queue(vec![
            autoplay_song_1.clone(),
            autoplay_song_2.clone(),
            autoplay_song_3.clone(),
        ]);
    drop(state_manager);

    let test_dir = _temp_dir.path().to_path_buf();
    let restarted = StateManager::new_with_context(PluginContext {
        data_dir: test_dir.clone(),
        cache_dir: test_dir.clone(),
        tmp_dir: test_dir,
        #[cfg(target_os = "android")]
        android_context: AndroidJNIContext::default(),
    })
    .expect("failed to restart state manager");
    let player_handler = restarted.get_player_handler();
    let handler = QueuePageHandler::new(&main_window, &restarted);
    handler.initialize();
    let model_1 = ModelRc::new(VecModel::from(vec![SongModel::from(autoplay_song_1)]));
    let model_2 = ModelRc::new(VecModel::from(vec![SongModel::from(autoplay_song_2)]));
    let model_3 = ModelRc::new(VecModel::from(vec![SongModel::from(autoplay_song_3)]));

    let menu_callbacks = main_window.global::<ContextMenuCallbacks>();
    let items = menu_callbacks.invoke_get_queue_menu_items(model_1.clone(), 0, true);
    let has_not_interested = (0..items.row_count()).any(|i| {
        items
            .row_data(i)
            .is_some_and(|item| item.action_id == "not_interested")
    });
    assert!(has_not_interested);

    menu_callbacks.invoke_queue_action(model_1, 0, true, "not_interested".into());
    tokio::time::sleep(Duration::from_millis(80)).await;
    let remaining_after_dismiss = player_handler.autoplay.get_queue();
    assert_eq!(remaining_after_dismiss.len(), 2);
    assert_eq!(
        remaining_after_dismiss[0]
            .song
            .as_ref()
            .and_then(|s| s.id.as_deref()),
        Some("ap_ctx_2")
    );
    let analytics = restarted
        .get_database()
        .get_song_analytics(AnalyticsQueryOptions::default())
        .await
        .unwrap();
    let dismissed = analytics
        .songs
        .iter()
        .find(|entry| entry.song_id == "ap_ctx_1");
    assert_eq!(dismissed.map(|entry| entry.feedback), Some(-1));

    menu_callbacks.invoke_queue_action(model_2, 0, true, "remove_from_queue".into());
    tokio::time::sleep(Duration::from_millis(80)).await;
    let remaining_after_remove = player_handler.autoplay.get_queue();
    assert_eq!(remaining_after_remove.len(), 1);
    assert_eq!(
        remaining_after_remove[0]
            .song
            .as_ref()
            .and_then(|s| s.id.as_deref()),
        Some("ap_ctx_3")
    );

    menu_callbacks.invoke_queue_action(model_3, 0, true, "play_now".into());
    tokio::time::sleep(Duration::from_millis(80)).await;
    assert_eq!(player_handler.autoplay.get_queue().len(), 0);
    assert_eq!(
        player_handler
            .player_data
            .current_song()
            .and_then(|s| s.song)
            .and_then(|s| s.id),
        Some("ap_ctx_3".to_string())
    );
    assert_eq!(
        player_handler.player_data.current_playback_source(),
        PlaybackSource::Autoplay
    );
}

#[rstest]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
fn test_queue_page_handler_update_ui_lyrics_synced_and_empty(main_window: MainWindow) {
    let lyrics = Lyrics {
        is_synced: true,
        lines: vec![
            LyricLine {
                text: "Hello".to_string(),
                time_ms: 1000,
            },
            LyricLine {
                text: "World".to_string(),
                time_ms: 2000,
            },
        ],
        ..Default::default()
    };

    QueuePageHandler::update_ui_lyrics(&main_window, Some(PreparedLyrics::new(lyrics)), -1);

    let props = main_window.global::<QueuePageProps>();
    assert!(props.get_has_lyrics());
    assert!(props.get_is_synced());
    assert_eq!(props.get_lyrics_lines().row_count(), 2);
    assert!(!props.get_lyrics_loading());

    QueuePageHandler::update_ui_lyrics(&main_window, None, -1);
    assert!(!props.get_has_lyrics());
    assert_eq!(props.get_lyrics_lines().row_count(), 0);
}

#[rstest]
#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_queue_page_handler_update_ui_blurred_cover_and_queue(
    main_window: MainWindow,
    state_manager_fixture: TestSlintSmContext,
) {
    let TestSlintSmContext { sm, .. } = state_manager_fixture;
    let song = Song {
        song: Some(InnerSong {
            id: Some("q_blur_1".into()),
            title: Some("Blur 1".into()),
            ..Default::default()
        }),
        ..Default::default()
    };

    QueuePageHandler::update_ui_queue(&main_window, &sm, vec![song]);
    QueuePageHandler::update_ui_blurred_cover(&main_window, &None);

    let props = main_window.global::<QueuePageProps>();
    assert_eq!(props.get_queue().row_count(), 1);
}

#[rstest]
#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_queue_page_handler_on_show_and_hide(
    main_window: MainWindow,
    state_manager_fixture: TestSlintSmContext,
) {
    let TestSlintSmContext { sm, .. } = state_manager_fixture;
    let main_window = main_window;
    let state_manager = sm;
    let handler = QueuePageHandler::new(&main_window, &state_manager);

    handler.on_show();
    assert!(handler.is_visible());

    handler.on_hide();
    assert!(!handler.is_visible());

    handler.clear_queue_ui();

    let props = main_window.global::<QueuePageProps>();
    assert_eq!(props.get_queue().row_count(), 0);
    assert_eq!(props.get_active_idx(), -1);
}

#[rstest]
#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_queue_duplicate_song_active_index(
    main_window: MainWindow,
    state_manager_fixture: TestSlintSmContext,
) {
    let TestSlintSmContext { sm, .. } = state_manager_fixture;
    let song = Song {
        song: Some(InnerSong {
            id: Some("dup_song".into()),
            title: Some("Duplicate Song".into()),
            path: Some("/music/dup.mp3".into()),
            ..Default::default()
        }),
        ..Default::default()
    };
    {
        let ph = sm.get_player_handler();
        ph.add_to_queue(vec![song.clone(), song.clone(), song])
            .await;
    }

    let main_window = main_window;
    let state_manager = sm.clone();
    let handler = QueuePageHandler::new(&main_window, &state_manager);
    handler.initialize();

    main_window
        .global::<AppCallbacks>()
        .invoke_play_queue_index(2);
    tokio::time::sleep(Duration::from_millis(50)).await;

    let ph = sm.get_player_handler();
    assert_eq!(ph.player_data.get_current_idx(), 2);
    assert_eq!(main_window.global::<QueuePageProps>().get_active_idx(), 2);
}

#[rstest]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
fn test_queue_page_handler_update_ui_lyrics_sorts_and_resets_index(main_window: MainWindow) {
    let props = main_window.global::<QueuePageProps>();
    props.set_active_lyric_index(4);
    let lyrics = Lyrics {
        is_synced: true,
        lines: vec![
            LyricLine {
                text: "Second".to_string(),
                time_ms: 3_000,
            },
            LyricLine {
                text: "First".to_string(),
                time_ms: 1_000,
            },
        ],
        ..Default::default()
    };

    QueuePageHandler::update_ui_lyrics(&main_window, Some(PreparedLyrics::new(lyrics)), -1);

    assert_eq!(props.get_active_lyric_index(), -1);
    assert_eq!(
        props
            .get_lyrics_lines()
            .row_data(0)
            .map(|l| l.text.to_string()),
        Some("First".to_string())
    );
    assert_eq!(
        props
            .get_lyrics_lines()
            .row_data(1)
            .map(|l| l.text.to_string()),
        Some("Second".to_string())
    );
}

#[rstest]
#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_synced_lyrics_scroll_with_timestamp(
    main_window: MainWindow,
    state_manager_fixture: TestSlintSmContext,
) {
    let TestSlintSmContext { sm, .. } = state_manager_fixture;
    main_window
        .window()
        .set_size(slint::LogicalSize::new(1200.0, 800.0));
    let window_info = main_window.global::<WindowInfo>();
    window_info.set_window_width(1200.0);
    window_info.set_window_height(800.0);
    window_info.set_window_size(2);
    let handler = QueuePageHandler::new(&main_window, &sm);
    handler.initialize();

    let lines: Vec<LyricLine> = (0..50)
        .map(|i| LyricLine {
            text: format!("Lyric line {i}"),
            time_ms: i * 1000,
        })
        .collect();
    let lyrics = Lyrics {
        is_synced: true,
        lines,
        ..Default::default()
    };

    let props = main_window.global::<QueuePageProps>();
    props.set_show_queue(true);
    props.set_show_lyrics(true);
    QueuePageHandler::update_ui_lyrics(&main_window, Some(PreparedLyrics::new(lyrics)), -1);
    props.set_active_lyric_index(0);

    let line30_initial: Vec<i_slint_backend_testing::ElementHandle> =
        i_slint_backend_testing::ElementHandle::find_by_accessible_label(
            &main_window,
            "Lyric line 30",
        )
        .collect();
    let initial_line30_y = line30_initial.first().map(|h| h.absolute_position().y);

    props.set_active_lyric_index(30);
    i_slint_backend_testing::mock_elapsed_time(Duration::from_millis(50));
    i_slint_backend_testing::mock_elapsed_time(Duration::from_millis(500));

    let line30_after: Vec<i_slint_backend_testing::ElementHandle> =
        i_slint_backend_testing::ElementHandle::find_by_accessible_label(
            &main_window,
            "Lyric line 30",
        )
        .collect();
    assert!(
        !line30_after.is_empty(),
        "Lyric line 30 should be visible in viewport after scrolling"
    );
    let after_y = line30_after[0].absolute_position().y;
    assert!(
        (0.0..800.0).contains(&after_y),
        "Lyric line 30 should be within window viewport after scrolling (after_y={after_y})"
    );
    if let Some(init_y) = initial_line30_y {
        assert!(
            after_y < init_y - 50.0,
            "synced lyrics should scroll upward when timestamp advances (init_y={init_y}, after_y={after_y})"
        );
    }
}

#[rstest]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
fn test_lyrics_view_width_does_not_overlap_queue(main_window: MainWindow) {
    main_window
        .window()
        .set_size(slint::LogicalSize::new(1200.0, 800.0));
    let window_info = main_window.global::<WindowInfo>();
    window_info.set_window_width(1200.0);
    window_info.set_window_height(800.0);
    window_info.set_window_size(2);

    let lyrics = Lyrics {
        is_synced: true,
        lines: vec![LyricLine {
            text: "Sample lyric line".to_string(),
            time_ms: 1000,
        }],
        ..Default::default()
    };

    let props = main_window.global::<QueuePageProps>();
    props.set_show_queue(true);
    props.set_show_lyrics(true);
    QueuePageHandler::update_ui_lyrics(&main_window, Some(PreparedLyrics::new(lyrics)), -1);

    let lyrics_heading: Vec<i_slint_backend_testing::ElementHandle> =
        i_slint_backend_testing::ElementHandle::find_by_accessible_label(&main_window, "Lyrics")
            .collect();
    let offset_btn: Vec<i_slint_backend_testing::ElementHandle> =
        i_slint_backend_testing::ElementHandle::find_by_accessible_label(&main_window, "+100ms")
            .collect();
    let save_queue_btn: Vec<i_slint_backend_testing::ElementHandle> =
        i_slint_backend_testing::ElementHandle::find_by_accessible_label(
            &main_window,
            "Save as playlist",
        )
        .collect();

    assert!(!lyrics_heading.is_empty());
    assert!(!offset_btn.is_empty());
    assert!(!save_queue_btn.is_empty());

    let heading_bottom = lyrics_heading[0].absolute_position().y + lyrics_heading[0].size().height;
    let offset_top = offset_btn[0].absolute_position().y;
    assert!(
        offset_top >= heading_bottom,
        "offset buttons (y={offset_top}) should be below lyrics heading (bottom={heading_bottom})"
    );

    let offset_right = offset_btn[0].absolute_position().x + offset_btn[0].size().width;
    let queue_left = save_queue_btn[0].absolute_position().x;
    assert!(
        offset_right < queue_left,
        "lyrics offset buttons (right={offset_right}) should not overlap queue (left={queue_left})"
    );
}

#[rstest]
#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_queue_page_autoplay_ui_update_and_clear(
    main_window: MainWindow,
    state_manager_fixture: TestSlintSmContext,
) {
    let TestSlintSmContext {
        sm: state_manager, ..
    } = state_manager_fixture;
    let handler = QueuePageHandler::new(&main_window, &state_manager);
    handler.initialize();

    let rec1 = Song {
        song: Some(InnerSong {
            id: Some("auto_1".to_string()),
            title: Some("Auto Song 1".to_string()),
            ..Default::default()
        }),
        ..Default::default()
    };
    QueuePageHandler::update_ui_autoplay_queue(&main_window, &state_manager, vec![rec1]);

    let props = main_window.global::<QueuePageProps>();
    assert_eq!(props.get_autoplay_queue().row_count(), 1);
    assert_eq!(
        props.get_autoplay_queue().row_data(0).unwrap().title,
        "Auto Song 1"
    );

    handler.clear_queue_ui();
    assert_eq!(props.get_autoplay_queue().row_count(), 0);
}

#[rstest]
#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_queue_page_is_autoplay_transfer_and_drag(
    main_window: MainWindow,
    state_manager_fixture: TestSlintSmContext,
) {
    let TestSlintSmContext {
        sm: state_manager, ..
    } = state_manager_fixture;
    let handler = QueuePageHandler::new(&main_window, &state_manager);
    handler.initialize();

    let callbacks = main_window.global::<AppCallbacks>();
    assert!(callbacks.invoke_is_autoplay_transfer("autoplay:0".into()));
    assert!(!callbacks.invoke_is_autoplay_transfer("0".into()));
}

#[rstest]
#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_queue_page_rearrange_preserves_loaded_images(
    main_window: MainWindow,
    state_manager_fixture: TestSlintSmContext,
) {
    let TestSlintSmContext {
        sm: state_manager, ..
    } = state_manager_fixture;
    let song1 = Song {
        song: Some(InnerSong {
            id: Some("rearrange_s1".into()),
            title: Some("Song 1".into()),
            song_cover_path_low: Some("http://example.com/cover1.jpg".into()),
            ..Default::default()
        }),
        ..Default::default()
    };
    let song2 = Song {
        song: Some(InnerSong {
            id: Some("rearrange_s2".into()),
            title: Some("Song 2".into()),
            song_cover_path_low: Some("http://example.com/cover2.jpg".into()),
            ..Default::default()
        }),
        ..Default::default()
    };

    QueuePageHandler::update_ui_queue(
        &main_window,
        &state_manager,
        vec![song1.clone(), song2.clone()],
    );
    let props = main_window.global::<QueuePageProps>();
    {
        let queue_model = props.get_queue();
        let lazy_model = queue_model
            .as_any()
            .downcast_ref::<crate::utils::LazySongVecModel<SongModel>>()
            .expect("queue must use LazySongVecModel");
        let img1 =
            slint::Image::from_rgba8(slint::SharedPixelBuffer::<slint::Rgba8Pixel>::new(2, 2));
        let img2 =
            slint::Image::from_rgba8(slint::SharedPixelBuffer::<slint::Rgba8Pixel>::new(3, 3));
        lazy_model.set_row_image_for_test(0, img1);
        lazy_model.set_row_image_for_test(1, img2);
    }

    QueuePageHandler::update_ui_queue(&main_window, &state_manager, vec![song2, song1]);

    let updated_queue = props.get_queue();
    assert_eq!(updated_queue.row_count(), 2);
    let row0 = updated_queue.row_data(0).unwrap();
    let row1 = updated_queue.row_data(1).unwrap();
    assert_eq!(row0.id, "rearrange_s2");
    assert_eq!(row1.id, "rearrange_s1");
    assert_eq!(
        (
            row0.coverPathLow.size().width,
            row0.coverPathLow.size().height
        ),
        (3, 3)
    );
    assert_eq!(
        (
            row1.coverPathLow.size().width,
            row1.coverPathLow.size().height
        ),
        (2, 2)
    );
}

#[rstest]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
fn test_lyrics_consistent_line_margin_across_multiline_text(main_window: MainWindow) {
    main_window
        .window()
        .set_size(slint::LogicalSize::new(1200.0, 800.0));
    let window_info = main_window.global::<WindowInfo>();
    window_info.set_window_width(1200.0);
    window_info.set_window_height(800.0);
    window_info.set_window_size(2);
    let props = main_window.global::<QueuePageProps>();
    props.set_show_queue(true);
    props.set_show_lyrics(true);
    let texts = [
        "Short line A",
        "Short line B",
        "This is a long lyric line that wraps across multiple visual text lines inside the desktop lyrics panel",
        "Another long lyric line that also wraps across multiple visual text lines right below the first",
        "Short line C",
    ];
    let lines: Vec<LyricLine> = texts
        .iter()
        .enumerate()
        .map(|(index, text)| LyricLine {
            text: (*text).to_string(),
            time_ms: index as i64 * 1000,
        })
        .collect();
    let lyrics = Lyrics {
        is_synced: true,
        lines,
        ..Default::default()
    };

    QueuePageHandler::update_ui_lyrics(&main_window, Some(PreparedLyrics::new(lyrics)), -1);
    i_slint_backend_testing::mock_elapsed_time(Duration::from_millis(50));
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

    assert!(rects[2].1 > rects[0].1 * 1.5);
    assert!(rects[3].1 > rects[0].1 * 1.5);
    assert!(gaps.iter().all(|gap| *gap >= 12.0));
    assert!((gaps[0] - gaps[1]).abs() <= 1.0);
    assert!((gaps[1] - gaps[2]).abs() <= 1.0);
    assert!((gaps[2] - gaps[3]).abs() <= 1.0);
}

#[rstest]
#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_queue_page_handler_initializes_playback_source(
    main_window: MainWindow,
    state_manager_fixture: TestSlintSmContext,
) {
    let TestSlintSmContext { sm, .. } = state_manager_fixture;
    let song = Song {
        song: Some(InnerSong {
            id: Some("ps_init_1".into()),
            title: Some("Source Song".into()),
            playback_url: Some(songs_proto::moosync::types::PlaybackUrl {
                url: "https://example.com/ps_init_1.mp3".into(),
                ..Default::default()
            }),
            extension: Some("ext.test".into()),
            ..Default::default()
        }),
        ..Default::default()
    };
    let player_handler = sm.get_player_handler();
    player_handler.play_now(vec![song]).await;
    let expected = player_handler.get_playback_source();

    let handler = QueuePageHandler::new(&main_window, &sm);
    handler.initialize();

    assert!(!expected.is_empty());
    assert_eq!(
        main_window
            .global::<QueuePageProps>()
            .get_playback_source()
            .as_str(),
        expected
    );
}

#[rstest]
#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_queue_page_handler_initializes_and_updates_cache_status(
    main_window: MainWindow,
    state_manager_fixture: TestSlintSmContext,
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

    let TestSlintSmContext { sm, .. } = state_manager_fixture;
    let notifier = SubscriberList::new();
    let player_handler = sm.get_player_handler();
    player_handler.set_audio_cache_context(Arc::new(MockCacheContext {
        notifier: notifier.clone(),
    }));
    let song = Song {
        song: Some(InnerSong {
            id: Some("cs_init_1".into()),
            title: Some("Cache Song".into()),
            playback_url: Some(songs_proto::moosync::types::PlaybackUrl {
                url: "https://example.com/cs_init_1.mp3".into(),
                cache_key: Some("cs_init_key".into()),
                ..Default::default()
            }),
            ..Default::default()
        }),
        ..Default::default()
    };
    player_handler.play_now(vec![song]).await;

    let handler = QueuePageHandler::new(&main_window, &sm);
    handler.initialize();
    let initial = main_window
        .global::<QueuePageProps>()
        .get_cache_status()
        .to_string();
    notifier.emit(("cs_init_key".to_string(), AudioCacheStatus::Cached));

    assert_eq!(initial, "Cache: Downloading");
    assert_eq!(player_handler.get_cache_status(), "Cache: Cached");
}
