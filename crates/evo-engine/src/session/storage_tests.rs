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
