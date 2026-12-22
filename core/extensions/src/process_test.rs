use std::{
    collections::HashMap,
    fs,
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
    time::Duration,
};

use extensions_proto::moosync::types::{
    BinaryPermission, GetProcessStatusRequest, KillProcessRequest, ReadProcessStdoutRequest,
    SpawnProcessRequest, WriteProcessStdinRequest,
};

use crate::process::{ExtensionProcessManager, md5_hex, sha256_hex, sha512_hex};

#[cfg(unix)]
fn create_test_binary(dir: &Path, name: &str, script_content: &str) -> (PathBuf, BinaryPermission) {
    let binary_path = dir.join(name);
    fs::write(&binary_path, script_content).unwrap();
    let mut perms = fs::metadata(&binary_path).unwrap().permissions();
    perms.set_mode(0o755);
    fs::set_permissions(&binary_path, perms).unwrap();

    let bytes = fs::read(&binary_path).unwrap();
    let mut hashes = HashMap::new();
    hashes.insert("sha256".to_string(), sha256_hex(&bytes));
    hashes.insert("sha512".to_string(), sha512_hex(&bytes));
    hashes.insert("md5".to_string(), md5_hex(&bytes));

    let perm = BinaryPermission {
        name: name.to_string(),
        hashes,
        justification: "Test binary".to_string(),
    };
    (binary_path, perm)
}

#[test]
#[cfg(unix)]
fn test_process_manager_lifecycle_and_stdio() {
    let tmp = tempdir::TempDir::new("test_proc_mgr").unwrap();
    let script = "#!/bin/sh\nread line\necho \"REPLY:$line\"\n";
    let (bin_path, perm) = create_test_binary(tmp.path(), "echo_bin", script);

    let mut allowed_paths = HashMap::new();
    allowed_paths.insert("test".to_string(), tmp.path().to_path_buf());

    let mgr = ExtensionProcessManager::new(Some(allowed_paths), vec![perm]);

    let spawn_res = mgr.spawn_process(SpawnProcessRequest {
        path: bin_path.file_name().unwrap().to_str().unwrap().to_string(),
        args: vec![],
        env: Default::default(),
    });
    assert!(spawn_res.is_ok());
    let proc_info = spawn_res.unwrap();
    assert_eq!(proc_info.process_id, 1);
    assert!(proc_info.pid > 0);

    let write_res = mgr.write_process_stdin(WriteProcessStdinRequest {
        process_id: proc_info.process_id,
        data: b"hello world\n".to_vec(),
    });
    assert!(write_res.is_ok());
    assert_eq!(write_res.unwrap().bytes_written, 12);

    std::thread::sleep(Duration::from_millis(150));

    let read_res = mgr.read_process_stdout(ReadProcessStdoutRequest {
        process_id: proc_info.process_id,
        max_bytes: Some(1024),
    });
    assert!(read_res.is_ok());
    let stdout_data = read_res.unwrap().data;
    assert_eq!(String::from_utf8_lossy(&stdout_data), "REPLY:hello world\n");

    let status_res = mgr.get_process_status(GetProcessStatusRequest {
        process_id: proc_info.process_id,
    });
    assert!(status_res.is_ok());

    let kill_res = mgr.kill_process(KillProcessRequest {
        process_id: proc_info.process_id,
    });
    assert!(kill_res.is_ok());
    assert!(kill_res.unwrap().success);
}

