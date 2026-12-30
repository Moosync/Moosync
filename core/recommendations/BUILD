load("@rules_rust//rust:defs.bzl", "rust_library", "rust_test")

rust_library(
    name = "recommendations",
    srcs = [
        "src/backend.rs",
        "src/backend_test.rs",
        "src/covers.rs",
        "src/covers_test.rs",
        "src/lib.rs",
        "src/library.rs",
        "src/library_test.rs",
        "src/playlists.rs",
        "src/playlists_test.rs",
        "src/service.rs",
        "src/service_test.rs",
        "src/timezone.rs",
        "src/timezone_test.rs",
    ],
    crate_root = "src/lib.rs",
    edition = "2024",
    proc_macro_deps = [
        "@crates//:async-trait",
    ],
    visibility = ["//visibility:public"],
    deps = [
        "//core/database",
        "//core/extensions",
        "//core/preferences",
        "//core/types/protos:extensions_rs",
        "//core/types/protos:songs_rs",
        "@crates//:base64",
        "@crates//:prost",
        "@crates//:thiserror",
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
