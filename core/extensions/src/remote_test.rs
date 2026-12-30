use std::{collections::HashSet, fs};

use assertables::{assert_err, assert_is_empty, assert_len_eq_x, assert_ok};
use extensions_proto::moosync::types::{
    ExtensionBuild, ExtensionManifest, ExtensionRegistryManifest,
};
use prost::Message;
use rstest::{fixture, rstest};
use tempdir::TempDir;
use tracing_test::traced_test;
use wiremock::{
    Mock, MockServer, ResponseTemplate,
    matchers::{method, path},
};

use crate::{errors::ExtensionError, remote::RemoteExtensions};

struct TestRemoteContext {
    pub _temp_dir: TempDir,
    pub remote: RemoteExtensions,
}

#[fixture]
#[tracing::instrument(level = "debug", skip_all)]
fn remote_context() -> TestRemoteContext {
    let temp_dir = TempDir::new("moosync_remote_test").expect("failed to create temp dir");
    let tmp_dir = temp_dir.path().join("tmp");
    fs::create_dir_all(&tmp_dir).unwrap();

    let cache_dir = temp_dir.path().join("cache");
    fs::create_dir_all(&cache_dir).unwrap();

    let remote = RemoteExtensions::new(tmp_dir);
    TestRemoteContext {
        _temp_dir: temp_dir,
        remote,
    }
}

#[tracing::instrument(level = "debug", skip_all)]
fn universal_build(url: &str) -> Vec<ExtensionBuild> {
    vec![ExtensionBuild {
        url: Some(url.to_string()),
        ..Default::default()
    }]
}

#[rstest]
#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_fetch_registry_success_and_caching(remote_context: TestRemoteContext) {
    let server = MockServer::start().await;
    let manifest = ExtensionRegistryManifest {
        name: "test_community_registry".to_string(),
        public_key: None,
        extensions: vec![ExtensionManifest {
            moosync_extension: false,
            display_name: "Discord Integration".to_string(),
            extension_entry: "".to_string(),
            author: None,
            package_name: "org.test.discord".to_string(),
            version: "1.2.3".to_string(),
            icon: "assets/discord.svg".to_string(),
            permissions: None,
            description: Some("Rich presence for discord".to_string()),
            registry: None,
            builds: universal_build("discord.msox"),
            scopes: vec![],
        }],
    };

    Mock::given(method("GET"))
        .and(path("/manifest.pb"))
        .respond_with(ResponseTemplate::new(200).set_body_bytes(manifest.encode_to_vec()))
        .mount(&server)
        .await;

    let TestRemoteContext {
        remote, _temp_dir, ..
    } = remote_context;
    let mut registries = HashSet::new();
    let registry_url = format!("{}/manifest.pb", server.uri());
    registries.insert(registry_url.clone());

    let results = remote.get_extension_manifest(&registries).await;

    assert_ok!(results.as_ref());
    let results = results.unwrap();
    assert_len_eq_x!(&results, 1);

    let item = results
        .iter()
        .find(|i| i.package_name == "org.test.discord")
        .unwrap();
    assert_eq!(item.display_name, "Discord Integration");
    assert_eq!(item.version, "1.2.3");
    assert_eq!(item.registry, Some("test_community_registry".to_string()));
    assert_eq!(
        item.builds[0].url,
        Some(format!("{}/discord.msox", server.uri()))
    );
    assert_eq!(item.icon, format!("{}/assets/discord.svg", server.uri()));
}

