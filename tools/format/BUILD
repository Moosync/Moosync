load("@rules_rust//rust:defs.bzl", "rust_binary", "rust_test")
load("@rules_shell//shell:sh_binary.bzl", "sh_binary")
load(":rustfmt_bin.bzl", "rustfmt_bin")

package(default_visibility = ["//visibility:public"])

rustfmt_bin(
    name = "rustfmt_bin",
)

rust_binary(
    name = "slint_fmt",
    srcs = ["slint_fmt_main.rs"],
    edition = "2024",
    deps = [
        "@crates//:tracing",
        "@slint_fmt_src//:slint_fmt_lib",
    ],
)

rust_test(
    name = "slint_fmt_test",
    crate = ":slint_fmt",
)

sh_binary(
    name = "format",
    srcs = ["format.sh"],
    args = [
        "$(rlocationpath :rustfmt_bin)",
        "$(rlocationpath :slint_fmt)",
        "$(rlocationpath @buildifier_prebuilt//:buildifier)",
        "$(rlocationpath @rules_buf_toolchains//:buf)",
    ],
    data = [
        ":rustfmt_bin",
        ":slint_fmt",
        "@buildifier_prebuilt//:buildifier",
        "@rules_buf_toolchains//:buf",
    ],
    deps = ["@bazel_tools//tools/bash/runfiles"],
)

sh_binary(
    name = "format_rs",
    srcs = ["format.sh"],
    args = [
        "$(rlocationpath :rustfmt_bin)",
        "-",
        "-",
        "-",
    ],
    data = [
        ":rustfmt_bin",
    ],
    deps = ["@bazel_tools//tools/bash/runfiles"],
)

sh_binary(
    name = "format_slint",
    srcs = ["format.sh"],
    args = [
        "-",
        "$(rlocationpath :slint_fmt)",
        "-",
        "-",
    ],
    data = [
        ":slint_fmt",
    ],
    deps = ["@bazel_tools//tools/bash/runfiles"],
)

sh_binary(
    name = "format_bazel",
    srcs = ["format.sh"],
    args = [
        "-",
        "-",
        "$(rlocationpath @buildifier_prebuilt//:buildifier)",
        "-",
    ],
    data = [
        "@buildifier_prebuilt//:buildifier",
    ],
    deps = ["@bazel_tools//tools/bash/runfiles"],
)

sh_binary(
    name = "format_proto",
    srcs = ["format.sh"],
    args = [
        "-",
        "-",
        "-",
        "$(rlocationpath @rules_buf_toolchains//:buf)",
    ],
    data = [
        "@rules_buf_toolchains//:buf",
    ],
    deps = ["@bazel_tools//tools/bash/runfiles"],
)