#[test]
#[cfg(unix)]
fn test_process_manager_hash_mismatch_rejected() {
    let tmp = tempdir::TempDir::new("test_hash_reject").unwrap();
    let script = "#!/bin/sh\necho hi\n";
    let (bin_path, _perm) = create_test_binary(tmp.path(), "test_bin", script);

    let mut allowed_paths = HashMap::new();
    allowed_paths.insert("test".to_string(), tmp.path().to_path_buf());

    let bad_perm = BinaryPermission {
        name: "test_bin".to_string(),
        hashes: [(
            "sha256".to_string(),
            "0000000000000000000000000000000000000000000000000000000000000000".to_string(),
        )]
        .into_iter()
        .collect(),
        justification: "test".to_string(),
    };

    let mgr = ExtensionProcessManager::new(Some(allowed_paths), vec![bad_perm]);

    let spawn_res = mgr.spawn_process(SpawnProcessRequest {
        path: bin_path.file_name().unwrap().to_str().unwrap().to_string(),
        args: vec![],
        env: Default::default(),
    });
    assert!(spawn_res.is_err());
    let err_str = spawn_res.err().unwrap().to_string();
    assert!(err_str.contains("Binary hash"));
}

#[test]
#[cfg(unix)]
fn test_process_manager_sha512_and_md5_verification() {
    let tmp = tempdir::TempDir::new("test_multi_hash").unwrap();
    let script = "#!/bin/sh\necho ok\n";
    let (bin_path, mut perm) = create_test_binary(tmp.path(), "test_bin", script);

    let mut allowed_paths = HashMap::new();
    allowed_paths.insert("test".to_string(), tmp.path().to_path_buf());

    let mgr = ExtensionProcessManager::new(Some(allowed_paths.clone()), vec![perm.clone()]);
    let spawn_res = mgr.spawn_process(SpawnProcessRequest {
        path: bin_path.file_name().unwrap().to_str().unwrap().to_string(),
        args: vec![],
        env: Default::default(),
    });
    assert!(spawn_res.is_ok());

    perm.hashes
        .insert("md5".to_string(), "badmd5hash".to_string());
    let mgr_bad_md5 = ExtensionProcessManager::new(Some(allowed_paths.clone()), vec![perm.clone()]);
    let spawn_bad_md5 = mgr_bad_md5.spawn_process(SpawnProcessRequest {
        path: bin_path.file_name().unwrap().to_str().unwrap().to_string(),
        args: vec![],
        env: Default::default(),
    });
    assert!(spawn_bad_md5.is_err());

    perm.hashes.remove("md5");
    perm.hashes
        .insert("sha512".to_string(), "badsha512hash".to_string());
    let mgr_bad_sha512 = ExtensionProcessManager::new(Some(allowed_paths), vec![perm]);
    let spawn_bad_sha512 = mgr_bad_sha512.spawn_process(SpawnProcessRequest {
        path: bin_path.file_name().unwrap().to_str().unwrap().to_string(),
        args: vec![],
        env: Default::default(),
    });
    assert!(spawn_bad_sha512.is_err());
}

#[test]
#[cfg(unix)]
fn test_process_manager_unpermitted_binary_name_rejected() {
    let tmp = tempdir::TempDir::new("test_unpermitted_bin").unwrap();
    let script = "#!/bin/sh\necho unpermitted\n";
    let (bin_path, perm) = create_test_binary(tmp.path(), "test_bin", script);

    let mut allowed_paths = HashMap::new();
    allowed_paths.insert("test".to_string(), tmp.path().to_path_buf());

    let mut unpermitted_perm = perm;
    unpermitted_perm.name = "other_bin".to_string();

    let mgr = ExtensionProcessManager::new(Some(allowed_paths), vec![unpermitted_perm]);
    let spawn_res = mgr.spawn_process(SpawnProcessRequest {
        path: bin_path.file_name().unwrap().to_str().unwrap().to_string(),
        args: vec![],
        env: Default::default(),
    });
    assert!(spawn_res.is_err());
    let err_str = spawn_res.err().unwrap().to_string();
    assert!(err_str.contains("Binary") || err_str.contains("permitted"));
}