#[rstest]
#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_fetch_registry_fallback_to_name(remote_context: TestRemoteContext) {
    let server = MockServer::start().await;
    let manifest = ExtensionRegistryManifest {
        name: "raw_registry_name".to_string(),
        public_key: None,
        extensions: vec![ExtensionManifest {
            moosync_extension: false,
            display_name: "Ext".to_string(),
            extension_entry: "".to_string(),
            author: None,
            package_name: "org.test.ext".to_string(),
            version: "1.0.0".to_string(),
            icon: "".to_string(),
            permissions: None,
            description: None,
            registry: None,
            builds: universal_build("ext.msox"),
            scopes: vec![],
        }],
    };

    Mock::given(method("GET"))
        .and(path("/fallback.pb"))
        .respond_with(ResponseTemplate::new(200).set_body_bytes(manifest.encode_to_vec()))
        .mount(&server)
        .await;

    let TestRemoteContext { remote, .. } = remote_context;
    let mut registries = HashSet::new();
    registries.insert(format!("{}/fallback.pb", server.uri()));

    let results = remote.get_extension_manifest(&registries).await;

    assert_ok!(results.as_ref());
    let results = results.unwrap();
    assert_len_eq_x!(&results, 1);
    let item = results.into_iter().next().unwrap();
    assert_eq!(item.registry, Some("raw_registry_name".to_string()));
}

#[rstest]
#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_fetch_registry_rejects_missing_version(remote_context: TestRemoteContext) {
    let server = MockServer::start().await;
    let manifest = ExtensionRegistryManifest {
        name: "Verified Registry".to_string(),
        public_key: None,
        extensions: vec![
            ExtensionManifest {
                moosync_extension: false,
                display_name: "Valid Ext".to_string(),
                extension_entry: "".to_string(),
                author: None,
                package_name: "valid.ext".to_string(),
                version: "2.0.0".to_string(),
                icon: "".to_string(),
                permissions: None,
                description: None,
                registry: None,
                builds: universal_build("valid.msox"),
                scopes: vec![],
            },
            ExtensionManifest {
                moosync_extension: false,
                display_name: "No Version Ext".to_string(),
                extension_entry: "".to_string(),
                author: None,
                package_name: "invalid.ext".to_string(),
                version: "".to_string(),
                icon: "".to_string(),
                permissions: None,
                description: None,
                registry: None,
                builds: universal_build("invalid.msox"),
                scopes: vec![],
            },
        ],
    };

    Mock::given(method("GET"))
        .and(path("/version_check.pb"))
        .respond_with(ResponseTemplate::new(200).set_body_bytes(manifest.encode_to_vec()))
        .mount(&server)
        .await;

    let TestRemoteContext { remote, .. } = remote_context;
    let mut registries = HashSet::new();
    registries.insert(format!("{}/version_check.pb", server.uri()));

    let results = remote.get_extension_manifest(&registries).await;

    assert_ok!(results.as_ref());
    let results = results.unwrap();
    assert_len_eq_x!(&results, 1);
    let item = results.into_iter().next().unwrap();
    assert_eq!(item.package_name, "valid.ext");
}

#[rstest]
#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_fetch_multiple_registries_and_download(remote_context: TestRemoteContext) {
    let server = MockServer::start().await;
    let reg1 = ExtensionRegistryManifest {
        name: "reg1".to_string(),
        public_key: None,
        extensions: vec![ExtensionManifest {
            moosync_extension: false,
            display_name: "Extension One".to_string(),
            extension_entry: "".to_string(),
            author: None,
            package_name: "ext.one".to_string(),
            version: "1.0.0".to_string(),
            icon: "".to_string(),
            permissions: None,
            description: None,
            registry: None,
            builds: universal_build("pkg1.msox"),
            scopes: vec![],
        }],
    };
    let reg2 = ExtensionRegistryManifest {
        name: "reg2".to_string(),
        public_key: None,
        extensions: vec![ExtensionManifest {
            moosync_extension: false,
            display_name: "Extension Two".to_string(),
            extension_entry: "".to_string(),
            author: None,
            package_name: "ext.two".to_string(),
            version: "1.0.0".to_string(),
            icon: "".to_string(),
            permissions: None,
            description: None,
            registry: None,
            builds: universal_build("pkg2.msox"),
            scopes: vec![],
        }],
    };

    Mock::given(method("GET"))
        .and(path("/reg1.pb"))
        .respond_with(ResponseTemplate::new(200).set_body_bytes(reg1.encode_to_vec()))
        .mount(&server)
        .await;

    Mock::given(method("GET"))
        .and(path("/reg2.pb"))
        .respond_with(ResponseTemplate::new(200).set_body_bytes(reg2.encode_to_vec()))
        .mount(&server)
        .await;

    let dummy_pkg = b"dummy zip payload";
    Mock::given(method("GET"))
        .and(path("/pkg1.msox"))
        .respond_with(ResponseTemplate::new(200).set_body_bytes(dummy_pkg.to_vec()))
        .mount(&server)
        .await;

    let TestRemoteContext { remote, .. } = remote_context;
    let mut registries = HashSet::new();
    registries.insert(format!("{}/reg1.pb", server.uri()));
    registries.insert(format!("{}/reg2.pb", server.uri()));

    let results = remote.get_extension_manifest(&registries).await;
    assert_ok!(results.as_ref());
    let results = results.unwrap();
    assert_len_eq_x!(&results, 2);

    let ext_one = results
        .iter()
        .find(|i| i.package_name == "ext.one")
        .unwrap();
    let downloaded_path = remote.download_extension(ext_one.clone()).await;

    assert_ok!(downloaded_path.as_ref());
    let downloaded_path = downloaded_path.unwrap();
    assert!(downloaded_path.exists());
    assert_eq!(fs::read(downloaded_path).unwrap(), dummy_pkg);
}

