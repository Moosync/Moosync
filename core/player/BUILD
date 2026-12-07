load("@rules_rust//cargo:defs.bzl", "cargo_build_script")
load("@rules_rust//rust:defs.bzl", "rust_library", "rust_test")

cargo_build_script(
    name = "build_script",
    srcs = ["build.rs"],
    crate_root = "build.rs",
    data = ["//external/ffmpeg:gen_dir"],
    visibility = ["//visibility:public"],
)

config_setting(
    name = "test_enabled",
    values = {"define": "moosync_test=true"},
)

rust_library(
    name = "player",
    srcs = [
        "src/autoplay.rs",
        "src/autoplay_test.rs",
        "src/cache/cache_test.rs",
        "src/cache/downloader.rs",
        "src/cache/mod.rs",
        "src/cache/reader.rs",
        "src/cache/sparse_file.rs",
        "src/context/dummy.rs",
        "src/context/file_persist.rs",
        "src/context/mod.rs",
        "src/context/mod_test.rs",
        "src/context/rodio.rs",
        "src/error.rs",
        "src/lib.rs",
        "src/lib_test.rs",
        "src/lib_test_smoke.rs",
        "src/mux_player.rs",
        "src/mux_player_test.rs",
        "src/player_data_ext.rs",
        "src/player_data_ext_test.rs",
        "src/player_data_state.rs",
        "src/player_data_state_test.rs",
        "src/rodio/crossfade.rs",
        "src/rodio/crossfade_test.rs",
        "src/rodio/decoder.rs",
        "src/rodio/decoder_test.rs",
        "src/rodio/gapless.rs",
        "src/rodio/gapless_test.rs",
        "src/rodio/mod.rs",
        "src/rodio/normalization.rs",
        "src/rodio/normalization_test.rs",
        "src/rodio/prefetch.rs",
        "src/rodio/prefetch_test.rs",
        "src/rodio/pulse_monitor.rs",
        "src/rodio/pulse_monitor_test.rs",
        "src/source.rs",
        "src/source_test.rs",
    ],
    crate_features = select({
        ":test_enabled": ["test"],
        "//conditions:default": [],
    }),
    crate_root = "src/lib.rs",
    data = ["//external/ffmpeg:gen_dir"],
    link_deps = ["//external/ffmpeg"],
    proc_macro_deps = [
        "//core/plugin_macro",
        "@crates//:async-trait",
    ],
    rustc_env = {
        "FFMPEG_INCLUDE_DIR": "$(execpath //external/ffmpeg:gen_dir)/include",
        "FFMPEG_LIB_DIR": "$(execpath //external/ffmpeg:gen_dir)/lib",
    },
    rustc_flags = select({
        "@platforms//os:windows": [],
        "//conditions:default": ["-lz"],
    }),
    visibility = ["//visibility:public"],
    deps = [
        ":build_script",
        "//core/cache",
        "//core/types",
        "//core/types/protos:extensions_rs",
        "//core/types/protos:player_rs",
        "//core/types/protos:songs_rs",
        "@crates//:ebur128",
        "@crates//:futures-util",
        "@crates//:prost",
        "@crates//:rand",
        "@crates//:reqwest",
        "@crates//:rodio",
        "@crates//:rsmpeg",
        "@crates//:rusty_ffmpeg",
        "@crates//:serde",
        "@crates//:serde_json",
        "@crates//:sha2",
        "@crates//:thiserror",
        "@crates//:tokio",
        "@crates//:tracing",
    ] + select({
        "@platforms//os:linux": ["@crates//:libpulse-binding"],
        "//conditions:default": [],
    }),
)

rust_test(
    name = "player_test",
    crate = ":player",
    data = [
        "src/rodio/test_data/LRMonoPhase4.mp3",
        "src/rodio/test_data/ff-16b-2c-44100hz.mp3",
    ],
    rustc_flags = select({
        "@platforms//os:windows": [],
        "//conditions:default": ["-lz"],
    }),
    deps = [
        "@crates//:assertables",
        "@crates//:rstest",
        "@crates//:tempdir",
        "@crates//:tracing-test",
        "@crates//:wiremock",
    ],
)
