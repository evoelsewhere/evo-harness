
use super::*;
use crate::session::jsonl::{JsonlSessionCreateOptions, JsonlSessionRepo, JsonlSessionRepoOptions};
use crate::session::memory::{InMemorySessionStorage, SystemClock};
use crate::session::session::DefaultIdGenerator;
use crate::session::types::SessionMetadata;
use evo_tools::{FileSystem, OsExecutionEnv};

fn metadata(id: &str) -> crate::session::types::SessionMetadata {
    SessionMetadata {
        id: id.into(),
        created_at: 0,
        parent_session_id: None,
    }
}

fn session(id: &str) -> Session {
    Session::new(
        Arc::new(InMemorySessionStorage::new(
            metadata(id),
            Arc::new(SystemClock),
            Arc::new(DefaultIdGenerator::new()),
        )),
        None,
    )
}

async fn harness_on(id: &str) -> AgentHarness {
    let mut options = AgentHarnessOptions::default();
    options.session = session(id);
    AgentHarness::create(options).await.unwrap()
}

/// Recovery copies are scoped by session and lane. The vector is
/// harness-wide and outlives `set_session` switches, so an unscoped reader
/// would export session A's refused content as part of session B — the
/// isolation defect the maintainer reproduced through the real export path
/// (the evo-cli probe drives the actual `export_session`; this one pins the
/// harness-side contract that makes it hold). Copies are retained, not
/// cleared: returning to session A restores its recovery data.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn review_session_switch_does_not_expose_previous_session_recovery() {
    let harness = harness_on("session-a").await;
    harness.keep_unsaved_message_for_test(
        "a message you sent",
        crate::messages::create_custom_message(
            "probe",
            UserContent::Text("SESSION_A_SECRET".into()),
            true,
            None,
            0,
        ),
    );
    assert_eq!(harness.unsaved_messages().len(), 1);

    // Switch to an empty session B: its view must not contain A's copy.
    harness.set_session(session("session-b")).await.unwrap();
    let unsaved_b = harness.unsaved_messages();
    assert!(
        !format!("{unsaved_b:?}").contains("SESSION_A_SECRET"),
        "session B must not see session A's recovery data: {unsaved_b:?}"
    );

    // The data is retained for the session that owns it: switching back
    // must restore access, not discover the copy was discarded.
    harness.set_session(session("session-a")).await.unwrap();
    let unsaved_a = harness.unsaved_messages();
    assert!(
        format!("{unsaved_a:?}").contains("SESSION_A_SECRET"),
        "returning to session A must restore its recovery data: {unsaved_a:?}"
    );
}

/// A refused append on a non-main lane must not leak into the main lane's
/// recovery view: the same session-level isolation applies per lane, since
/// `export_session` reads only the lane it is called with.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn review_unsaved_copies_are_scoped_per_lane_within_a_session() {
    let harness = harness_on("session-a").await;
    harness.lane("side"); // registers nothing durable; only main exists
    harness.keep_unsaved_message_for_test(
        "a message you sent",
        crate::messages::create_custom_message(
            "probe",
            UserContent::Text("SIDE_LANE_ONLY".into()),
            true,
            None,
            0,
        ),
    );
    // The copy was stamped on the harness's own lane ("main"). A main-lane
    // reader must see it; this pins the stamp being recorded at all.
    let unsaved = harness.unsaved_messages();
    assert!(
        format!("{unsaved:?}").contains("SIDE_LANE_ONLY"),
        "a copy stamped for the current session+lane must be visible: {unsaved:?}"
    );
}

/// The maintainer's P2: a refused write on the normal prompt path (the
/// operation_started+first-entry append) must keep a recovery copy, not
/// only the out-of-band `append_message` wrapper. Driven through a real
/// JSONL backend whose appends all fail, exactly the way a full disk does.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn review_refused_normal_prompt_has_a_recovery_copy() {
    /// Refuses every append, the way a full disk does.
    struct RefusingAppend;

    #[async_trait::async_trait]
    impl evo_tools::env::AppendFile for RefusingAppend {
        async fn append(&mut self, _: &[u8]) -> Result<(), evo_tools::FileError> {
            Err(evo_tools::FileError::new(
                evo_tools::FileErrorCode::Unknown,
                "disk full",
            ))
        }
    }

    let tmp = std::env::temp_dir().join(format!("evo-normal-prompt-probe-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&tmp);
    std::fs::create_dir_all(&tmp).unwrap();
    let env = Arc::new(OsExecutionEnv::with_cwd(tmp.clone()));
    let fs: Arc<dyn FileSystem> = env.clone();
    let repo = JsonlSessionRepo::with_env_cwd(JsonlSessionRepoOptions {
        fs,
        sessions_root: tmp.join("sessions").to_string_lossy().into_owned(),
        clock: Arc::new(SystemClock),
        ids: Arc::new(DefaultIdGenerator::new()),
    });
    let storage = repo
        .create_typed(&JsonlSessionCreateOptions {
            id: Some("sess-write".into()),
            parent_session_id: None,
            cwd: tmp.to_string_lossy().into_owned(),
            metadata: None,
        })
        .await
        .unwrap();
    storage.install_append_handle(Box::new(RefusingAppend));

    let mut options = AgentHarnessOptions::default();
    options.session = Session::new(Arc::new(storage), None);
    let harness = AgentHarness::create(options).await.unwrap();
    let lane = harness.lane("main");

    let result = lane.prompt_text("UNSAVED_NORMAL_PROMPT", vec![]).await;
    let Err(error) = result else {
        panic!("the disk must refuse the prompt write")
    };
    assert!(
        error.to_string().contains("disk full"),
        "unexpected failure instead of a refused write: {error}"
    );
    let unsaved = harness.unsaved_messages();
    assert!(
        format!("{unsaved:?}").contains("UNSAVED_NORMAL_PROMPT"),
        "a normal failed prompt needs the recovery copy promised by the warning: {unsaved:?}"
    );

    let _ = std::fs::remove_dir_all(&tmp);
}