#[rstest]
#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_fetch_registry_malformed_protobuf(remote_context: TestRemoteContext) {
    let server = MockServer::start().await;

    Mock::given(method("GET"))
        .and(path("/malformed.pb"))
        .respond_with(ResponseTemplate::new(200).set_body_bytes(vec![0xFF, 0xFF, 0xFF]))
        .mount(&server)
        .await;

    let TestRemoteContext { remote, .. } = remote_context;
    let mut registries = HashSet::new();
    registries.insert(format!("{}/malformed.pb", server.uri()));

    let results = remote.get_extension_manifest(&registries).await;

    assert_ok!(results.as_ref());
    assert_is_empty!(&results.unwrap());
}

#[rstest]
#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_fetch_registry_http_404_not_found(remote_context: TestRemoteContext) {
    let server = MockServer::start().await;

    Mock::given(method("GET"))
        .and(path("/not_found.pb"))
        .respond_with(ResponseTemplate::new(404))
        .mount(&server)
        .await;

    let TestRemoteContext { remote, .. } = remote_context;
    let mut registries = HashSet::new();
    registries.insert(format!("{}/not_found.pb", server.uri()));

    let results = remote.get_extension_manifest(&registries).await;

    assert_ok!(results.as_ref());
    assert_is_empty!(&results.unwrap());
}

#[rstest]
#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_fetch_registry_http_500_server_error(remote_context: TestRemoteContext) {
    let server = MockServer::start().await;

    Mock::given(method("GET"))
        .and(path("/server_error.pb"))
        .respond_with(ResponseTemplate::new(500).set_body_string("Internal Server Error"))
        .mount(&server)
        .await;

    let TestRemoteContext { remote, .. } = remote_context;
    let mut registries = HashSet::new();
    registries.insert(format!("{}/server_error.pb", server.uri()));

    let results = remote.get_extension_manifest(&registries).await;

    assert_ok!(results.as_ref());
    assert_is_empty!(&results.unwrap());
}

#[rstest]
#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_fetch_registry_network_connection_error(remote_context: TestRemoteContext) {
    let TestRemoteContext { remote, .. } = remote_context;
    let mut registries = HashSet::new();
    registries.insert("http://127.0.0.1:1/non_existent.pb".to_string());

    let results = remote.get_extension_manifest(&registries).await;

    assert_ok!(results.as_ref());
    assert_is_empty!(&results.unwrap());
}

#[rstest]
#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_download_extension_http_404_error(remote_context: TestRemoteContext) {
    let server = MockServer::start().await;

    Mock::given(method("GET"))
        .and(path("/broken_pkg.msox"))
        .respond_with(ResponseTemplate::new(404))
        .mount(&server)
        .await;

    let TestRemoteContext { remote, .. } = remote_context;
    let fake_ext = ExtensionManifest {
        moosync_extension: false,
        display_name: "Broken Extension".to_string(),
        extension_entry: "".to_string(),
        author: None,
        package_name: "broken.ext".to_string(),
        version: "1.0.0".to_string(),
        icon: "".to_string(),
        permissions: None,
        description: Some("Has a broken 404 download link".to_string()),
        registry: Some("Test Registry".to_string()),
        builds: universal_build(&format!("{}/broken_pkg.msox", server.uri())),
        scopes: vec![],
    };

    let result = remote.download_extension(fake_ext).await;

    assert_err!(result.as_ref());
}

