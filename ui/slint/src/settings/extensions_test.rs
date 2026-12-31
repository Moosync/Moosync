use std::{
    collections::{HashMap, HashSet},
    fs,
    path::PathBuf,
    time::Duration,
};

use extensions::ExtensionInfo;
use extensions_proto::moosync::types::ExtensionManifest;
use image::{Rgba, RgbaImage};
use rstest::rstest;
use slint::{ComponentHandle, Model, ModelRc};
use tracing_test::traced_test;
use wiremock::{Mock, MockServer, ResponseTemplate, matchers::method};

use crate::{
    AppCallbacks, ExtensionDetailsState, ExtensionItem, ExtensionsPageProps, MainWindow,
    pages::PageHandler,
    settings::{
        extensions::{ExtensionsPageHandler, PendingExtensionPrompt, PromptQueue},
        handle_preference_change,
    },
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
    ExtensionsPageHandler::render_extensions(
        &main_window,
        &sm,
        extensions,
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
    assert_eq!(handler.cancel_handles_len(), 6);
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
    ExtensionsPageHandler::render_extensions(&main_window, &sm, extensions, progress_map);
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
        &sm,
        vec![ExtensionInfo::Remote(manifest)],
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

#[rstest]
#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_apply_prompt_populates_modal_icon_from_local_and_http(
    main_window: MainWindow,
    state_manager_fixture: TestSlintSmContext,
) {
    use prost::Message;

    let TestSlintSmContext { sm, .. } = state_manager_fixture;
    sm.setup().await;
    crate::setup_song_list_helper(&main_window, &sm);
    let ext_handler = sm.get_extension_handler();
    let pkg_dir = ext_handler.extensions_dir.join("app.test.local_modal");
    fs::create_dir_all(&pkg_dir).unwrap();
    let png_path = pkg_dir.join("icon.png");
    let mut img = RgbaImage::new(2, 2);
    img.put_pixel(0, 0, Rgba([255, 0, 0, 255]));
    img.save(&png_path).unwrap();
    let png_bytes = fs::read(&png_path).unwrap();
    fs::write(pkg_dir.join("main.wasm"), b"wasm").unwrap();
    let local_manifest = ExtensionManifest {
        moosync_extension: true,
        display_name: "Local Ext".to_string(),
        package_name: "app.test.local_modal".to_string(),
        version: "1.0.0".to_string(),
        extension_entry: "main.wasm".to_string(),
        icon: "icon.png".to_string(),
        ..Default::default()
    };
    let manifest_path = pkg_dir.join("manifest.pb");
    fs::write(&manifest_path, local_manifest.encode_to_vec()).unwrap();
    ext_handler
        .load_extension(&manifest_path, true)
        .await
        .unwrap();

    ExtensionsPageHandler::apply_prompt(
        &main_window,
        &sm,
        PendingExtensionPrompt {
            manifest: Box::new(local_manifest),
            local_package_path: String::new(),
            is_unsigned: false,
            unsigned_manifest_path: None,
        },
    );

    let util_callbacks = main_window.global::<crate::UtilCallbacks>();
    let local_item = main_window.global::<ExtensionDetailsState>().get_item();
    assert_eq!(local_item.package_name, "app.test.local_modal");
    assert_eq!(
        util_callbacks
            .invoke_resolve_extension_icon(local_item.package_name)
            .size()
            .width,
        2
    );

    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .respond_with(
            ResponseTemplate::new(200)
                .insert_header("content-type", "image/png")
                .set_body_bytes(png_bytes),
        )
        .mount(&server)
        .await;
    let url = format!("{}/icon.png", server.uri());
    let loaded = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let loaded_clone = std::sync::Arc::clone(&loaded);
    let _handle = ext_handler.on_extension_icon_loaded.listen(move |pkg| {
        if pkg == "app.test.remote_modal" {
            loaded_clone.store(true, std::sync::atomic::Ordering::SeqCst);
        }
    });
    ext_handler.set_remote_manifests(vec![ExtensionManifest {
        display_name: "Remote Ext".to_string(),
        package_name: "app.test.remote_modal".to_string(),
        version: "1.0.0".to_string(),
        icon: url.clone(),
        ..Default::default()
    }]);

    ExtensionsPageHandler::apply_prompt(
        &main_window,
        &sm,
        PendingExtensionPrompt {
            manifest: Box::new(ExtensionManifest {
                display_name: "Remote Ext".to_string(),
                package_name: "app.test.remote_modal".to_string(),
                version: "1.0.0".to_string(),
                icon: url,
                ..Default::default()
            }),
            local_package_path: String::new(),
            is_unsigned: false,
            unsigned_manifest_path: None,
        },
    );

    let remote_item = main_window.global::<ExtensionDetailsState>().get_item();
    assert_eq!(remote_item.package_name, "app.test.remote_modal");
    assert_eq!(
        util_callbacks
            .invoke_resolve_extension_icon(remote_item.package_name.clone())
            .size()
            .width,
        0
    );
    for _ in 0..50 {
        if loaded.load(std::sync::atomic::Ordering::SeqCst) {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
    assert!(
        util_callbacks
            .invoke_resolve_extension_icon(remote_item.package_name)
            .size()
            .width
            > 0
    );
}

#[rstest]
#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_apply_extension_loading_updates_vec_model_row(
    main_window: MainWindow,
    state_manager_fixture: TestSlintSmContext,
) {
    let TestSlintSmContext { sm, .. } = state_manager_fixture;
    let manifest = ExtensionManifest {
        display_name: "Lyrics".to_string(),
        package_name: "app.moosync.lyrics".to_string(),
        version: "1.0.0".to_string(),
        ..Default::default()
    };
    ExtensionsPageHandler::render_extensions(
        &main_window,
        &sm,
        vec![ExtensionInfo::Remote(manifest)],
        HashMap::new(),
    );

    ExtensionsPageHandler::apply_extension_loading(
        &main_window,
        "app.moosync.lyrics",
        None,
        true,
        Some(0.42),
    );

    let row = main_window
        .global::<ExtensionsPageProps>()
        .get_extensions()
        .row_data(0)
        .unwrap();
    assert!(row.loading);
    assert!(row.is_installed);
    assert!((row.download_progress - 0.42).abs() < 1e-5);
}

#[rstest]
#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_queue_or_apply_prompt_deduplicates_active_and_queued_prompts(
    main_window: MainWindow,
    state_manager_fixture: TestSlintSmContext,
) {
    let TestSlintSmContext { sm, .. } = state_manager_fixture;
    let prompt_queue: PromptQueue = Default::default();
    let prompt_a = PendingExtensionPrompt {
        manifest: Box::new(ExtensionManifest {
            display_name: "Dup A".to_string(),
            package_name: "app.test.dup_a".to_string(),
            version: "1.0.0".to_string(),
            ..Default::default()
        }),
        local_package_path: String::new(),
        is_unsigned: true,
        unsigned_manifest_path: Some(PathBuf::from("/ext/dup_a/manifest.pb")),
    };
    let prompt_b = PendingExtensionPrompt {
        manifest: Box::new(ExtensionManifest {
            display_name: "Dup B".to_string(),
            package_name: "app.test.dup_b".to_string(),
            version: "1.0.0".to_string(),
            ..Default::default()
        }),
        local_package_path: String::new(),
        is_unsigned: true,
        unsigned_manifest_path: Some(PathBuf::from("/ext/dup_b/manifest.pb")),
    };

    ExtensionsPageHandler::queue_or_apply_prompt(
        &main_window,
        &sm,
        &prompt_queue,
        prompt_a.clone(),
    );
    ExtensionsPageHandler::queue_or_apply_prompt(&main_window, &sm, &prompt_queue, prompt_a);
    ExtensionsPageHandler::queue_or_apply_prompt(
        &main_window,
        &sm,
        &prompt_queue,
        prompt_b.clone(),
    );
    ExtensionsPageHandler::queue_or_apply_prompt(&main_window, &sm, &prompt_queue, prompt_b);

    let details_state = main_window.global::<ExtensionDetailsState>();
    assert!(details_state.get_show_modal());
    assert_eq!(details_state.get_item().package_name, "app.test.dup_a");
    let queue = prompt_queue.lock().unwrap();
    assert_eq!(queue.len(), 1);
    assert_eq!(queue[0].manifest.package_name, "app.test.dup_b");
}

#[rstest]
#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_extensions_page_handler_refresh_sets_refreshing_state(
    main_window: MainWindow,
    state_manager_fixture: TestSlintSmContext,
) {
    let TestSlintSmContext { sm, .. } = state_manager_fixture;
    let handler = ExtensionsPageHandler::new(&main_window, &sm);
    handler.initialize();
    let props = main_window.global::<ExtensionsPageProps>();
    props.set_is_refreshing_registries(false);
    let callbacks = main_window.global::<AppCallbacks>();

    callbacks.invoke_refresh_extension_registries();
    let started = props.get_is_refreshing_registries();
    callbacks.invoke_refresh_extension_registries();

    assert!(started);
}

