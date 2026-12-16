use std::{sync::Arc, time::Duration};

use i_slint_backend_testing::ElementHandle;
use slint::{ComponentHandle, Model, ModelRc, VecModel};
use slint_app::{
    AppCallbacks, MainWindow, QueuePageProps, SavePlaylistState, SongModel, WindowInfo,
    test_utils::integration::{
        click_element, create_test_song, integration_test, wait_until, wait_until_timeout,
    },
};
use songs_proto::{
    duration_proto::google::protobuf::Duration as ProtoDuration,
    moosync::types::{LyricLine, Lyrics},
};
use state_manager::StateManager;
use tracing::Instrument;
use types::{
    player::{AudioCacheContext, AudioCacheStatus, CachedStream},
    subscription::SubscriberList,
};

#[tracing::instrument(level = "debug", skip_all)]
async fn do_queue_toggle_overlay(main_window: MainWindow, _state_manager: StateManager) {
    let found =
        wait_until(|| ElementHandle::find_by_accessible_label(&main_window, "Queue").count() > 0)
            .await;
    assert!(found);

    let queue_handles: Vec<ElementHandle> =
        ElementHandle::find_by_accessible_label(&main_window, "Queue").collect();
    assert!(!queue_handles.is_empty());
    assert!(queue_handles[0].is_valid());
    click_element(&queue_handles[0]).await;

    let opened = wait_until(|| main_window.global::<QueuePageProps>().get_show_queue()).await;
    assert!(opened);

    click_element(&queue_handles[0]).await;
    let closed = wait_until(|| !main_window.global::<QueuePageProps>().get_show_queue()).await;
    assert!(closed);
}

#[tracing::instrument(level = "debug", skip_all)]
async fn do_queue_display_items(main_window: MainWindow, state_manager: StateManager) {
    let s1 = create_test_song("q1", "Queue Track 1", "Album Q", "Artist Q");
    let s2 = create_test_song("q2", "Queue Track 2", "Album Q", "Artist Q");

    {
        let ph = state_manager.get_player_handler();
        ph.add_to_queue(vec![s1.clone(), s2.clone()]).await;
    }

    main_window
        .global::<QueuePageProps>()
        .set_queue(ModelRc::new(VecModel::from(vec![
            SongModel::from(s1),
            SongModel::from(s2),
        ])));

    main_window.global::<QueuePageProps>().set_show_queue(true);
    main_window
        .global::<AppCallbacks>()
        .invoke_queue_toggled(true);

    let loaded = wait_until(|| {
        let q = main_window.global::<QueuePageProps>().get_queue();
        q.row_count() == 2
            && q.row_data(0).is_some_and(|s| s.title == "Queue Track 1")
            && q.row_data(1).is_some_and(|s| s.title == "Queue Track 2")
    })
    .await;
    assert!(loaded);

    let found1 = wait_until(|| {
        ElementHandle::find_by_accessible_label(&main_window, "Queue Track 1").count() > 0
    })
    .await;
    assert!(found1);

    let handles1: Vec<ElementHandle> =
        ElementHandle::find_by_accessible_label(&main_window, "Queue Track 1").collect();
    assert_eq!(handles1.len(), 1);
    assert!(handles1[0].is_valid());

    let found2 = wait_until(|| {
        ElementHandle::find_by_accessible_label(&main_window, "Queue Track 2").count() > 0
    })
    .await;
    assert!(found2);

    let handles2: Vec<ElementHandle> =
        ElementHandle::find_by_accessible_label(&main_window, "Queue Track 2").collect();
    assert_eq!(handles2.len(), 1);
    assert!(handles2[0].is_valid());
}