#[rstest]
#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_download_extension_http_500_error(remote_context: TestRemoteContext) {
    let server = MockServer::start().await;

    Mock::given(method("GET"))
        .and(path("/crash_pkg.msox"))
        .respond_with(ResponseTemplate::new(500).set_body_string("Server Crashed"))
        .mount(&server)
        .await;

    let TestRemoteContext { remote, .. } = remote_context;
    let fake_ext = ExtensionManifest {
        moosync_extension: false,
        display_name: "Crash Extension".to_string(),
        extension_entry: "".to_string(),
        author: None,
        package_name: "crash.ext".to_string(),
        version: "1.0.0".to_string(),
        icon: "".to_string(),
        permissions: None,
        description: Some("Fails with 500 error".to_string()),
        registry: Some("Test Registry".to_string()),
        builds: universal_build(&format!("{}/crash_pkg.msox", server.uri())),
        scopes: vec![],
    };

    let result = remote.download_extension(fake_ext).await;

    assert_err!(result.as_ref());
}

#[rstest]
#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_fetch_registry_with_mixed_and_broken_extensions(remote_context: TestRemoteContext) {
    let server = MockServer::start().await;

    let manifest = ExtensionRegistryManifest {
        name: "fake_server".to_string(),
        public_key: None,
        extensions: vec![
            ExtensionManifest {
                moosync_extension: false,
                display_name: "Fake Spotify Integration".to_string(),
                extension_entry: "".to_string(),
                author: None,
                package_name: "app.fake.spotify".to_string(),
                version: "2.1.0".to_string(),
                icon: "icons/spotify_logo.png".to_string(),
                permissions: None,
                description: Some("Stream metadata and controls from fake spotify".to_string()),
                registry: None,
                builds: universal_build("downloads/spotify.msox"),
                scopes: vec![],
            },
            ExtensionManifest {
                moosync_extension: false,
                display_name: "Broken Missing Version".to_string(),
                extension_entry: "".to_string(),
                author: None,
                package_name: "app.fake.broken_version".to_string(),
                version: "".to_string(),
                icon: "".to_string(),
                permissions: None,
                description: None,
                registry: None,
                builds: universal_build("broken.msox"),
                scopes: vec![],
            },
            ExtensionManifest {
                moosync_extension: false,
                display_name: "Absolute URLs Extension".to_string(),
                extension_entry: "".to_string(),
                author: None,
                package_name: "app.fake.absolute_urls".to_string(),
                version: "3.0.0".to_string(),
                icon: "https://cdn.example.com/icon.svg".to_string(),
                permissions: None,
                description: None,
                registry: None,
                builds: universal_build("https://cdn.example.com/download.msox"),
                scopes: vec![],
            },
        ],
    };

    Mock::given(method("GET"))
        .and(path("/manifest.pb"))
        .respond_with(ResponseTemplate::new(200).set_body_bytes(manifest.encode_to_vec()))
        .mount(&server)
        .await;

    let TestRemoteContext { remote, .. } = remote_context;
    let mut registries = HashSet::new();
    registries.insert(format!("{}/manifest.pb", server.uri()));

    let results = remote.get_extension_manifest(&registries).await;

    assert_ok!(results.as_ref());
    let results = results.unwrap();
    assert_len_eq_x!(&results, 2);

    let spotify = results
        .iter()
        .find(|i| i.package_name == "app.fake.spotify")
        .unwrap();
    assert_eq!(spotify.display_name, "Fake Spotify Integration");
    assert_eq!(spotify.version, "2.1.0");
    assert_eq!(
        spotify.description,
        Some("Stream metadata and controls from fake spotify".to_string())
    );
    assert_eq!(
        spotify.icon,
        format!("{}/icons/spotify_logo.png", server.uri())
    );
    assert_eq!(
        spotify.builds[0].url,
        Some(format!("{}/downloads/spotify.msox", server.uri()))
    );

    let absolute = results
        .iter()
        .find(|i| i.package_name == "app.fake.absolute_urls")
        .unwrap();
    assert_eq!(absolute.display_name, "Absolute URLs Extension");
    assert_eq!(absolute.icon, "");
    assert_eq!(
        absolute.builds[0].url,
        Some("https://cdn.example.com/download.msox".to_string())
    );
}

