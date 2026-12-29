load("@rules_rust//rust:defs.bzl", "rust_library", "rust_test")
load("//:version.bzl", "VERSION")

package(default_visibility = ["//visibility:public"])

rust_library(
    name = "types",
    srcs = [
        "src/android/args.rs",
        "src/android/mod.rs",
        "src/canvaz.rs",
        "src/debounce.rs",
        "src/debounce_test.rs",
        "src/errors/mod.rs",
        "src/lib.rs",
        "src/lib_test.rs",
        "src/player.rs",
        "src/player_test.rs",
        "src/plugin.rs",
        "src/plugin_test.rs",
        "src/preferences.rs",
        "src/providers/generic.rs",
        "src/providers/generic_test.rs",
        "src/providers/mod.rs",
        "src/recommendations.rs",
        "src/recommendations_test.rs",
        "src/subscription.rs",
        "src/subscription_test.rs",
        "src/ui/mod.rs",
        "src/ui/player_details.rs",
        "src/window.rs",
    ],
    proc_macro_deps = [
        "@crates//:async-trait",
    ],
    rustc_env = {
        "MOOSYNC_VERSION": VERSION,
    },
    visibility = ["//visibility:public"],
    deps =
        [
            "//core/types/protos:extensions_rs",
            "//core/types/protos:preferences_rs",
            "//core/types/protos:songs_rs",
            "//core/types/protos:ui_rs",
            "@crates//:prost",
            "@crates//:rand",
            "@crates//:serde",
            "@crates//:thiserror",
            "@crates//:tokio",
            "@crates//:tracing",
        ] + select({
            "//:android_x86_64_config": ["@crates//:jni"],
            "//:android_arm64_config": ["@crates//:jni"],
            "//conditions:default": [],
        }),
)

rust_test(
    name = "types_test",
    crate = ":types",
    deps = [
        "@crates//:assertables",
        "@crates//:rstest",
        "@crates//:tracing-test",
    ],
)
