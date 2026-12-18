use std::collections::HashMap;

use extensions::ExtensionInfo;
use extensions_proto::moosync::types::ExtensionManifest;
use rstest::rstest;
use slint::{ComponentHandle, Model, ModelRc};
use tracing_test::traced_test;

use crate::{
    AppCallbacks, ExtensionDetailsState, ExtensionItem, ExtensionsPageProps, MainWindow,
    pages::PageHandler,
    settings::{extensions::ExtensionsPageHandler, handle_preference_change},
    test_utils::{TestSlintSmContext, main_window, state_manager_fixture},
};

#[rstest]
#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_extensions_page_handler_on_show(
    main_window: MainWindow,
    state_manager_fixture: TestSlintSmContext,
) {
    let TestSlintSmContext { sm, .. } = state_manager_fixture;
    let main_window = main_window;
    let state_manager = sm;
    let props = main_window.global::<ExtensionsPageProps>();
    props.set_extensions(ModelRc::default());
    let handler = ExtensionsPageHandler::new(&main_window, &state_manager);

    handler.on_show();

    assert_eq!(props.get_extensions().row_count(), 0);
}

#[rstest]
#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_extensions_page_handler_on_hide(
    main_window: MainWindow,
    state_manager_fixture: TestSlintSmContext,
) {
    let TestSlintSmContext { sm, .. } = state_manager_fixture;
    let main_window = main_window;
    let state_manager = sm;
    let props = main_window.global::<ExtensionsPageProps>();
    let dummy_exts = vec![ExtensionItem::default(), ExtensionItem::default()];
    props.set_extensions(ModelRc::new(slint::VecModel::from(dummy_exts)));
    let handler = ExtensionsPageHandler::new(&main_window, &state_manager);

    handler.on_hide();

    assert_eq!(props.get_extensions().row_count(), 0);
}

#[rstest]
#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_extensions_page_handler_initialize(
    main_window: MainWindow,
    state_manager_fixture: TestSlintSmContext,
) {
    let TestSlintSmContext { sm, .. } = state_manager_fixture;
    let main_window = main_window;
    let state_manager = sm;
    let props = main_window.global::<ExtensionsPageProps>();
    props.set_extensions(ModelRc::default());
    let handler = ExtensionsPageHandler::new(&main_window, &state_manager);

    handler.initialize();

    assert_eq!(props.get_extensions().row_count(), 0);
}

#[rstest]
#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_extensions_page_handler_registries(
    main_window: MainWindow,
    state_manager_fixture: TestSlintSmContext,
) {
    use preferences::keys::{EXTENSION_REGISTRIES, PreferenceItemExt};

    let TestSlintSmContext { sm, .. } = state_manager_fixture;
    let main_window = main_window;
    let state_manager = sm;
    let handler = ExtensionsPageHandler::new(&main_window, &state_manager);
    handler.initialize();
    handle_preference_change(
        "extension_registries".to_string(),
        "".to_string(),
        false,
        0.0,
        vec!["https://new-registry.org/manifest.json".to_string()],
        state_manager.clone(),
        main_window.as_weak(),
    )
    .await;

    let pref = state_manager.get_preference_config();
    let saved: Vec<String> = pref
        .load(&EXTENSION_REGISTRIES)
        .value::<Vec<String>>()
        .unwrap();
    assert!(saved.contains(&"https://new-registry.org/manifest.json".to_string()));
}

#[rstest]
#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_extensions_page_handler_props(
    main_window: MainWindow,
    state_manager_fixture: TestSlintSmContext,
) {
    let TestSlintSmContext { sm, .. } = state_manager_fixture;
    let main_window = main_window;
    let state_manager = sm;
    let handler = ExtensionsPageHandler::new(&main_window, &state_manager);
    handler.initialize();
    let props = main_window.global::<ExtensionsPageProps>();

    props.set_has_updates(true);

    assert!(props.get_has_updates());
}

