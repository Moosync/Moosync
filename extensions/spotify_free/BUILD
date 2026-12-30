load("@extensions_sdk//:defs.bzl", "PROVIDER_SCOPES", "rust_extension")
load("@rules_rust//rust:defs.bzl", "rust_library", "rust_test")

package(default_visibility = ["//visibility:public"])

rust_library(
    name = "spotify_free_protocol",
    srcs = [
        "src/protocol.rs",
        "src/protocol_test.rs",
    ],
    crate_root = "src/protocol.rs",
    edition = "2024",
    deps = [
        "@crates//:serde_json",
    ],
)

rust_test(
    name = "spotify_free_protocol_test",
    crate = ":spotify_free_protocol",
    deps = [
        "@crates//:rstest",
        "@crates//:serde_json",
    ],
)

rust_extension(
    name = "spotify_free",
    package_name = "app.moosync.spotify_free",
    srcs = [
        "src/client.rs",
        "src/lib.rs",
        "src/protocol.rs",
    ],
    allowed_hosts = [
        {
            "hosts": [
                "open.spotify.com",
                "open.spotifycdn.com",
                "clienttoken.spotify.com",
                "api-partner.spotify.com",
            ],
            "justification": "Sync free-account Spotify playlists and Liked Songs via the Spotify web-player API",
        },
    ],
    crate_root = "src/lib.rs",
    display_name = "Spotify Sync (Free Account)",
    opt = False,
    scopes = [
        {
            "scopes": [
                PROVIDER_SCOPES.PLAYLISTS,
                PROVIDER_SCOPES.PLAYLIST_SONGS,
            ],
            "justification": "Read user playlists, Liked Songs, and public Spotify playlist links without a paid Developer API app",
        },
    ],
    version = "1.0.0",
)
