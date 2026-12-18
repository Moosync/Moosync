use extensions_proto::moosync::types::ExtensionDetail;
use rstest::rstest;
use slint::{ComponentHandle, Model, ModelRc, VecModel};
use songs_proto::moosync::types::{InnerSong, Song};
use tracing_test::traced_test;

use crate::{
    ExplorePageProps, MainWindow, ProviderRecommendations,
    main_content::explore::ExplorePageHandler,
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
    let TestSlintSmContext { sm, .. } = state_manager_fixture;
    let main_window = main_window;
    let state_manager = sm;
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
async fn test_explore_page_handler_on_hide(
    main_window: MainWindow,
    state_manager_fixture: TestSlintSmContext,
) {
    let TestSlintSmContext { sm, .. } = state_manager_fixture;
    let main_window = main_window;
    let state_manager = sm;
    let dummy_recs = vec![
        ProviderRecommendations::default(),
        ProviderRecommendations::default(),
    ];
    main_window
        .global::<ExplorePageProps>()
        .set_provider_recommendations(ModelRc::new(VecModel::from(dummy_recs)));
    assert_eq!(
        main_window
            .global::<ExplorePageProps>()
            .get_provider_recommendations()
            .row_count(),
        2
    );

    let handler = ExplorePageHandler::new(&main_window, &state_manager);
    handler.on_hide();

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
async fn test_explore_page_handler_render_recommendations(
    main_window: MainWindow,
    state_manager_fixture: TestSlintSmContext,
) {
    let TestSlintSmContext { sm, .. } = state_manager_fixture;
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
    ExplorePageHandler::append_recommendation(&main_window, &sm, (detail, vec![song]));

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
    assert_eq!(recs.row_data(0).unwrap().songs.row_count(), 1);
}

#[rstest]
#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_explore_page_handler_on_show_sets_loading_and_clears_on_hide(
    main_window: MainWindow,
    state_manager_fixture: TestSlintSmContext,
) {
    let TestSlintSmContext { sm, .. } = state_manager_fixture;
    let handler = ExplorePageHandler::new(&main_window, &sm);

    handler.on_show();
    assert!(main_window.global::<ExplorePageProps>().get_is_loading());

    handler.on_hide();
    assert!(!main_window.global::<ExplorePageProps>().get_is_loading());
    assert_eq!(
        main_window
            .global::<ExplorePageProps>()
            .get_provider_recommendations()
            .row_count(),
        0
    );
}