#[test]
#[cfg(unix)]
fn test_process_manager_path_traversal_rejected() {
    let tmp = tempdir::TempDir::new("test_traversal").unwrap();
    let script = "#!/bin/sh\necho hi\n";
    let (_bin_path, perm) = create_test_binary(tmp.path(), "test_bin", script);

    let sub_dir = tmp.path().join("sub");
    fs::create_dir_all(&sub_dir).unwrap();

    let mut allowed_paths = HashMap::new();
    allowed_paths.insert("sub".to_string(), sub_dir);

    let mgr = ExtensionProcessManager::new(Some(allowed_paths), vec![perm]);

    let spawn_res = mgr.spawn_process(SpawnProcessRequest {
        path: "../test_bin".to_string(),
        args: vec![],
        env: Default::default(),
    });
    assert!(spawn_res.is_err());
    let err_str = spawn_res.err().unwrap().to_string();
    assert!(err_str.contains("outside allowed extension paths"));
}

#[test]
#[cfg(unix)]
fn test_process_manager_internal_parent_dir_allowed() {
    let tmp = tempdir::TempDir::new("test_internal_parent").unwrap();
    let sub = tmp.path().join("sub");
    fs::create_dir_all(&sub).unwrap();
    let script = "#!/bin/sh\necho hi\n";
    let (_bin_path, perm) = create_test_binary(&sub, "test_bin", script);

    let mut allowed_paths = HashMap::new();
    allowed_paths.insert("root".to_string(), tmp.path().to_path_buf());

    let mgr = ExtensionProcessManager::new(Some(allowed_paths), vec![perm]);

    let spawn_res = mgr.spawn_process(SpawnProcessRequest {
        path: "sub/../sub/test_bin".to_string(),
        args: vec![],
        env: Default::default(),
    });
    assert!(spawn_res.is_ok());
}

#[test]
#[cfg(unix)]
fn test_process_manager_outside_allowed_rejected() {
    let tmp1 = tempdir::TempDir::new("test_allowed").unwrap();
    let tmp2 = tempdir::TempDir::new("test_outside").unwrap();

    let script = "#!/bin/sh\necho outside\n";
    let (outside_bin, perm) = create_test_binary(tmp2.path(), "outside_bin", script);

    let mut allowed_paths = HashMap::new();
    allowed_paths.insert("test".to_string(), tmp1.path().to_path_buf());

    let mgr = ExtensionProcessManager::new(Some(allowed_paths), vec![perm]);

    let spawn_res = mgr.spawn_process(SpawnProcessRequest {
        path: outside_bin.to_string_lossy().to_string(),
        args: vec![],
        env: Default::default(),
    });
    assert!(spawn_res.is_err());
    let err_str = spawn_res.err().unwrap().to_string();
    assert!(err_str.contains("outside allowed extension paths"));
}

#[tokio::test]
#[cfg(unix)]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_process_manager_streams_output_events_and_resolves_args() {
    use std::sync::Arc;

    use extensions_proto::moosync::types::{
        ExtensionCommand, extension_command, process_event_request,
    };
    use tokio::sync::mpsc;

    use crate::{errors::ExtensionError, event_sink::ExtensionEventSink};

    struct ChannelSink {
        tx: mpsc::UnboundedSender<ExtensionCommand>,
    }

    #[async_trait::async_trait]
    impl ExtensionEventSink for ChannelSink {
        #[tracing::instrument(level = "debug", skip_all)]
        async fn dispatch(&self, command: ExtensionCommand) -> Result<(), ExtensionError> {
            let _ = self.tx.send(command);
            Ok(())
        }
    }

    let tmp = tempdir::TempDir::new("test_proc_events").unwrap();
    let data_file = tmp.path().join("data.txt");
    fs::write(&data_file, b"payload").unwrap();
    let script = "#!/bin/sh\necho \"ARG1:$1\"\necho \"ARG2:$2\"\necho \"ERR\" >&2\n";
    let (bin_path, perm) = create_test_binary(tmp.path(), "emit_bin", script);

    let mut allowed_paths = HashMap::new();
    allowed_paths.insert(
        tmp.path().to_string_lossy().to_string(),
        PathBuf::from("/guest"),
    );
    let (tx, mut rx) = mpsc::unbounded_channel();
    let mgr = ExtensionProcessManager::with_sink(
        Some(allowed_paths),
        vec![perm],
        Arc::new(ChannelSink { tx }),
    );

    let spawn_res = mgr
        .spawn_process(SpawnProcessRequest {
            path: bin_path.file_name().unwrap().to_str().unwrap().to_string(),
            args: vec!["/guest/data.txt".to_string(), "--flag".to_string()],
            env: Default::default(),
        })
        .unwrap();

    let mut stdout = Vec::new();
    let mut stderr = Vec::new();
    while let Ok(Some(cmd)) = tokio::time::timeout(Duration::from_millis(500), rx.recv()).await {
        if let Some(extension_command::Event::ProcessEvent(ev)) = cmd.event
            && let Some(process_event_request::Event::Output(out)) = ev.event
        {
            assert_eq!(ev.process_id, spawn_res.process_id);
            stdout.extend_from_slice(&out.stdout);
            stderr.extend_from_slice(&out.stderr);
            if stdout.contains(&b'\n') && stderr.contains(&b'\n') {
                break;
            }
        }
    }

    let stdout_str = String::from_utf8_lossy(&stdout);
    assert!(stdout_str.contains(&format!(
        "ARG1:{}",
        dunce::canonicalize(&data_file).unwrap().display()
    )));
    assert!(stdout_str.contains("ARG2:--flag"));
    assert_eq!(stderr, b"ERR\n");
}

