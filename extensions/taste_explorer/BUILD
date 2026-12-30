load("@extensions_sdk//:defs.bzl", "PROVIDER_SCOPES", "rust_extension")
load("@rules_rust//rust:defs.bzl", "rust_library", "rust_test")

package(default_visibility = ["//visibility:public"])

ENGINE_SRCS = [
    "src/engine/clustering.rs",
    "src/engine/config.rs",
    "src/engine/context.rs",
    "src/engine/discovery.rs",
    "src/engine/features.rs",
    "src/engine/mod.rs",
    "src/engine/profiles.rs",
    "src/engine/ranker.rs",
]

ENGINE_TEST_SRCS = [
    "src/engine/clustering_test.rs",
    "src/engine/config_test.rs",
    "src/engine/context_test.rs",
    "src/engine/discovery_test.rs",
    "src/engine/features_test.rs",
    "src/engine/profiles_test.rs",
    "src/engine/ranker_test.rs",
]

rust_library(
    name = "taste_explorer_engine",
    srcs = ENGINE_SRCS + ENGINE_TEST_SRCS,
    crate_root = "src/engine/mod.rs",
    edition = "2024",
    deps = [
        "@crates//:serde_json",
    ],
)

rust_test(
    name = "taste_explorer_engine_test",
    crate = ":taste_explorer_engine",
    deps = [
        "@crates//:rstest",
        "@crates//:serde_json",
    ],
)

rust_extension(
    name = "taste_explorer",
    package_name = "app.moosync.taste_explorer",
    srcs = [
        "src/host_bridge.rs",
        "src/lib.rs",
        "src/playlists.rs",
        "src/preferences_ui.rs",
    ] + ENGINE_SRCS,
    allowed_hosts = [
        {
            "hosts": [
                "api.listenbrainz.org",
                "labs.api.listenbrainz.org",
                "musicbrainz.org",
                "acousticbrainz.org",
            ],
            "justification": "Fetch open collaborative-filtering suggestions and Essentia audio features without Spotify or YouTube recommenders",
        },
    ],
    crate_root = "src/lib.rs",
    display_name = "Taste Explorer (ML Recommendations)",
    opt = False,
    scopes = [
        {
            "scopes": [
                PROVIDER_SCOPES.RECOMMENDATIONS,
                PROVIDER_SCOPES.PLAYLISTS,
                PROVIDER_SCOPES.PLAYLIST_SONGS,
                PROVIDER_SCOPES.ANALYTICS,
                PROVIDER_SCOPES.PLAYER_DATA_EVENTS,
                PROVIDER_SCOPES.SONG_CONTEXT_MENU,
                PROVIDER_SCOPES.PLAYLIST_CONTEXT_MENU,
            ],
            "justification": "Build local contextual taste profiles, cluster recommendations, and populate dynamic or saved playlists",
        },
    ],
    version = "1.0.0",
)

rust_test(
    name = "taste_explorer_wasm_test",
    timeout = "long",
    srcs = ["tests/wasm_integration_test.rs"],
    data = [":taste_explorer"],
    edition = "2024",
    deps = [
        "//core/extensions",
        "//core/types/protos:extensions_rs",
        "//core/types/protos:preferences_rs",
        "//core/types/protos:songs_rs",
        "@crates//:prost",
        "@crates//:tempdir",
        "@crates//:tokio",
    ],
)
