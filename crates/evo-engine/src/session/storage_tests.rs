use super::*;

/// A unique scratch file for one summary test.
fn scratch(name: &str) -> PathBuf {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let path = std::env::temp_dir().join(format!(
        "evo-summary-{}-{nanos}-{name}.jsonl",
        std::process::id()
    ));
    path
}

#[test]
fn summary_marks_a_header_only_session_empty() {
    let path = scratch("empty");
    std::fs::write(
        &path,
        "{\"kind\":\"header\",\"version\":4,\"id\":\"abc\",\"createdAt\":1,\"cwd\":\"x\"}\n",
    )
    .unwrap();
    let summary = summarize_session_file(&path);
    assert!(summary.empty, "a header-only file has nothing to resume");
    assert!(summary.preview.is_none());
    assert_eq!(summary.bytes, std::fs::metadata(&path).unwrap().len());
    std::fs::remove_file(&path).ok();
}

#[test]
fn summary_reads_the_first_user_prompt_and_name() {
    let path = scratch("content");
    let body = concat!(
            "{\"kind\":\"header\",\"version\":4,\"id\":\"abc\",\"createdAt\":1,\"cwd\":\"x\"}\n",
            "{\"kind\":\"fact\",\"seq\":1,\"fact\":\"name\",\"name\":\"fix resume picker\"}\n",
            "{\"kind\":\"record\",\"type\":\"operation_started\",\"id\":\"r1\"}\n",
            "{\"kind\":\"entry\",\"lane\":\"main\",\"type\":\"message\",\"id\":\"e1\",\"message\":{\"kind\":\"user\",\"role\":\"user\",\"content\":\"read the evo -r picker\"}}\n",
            "{\"kind\":\"entry\",\"lane\":\"main\",\"type\":\"message\",\"id\":\"e2\",\"message\":{\"kind\":\"assistant\",\"role\":\"assistant\",\"content\":[{\"type\":\"text\",\"text\":\"second\"}]}}\n",
        );
    std::fs::write(&path, body).unwrap();
    let summary = summarize_session_file(&path);
    assert!(!summary.empty);
    assert_eq!(summary.name.as_deref(), Some("fix resume picker"));
    assert_eq!(summary.preview.as_deref(), Some("read the evo -r picker"));
    std::fs::remove_file(&path).ok();
}

#[test]
fn summary_extracts_a_block_style_user_prompt() {
    let path = scratch("blocks");
    let body = concat!(
            "{\"kind\":\"header\",\"version\":4,\"id\":\"abc\",\"createdAt\":1,\"cwd\":\"x\"}\n",
            "{\"kind\":\"entry\",\"type\":\"message\",\"id\":\"e1\",\"message\":{\"role\":\"user\",\"content\":[{\"type\":\"text\",\"text\":\"line one\\nline two\"}]}}\n",
        );
    std::fs::write(&path, body).unwrap();
    let summary = summarize_session_file(&path);
    assert_eq!(summary.preview.as_deref(), Some("line one line two"));
    assert_eq!(session_display_label(&summary), "line one line two");
    std::fs::remove_file(&path).ok();
}

fn meta_for(path: &Path, id: &str) -> evo_harness::session::jsonl::JsonlSessionMetadata {
    evo_harness::session::jsonl::JsonlSessionMetadata {
        id: id.to_string(),
        created_at: 0,
        cwd: ".".to_string(),
        path: path.to_string_lossy().into_owned(),
        modified_at: 0,
        source_format: evo_harness::session::jsonl::JsonlSourceFormat::V4,
        parent_session_id: None,
        legacy_parent_session_path: None,
        metadata: None,
    }
}

#[test]
fn continue_skips_newer_empty_sessions() {
    let empty = scratch("newest-empty");
    std::fs::write(
        &empty,
        "{\"kind\":\"header\",\"version\":4,\"id\":\"empty\",\"createdAt\":1,\"cwd\":\"x\"}\n",
    )
    .unwrap();
    let content = scratch("older-content");
    std::fs::write(
            &content,
            concat!(
                "{\"kind\":\"header\",\"version\":4,\"id\":\"old\",\"createdAt\":1,\"cwd\":\"x\"}\n",
                "{\"kind\":\"entry\",\"type\":\"message\",\"id\":\"e1\",\"message\":{\"role\":\"user\",\"content\":\"hello\"}}\n",
            ),
        )
        .unwrap();

    let metas = vec![meta_for(&empty, "empty"), meta_for(&content, "old")];
    let picked = first_resumable_session(&metas).expect("a resumable session");
    assert_eq!(picked.id, "old");

    // When every session is empty, fall back to the newest rather than
    // erroring.
    let all_empty = vec![meta_for(&empty, "empty")];
    assert_eq!(first_resumable_session(&all_empty).unwrap().id, "empty");

    std::fs::remove_file(&empty).ok();
    std::fs::remove_file(&content).ok();
}

