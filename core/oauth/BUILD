load("@rules_rust//rust:defs.bzl", "rust_library", "rust_shared_library", "rust_test")

rust_library(
    name = "oauth",
    srcs = [
        "src/errors.rs",
        "src/lib.rs",
        "src/lib_test.rs",
        "src/webview/context/mod.rs",
        "src/webview/mod.rs",
        "src/webview/models.rs",
        "src/webview/models_test.rs",
        "src/webview/script.rs",
        "src/webview/script_test.rs",
        "src/webview/validation.rs",
        "src/webview/validation_test.rs",
    ] + select({
        "@platforms//os:android": [
            "src/webview/context/android.rs",
            "src/webview/context/android_test.rs",
        ],
        "@platforms//os:ios": ["src/webview/context/ios.rs"],
        "//conditions:default": [
            "src/webview/context/desktop.rs",
            "src/webview/context/desktop_test.rs",
        ],
    }),
    crate_root = "src/lib.rs",
    proc_macro_deps = [
        "//core/plugin_macro",
        "@crates//:async-trait",
    ],
    visibility = ["//visibility:public"],
    deps = [
        "//core/types",
        "//core/types/protos:extensions_rs",
        "@crates//:serde",
        "@crates//:serde_json",
        "@crates//:thiserror",
        "@crates//:tokio",
        "@crates//:tracing",
        "@crates//:url",
        "@crates//:uuid",
    ] + select({
        "@platforms//os:android": [
            "@crates//:jni",
        ],
        "@platforms//os:ios": ["//core/ios_bridge"],
        "//conditions:default": [
            "@crates//:libloading",
        ],
    }),
)

rust_shared_library(
    name = "moosync_webview",
    srcs = [
        "src/webview/desktop_runner.rs",
    ],
    crate_root = "src/webview/desktop_runner.rs",
    target_compatible_with = select({
        "@platforms//os:android": ["@platforms//:incompatible"],
        "@platforms//os:ios": ["@platforms//:incompatible"],
        "//conditions:default": [],
    }),
    visibility = ["//visibility:public"],
    deps = [
        ":oauth",
        "@crates//:serde",
        "@crates//:serde_json",
        "@crates//:tao",
        "@crates//:tempdir",
        "@crates//:tracing",
        "@crates//:url",
        "@crates//:wry",
    ] + select({
        "@platforms//os:linux": [
            "@crates//:gtk",
        ],
        "//conditions:default": [],
    }),
)

rust_test(
    name = "oauth_test",
    crate = ":oauth",
    deps = [
        "@crates//:assertables",
        "@crates//:rstest",
        "@crates//:tempdir",
        "@crates//:tracing-test",
    ],
)
