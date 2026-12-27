load("@rules_rust//rust:defs.bzl", "rust_library", "rust_test")

rust_library(
    name = "updater",
    srcs = [
        "src/context/android.rs",
        "src/context/android_test.rs",
        "src/context/linux.rs",
        "src/context/linux_test.rs",
        "src/context/macos.rs",
        "src/context/macos_test.rs",
        "src/context/mod.rs",
        "src/context/windows.rs",
        "src/context/windows_test.rs",
        "src/downloader.rs",
        "src/downloader_test.rs",
        "src/errors.rs",
        "src/lib.rs",
        "src/lib_test.rs",
        "src/lib_test_smoke.rs",
        "src/manifest.rs",
        "src/manifest_test.rs",
        "src/models.rs",
        "src/models_test.rs",
        "src/verify.rs",
        "src/verify_test.rs",
    ],
    compile_data = [
        "src/release_public_key.asc",
    ],
    crate_root = "src/lib.rs",
    proc_macro_deps = [
        "//core/plugin_macro",
        "@crates//:async-trait",
    ],
    visibility = ["//visibility:public"],
    deps = [
        "//core/types",
        "@crates//:futures",
        "@crates//:hex",
        "@crates//:humansize",
        "@crates//:pgp",
        "@crates//:reqwest",
        "@crates//:semver",
        "@crates//:serde",
        "@crates//:serde_json",
        "@crates//:thiserror",
        "@crates//:tokio",
        "@crates//:tracing",
        "@crates//:url",
        "@crates//:zip-extensions",
        "@crates__sha2-0.10.9//:sha2",
    ] + select({
        "@platforms//os:android": [
            "@crates//:jni",
        ],
        "//conditions:default": [],
    }),
)

rust_test(
    name = "updater_test",
    crate = ":updater",
    deps = [
        "@crates//:assertables",
        "@crates//:mockall",
        "@crates//:rstest",
        "@crates//:tempdir",
        "@crates//:tracing-test",
        "@crates//:wiremock",
    ],
)