#[tokio::test]
async fn import_preserves_validates_and_locks_the_recovery_pair() {
    use evo_harness::session::jsonl::{JsonlSessionStorage, JsonlV4Header};
    use evo_harness::session::types::{
        AssistantFrameOp, AssistantFrameRecord, RecordBase, SessionStorage,
    };
    let tmp = tempfile::tempdir().unwrap();
    let source = tmp.path().join("source.jsonl");
    let progress = tmp.path().join("source.jsonl.progress.jsonl");
    let fs: Arc<dyn evo_tools::FileSystem> = Arc::new(OsExecutionEnv::with_cwd(tmp.path().into()));
    let storage = JsonlSessionStorage::create(
        fs,
        &source.to_string_lossy(),
        JsonlV4Header::new("import-pair".into(), 1, "/".into(), None, None, None),
        Arc::new(SystemClock),
        Arc::new(DefaultIdGenerator::new()),
    )
    .await
    .unwrap();
    storage
        .append_progress(vec![AssistantFrameRecord {
            base: RecordBase {
                id: "accepted-prefix".into(),
                seq: 0,
                lane: "main".into(),
                timestamp: 0,
            },
            run_id: "run".into(),
            stream_index: 0,
            op: AssistantFrameOp::Append,
            frame: Some(serde_json::json!({"payload":"keep"})),
        }])
        .await
        .unwrap();
    drop(storage);
    let original = std::fs::read(&progress).unwrap();
    let destination = tmp.path().join("imported");
    let imported = import_session_file(&source, &tmp.path().to_string_lossy(), &destination)
        .await
        .unwrap();
    assert_eq!(
        imported.read_progress("run").await.unwrap()[0].base.id,
        "accepted-prefix"
    );
    assert_eq!(
        std::fs::read(&progress).unwrap(),
        original,
        "import must not repair or mutate its source"
    );
    let lock = std::fs::OpenOptions::new()
        .create(true)
        .write(true)
        .open(tmp.path().join("source.jsonl.lock"))
        .unwrap();
    fs2::FileExt::try_lock_exclusive(&lock).unwrap();
    assert!(import_session_file(
        &source,
        &tmp.path().to_string_lossy(),
        &tmp.path().join("busy")
    )
    .await
    .is_err());
    drop(lock);
    let mut corrupt = String::from_utf8(original.clone()).unwrap();
    corrupt = corrupt.replace(
        "\"session_id\":\"import-pair\"",
        "\"session_id\":\"foreign\"",
    );
    assert_ne!(corrupt.as_bytes(), original.as_slice());
    std::fs::write(&progress, corrupt).unwrap();
    assert!(import_session_file(
        &source,
        &tmp.path().to_string_lossy(),
        &tmp.path().join("foreign")
    )
    .await
    .is_err());
    std::fs::remove_file(&progress).unwrap();
    assert!(import_session_file(
        &source,
        &tmp.path().to_string_lossy(),
        &tmp.path().join("missing")
    )
    .await
    .is_err());
}

#[test]
fn list_session_files_sync_walks_the_cwd_subdirectory() {
    let root = std::env::temp_dir().join(format!("evo-summary-{}-dir", std::process::id()));
    let nested = root.join("--proj--");
    std::fs::create_dir_all(&nested).unwrap();
    let file = nested.join("2026-01-01_a.jsonl");
    std::fs::write(&file, "{}\n").unwrap();
    let sidecar = nested.join("2026-01-01_a.jsonl.progress.jsonl");
    std::fs::write(&sidecar, "{}\n").unwrap();
    let found = list_session_files_sync(&root);
    assert!(found.iter().any(|p| p == &file));
    assert!(!found.contains(&sidecar));
    std::fs::remove_dir_all(&root).ok();
}
