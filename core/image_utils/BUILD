load("@rules_rust//rust:defs.bzl", "rust_library", "rust_test")

package(default_visibility = ["//visibility:public"])

rust_library(
    name = "image_utils",
    srcs = [
        "src/lib.rs",
        "src/lib_test.rs",
    ],
    crate_root = "src/lib.rs",
    deps = [
        "//core/cache",
        "@crates//:image",
        "@crates//:reqwest",
        "@crates//:tracing",
    ],
)

rust_test(
    name = "image_utils_test",
    crate = ":image_utils",
    deps = [
        "@crates//:tempdir",
        "@crates//:tracing-test",
    ],
)