#[cfg(unix)]
#[tokio::test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_spawn_process_dispatches_exited_event() {
    use std::sync::Arc;

    use extensions_proto::moosync::types::{
        ExtensionCommand, extension_command, process_event_request,
    };
    use tokio::sync::mpsc;

    use crate::{errors::ExtensionError, event_sink::ExtensionEventSink};

    struct ChannelSink {
        tx: mpsc::UnboundedSender<ExtensionCommand>,
    }

    #[async_trait::async_trait]
    impl ExtensionEventSink for ChannelSink {
        #[tracing::instrument(level = "debug", skip_all)]
        async fn dispatch(&self, command: ExtensionCommand) -> Result<(), ExtensionError> {
            let _ = self.tx.send(command);
            Ok(())
        }
    }

    let tmp = tempdir::TempDir::new("proc_exit_event").unwrap();
    let (bin_path, perm) =
        create_test_binary(tmp.path(), "exit_test.sh", "#!/bin/sh\necho done\nexit 0\n");

    let mut allowed_paths = HashMap::new();
    allowed_paths.insert(
        tmp.path().to_string_lossy().to_string(),
        PathBuf::from("/guest"),
    );
    let (tx, mut rx) = mpsc::unbounded_channel();
    let mgr = ExtensionProcessManager::with_sink(
        Some(allowed_paths),
        vec![perm],
        Arc::new(ChannelSink { tx }),
    );

    let spawn_res = mgr
        .spawn_process(SpawnProcessRequest {
            path: bin_path.file_name().unwrap().to_str().unwrap().to_string(),
            args: vec![],
            env: Default::default(),
        })
        .unwrap();

    let mut exit_code = None;
    while let Ok(Some(cmd)) = tokio::time::timeout(Duration::from_secs(2), rx.recv()).await {
        if let Some(extension_command::Event::ProcessEvent(ev)) = cmd.event
            && let Some(process_event_request::Event::Exited(code)) = ev.event
        {
            assert_eq!(ev.process_id, spawn_res.process_id);
            exit_code = Some(code);
            break;
        }
    }

    assert_eq!(exit_code, Some(0));
}

