load("@com_google_protobuf//bazel:java_lite_proto_library.bzl", "java_lite_proto_library")
load("@rules_proto//proto:defs.bzl", "proto_library")
load("@rules_rust_prost//:defs.bzl", "rust_prost_library")

package(default_visibility = ["//visibility:public"])

exports_files([
    "android_scanner.proto",
    "extensions.proto",
    "preferences.proto",
    "songs.proto",
    "themes.proto",
    "ui.proto",
    "player.proto",
])

proto_library(
    name = "preferences_proto",
    srcs = ["preferences.proto"],
)

rust_prost_library(
    name = "preferences_rs",
    proto = ":preferences_proto",
    visibility = ["//visibility:public"],
)

proto_library(
    name = "extensions_proto",
    srcs = ["extensions.proto"],
    deps = [
        ":player_proto",
        ":preferences_proto",
        ":songs_proto",
        "@com_google_protobuf//:duration_proto",
        "@com_google_protobuf//:empty_proto",
        "@com_google_protobuf//:struct_proto",
        "@com_google_protobuf//:timestamp_proto",
    ],
)

proto_library(
    name = "ui_proto",
    srcs = ["ui.proto"],
    deps = [
        ":preferences_proto",
        "@com_google_protobuf//:struct_proto",
    ],
)

rust_prost_library(
    name = "ui_rs",
    proto = ":ui_proto",
    visibility = ["//visibility:public"],
)

rust_prost_library(
    name = "extensions_rs",
    proto = ":extensions_proto",
    visibility = ["//visibility:public"],
)

proto_library(
    name = "songs_proto",
    srcs = ["songs.proto"],
    deps = [
        "@com_google_protobuf//:duration_proto",
        "@com_google_protobuf//:timestamp_proto",
    ],
)

rust_prost_library(
    name = "songs_rs",
    proto = ":songs_proto",
    visibility = ["//visibility:public"],
)

java_lite_proto_library(
    name = "songs_java_proto_lite",
    deps = [":songs_proto"],
)

proto_library(
    name = "android_scanner_proto",
    srcs = ["android_scanner.proto"],
    deps = [":songs_proto"],
)

rust_prost_library(
    name = "android_scanner_rs",
    proto = ":android_scanner_proto",
    visibility = ["//visibility:public"],
)

java_lite_proto_library(
    name = "android_scanner_java_proto_lite",
    deps = [":android_scanner_proto"],
)

proto_library(
    name = "themes_proto",
    srcs = ["themes.proto"],
)

rust_prost_library(
    name = "themes_rs",
    proto = ":themes_proto",
    visibility = ["//visibility:public"],
)

proto_library(
    name = "player_proto",
    srcs = ["player.proto"],
    deps = [":songs_proto"],
)

rust_prost_library(
    name = "player_rs",
    proto = ":player_proto",
    visibility = ["//visibility:public"],
)