#[test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
fn test_select_compatible_build_specificity_and_fallback() {
    let universal = ExtensionBuild {
        os: Some("universal".to_string()),
        arch: Some("universal".to_string()),
        url: Some("universal.msxt".to_string()),
        ..Default::default()
    };
    let os_only = ExtensionBuild {
        os: Some("linux".to_string()),
        arch: None,
        url: Some("linux-universal.msxt".to_string()),
        ..Default::default()
    };
    let arch_only = ExtensionBuild {
        os: None,
        arch: Some("x86_64".to_string()),
        url: Some("universal-x86_64.msxt".to_string()),
        ..Default::default()
    };
    let exact = ExtensionBuild {
        os: Some("linux".to_string()),
        arch: Some("x86_64".to_string()),
        url: Some("linux-x86_64.msxt".to_string()),
        ..Default::default()
    };
    let other = ExtensionBuild {
        os: Some("android".to_string()),
        arch: Some("aarch64".to_string()),
        url: Some("android-aarch64.msxt".to_string()),
        ..Default::default()
    };

    let all = vec![
        universal.clone(),
        arch_only.clone(),
        os_only.clone(),
        exact.clone(),
        other.clone(),
    ];
    let matched =
        crate::platform::select_compatible_build(&all, "linux", "x86_64", "app.test.multi")
            .unwrap()
            .unwrap();
    assert_eq!(matched.url.as_deref(), Some("linux-x86_64.msxt"));

    let arm_builds = [universal.clone(), os_only.clone(), other.clone()];
    let matched_arm =
        crate::platform::select_compatible_build(&arm_builds, "linux", "aarch64", "app.test.multi")
            .unwrap()
            .unwrap();
    assert_eq!(matched_arm.url.as_deref(), Some("linux-universal.msxt"));

    let mac_builds = [universal, os_only, other.clone()];
    let matched_mac =
        crate::platform::select_compatible_build(&mac_builds, "macos", "aarch64", "app.test.multi")
            .unwrap()
            .unwrap();
    assert_eq!(matched_mac.url.as_deref(), Some("universal.msxt"));

    let win_builds = [other];
    let none_matched = crate::platform::select_compatible_build(
        &win_builds,
        "windows",
        "x86_64",
        "app.test.multi",
    )
    .unwrap();
    assert!(none_matched.is_none());
}

#[test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
fn test_select_compatible_build_macos_rosetta_fallback() {
    let intel_mac = ExtensionBuild {
        os: Some("macos".to_string()),
        arch: Some("x86_64".to_string()),
        url: Some("macos-x86_64.msxt".to_string()),
        ..Default::default()
    };
    let apple_mac = ExtensionBuild {
        os: Some("macos".to_string()),
        arch: Some("aarch64".to_string()),
        url: Some("macos-aarch64.msxt".to_string()),
        ..Default::default()
    };
    let universal = ExtensionBuild {
        os: Some("universal".to_string()),
        arch: Some("universal".to_string()),
        url: Some("universal.msxt".to_string()),
        ..Default::default()
    };

    let only_intel = [intel_mac.clone(), universal];
    let matched_fallback = crate::platform::select_compatible_build(
        &only_intel,
        "macos",
        "aarch64",
        "app.test.spotify",
    )
    .unwrap()
    .unwrap();
    assert_eq!(matched_fallback.url.as_deref(), Some("macos-x86_64.msxt"));

    let both = [intel_mac, apple_mac];
    let matched_native =
        crate::platform::select_compatible_build(&both, "macos", "aarch64", "app.test.spotify")
            .unwrap()
            .unwrap();
    assert_eq!(matched_native.url.as_deref(), Some("macos-aarch64.msxt"));
}

