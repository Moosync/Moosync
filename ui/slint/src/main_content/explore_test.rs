use std::collections::HashSet;

use extensions_proto::moosync::types::ExtensionDetail;
use rstest::rstest;
use slint::{ComponentHandle, Model, ModelRc, VecModel};
use songs_proto::moosync::types::{Artist, InnerSong, Song};
use tracing_test::traced_test;

use crate::{
    ExplorePageProps, MainWindow, ProviderRecommendations,
    main_content::{
        explore::ExplorePageHandler,
        explore_feed::{
            PROVIDER_KEY_FOR_YOU, append_for_you_songs, append_recommendation,
            remove_matching_songs,
        },
    },
    pages::PageHandler,
    test_utils::{TestSlintSmContext, main_window, state_manager_fixture},
};

#[rstest]
#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_explore_page_handler_on_show_empty(
    main_window: MainWindow,
    state_manager_fixture: TestSlintSmContext,
) {
    let TestSlintSmContext {
        sm: state_manager, ..
    } = state_manager_fixture;
    let handler = ExplorePageHandler::new(&main_window, &state_manager);

    handler.on_show();
    let count = main_window
        .global::<ExplorePageProps>()
        .get_provider_recommendations()
        .row_count();

    assert_eq!(count, 0);
}

#[rstest]
#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_explore_page_handler_on_hide_preserves_state(
    main_window: MainWindow,
    state_manager_fixture: TestSlintSmContext,
) {
    let TestSlintSmContext {
        sm: state_manager, ..
    } = state_manager_fixture;
    let dummy_recs = vec![
        ProviderRecommendations::default(),
        ProviderRecommendations::default(),
    ];
    main_window
        .global::<ExplorePageProps>()
        .set_provider_recommendations(ModelRc::new(VecModel::from(dummy_recs)));
    let handler = ExplorePageHandler::new(&main_window, &state_manager);

    handler.on_hide();

    let count = main_window
        .global::<ExplorePageProps>()
        .get_provider_recommendations()
        .row_count();
    assert_eq!(count, 2);
}

#[rstest]
#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_explore_page_handler_render_recommendations_and_select_provider(
    main_window: MainWindow,
    state_manager_fixture: TestSlintSmContext,
) {
    let TestSlintSmContext {
        sm: state_manager, ..
    } = state_manager_fixture;
    let handler = ExplorePageHandler::new(&main_window, &state_manager);
    handler.initialize();
    let detail = ExtensionDetail {
        name: "Test Provider".to_string(),
        package_name: "test.provider".to_string(),
        ..Default::default()
    };
    let song = Song {
        song: Some(InnerSong {
            id: Some("rec_song_1".to_string()),
            title: Some("Rec Song".to_string()),
            ..Default::default()
        }),
        ..Default::default()
    };

    append_recommendation(&main_window, &state_manager, (detail, vec![song]));
    main_window
        .global::<ExplorePageProps>()
        .invoke_select_provider("test.provider".into());

    let props = main_window.global::<ExplorePageProps>();
    let recs = props.get_provider_recommendations();
    assert_eq!(recs.row_count(), 1);
    assert_eq!(
        recs.row_data(0).unwrap().provider_name.as_str(),
        "Test Provider"
    );
    assert_eq!(
        recs.row_data(0).unwrap().provider_extension.as_str(),
        "test.provider"
    );
    assert_eq!(props.get_selected_provider_key().as_str(), "test.provider");
    assert_eq!(props.get_active_songs().row_count(), 1);
    assert_eq!(
        props.get_active_subtitle().as_str(),
        "Recommended by Test Provider"
    );
}

#[rstest]
#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_explore_page_handler_remove_matching_songs_updates_visible_feeds(
    main_window: MainWindow,
    state_manager_fixture: TestSlintSmContext,
) {
    let TestSlintSmContext {
        sm: state_manager, ..
    } = state_manager_fixture;
    let detail = ExtensionDetail {
        name: "Provider".to_string(),
        package_name: "prov.a".to_string(),
        ..Default::default()
    };
    let song_keep = Song {
        song: Some(InnerSong {
            id: Some("prov.a:keep".to_string()),
            title: Some("Keep Track".to_string()),
            ..Default::default()
        }),
        artists: vec![Artist {
            artist_name: Some("Artist One".to_string()),
            ..Default::default()
        }],
        ..Default::default()
    };
    let song_dismiss = Song {
        song: Some(InnerSong {
            id: Some("prov.a:drop".to_string()),
            title: Some("Drop Track".to_string()),
            ..Default::default()
        }),
        artists: vec![Artist {
            artist_name: Some("Artist Two".to_string()),
            ..Default::default()
        }],
        ..Default::default()
    };
    append_recommendation(
        &main_window,
        &state_manager,
        (detail, vec![song_keep, song_dismiss]),
    );

    remove_matching_songs(
        &main_window,
        &HashSet::from(["prov.a:drop".to_string()]),
        &HashSet::new(),
    );

    let props = main_window.global::<ExplorePageProps>();
    assert_eq!(props.get_active_songs().row_count(), 1);
    assert_eq!(
        props.get_active_songs().row_data(0).unwrap().id.as_str(),
        "prov.a:keep"
    );
    assert_ne!(
        props.get_selected_provider_key().as_str(),
        PROVIDER_KEY_FOR_YOU
    );
}

#[rstest]
#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_explore_append_for_you_preserves_existing_rows_in_place(
    main_window: MainWindow,
    state_manager_fixture: TestSlintSmContext,
) {
    let TestSlintSmContext {
        sm: state_manager, ..
    } = state_manager_fixture;
    let first_song = Song {
        song: Some(InnerSong {
            id: Some("prov.a:1".to_string()),
            title: Some("Wave 1 Track".to_string()),
            ..Default::default()
        }),
        ..Default::default()
    };
    let second_song = Song {
        song: Some(InnerSong {
            id: Some("prov.b:2".to_string()),
            title: Some("Wave 2 Track".to_string()),
            ..Default::default()
        }),
        ..Default::default()
    };

    append_for_you_songs(&main_window, &state_manager, vec![first_song]);
    append_for_you_songs(&main_window, &state_manager, vec![second_song]);

    let props = main_window.global::<ExplorePageProps>();
    let active = props.get_active_songs();
    assert_eq!(
        props.get_selected_provider_key().as_str(),
        PROVIDER_KEY_FOR_YOU
    );
    assert_eq!(active.row_count(), 2);
    assert_eq!(active.row_data(0).unwrap().id.as_str(), "prov.a:1");
    assert_eq!(active.row_data(1).unwrap().id.as_str(), "prov.b:2");
}

#[rstest]
#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_explore_append_recommendation_preserves_for_you_selection(
    main_window: MainWindow,
    state_manager_fixture: TestSlintSmContext,
) {
    let TestSlintSmContext {
        sm: state_manager, ..
    } = state_manager_fixture;
    let detail = ExtensionDetail {
        name: "Provider A".to_string(),
        package_name: "prov.a".to_string(),
        ..Default::default()
    };
    let song = Song {
        song: Some(InnerSong {
            id: Some("prov.a:1".to_string()),
            title: Some("Provider Track".to_string()),
            ..Default::default()
        }),
        ..Default::default()
    };

    append_recommendation(&main_window, &state_manager, (detail, vec![song]));

    let props = main_window.global::<ExplorePageProps>();
    assert_eq!(
        props.get_selected_provider_key().as_str(),
        PROVIDER_KEY_FOR_YOU
    );
    assert_eq!(props.get_provider_recommendations().row_count(), 1);
}