#[test]
#[cfg(unix)]
#[tracing::instrument(level = "debug", skip_all)]
fn test_process_manager_hash_mismatch_identifies_binary_and_algo() {
    let tmp = tempdir::TempDir::new("test_hash_diag").unwrap();
    let (bin_path, _perm) = create_test_binary(tmp.path(), "aaudio_sink", "#!/bin/sh\necho hi\n");
    let mut allowed_paths = HashMap::new();
    allowed_paths.insert(
        tmp.path().to_string_lossy().to_string(),
        PathBuf::from("/cache/bin"),
    );
    let bad_perm = BinaryPermission {
        name: bin_path.to_string_lossy().to_string(),
        hashes: [(
            "sha256".to_string(),
            "0000000000000000000000000000000000000000000000000000000000000000".to_string(),
        )]
        .into_iter()
        .collect(),
        justification: "test".to_string(),
    };
    let mgr = ExtensionProcessManager::new(Some(allowed_paths), vec![bad_perm]);

    let spawn_res = mgr.spawn_process(SpawnProcessRequest {
        path: "/cache/bin/aaudio_sink".to_string(),
        args: vec![],
        env: Default::default(),
    });

    assert!(spawn_res.is_err());
    let err_str = spawn_res.err().unwrap().to_string();
    assert!(err_str.contains("Binary hash"));
    assert!(err_str.contains("not declared in manifest permissions"));
    assert!(err_str.contains("aaudio_sink"));
    assert!(err_str.contains("sha256"));
}

#[test]
#[cfg(unix)]
#[tracing::instrument(level = "debug", skip_all)]
fn test_process_manager_matches_distinct_binaries_in_same_allowed_dir() {
    let tmp = tempdir::TempDir::new("test_distinct_bins").unwrap();
    let (soloist_path, mut soloist_perm) =
        create_test_binary(tmp.path(), "soloist", "#!/bin/sh\necho soloist\n");
    let (aligned_path, mut aligned_perm) =
        create_test_binary(tmp.path(), "soloist_aligned", "#!/bin/sh\necho aligned\n");
    let (aaudio_path, mut aaudio_perm) =
        create_test_binary(tmp.path(), "aaudio_sink", "#!/bin/sh\necho aaudio\n");
    soloist_perm.name = soloist_path.to_string_lossy().to_string();
    aligned_perm.name = aligned_path.to_string_lossy().to_string();
    aaudio_perm.name = aaudio_path.to_string_lossy().to_string();
    let mut allowed_paths = HashMap::new();
    allowed_paths.insert(
        tmp.path().to_string_lossy().to_string(),
        PathBuf::from("/cache/bin"),
    );
    let mgr = ExtensionProcessManager::new(
        Some(allowed_paths),
        vec![soloist_perm, aligned_perm, aaudio_perm],
    );

    let aligned_res = mgr.spawn_process(SpawnProcessRequest {
        path: "/cache/bin/soloist_aligned".to_string(),
        args: vec![],
        env: Default::default(),
    });
    let aaudio_res = mgr.spawn_process(SpawnProcessRequest {
        path: "/cache/bin/aaudio_sink".to_string(),
        args: vec![],
        env: Default::default(),
    });

    assert!(aligned_res.is_ok());
    assert!(aaudio_res.is_ok());
}

#[test]
#[cfg(unix)]
#[tracing::instrument(level = "debug", skip_all)]
fn test_process_manager_undeclared_binary_reports_not_declared_in_manifest() {
    let tmp = tempdir::TempDir::new("test_undeclared_bin").unwrap();
    let (bin_path, mut perm) =
        create_test_binary(tmp.path(), "soloist_v2.1.1_new", "#!/bin/sh\necho hi\n");
    perm.name = "soloist_v2.1.1_old".to_string();
    let mut allowed_paths = HashMap::new();
    allowed_paths.insert("bin".to_string(), tmp.path().to_path_buf());
    let mgr = ExtensionProcessManager::new(Some(allowed_paths), vec![perm]);

    let spawn_res = mgr.spawn_process(SpawnProcessRequest {
        path: bin_path.file_name().unwrap().to_str().unwrap().to_string(),
        args: vec![],
        env: Default::default(),
    });

    assert!(spawn_res.is_err());
    let err_str = spawn_res.err().unwrap().to_string();
    assert!(err_str.contains("is not declared in manifest permissions"));
    assert!(!err_str.contains("outside allowed extension paths"));
}