#[test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
fn test_select_compatible_build_rejects_aliases_and_invalid_values() {
    let alias_os = ExtensionBuild {
        os: Some("darwin".to_string()),
        arch: Some("x86_64".to_string()),
        ..Default::default()
    };
    assert!(matches!(
        crate::platform::select_compatible_build(&[alias_os], "macos", "x86_64", "app.test.alias"),
        Err(crate::errors::ExtensionError::InvalidPlatform { .. })
    ));

    let alias_arch = ExtensionBuild {
        os: Some("android".to_string()),
        arch: Some("arm64".to_string()),
        ..Default::default()
    };
    assert!(matches!(
        crate::platform::select_compatible_build(
            &[alias_arch],
            "android",
            "aarch64",
            "app.test.alias"
        ),
        Err(crate::errors::ExtensionError::InvalidPlatform { .. })
    ));
}

#[rstest]
#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_download_extension_incompatible_platform(remote_context: TestRemoteContext) {
    let other_os = if std::env::consts::OS == "linux" {
        "android"
    } else {
        "linux"
    };
    let manifest = ExtensionManifest {
        package_name: "app.test.incompat".to_string(),
        version: "1.0.0".to_string(),
        builds: vec![ExtensionBuild {
            os: Some(other_os.to_string()),
            arch: Some("x86_64".to_string()),
            url: Some("https://example.com/incompat.msxt".to_string()),
            ..Default::default()
        }],
        ..Default::default()
    };
    let result = remote_context.remote.download_extension(manifest).await;
    assert!(matches!(
        result,
        Err(crate::errors::ExtensionError::IncompatiblePlatform { .. })
    ));
}

#[rstest]
#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_download_extension_with_progress_reports_percentages(
    remote_context: TestRemoteContext,
) {
    use sha2::Digest;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    let payload = vec![b'a'; 1024];
    let expected_hash = hex::encode(sha2::Sha256::digest(&payload));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();

    tokio::spawn(async move {
        if let Ok((mut stream, _)) = listener.accept().await {
            let mut req_buf = [0u8; 1024];
            let _ = stream.read(&mut req_buf).await;
            let header = format!(
                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                payload.len()
            );
            let _ = stream.write_all(header.as_bytes()).await;
            let _ = stream.write_all(&payload[..512]).await;
            let _ = stream.flush().await;
            let _ = stream.write_all(&payload[512..]).await;
            let _ = stream.flush().await;
            let _ = stream.shutdown().await;
        }
    });

    let manifest = ExtensionManifest {
        package_name: "app.test.progress".to_string(),
        version: "1.0.0".to_string(),
        builds: vec![ExtensionBuild {
            url: Some(format!("http://{}/ext.msxt", addr)),
            sha256: Some(expected_hash),
            ..Default::default()
        }],
        ..Default::default()
    };

    let mut progress_updates = Vec::new();
    let downloaded_path = remote_context
        .remote
        .download_extension_with_progress(manifest, |p| {
            progress_updates.push(p);
        })
        .await
        .unwrap();

    assert!(downloaded_path.exists());
    assert_eq!(progress_updates.first().copied().flatten(), Some(0.0));
    assert_eq!(progress_updates.last().copied().flatten(), Some(1.0));
}

#[rstest]
#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_download_extension_rejects_non_2xx_status(remote_context: TestRemoteContext) {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        if let Ok((mut stream, _)) = listener.accept().await {
            let mut req_buf = [0u8; 1024];
            let _ = stream.read(&mut req_buf).await;
            let response = "HTTP/1.1 618 jwt:jwt-not-provided\r\nContent-Length: 16\r\nConnection: close\r\n\r\n<html>618</html>";
            let _ = stream.write_all(response.as_bytes()).await;
            let _ = stream.flush().await;
            let _ = stream.shutdown().await;
        }
    });
    let manifest = ExtensionManifest {
        package_name: "app.test.http618".to_string(),
        version: "1.0.0".to_string(),
        builds: vec![ExtensionBuild {
            url: Some(format!("http://{}/ext.msxt", addr)),
            sha256: Some(
                "0000000000000000000000000000000000000000000000000000000000000000".to_string(),
            ),
            ..Default::default()
        }],
        ..Default::default()
    };

    let result = remote_context
        .remote
        .download_extension_with_progress(manifest, |_| {})
        .await;

    assert!(matches!(
        result,
        Err(ExtensionError::HttpStatus { status: 618, .. })
    ));
}

