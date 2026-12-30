load("@rules_rust//rust:defs.bzl", "rust_library", "rust_test")

rust_library(
    name = "recommendations",
    srcs = [
        "src/lib.rs",
        "src/online.rs",
        "src/playlists.rs",
        "src/service.rs",
        "src/service_test.rs",
    ],
    crate_root = "src/lib.rs",
    edition = "2024",
    visibility = ["//visibility:public"],
    deps = [
        "//core/database",
        "//core/preferences",
        "//core/types",
        "//core/types/protos:preferences_rs",
        "//core/types/protos:songs_rs",
        "//extensions/taste_explorer:taste_explorer_engine",
        "@crates//:futures",
        "@crates//:reqwest",
        "@crates//:serde_json",
        "@crates//:tokio",
        "@crates//:tracing",
    ],
)

rust_test(
    name = "recommendations_test",
    crate = ":recommendations",
    deps = [
        "@crates//:assertables",
        "@crates//:rstest",
        "@crates//:tempdir",
        "@crates//:tracing-test",
    ],
)