#[tracing::instrument(level = "debug", skip_all)]
async fn do_queue_remove_item(main_window: MainWindow, state_manager: StateManager) {
    let s1 = create_test_song("qr1", "Remove Track 1", "Album", "Artist");
    let s2 = create_test_song("qr2", "Remove Track 2", "Album", "Artist");

    {
        let ph = state_manager.get_player_handler();
        ph.add_to_queue(vec![s1.clone(), s2.clone()]).await;
    }

    main_window
        .global::<QueuePageProps>()
        .set_queue(ModelRc::new(VecModel::from(vec![
            SongModel::from(s1),
            SongModel::from(s2.clone()),
        ])));
    main_window.global::<QueuePageProps>().set_show_queue(true);
    main_window
        .global::<AppCallbacks>()
        .invoke_queue_toggled(true);

    let _ = wait_until(|| {
        main_window
            .global::<QueuePageProps>()
            .get_queue()
            .row_count()
            == 2
    })
    .await;

    main_window
        .global::<AppCallbacks>()
        .invoke_remove_from_queue(0);

    main_window
        .global::<QueuePageProps>()
        .set_queue(ModelRc::new(VecModel::from(vec![SongModel::from(s2)])));

    let removed = wait_until(|| {
        let q = main_window.global::<QueuePageProps>().get_queue();
        q.row_count() == 1 && q.row_data(0).is_some_and(|s| s.title == "Remove Track 2")
    })
    .await;
    assert!(removed);

    let not_found = wait_until(|| {
        !ElementHandle::find_by_accessible_label(&main_window, "Remove Track 1")
            .any(|h| h.is_valid())
    })
    .await;
    assert!(not_found);
}

#[tracing::instrument(level = "debug", skip_all)]
async fn do_queue_clear(main_window: MainWindow, state_manager: StateManager) {
    let s1 = create_test_song("qc1", "Clear Track 1", "Album", "Artist");

    {
        let ph = state_manager.get_player_handler();
        ph.add_to_queue(vec![s1.clone()]).await;
    }

    main_window
        .global::<QueuePageProps>()
        .set_queue(ModelRc::new(VecModel::from(vec![SongModel::from(s1)])));
    main_window.global::<QueuePageProps>().set_show_queue(true);
    main_window
        .global::<AppCallbacks>()
        .invoke_queue_toggled(true);

    let _ = wait_until(|| {
        main_window
            .global::<QueuePageProps>()
            .get_queue()
            .row_count()
            == 1
    })
    .await;

    let found_clear =
        wait_until(|| ElementHandle::find_by_accessible_label(&main_window, "Clear").count() > 0)
            .await;
    assert!(found_clear);

    let clear_handles: Vec<ElementHandle> =
        ElementHandle::find_by_accessible_label(&main_window, "Clear").collect();
    assert_eq!(clear_handles.len(), 1);
    assert!(clear_handles[0].is_valid());
    click_element(&clear_handles[0]).await;

    let cleared = wait_until(|| {
        main_window
            .global::<QueuePageProps>()
            .get_queue()
            .row_count()
            == 0
    })
    .await;
    assert!(cleared);
}

#[tracing::instrument(level = "debug", skip_all)]
async fn do_queue_save_as_playlist_modal_lifecycle(
    main_window: MainWindow,
    state_manager: StateManager,
) {
    let s = create_test_song("qs", "Queue Song", "Album", "Artist");
    let ph = state_manager.get_player_handler();
    ph.add_to_queue(vec![s.clone()]).await;

    main_window
        .global::<QueuePageProps>()
        .set_queue(ModelRc::new(VecModel::from(vec![SongModel::from(s)])));
    main_window.global::<QueuePageProps>().set_show_queue(true);
    main_window
        .global::<AppCallbacks>()
        .invoke_queue_toggled(true);

    let _ = wait_until(|| main_window.global::<QueuePageProps>().get_show_queue()).await;

    let found_save = wait_until(|| {
        ElementHandle::find_by_accessible_label(&main_window, "Save as playlist").count() > 0
    })
    .await;
    assert!(found_save);

    let save_btn_handles: Vec<ElementHandle> =
        ElementHandle::find_by_accessible_label(&main_window, "Save as playlist").collect();
    assert_eq!(save_btn_handles.len(), 1);
    assert!(save_btn_handles[0].is_valid());
    click_element(&save_btn_handles[0]).await;

    let modal_opened =
        wait_until(|| main_window.global::<SavePlaylistState>().get_show_modal()).await;
    assert!(modal_opened);

    let found_save_modal =
        wait_until(|| ElementHandle::find_by_accessible_label(&main_window, "Save").count() > 0)
            .await;
    assert!(found_save_modal);

    let save_modal_btn: Vec<ElementHandle> =
        ElementHandle::find_by_accessible_label(&main_window, "Save").collect();
    assert_eq!(save_modal_btn.len(), 1);
    assert!(save_modal_btn[0].is_valid());

    main_window
        .global::<SavePlaylistState>()
        .set_show_modal(false);

    let modal_closed =
        wait_until(|| !main_window.global::<SavePlaylistState>().get_show_modal()).await;
    assert!(modal_closed);
}

