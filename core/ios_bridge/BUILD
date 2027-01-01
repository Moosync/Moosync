load("@rules_cc//cc:objc_library.bzl", "objc_library")
load("@rules_rust//rust:defs.bzl", "rust_library")

objc_library(
    name = "native",
    srcs = [
        "native/audio_session.m",
        "native/common.h",
        "native/documents.m",
        "native/keychain.m",
        "native/now_playing.m",
        "native/scene_delegate.m",
        "native/webview_login.m",
    ],
    copts = ["-fobjc-arc"],
    sdk_frameworks = [
        "AVFAudio",
        "Foundation",
        "MediaPlayer",
        "Security",
        "UIKit",
        "UniformTypeIdentifiers",
        "WebKit",
    ],
    target_compatible_with = ["@platforms//os:ios"],
    alwayslink = True,
)

rust_library(
    name = "ios_bridge",
    srcs = [
        "src/audio.rs",
        "src/documents.rs",
        "src/keychain.rs",
        "src/lib.rs",
        "src/webview.rs",
    ],
    crate_root = "src/lib.rs",
    link_deps = [":native"],
    target_compatible_with = ["@platforms//os:ios"],
    visibility = ["//visibility:public"],
    deps = ["@crates//:tracing"],
)