#[rstest]
#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_extensions_page_handler_on_show_syncs_refreshing_registries(
    main_window: MainWindow,
    state_manager_fixture: TestSlintSmContext,
) {
    let TestSlintSmContext { sm, .. } = state_manager_fixture;
    let handler = ExtensionsPageHandler::new(&main_window, &sm);
    let props = main_window.global::<ExtensionsPageProps>();
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .respond_with(
            ResponseTemplate::new(200)
                .set_delay(Duration::from_millis(200))
                .set_body_bytes(Vec::<u8>::new()),
        )
        .mount(&server)
        .await;
    let ext_handler = sm.get_extension_handler();
    let registries = HashSet::from([format!("{}/manifest.pb", server.uri())]);
    props.set_is_refreshing_registries(true);
    handler.on_show();
    let initial_sync = props.get_is_refreshing_registries();
    let fetch_task = tokio::spawn({
        let sm = sm.clone();
        async move {
            sm.get_extension_handler()
                .fetch_remote_manifests(registries)
                .await
        }
    });
    for _ in 0..100 {
        if ext_handler.is_fetching_remote_manifests() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(5)).await;
    }

    handler.on_show();
    let during_fetch = props.get_is_refreshing_registries();
    let _ = fetch_task.await.unwrap();

    assert!(!initial_sync);
    assert!(during_fetch);
}

#[rstest]
#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_taste_explorer_preferences_moved_from_system_to_extensions(
    main_window: MainWindow,
    state_manager_fixture: TestSlintSmContext,
) {
    use preferences::keys::{PreferenceItemExt, RECOMMENDATION_VIBE};

    use crate::settings::{
        extensions::TASTE_EXPLORER_PREFERENCES, find_preference_item, system::SystemPageHandler,
    };

    let TestSlintSmContext { sm, .. } = state_manager_fixture;
    let system_ids: HashSet<String> = SystemPageHandler::get_preferences()
        .into_iter()
        .map(|pref| pref.id)
        .collect();
    for pref in TASTE_EXPLORER_PREFERENCES {
        assert!(!system_ids.contains(&pref.id));
        assert!(find_preference_item(&pref.id, &sm).is_some());
    }

    handle_preference_change(
        RECOMMENDATION_VIBE.id.clone(),
        "focus".to_string(),
        false,
        0.0,
        vec![],
        sm.clone(),
        main_window.as_weak(),
    )
    .await;

    assert_eq!(
        sm.get_preference_config()
            .load(&RECOMMENDATION_VIBE)
            .value::<String>()
            .as_deref(),
        Some("focus")
    );
}