#[tracing::instrument(level = "debug", skip_all)]
async fn do_queue_lyrics_update_while_open(main_window: MainWindow, state_manager: StateManager) {
    let xl = main_window.global::<WindowInfo>().get_xl();
    main_window.global::<WindowInfo>().set_window_size(xl);
    let song = create_test_song("ql1", "Lyrics Sync Track", "Album L", "Artist L");
    let db = state_manager.get_database();
    db.insert_songs(vec![song.clone()]).await.unwrap();
    let lyrics = Lyrics {
        lines: vec![
            LyricLine {
                text: "First lyric line".into(),
                time_ms: 1_000,
            },
            LyricLine {
                text: "Second lyric line".into(),
                time_ms: 3_000,
            },
            LyricLine {
                text: "Third lyric line".into(),
                time_ms: 5_000,
            },
        ],
        is_synced: true,
        offset: Some(ProtoDuration {
            seconds: 0,
            nanos: 0,
        }),
    };
    db.update_lyrics("ql1", &lyrics).await.unwrap();
    let ph = state_manager.get_player_handler();
    ph.add_to_queue(vec![song]).await;
    let queue_props = main_window.global::<QueuePageProps>();
    queue_props.set_show_lyrics(true);
    queue_props.set_show_queue(true);
    main_window
        .global::<AppCallbacks>()
        .invoke_queue_toggled(true);
    let lyrics_ready = wait_until(|| {
        let props = main_window.global::<QueuePageProps>();
        props.get_has_lyrics()
            && props.get_is_synced()
            && !props.get_lyrics_loading()
            && props.get_lyrics_lines().row_count() == 3
            && ElementHandle::find_by_accessible_label(&main_window, "Show Details").count() == 1
    })
    .await;
    assert!(lyrics_ready);

    let sm_first = state_manager.clone();
    tokio::spawn(
        async move {
            sm_first
                .get_player_handler()
                .player_data
                .on_seeked
                .emit(Duration::from_millis(1_500));
        }
        .in_current_span(),
    )
    .await
    .unwrap();
    let first_updated = wait_until_timeout(Duration::from_secs(3), || {
        main_window
            .global::<QueuePageProps>()
            .get_active_lyric_index()
            == 0
    })
    .await;
    let sm_second = state_manager.clone();
    tokio::spawn(
        async move {
            sm_second
                .get_player_handler()
                .player_data
                .on_seeked
                .emit(Duration::from_millis(3_500));
        }
        .in_current_span(),
    )
    .await
    .unwrap();
    let second_updated = wait_until_timeout(Duration::from_secs(3), || {
        main_window
            .global::<QueuePageProps>()
            .get_active_lyric_index()
            == 1
    })
    .await;

    assert!(first_updated);
    assert!(second_updated);
    assert_eq!(
        main_window
            .global::<QueuePageProps>()
            .get_active_lyric_index(),
        1
    );
    let details_handles: Vec<ElementHandle> =
        ElementHandle::find_by_accessible_label(&main_window, "Show Details").collect();
    assert_eq!(details_handles.len(), 1);
    assert!(details_handles[0].is_valid());
}