#[rstest]
#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_extensions_page_handler_update_all_callback(
    main_window: MainWindow,
    state_manager_fixture: TestSlintSmContext,
) {
    let TestSlintSmContext { sm, .. } = state_manager_fixture;
    let main_window = main_window;
    let state_manager = sm;
    let props = main_window.global::<ExtensionsPageProps>();
    props.set_has_updates(true);
    let handler = ExtensionsPageHandler::new(&main_window, &state_manager);
    handler.initialize();

    main_window
        .global::<AppCallbacks>()
        .invoke_update_all_extensions();

    assert!(!props.get_has_updates());
}

#[rstest]
#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_extension_details_modal_state(main_window: MainWindow) {
    let state = main_window.global::<ExtensionDetailsState>();
    let test_item = ExtensionItem {
        name: "Test Extension".into(),
        package_name: "test.ext".into(),
        version: "1.0.0".into(),
        description: "Modal test description".into(),
        author: "Tester".into(),
        ..Default::default()
    };

    state.set_item(test_item);
    state.set_show_modal(true);

    assert!(state.get_show_modal());
    assert_eq!(state.get_item().name, "Test Extension");
    assert_eq!(state.get_item().package_name, "test.ext");
    assert_eq!(state.get_item().version, "1.0.0");
    assert_eq!(state.get_item().description, "Modal test description");
    assert_eq!(state.get_item().author, "Tester");
}

#[rstest]
#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_extension_item_with_error(main_window: MainWindow) {
    let state = main_window.global::<ExtensionDetailsState>();
    let test_item = ExtensionItem {
        name: "Broken Extension".into(),
        package_name: "broken.ext".into(),
        version: "1.0.0".into(),
        error: "failed to load wasm".into(),
        is_installed: true,
        loading: false,
        ..Default::default()
    };

    state.set_item(test_item);
    state.set_show_modal(true);

    assert_eq!(state.get_item().error, "failed to load wasm");
    assert!(!state.get_item().loading);
}

#[rstest]
#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_extensions_page_handler_render_and_preferences(
    main_window: MainWindow,
    state_manager_fixture: TestSlintSmContext,
) {
    let TestSlintSmContext { sm, .. } = state_manager_fixture;
    let prefs = ExtensionsPageHandler::get_preferences();
    assert!(!prefs.is_empty());

    let detail = extensions_proto::moosync::types::ExtensionDetail {
        name: "Mock Ext".to_string(),
        package_name: "mock.ext".to_string(),
        version: "1.0.0".to_string(),
        author: Some("Dev".to_string()),
        desc: Some("Test".to_string()),
        ..Default::default()
    };
    let extensions = vec![extensions::ExtensionInfo::Local(detail)];
    let cache_dir = sm.get_cache_dir();

    ExtensionsPageHandler::render_extensions(
        &main_window,
        extensions,
        cache_dir,
        std::collections::HashMap::new(),
    );
    tokio::time::sleep(std::time::Duration::from_millis(50)).await;

    let props = main_window.global::<ExtensionsPageProps>();
    assert_eq!(props.get_extensions().row_count(), 1);
}

#[rstest]
#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_extensions_page_handler_action_callbacks(
    main_window: MainWindow,
    state_manager_fixture: TestSlintSmContext,
) {
    let TestSlintSmContext { sm, .. } = state_manager_fixture;
    let main_window = main_window;
    let state_manager = sm;
    let handler = ExtensionsPageHandler::new(&main_window, &state_manager);
    handler.initialize();

    let callbacks = main_window.global::<AppCallbacks>();
    callbacks.invoke_toggle_extension("test.pkg".into());
    callbacks.invoke_install_extension("test.pkg".into());
    callbacks.invoke_update_all_extensions();
    callbacks.invoke_refresh_extension_registries();

    tokio::time::sleep(std::time::Duration::from_millis(50)).await;
}

#[rstest]
#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_extensions_page_handler_keeps_unsigned_listener_alive(
    main_window: MainWindow,
    state_manager_fixture: TestSlintSmContext,
) {
    let TestSlintSmContext { sm, .. } = state_manager_fixture;
    let handler = ExtensionsPageHandler::new(&main_window, &sm);
    assert_eq!(handler.cancel_handles_len(), 0);
    handler.initialize();
    assert_eq!(handler.cancel_handles_len(), 5);
}