#[cfg(unix)]
#[tokio::test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_exited_process_removed_on_exit() {
    use std::sync::Arc;

    use extensions_proto::moosync::types::{
        ExtensionCommand, extension_command, process_event_request,
    };
    use tokio::sync::mpsc;

    use crate::{errors::ExtensionError, event_sink::ExtensionEventSink};

    struct ChannelSink {
        tx: mpsc::UnboundedSender<ExtensionCommand>,
    }

    #[async_trait::async_trait]
    impl ExtensionEventSink for ChannelSink {
        #[tracing::instrument(level = "debug", skip_all)]
        async fn dispatch(&self, command: ExtensionCommand) -> Result<(), ExtensionError> {
            let _ = self.tx.send(command);
            Ok(())
        }
    }

    let tmp = tempdir::TempDir::new("proc_exit_cleanup").unwrap();
    let (bin_path, perm) = create_test_binary(tmp.path(), "exit7.sh", "#!/bin/sh\nexit 7\n");
    let mut allowed_paths = HashMap::new();
    allowed_paths.insert(
        tmp.path().to_string_lossy().to_string(),
        PathBuf::from("/guest"),
    );
    let (tx, mut rx) = mpsc::unbounded_channel();
    let mgr = ExtensionProcessManager::with_sink(
        Some(allowed_paths),
        vec![perm],
        Arc::new(ChannelSink { tx }),
    );
    let spawn_res = mgr
        .spawn_process(SpawnProcessRequest {
            path: bin_path.file_name().unwrap().to_str().unwrap().to_string(),
            args: vec![],
            env: Default::default(),
        })
        .unwrap();

    let mut exit_code = None;
    while let Ok(Some(cmd)) = tokio::time::timeout(Duration::from_secs(2), rx.recv()).await {
        if let Some(extension_command::Event::ProcessEvent(ev)) = cmd.event
            && let Some(process_event_request::Event::Exited(code)) = ev.event
        {
            exit_code = Some(code);
            break;
        }
    }
    let status_res = mgr.get_process_status(GetProcessStatusRequest {
        process_id: spawn_res.process_id,
    });
    let write_res = mgr.write_process_stdin(WriteProcessStdinRequest {
        process_id: spawn_res.process_id,
        data: b"x".to_vec(),
    });
    let kill_res = mgr.kill_process(KillProcessRequest {
        process_id: spawn_res.process_id,
    });

    assert_eq!(exit_code, Some(7));
    assert!(matches!(
        status_res,
        Err(ExtensionError::ProcessNotFound(_))
    ));
    assert!(matches!(write_res, Err(ExtensionError::ProcessNotFound(_))));
    assert!(!kill_res.unwrap().success);
}

#[test]
#[cfg(unix)]
#[tracing::instrument(level = "debug", skip_all)]
fn test_get_process_status_closes_stdin_on_exit() {
    use crate::errors::ExtensionError;

    let tmp = tempdir::TempDir::new("proc_stdin_close").unwrap();
    let (bin_path, perm) = create_test_binary(tmp.path(), "exit0.sh", "#!/bin/sh\nexit 0\n");
    let mut allowed_paths = HashMap::new();
    allowed_paths.insert("test".to_string(), tmp.path().to_path_buf());
    let mgr = ExtensionProcessManager::new(Some(allowed_paths), vec![perm]);
    let spawn_res = mgr
        .spawn_process(SpawnProcessRequest {
            path: bin_path.file_name().unwrap().to_str().unwrap().to_string(),
            args: vec![],
            env: Default::default(),
        })
        .unwrap();

    let mut exited = false;
    for _ in 0..50 {
        let status = mgr
            .get_process_status(GetProcessStatusRequest {
                process_id: spawn_res.process_id,
            })
            .unwrap();
        if !status.is_running {
            exited = true;
            break;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    let write_res = mgr.write_process_stdin(WriteProcessStdinRequest {
        process_id: spawn_res.process_id,
        data: b"x".to_vec(),
    });

    assert!(exited);
    assert!(matches!(
        write_res,
        Err(ExtensionError::ProcessStdinNotOpen(_))
    ));
}
