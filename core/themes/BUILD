load("@rules_rust//rust:defs.bzl", "rust_library", "rust_test")

rust_library(
    name = "themes",
    srcs = [
        "src/error.rs",
        "src/error_test.rs",
        "src/lib.rs",
        "src/lib_test_smoke.rs",
        "src/remote.rs",
        "src/remote_test.rs",
        "src/themes.rs",
        "src/themes_test.rs",
    ],
    compile_data = [
        "//ui/slint:src/constants.slint",
        "//ui/slint:src/constants_mobile.slint",
    ],
    crate_root = "src/lib.rs",
    proc_macro_deps = [
        "//core/plugin_macro",
        "//core/theme_macro",
    ],
    visibility = ["//visibility:public"],
    deps = [
        "//core/types",
        "//core/types/protos:themes_rs",
        "@crates//:fs_extra",
        "@crates//:futures",
        "@crates//:notify",
        "@crates//:prost",
        "@crates//:regex",
        "@crates//:reqwest",
        "@crates//:thiserror",
        "@crates//:tokio",
        "@crates//:tracing",
        "@crates//:uuid",
        "@crates//:zip-extensions",
    ],
)

rust_test(
    name = "themes_test",
    crate = ":themes",
    deps = [
        "@crates//:assertables",
        "@crates//:rstest",
        "@crates//:tempdir",
        "@crates//:tokio",
        "@crates//:tracing-test",
        "@crates//:wiremock",
    ],
)