#[tracing::instrument(level = "debug", skip_all)]
async fn do_queue_on_show_does_not_fetch_lyrics(
    main_window: MainWindow,
    state_manager: StateManager,
) {
    let song = create_test_song(
        "no_show_fetch_song",
        "No Show Fetch Song",
        "Album",
        "Artist",
    );
    {
        let ph = state_manager.get_player_handler();
        ph.add_to_queue(vec![song.clone()]).await;
        ph.play_index(0).await;
    }
    tokio::time::sleep(Duration::from_millis(200)).await;
    {
        let db = state_manager.get_database();
        db.insert_songs(vec![song]).await.unwrap();
        let lyrics = Lyrics {
            lines: vec![LyricLine {
                time_ms: 1000,
                text: "Should not appear from on_show".into(),
            }],
            is_synced: true,
            ..Default::default()
        };
        db.update_lyrics("no_show_fetch_song", &lyrics)
            .await
            .unwrap();
    }

    let queue_btn = ElementHandle::find_by_accessible_label(&main_window, "Queue")
        .next()
        .unwrap();
    click_element(&queue_btn).await;
    let opened = wait_until(|| main_window.global::<QueuePageProps>().get_show_queue()).await;
    assert!(opened);
    tokio::time::sleep(Duration::from_millis(300)).await;

    let props = main_window.global::<QueuePageProps>();
    assert!(!props.get_has_lyrics());
    assert_eq!(props.get_lyrics_lines().row_count(), 0);
}

#[tracing::instrument(level = "debug", skip_all)]
async fn do_queue_song_change_fetches_lyrics_when_hidden(
    main_window: MainWindow,
    state_manager: StateManager,
) {
    let song = create_test_song(
        "hidden_song_change",
        "Hidden Song Change",
        "Album",
        "Artist",
    );
    {
        let db = state_manager.get_database();
        db.insert_songs(vec![song.clone()]).await.unwrap();
        let lyrics = Lyrics {
            lines: vec![
                LyricLine {
                    time_ms: 1000,
                    text: "Hidden line one".into(),
                },
                LyricLine {
                    time_ms: 5000,
                    text: "Hidden line two".into(),
                },
            ],
            is_synced: true,
            ..Default::default()
        };
        db.update_lyrics("hidden_song_change", &lyrics)
            .await
            .unwrap();
    }
    assert!(!main_window.global::<QueuePageProps>().get_show_queue());

    {
        let ph = state_manager.get_player_handler();
        ph.add_to_queue(vec![song]).await;
        ph.play_index(0).await;
    }
    let fetched = wait_until(|| main_window.global::<QueuePageProps>().get_has_lyrics()).await;

    assert!(fetched);
    let props = main_window.global::<QueuePageProps>();
    assert!(props.get_has_lyrics());
    assert_eq!(props.get_lyrics_lines().row_count(), 2);
}

#[tracing::instrument(level = "debug", skip_all)]
async fn do_queue_playback_source_subtitle(main_window: MainWindow, state_manager: StateManager) {
    let mut song = create_test_song("ps_desktop_1", "Source Track", "Album", "Artist");
    song.song.as_mut().unwrap().extension = Some("app.moosync.test.source".to_string());
    let player_handler = state_manager.get_player_handler();
    player_handler.play_now(vec![song]).await;

    let queue_button = ElementHandle::find_by_accessible_label(&main_window, "Queue")
        .next()
        .unwrap();
    click_element(&queue_button).await;
    let opened = wait_until(|| main_window.global::<QueuePageProps>().get_show_queue()).await;
    assert!(opened);

    let expected_text = player_handler.get_playback_source();
    let prop_updated = wait_until(|| {
        main_window.global::<QueuePageProps>().get_playback_source() == expected_text
    })
    .await;
    let element_visible = wait_until(|| {
        ElementHandle::find_by_accessible_label(&main_window, &expected_text).count() == 1
    })
    .await;

    assert!(expected_text.starts_with("Resolved by: app.moosync.test.source • Player: "));
    assert!(prop_updated);
    assert!(element_visible);
    let handles: Vec<ElementHandle> =
        ElementHandle::find_by_accessible_label(&main_window, &expected_text).collect();
    assert_eq!(handles.len(), 1);
    assert!(handles[0].is_valid());
}

