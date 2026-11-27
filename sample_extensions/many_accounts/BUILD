load("@extensions_sdk//:defs.bzl", "PROVIDER_SCOPES", "rust_extension")

package(default_visibility = ["//visibility:public"])

rust_extension(
    name = "many_accounts",
    package_name = "app.moosync.sample.many_accounts",
    srcs = ["src/lib.rs"],
    display_name = "Many Accounts Sample (Rust)",
    scopes = [
        {
            "scopes": [
                PROVIDER_SCOPES.ACCOUNTS,
            ],
            "justification": "Register 30 sample accounts for UI scroll testing",
        },
    ],
    version = "1.0.0",
)