#[rstest]
#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_extensions_page_handler_restores_spinner_and_download_progress(
    main_window: MainWindow,
    state_manager_fixture: TestSlintSmContext,
) {
    let TestSlintSmContext { sm, .. } = state_manager_fixture;
    let downloading_manifest = extensions_proto::moosync::types::ExtensionManifest {
        display_name: "Spotify".to_string(),
        package_name: "app.moosync.spotify".to_string(),
        version: "1.0.0".to_string(),
        ..Default::default()
    };
    let installing_manifest = extensions_proto::moosync::types::ExtensionManifest {
        display_name: "Other".to_string(),
        package_name: "app.moosync.other".to_string(),
        version: "1.0.0".to_string(),
        ..Default::default()
    };
    let extensions = vec![
        extensions::ExtensionInfo::Remote(downloading_manifest),
        extensions::ExtensionInfo::Remote(installing_manifest),
    ];
    let mut progress_map = std::collections::HashMap::new();
    progress_map.insert(
        "app.moosync.spotify".to_string(),
        extensions::ExtensionInstallProgress {
            package_name: "app.moosync.spotify".to_string(),
            stage: extensions::ExtensionInstallStage::Downloading,
            progress: Some(0.42),
        },
    );
    progress_map.insert(
        "app.moosync.other".to_string(),
        extensions::ExtensionInstallProgress {
            package_name: "app.moosync.other".to_string(),
            stage: extensions::ExtensionInstallStage::Installing,
            progress: None,
        },
    );
    let cache_dir = sm.get_cache_dir();

    ExtensionsPageHandler::render_extensions(&main_window, extensions, cache_dir, progress_map);
    tokio::time::sleep(std::time::Duration::from_millis(50)).await;

    let model = main_window.global::<ExtensionsPageProps>().get_extensions();
    assert_eq!(model.row_count(), 2);
    let mut items = Vec::new();
    for idx in 0..model.row_count() {
        items.push(model.row_data(idx).unwrap());
    }
    let spotify = items
        .iter()
        .find(|i| i.package_name == "app.moosync.spotify")
        .unwrap();
    let other = items
        .iter()
        .find(|i| i.package_name == "app.moosync.other")
        .unwrap();
    assert!(spotify.loading);
    assert!(spotify.is_installed);
    assert!((spotify.download_progress - 0.42).abs() < 1e-5);
    assert!(other.loading);
    assert!(other.is_installed);
    assert!(other.download_progress < 0.0);
}

#[rstest]
#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_extensions_page_handler_approve_updates_existing_row(
    main_window: MainWindow,
    state_manager_fixture: TestSlintSmContext,
) {
    let TestSlintSmContext { sm, .. } = state_manager_fixture;
    let handler = ExtensionsPageHandler::new(&main_window, &sm);
    handler.initialize();
    let manifest = ExtensionManifest {
        display_name: "Lyrics".to_string(),
        package_name: "app.moosync.lyrics".to_string(),
        version: "1.0.0".to_string(),
        ..Default::default()
    };
    ExtensionsPageHandler::render_extensions(
        &main_window,
        vec![ExtensionInfo::Remote(manifest)],
        sm.get_cache_dir(),
        HashMap::new(),
    );
    let details_state = main_window.global::<ExtensionDetailsState>();
    let existing = main_window
        .global::<ExtensionsPageProps>()
        .get_extensions()
        .row_data(0)
        .unwrap();
    details_state.set_item(existing);
    details_state.set_is_unsigned_start_prompt(false);
    details_state.set_local_package_path("".into());

    details_state.invoke_approve();

    let updated = main_window
        .global::<ExtensionsPageProps>()
        .get_extensions()
        .row_data(0)
        .unwrap();
    assert!(updated.loading);
    assert!(updated.is_installed);
}
