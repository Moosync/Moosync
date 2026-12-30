use std::{
    env, fs,
    panic::{AssertUnwindSafe, catch_unwind},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    thread,
    time::Duration,
};

use assertables::assert_some;
use extensions_proto::moosync::types::{
    ExtensionManifest, HostPermission, ManifestPermissions, PathPermission,
};
use extism::{Manifest, PluginBuilder, Wasm};
use prost::Message;
use rstest::rstest;
use tempdir::TempDir;
use tracing_test::traced_test;
use wiremock::{
    Mock, MockServer, ResponseTemplate,
    matchers::{method, path},
};

use crate::{
    context::{
        extism_context::{
            CompileSlotGuard, ExtismContext, MAX_CONCURRENT_COMPILATIONS, PluginFailureKind,
            classify_extism_error, interpreter_config, local_timezone_offset_minutes,
        },
        mod_test::MockReply,
    },
    extension::Extension,
};

#[test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
fn test_get_allowed_paths() {
    let temp_dir = TempDir::new("test_allowed_paths").unwrap();
    let cache_dir = temp_dir.path().join("cache");
    let existing_sub = cache_dir.join("sub_dir");
    fs::create_dir_all(&existing_sub).unwrap();
    let env_sub = temp_dir.path().join("env_dir");
    fs::create_dir_all(&env_sub).unwrap();
    unsafe {
        env::set_var("MOOSYNC_TEST_PATH_VAR", &env_sub);
    }
    let paths = vec![
        PathPermission {
            source: format!("{}/sub_dir", "{CACHE_DIR}"),
            target: "/guest/cache_sub".to_string(),
            justification: "Cache sub dir".to_string(),
        },
        PathPermission {
            source: "{MOOSYNC_TEST_PATH_VAR}".to_string(),
            target: "/guest/env_dir".to_string(),
            justification: "Env dir".to_string(),
        },
        PathPermission {
            source: "/non/existent/path/for/sure".to_string(),
            target: "/guest/invalid".to_string(),
            justification: "Invalid dir".to_string(),
        },
    ];
    let permissions = ManifestPermissions {
        paths,
        hosts: vec![],
        binaries: vec![],
        webview_keys: vec![],
    };

    let allowed = ExtismContext::get_allowed_paths(&permissions, &cache_dir, None, None);

    assert_some!(allowed.get(&existing_sub.to_string_lossy().to_string()));
    assert_some!(allowed.get(&env_sub.to_string_lossy().to_string()));
    assert_eq!(allowed.len(), 2);
}

#[rstest]
#[case(134, true, PluginFailureKind::Interrupted)]
#[case(134, false, PluginFailureKind::Trapped)]
#[case(1, false, PluginFailureKind::Trapped)]
#[case(-1, false, PluginFailureKind::ApplicationError)]
#[case(-1, true, PluginFailureKind::ApplicationError)]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
fn test_classify_extism_error(
    #[case] exit_code: i32,
    #[case] was_cancelled: bool,
    #[case] expected: PluginFailureKind,
) {
    let actual = classify_extism_error(exit_code, was_cancelled);

    assert_eq!(actual, expected);
}

#[test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
fn test_interpreter_config_runs_plugins() {
    let module_returning_zero = b"\0asm\x01\0\0\0\x01\x05\x01\x60\0\x01\x7f\x03\x02\x01\0\
        \x07\x07\x01\x03run\0\0\x0a\x06\x01\x04\0\x41\0\x0b";
    let manifest = Manifest::new([Wasm::data(module_returning_zero.to_vec())]);
    let mut plugin = PluginBuilder::new(manifest)
        .with_wasi(true)
        .with_cache_disabled()
        .with_wasmtime_config(interpreter_config().unwrap())
        .build()
        .unwrap();

    let output = plugin.call::<&str, Vec<u8>>("run", "").unwrap();

    assert!(output.is_empty());
}

#[test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
fn test_interpreter_config_runs_gc_allocation() {
    let gc_module = r#"(module
  (type $box (struct (field i64) (field i64) (field i64) (field i64) (field i64) (field i64)))
  (func (export "run") (result i32)
    (drop (struct.new $box
      (i64.const 1) (i64.const 2) (i64.const 3)
      (i64.const 4) (i64.const 5) (i64.const 6)))
    (i32.const 0)))"#;
    let manifest = Manifest::new([Wasm::data(gc_module.as_bytes().to_vec())]);
    let mut plugin = PluginBuilder::new(manifest)
        .with_wasi(true)
        .with_cache_disabled()
        .with_wasmtime_config(interpreter_config().unwrap())
        .build()
        .unwrap();

    let output = plugin.call::<&str, Vec<u8>>("run", "").unwrap();

    assert!(output.is_empty());
}

#[test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
fn test_compile_slot_guard_releases_slot_on_panic() {
    let (tx, rx) = mpsc::channel();
    thread::spawn(move || {
        for _ in 0..=MAX_CONCURRENT_COMPILATIONS {
            let _ = catch_unwind(AssertUnwindSafe(|| {
                let _guard = CompileSlotGuard::acquire();
                panic!("simulated compile panic");
            }));
        }
        let _ = tx.send(());
    });

    let completed = rx.recv_timeout(Duration::from_secs(5));

    assert!(completed.is_ok());
}

#[test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
fn test_local_timezone_offset_minutes_in_valid_range() {
    let offset = local_timezone_offset_minutes();

    assert!((-720..=840).contains(&offset));
}