#[rstest]
#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_fetch_registry_rejects_non_2xx_status(remote_context: TestRemoteContext) {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        if let Ok((mut stream, _)) = listener.accept().await {
            let mut req_buf = [0u8; 1024];
            let _ = stream.read(&mut req_buf).await;
            let response = "HTTP/1.1 618 jwt:jwt-not-provided\r\nContent-Length: 16\r\nConnection: close\r\n\r\n<html>618</html>";
            let _ = stream.write_all(response.as_bytes()).await;
            let _ = stream.flush().await;
            let _ = stream.shutdown().await;
        }
    });
    let mut registries = HashSet::new();
    registries.insert(format!("http://{}/manifest.pb", addr));

    let result = remote_context
        .remote
        .get_extension_manifest(&registries)
        .await;

    assert!(result.unwrap().is_empty());
    assert!(logs_contain("HttpStatus"));
}

#[rstest]
#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_fetch_registry_icon_origin_and_base_url_policy(remote_context: TestRemoteContext) {
    let server = MockServer::start().await;
    let same_origin_old_icon = format!(
        "{}/releases/download/release-old/app.demo-icon.png",
        server.uri()
    );
    let manifest = ExtensionRegistryManifest {
        name: "policy_registry".to_string(),
        public_key: None,
        extensions: vec![
            ExtensionManifest {
                display_name: "Relative".to_string(),
                package_name: "app.test.relative".to_string(),
                version: "1.0.0".to_string(),
                icon: "app.demo-icon.png".to_string(),
                builds: universal_build("relative.msxt"),
                ..Default::default()
            },
            ExtensionManifest {
                display_name: "Traversal".to_string(),
                package_name: "app.test.traversal".to_string(),
                version: "1.0.0".to_string(),
                icon: "../../escape.png".to_string(),
                builds: universal_build("traversal.msxt"),
                ..Default::default()
            },
            ExtensionManifest {
                display_name: "Same Origin".to_string(),
                package_name: "app.test.same_origin".to_string(),
                version: "1.0.0".to_string(),
                icon: same_origin_old_icon.clone(),
                builds: universal_build("same.msxt"),
                ..Default::default()
            },
            ExtensionManifest {
                display_name: "Cross Origin".to_string(),
                package_name: "app.test.cross_origin".to_string(),
                version: "1.0.0".to_string(),
                icon: "https://evil.example.com/icon.png".to_string(),
                builds: universal_build("cross.msxt"),
                ..Default::default()
            },
        ],
    };

    Mock::given(method("GET"))
        .and(path("/releases/latest/download/manifest.pb"))
        .respond_with(ResponseTemplate::new(200).set_body_bytes(manifest.encode_to_vec()))
        .mount(&server)
        .await;

    let mut registries = HashSet::new();
    registries.insert(format!(
        "{}/releases/latest/download/manifest.pb",
        server.uri()
    ));

    let results = remote_context
        .remote
        .get_extension_manifest(&registries)
        .await
        .unwrap();

    let by_pkg = |pkg: &str| results.iter().find(|i| i.package_name == pkg).unwrap();
    assert_eq!(
        by_pkg("app.test.relative").icon,
        format!(
            "{}/releases/latest/download/app.demo-icon.png",
            server.uri()
        )
    );
    assert_eq!(by_pkg("app.test.traversal").icon, "");
    assert_eq!(by_pkg("app.test.same_origin").icon, same_origin_old_icon);
    assert_eq!(by_pkg("app.test.cross_origin").icon, "");
}