#[tracing::instrument(level = "debug", skip_all)]
async fn do_queue_cache_status_subtitle(main_window: MainWindow, state_manager: StateManager) {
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
    let mut song = create_test_song("cs_desktop_1", "Cache Track", "Album", "Artist");
    song.song.as_mut().unwrap().path = None;
    player_handler.play_now(vec![song]).await;

    let queue_button = ElementHandle::find_by_accessible_label(&main_window, "Queue")
        .next()
        .unwrap();
    click_element(&queue_button).await;
    let opened = wait_until(|| main_window.global::<QueuePageProps>().get_show_queue()).await;
    assert!(opened);

    let downloading_visible = wait_until(|| {
        ElementHandle::find_by_accessible_label(&main_window, "Cache: Downloading").count() == 1
    })
    .await;
    notifier.emit((
        "https://example.com/cs_desktop_1".to_string(),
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
async fn do_queue_prefetched_indicator(main_window: MainWindow, state_manager: StateManager) {
    let mut unprefetched = create_test_song("q_pf_1", "Unprefetched Song", "Album", "Artist");
    unprefetched.song.as_mut().unwrap().playback_url = None;
    let prefetched = create_test_song("q_pf_2", "Prefetched Song", "Album", "Artist");
    let player_handler = state_manager.get_player_handler();
    player_handler
        .play_now(vec![unprefetched, prefetched])
        .await;

    let queue_button = ElementHandle::find_by_accessible_label(&main_window, "Queue")
        .next()
        .unwrap();
    click_element(&queue_button).await;
    let opened = wait_until(|| main_window.global::<QueuePageProps>().get_show_queue()).await;
    assert!(opened);

    let dot_visible = wait_until(|| {
        ElementHandle::find_by_accessible_label(&main_window, "Prefetched").count() == 1
    })
    .await;

    assert!(dot_visible);
    let queue_model = main_window.global::<QueuePageProps>().get_queue();
    assert_eq!(queue_model.row_count(), 2);
    assert!(!queue_model.row_data(0).unwrap().is_prefetched);
    assert!(queue_model.row_data(1).unwrap().is_prefetched);
    assert_eq!(player_handler.player_data.get_queue().len(), 2);
}

#[tracing::instrument(level = "debug", skip_all)]
async fn do_queue_prefetching_indicator(main_window: MainWindow, state_manager: StateManager) {
    let mut unprefetched = create_test_song("q_pf_active", "Prefetching Song", "Album", "Artist");
    unprefetched.song.as_mut().unwrap().playback_url = None;
    let player_handler = state_manager.get_player_handler();
    player_handler.play_now(vec![unprefetched]).await;

    let queue_button = ElementHandle::find_by_accessible_label(&main_window, "Queue")
        .next()
        .unwrap();
    click_element(&queue_button).await;
    let opened = wait_until(|| main_window.global::<QueuePageProps>().get_show_queue()).await;
    assert!(opened);

    let mut active_ids = std::collections::HashSet::new();
    active_ids.insert("q_pf_active".to_string());
    player_handler.on_prefetching_changed().emit(active_ids);
    let dot_visible = wait_until(|| {
        ElementHandle::find_by_accessible_label(&main_window, "Prefetching").count() == 1
    })
    .await;

    assert!(dot_visible);
    let queue_model = main_window.global::<QueuePageProps>().get_queue();
    assert!(queue_model.row_data(0).unwrap().is_prefetching);
}

integration_test!(
    test_queue_toggle_overlay => do_queue_toggle_overlay,
    test_queue_display_items => do_queue_display_items,
    test_queue_remove_item => do_queue_remove_item,
    test_queue_clear => do_queue_clear,
    test_queue_save_as_playlist_modal_lifecycle => do_queue_save_as_playlist_modal_lifecycle,
    test_queue_lyrics_update_while_open => do_queue_lyrics_update_while_open,
    test_queue_on_show_does_not_fetch_lyrics => do_queue_on_show_does_not_fetch_lyrics,
    test_queue_song_change_fetches_lyrics_when_hidden => do_queue_song_change_fetches_lyrics_when_hidden,
    test_queue_playback_source_subtitle => do_queue_playback_source_subtitle,
    test_queue_cache_status_subtitle => do_queue_cache_status_subtitle,
    test_queue_prefetched_indicator => do_queue_prefetched_indicator,
    test_queue_prefetching_indicator => do_queue_prefetching_indicator,
);
