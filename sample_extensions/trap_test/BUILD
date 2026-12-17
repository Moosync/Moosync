load("@extensions_sdk//:defs.bzl", "PROVIDER_SCOPES", "rust_extension")

package(default_visibility = ["//visibility:public"])

rust_extension(
    name = "sample_extension",
    package_name = "app.moosync.sample.trap_test",
    srcs = ["src/lib.rs"],
    display_name = "Trap Test Extension (Rust)",
    scopes = [
        {
            "scopes": [
                PROVIDER_SCOPES.SEARCH,
            ],
            "justification": "Test extension for WASM trap detection and recovery",
        },
    ],
    version = "1.0.0",
)

alias(
    name = "trap_test",
    actual = ":sample_extension",
)