#[tracing::instrument(level = "debug", skip_all)]
fn build_http_headers_check_wat(url: &str, expected_header_fragment: &str) -> String {
    let req_json = format!(r#"{{"url":"{url}"}}"#);
    let req_len = req_json.len();
    let needle_len = expected_header_fragment.len();
    let req_escaped = req_json.replace('\\', "\\\\").replace('"', "\\\"");
    let needle_escaped = expected_header_fragment
        .replace('\\', "\\\\")
        .replace('"', "\\\"");
    format!(
        r#"(module
  (import "extism:host/env" "alloc" (func $alloc (param i64) (result i64)))
  (import "extism:host/env" "store_u8" (func $store_u8 (param i64 i32)))
  (import "extism:host/env" "load_u8" (func $load_u8 (param i64) (result i32)))
  (import "extism:host/env" "length" (func $length (param i64) (result i64)))
  (import "extism:host/env" "http_request" (func $http_request (param i64 i64) (result i64)))
  (import "extism:host/env" "http_status_code" (func $http_status_code (result i32)))
  (import "extism:host/env" "http_headers" (func $http_headers (result i64)))
  (memory (export "memory") 1)
  (data (i32.const 0) "{req_escaped}")
  (data (i32.const 512) "{needle_escaped}")
  (func (export "entry") (result i32)
    (local $req_ptr i64)
    (local $i i32)
    (local $headers_ptr i64)
    (local $headers_len i64)
    (local $pos i64)
    (local $j i32)
    (local $matched i32)
    (local.set $req_ptr (call $alloc (i64.const {req_len})))
    (block $copy_done
      (loop $copy_loop
        (br_if $copy_done (i32.ge_u (local.get $i) (i32.const {req_len})))
        (call $store_u8
          (i64.add (local.get $req_ptr) (i64.extend_i32_u (local.get $i)))
          (i32.load8_u (local.get $i)))
        (local.set $i (i32.add (local.get $i) (i32.const 1)))
        (br $copy_loop)))
    (drop (call $http_request (local.get $req_ptr) (i64.const 0)))
    (if (i32.ne (call $http_status_code) (i32.const 200))
      (then (return (i32.const 1))))
    (local.set $headers_ptr (call $http_headers))
    (if (i64.eqz (local.get $headers_ptr))
      (then (return (i32.const 2))))
    (local.set $headers_len (call $length (local.get $headers_ptr)))
    (if (i64.lt_u (local.get $headers_len) (i64.const {needle_len}))
      (then (return (i32.const 3))))
    (block $outer_done
      (loop $outer_loop
        (br_if $outer_done
          (i64.gt_u
            (i64.add (local.get $pos) (i64.const {needle_len}))
            (local.get $headers_len)))
        (local.set $j (i32.const 0))
        (local.set $matched (i32.const 1))
        (block $inner_done
          (loop $inner_loop
            (br_if $inner_done (i32.ge_u (local.get $j) (i32.const {needle_len})))
            (if (i32.ne
                  (call $load_u8
                    (i64.add
                      (i64.add (local.get $headers_ptr) (local.get $pos))
                      (i64.extend_i32_u (local.get $j))))
                  (i32.load8_u (i32.add (i32.const 512) (local.get $j))))
              (then
                (local.set $matched (i32.const 0))
                (br $inner_done)))
            (local.set $j (i32.add (local.get $j) (i32.const 1)))
            (br $inner_loop)))
        (if (local.get $matched)
          (then (return (i32.const 0))))
        (local.set $pos (i64.add (local.get $pos) (i64.const 1)))
        (br $outer_loop)))
    (i32.const 3))
)"#
    )
}

#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_extism_plugin_receives_http_response_headers() {
    let temp_dir = TempDir::new("test_extism_http_headers").unwrap();
    let ext_dir = temp_dir.path().join("ext");
    let cache_dir = temp_dir.path().join("cache");
    fs::create_dir_all(&ext_dir).unwrap();
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/check"))
        .respond_with(
            ResponseTemplate::new(200)
                .insert_header("Last-Modified", "Fri, 25 Dec 2026 18:25:11 GMT")
                .set_body_string("ok"),
        )
        .mount(&server)
        .await;
    let wasm_path = ext_dir.join("plugin.wasm");
    fs::write(
        &wasm_path,
        build_http_headers_check_wat(&format!("{}/check", server.uri()), "25 Dec 2026"),
    )
    .unwrap();
    let manifest = ExtensionManifest {
        package_name: "app.test.httpheaders".to_string(),
        extension_entry: "plugin.wasm".to_string(),
        permissions: Some(ManifestPermissions {
            hosts: vec![HostPermission {
                host: "127.0.0.1".to_string(),
                justification: "Local test server".to_string(),
            }],
            paths: vec![],
            binaries: vec![],
            webview_keys: vec![],
        }),
        ..Default::default()
    };
    let manifest_path = ext_dir.join("manifest.pb");
    fs::write(&manifest_path, manifest.encode_to_vec()).unwrap();
    let has_started = Arc::new(AtomicBool::new(false));

    let extension = Extension::new(
        &manifest_path,
        Arc::new(MockReply::default()),
        cache_dir,
        Arc::clone(&has_started),
    )
    .unwrap();
    let context_result = extension.wait_context().await;

    assert!(context_result.is_ok());
    assert!(has_started.load(Ordering::SeqCst));
}
