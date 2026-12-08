//! Opening, restoring, forking, listing, importing and locking session files.

use super::*;

/// Build the `Session` facade for the chosen selection.
pub(super) async fn build_session(
    selection: &SessionSelection,
    cwd: &str,
    selected: Option<&crate::resource_selection::ResolvedSelection>,
) -> Result<Session, BuildError> {
    match selection {
        SessionSelection::Ephemeral => Ok(ephemeral_session()),
        SessionSelection::New { dir, .. } => {
            // Ensure the sessions directory exists, then create a fresh JSONL
            // session file inside it.
            std::fs::create_dir_all(dir)
                .map_err(|e| BuildError::SessionDir(format!("{}: {e}", dir.display())))?;
            let session = create_jsonl_session(dir, cwd)
                .await
                .map_err(|e| BuildError::SessionDir(format!("{}: {e}", dir.display())))?;
            Ok(session)
        }
        SessionSelection::Latest { .. }
        | SessionSelection::ById { .. }
        | SessionSelection::ByExactId { .. } => restore_session(selection, cwd).await,
        SessionSelection::Fork { source, dir } => {
            fork_session_at_launch(source, dir, cwd, selected).await
        }
        SessionSelection::Database { db, id, .. } => database_session(db, id).await,
    }
}

/// Open (or create) session `id` in the SQLite file at `db`.
///
/// The desktop gives each chat a transcript file of its own
/// (`transcripts/<chat id>.db`, written only by this engine, ADR 0007).
/// `evo-store` stamps a new file as a transcript before the harness repository
/// creates its tables, and refuses any other SQLite file. The app database
/// itself (`evo.db`, what older desktops passed) still works: its migrations
/// run first, as they did then.
pub(super) async fn database_session(db: &Path, id: &str) -> Result<Session, BuildError> {
    use evo_harness::session::sqlite::SqliteSessionRepo;
    use evo_harness::session::types::{SessionCreateOptions, SessionMetadata, SessionRepo};
    use evo_store::transcripts::{self, FileKind};

    let open_error =
        |e: evo_store::DbError| BuildError::SessionOpen(format!("{}: {e}", db.display()));
    match transcripts::kind(db).map_err(open_error)? {
        FileKind::AppDatabase => {
            crate::app_db::open_at(db).map_err(open_error)?;
        }
        FileKind::New | FileKind::Transcript => transcripts::prepare(db).map_err(open_error)?,
        FileKind::Other => {
            return Err(BuildError::SessionOpen(format!(
                "{} is not an evo transcript or database",
                db.display()
            )))
        }
    }
    let repo = SqliteSessionRepo::open(db)
        .map_err(|e| BuildError::SessionOpen(format!("{}: {e}", db.display())))?;
    let metadata = SessionMetadata {
        id: id.to_string(),
        created_at: 0,
        parent_session_id: None,
    };
    let storage = match repo.open(&metadata).await {
        Ok(storage) => storage,
        Err(error) if error.to_string().contains("not found") => repo
            .create(&SessionCreateOptions {
                id: Some(id.to_string()),
                ..Default::default()
            })
            .await
            .map_err(|e| BuildError::SessionOpen(e.to_string()))?,
        Err(error) => return Err(BuildError::SessionOpen(error.to_string())),
    };
    Ok(Session::new(Arc::new(storage), None))
}

/// Open an existing JSONL session for `Latest` / `ById`. Mirrors the TS
/// `SessionManager.resume`/`open` flow: list the session dir (newest-first),
/// match the request, then open the matched file and wrap it in a `Session`
/// facade. The restored transcript renders into the TUI at startup and the
/// harness continues appending to the same file.
pub(super) async fn restore_session(
    selection: &SessionSelection,
    cwd: &str,
) -> Result<Session, BuildError> {
    // `resolve_restore_target` is newest-first; `Latest` takes the head, `ById`
    // matches the id exactly or by file-name containment (so `--session 01a02…`
    // or a partial id works, mirroring the TS id/path matching).
    let Some(meta) = resolve_restore_target(selection, cwd).await? else {
        return match selection {
            // Exact id match only (evo `--session-id`): a missing session is
            // created fresh under the selected dir instead of an error.
            SessionSelection::ByExactId { id, dir } => {
                std::fs::create_dir_all(dir)
                    .map_err(|e| BuildError::SessionDir(format!("{}: {e}", dir.display())))?;
                create_jsonl_session_with_id(dir, cwd, Some(id.clone()))
                    .await
                    .map_err(|e| BuildError::SessionDir(format!("{}: {e}", dir.display())))
            }
            SessionSelection::Latest { dir } => Err(BuildError::SessionNotFound {
                requested: "the most recent session".to_string(),
                dir: dir.display().to_string(),
            }),
            SessionSelection::ById { id, dir } => Err(BuildError::SessionNotFound {
                requested: format!("session {id}"),
                dir: dir.display().to_string(),
            }),
            _ => unreachable!("resolve_restore_target only returns None for restore selections"),
        };
    };
    let sessions_root = selection_dir(selection);
    let writer_restore = StartupSpan::start(Phase::WriterRestore);
    let result = open_session(&meta, cwd, &sessions_root)
        .await
        .map(|restored| restored.session);
    if result.is_ok() {
        writer_restore.finish();
    }
    result
}

/// The sessions root a selection was resolved against.
pub(super) fn selection_dir(selection: &SessionSelection) -> PathBuf {
    match selection {
        SessionSelection::Ephemeral => PathBuf::new(),
        SessionSelection::New { dir, .. }
        | SessionSelection::Latest { dir }
        | SessionSelection::ById { dir, .. }
        | SessionSelection::ByExactId { dir, .. }
        | SessionSelection::Fork { dir, .. }
        | SessionSelection::Database { dir, .. } => dir.clone(),
    }
}

/// Resolve the metadata a restore selection names, without opening the file.
///
/// Shared by the startup build ([`restore_session`]) and the cwd peek
/// ([`peek_restored_session_cwd`]) so the two can never disagree about which
/// session a launch restores. Pure listing + matching: no session lock is
/// claimed and nothing is created.
pub(super) async fn resolve_restore_target(
    selection: &SessionSelection,
    cwd: &str,
) -> Result<Option<evo_harness::session::jsonl::JsonlSessionMetadata>, BuildError> {
    match selection {
        SessionSelection::Latest { dir } => {
            let metas = list_session_metadata_in_dir(cwd, dir).await?;
            Ok(first_resumable_session(&metas).cloned())
        }
        SessionSelection::ById { id, dir } => find_session_metadata(id, cwd, dir).await,
        SessionSelection::ByExactId { id, dir } => {
            let metas = list_session_metadata_in_dir(cwd, dir).await?;
            Ok(metas.into_iter().find(|m| m.id == *id))
        }
        SessionSelection::Fork { .. }
        | SessionSelection::New { .. }
        | SessionSelection::Database { .. }
        | SessionSelection::Ephemeral => Ok(None),
    }
}

/// The metadata of the session whose id matches exactly or by file-name
/// containment (so `--session 01a02…` / a partial id / a full file name all
/// work), or `None` when nothing matches.
pub(super) async fn find_session_metadata(
    id: &str,
    cwd: &str,
    dir: &Path,
) -> Result<Option<evo_harness::session::jsonl::JsonlSessionMetadata>, BuildError> {
    let metas = list_session_metadata_in_dir(cwd, dir).await?;
    Ok(metas
        .into_iter()
        .find(|m| m.id == id || m.path.contains(id) || id.contains(&m.id)))
}

/// What a launch that would restore a session says about the working directory.
pub struct RestoredSessionCwd {
    /// The id of the session this launch will restore. The host pins it into
    /// `args` so the later build opens exactly this session — a directory
    /// listing taken twice can disagree (another `evo` may write a newer
    /// session in between), and adopting one session's directory while opening
    /// another is the very bug this restores.
    pub id: String,
    /// The directory recorded in the session header.
    pub recorded: PathBuf,
    /// `Some` when the recorded directory still exists and the run adopts it;
    /// `None` when the caller must fall back to the launch cwd and say so.
    pub adopted: Option<PathBuf>,
}

/// The working directory the launch's restored session was created in, resolved
/// WITHOUT opening, locking, or creating anything.
///
/// Read-only by design: this runs before trust resolution and extension
/// preparation, where a failure must not take the run down — the real open
/// happens later and surfaces its own errors. Returns `None` when the selection
/// is not a restore (fresh/ephemeral/fork) or cannot be resolved.
pub async fn peek_restored_session_cwd(
    selection: &SessionSelection,
    launch_cwd: &Path,
) -> Option<RestoredSessionCwd> {
    let cwd_str = launch_cwd.to_string_lossy().into_owned();
    let meta = resolve_restore_target(selection, &cwd_str).await.ok()??;
    let recorded = PathBuf::from(&meta.cwd);
    if recorded.as_os_str().is_empty() {
        return None;
    }
    Some(RestoredSessionCwd {
        id: meta.id,
        adopted: crate::session_cwd::resolve_session_cwd(&recorded),
        recorded,
    })
}

/// Pin a peeked restore target into `args` so the later build opens exactly the
/// session the peek inspected.
///
/// `Latest` (`-c`) re-lists the session directory when the build runs, and
/// another `evo` may have written a newer session in between. Adopting one
/// session's working directory while opening a different conversation would put
/// the tools in a directory that conversation never used — the exact failure
/// this adoption exists to prevent. Pinning the resolved id turns the second
/// listing into an exact match instead of a fresh "newest" choice.
pub fn pin_restored_selection(args: &mut Args, restored: &RestoredSessionCwd) {
    args.continue_session = false;
    args.resume = false;
    args.session = Some(restored.id.clone());
}

/// `--fork <path|id>`: open the source session, fork it into a new JSONL
/// session (records the parent id), and start in the fork.
pub(super) async fn fork_session_at_launch(
    source: &str,
    dir: &Path,
    cwd: &str,
    selected: Option<&crate::resource_selection::ResolvedSelection>,
) -> Result<Session, BuildError> {
    use evo_harness::session::jsonl::{
        JsonlSessionCreateOptions, JsonlSessionRepo, JsonlSessionRepoOptions,
    };
    use evo_harness::session::types::{ForkOptions, SessionStorage};
    use evo_tools::FileSystem;

    let dir = dir.to_path_buf();
    std::fs::create_dir_all(&dir)
        .map_err(|e| BuildError::SessionDir(format!("{}: {e}", dir.display())))?;
    let env = Arc::new(OsExecutionEnv::with_cwd(PathBuf::from(cwd)));
    let fs: Arc<dyn FileSystem> = env.clone();
    let repo = JsonlSessionRepo::with_env_cwd(JsonlSessionRepoOptions {
        fs: fs.clone(),
        sessions_root: dir.to_string_lossy().into_owned(),
        clock: Arc::new(SystemClock),
        ids: Arc::new(DefaultIdGenerator::new()),
    });
    // A session file given by path forks from wherever it lives (evo parity:
    // `evo --fork <file>` takes any session file); an id or a name fragment is
    // looked up in the session directory.
    let source_meta = match session_metadata_at(Path::new(source)) {
        Some(meta) => meta,
        None => {
            let metas = repo
                .list_typed(&evo_harness::session::jsonl::JsonlSessionListOptions::default())
                .await
                .map_err(|e| BuildError::SessionDir(format!("list sessions: {e}")))?;
            metas
                .into_iter()
                .find(|m| m.id == *source || m.path.contains(source) || source.contains(&m.id))
                .ok_or_else(|| BuildError::SessionNotFound {
                    requested: format!("--fork {source}"),
                    dir: dir.display().to_string(),
                })?
        }
    };
    let fork_storage = repo
        .fork_typed_with_value_initializer(
            &source_meta,
            &JsonlSessionCreateOptions {
                id: None,
                parent_session_id: Some(source_meta.id.clone()),
                cwd: cwd.to_string(),
                metadata: None,
            },
            &ForkOptions::default(),
            |values| crate::resource_selection::fork_initial_values_for_selection(values, selected),
        )
        .await
        .map_err(|e| BuildError::SessionDir(format!("fork {}: {e}", source_meta.path)))?;
    claim_session_lock(&fork_storage.jsonl_metadata().path).map_err(BuildError::SessionOpen)?;
    let storage_arc: Arc<dyn SessionStorage> = Arc::new(fork_storage);
    Ok(Session::new(storage_arc, None))
}

/// The metadata of the JSONL session file at `path`, or `None` when `path` is
/// not a readable session file.
pub(super) fn session_metadata_at(
    path: &Path,
) -> Option<evo_harness::session::jsonl::JsonlSessionMetadata> {
    use evo_harness::session::jsonl::codec::{metadata_from_header, parse_header};
    use std::io::BufRead;

    let file = std::fs::File::open(path).ok()?;
    let modified_at = file
        .metadata()
        .ok()?
        .modified()
        .ok()?
        .duration_since(std::time::UNIX_EPOCH)
        .ok()?
        .as_millis() as i64;
    let mut first_line = String::new();
    std::io::BufReader::new(file)
        .read_line(&mut first_line)
        .ok()?;
    let header = parse_header(first_line.trim_end()).ok()?;
    let path = std::fs::canonicalize(path).ok()?;
    Some(metadata_from_header(
        &header,
        &path.to_string_lossy(),
        modified_at,
    ))
}

/// Errors from [`open_session_by_id`], split so the CLI can map them to
/// [`BuildError`] while the TUI can surface a friendlier note.
pub enum OpenError {
    /// No session matched the request.
    NotFound { requested: String },
    /// The match existed but could not be opened/parsed.
    Other(String),
}

impl std::fmt::Display for OpenError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            OpenError::NotFound { requested } => write!(f, "no session matches {requested}"),
            // `Other` carries the bare reason (see `open_session_by_id`); the
            // prefix lives here so the TUI and the CLI's
            // `BuildError::SessionOpen` wrapper each render it exactly once
            // (wrapping the already-prefixed `BuildError` string doubled it).
            OpenError::Other(msg) => write!(f, "Could not open the saved session: {msg}"),
        }
    }
}

/// List the JSONL session metadata under the default session dir, newest
/// first. Shared by startup restore and the TUI `/session` hot-switch.
pub async fn list_session_metadata(
    cwd: &str,
) -> Result<Vec<evo_harness::session::jsonl::JsonlSessionMetadata>, BuildError> {
    let dir = default_session_dir(Path::new(cwd));
    list_session_metadata_in_dir(cwd, &dir).await
}

pub(crate) async fn list_session_metadata_in_dir(
    cwd: &str,
    dir: &Path,
) -> Result<Vec<evo_harness::session::jsonl::JsonlSessionMetadata>, BuildError> {
    use evo_harness::session::jsonl::{
        JsonlSessionListOptions, JsonlSessionRepo, JsonlSessionRepoOptions,
    };
    use evo_tools::FileSystem;

    let env = Arc::new(OsExecutionEnv::with_cwd(PathBuf::from(cwd)));
    let fs: Arc<dyn FileSystem> = env.clone();
    let repo = JsonlSessionRepo::with_env_cwd(JsonlSessionRepoOptions {
        fs: fs.clone(),
        sessions_root: dir.to_string_lossy().into_owned(),
        clock: Arc::new(SystemClock),
        ids: Arc::new(DefaultIdGenerator::new()),
    });
    let metadata_lookup = StartupSpan::start(Phase::MetadataLookup);
    let result = repo
        .list_typed(&JsonlSessionListOptions::default())
        .await
        .map_err(|e| BuildError::SessionDir(format!("list sessions: {e}")));
    if result.is_ok() {
        metadata_lookup.finish();
    }
    result
}

/// A cheap, display-oriented summary of one JSONL session file.
///
/// The session pickers (`-r` and `/session`) need enough context to tell saved
/// sessions apart. The header-only [`JsonlSessionMetadata`] carries no name and
/// no transcript, so a list built from it renders as a wall of identical
/// `2026-09-25T15-05-15-847Z_…` file names — including the many header-only
/// sessions an abandoned launch leaves behind. This reads just the head (and a
/// small tail, for a late `--name`/`/name` fact) of the file to recover:
///
/// - the session display name, when one was recorded;
/// - the first user prompt, single-lined and truncated, for a readable label;
/// - whether the file is header-only (nothing to resume).
///
/// It intentionally does **not** parse the whole log: sessions can be tens of
/// megabytes, and the picker runs over every session at startup.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SessionSummary {
    /// The session display name (`--name` / `/name`), if one was recorded.
    pub name: Option<String>,
    /// The first user prompt, single-lined and trimmed to a label-sized length.
    pub preview: Option<String>,
    /// True when the file holds only its header (a session with no content).
    pub empty: bool,
    /// On-disk size in bytes (a rough content-volume hint for the picker).
    pub bytes: u64,
}

/// Bytes read from the head of a session file to recover a name + first prompt.
pub(super) const SUMMARY_HEAD_BYTES: u64 = 256 * 1024;
/// Bytes read from the tail of a session file to recover a late name fact.
pub(super) const SUMMARY_TAIL_BYTES: u64 = 8 * 1024;
/// Longest preview retained (characters, not bytes).
pub(super) const SUMMARY_PREVIEW_CHARS: usize = 80;

/// Summarize one session file for the pickers. Best-effort: an unreadable or
/// malformed file yields a summary with `empty: false` and no label, so it is
/// still selectable rather than silently dropped.
pub fn summarize_session_file(path: &Path) -> SessionSummary {
    use std::io::{Read, Seek, SeekFrom};

    let Ok(mut file) = std::fs::File::open(path) else {
        return SessionSummary::default();
    };
    let Ok(size) = file.metadata().map(|m| m.len()) else {
        return SessionSummary::default();
    };
    if size == 0 {
        return SessionSummary {
            name: None,
            preview: None,
            empty: true,
            bytes: 0,
        };
    }

    // Head: the header line (for the empty check) + a name fact + the first user
    // prompt. The whole window is scanned; it is already in memory.
    let mut head = vec![0u8; SUMMARY_HEAD_BYTES.min(size) as usize];
    let head_len = file.read(&mut head).unwrap_or(0);
    head.truncate(head_len);
    let head = String::from_utf8_lossy(&head);
    let mut lines: Vec<&str> = head.lines().collect();
    let header_len = lines.first().map(|line| line.len()).unwrap_or(0);
    // A header-only file is exactly the header plus an optional trailing `\n`.
    let empty = (size as usize) <= header_len + 1;
    // When the window stopped short of the file end, its final line is partial:
    // drop it so a half-read message can never be mistaken for a complete one.
    if (head_len as u64) < size && !lines.is_empty() {
        lines.pop();
    }

    let mut summary = SessionSummary {
        name: None,
        preview: None,
        empty,
        bytes: size,
    };
    for line in lines {
        apply_summary_line(line, &mut summary);
    }

    // Tail: a name set late in the session lives after the head window. Read the
    // last window and scan only complete lines so a torn/partial first line is
    // ignored. Only do this when the file is larger than the head window.
    if size > SUMMARY_HEAD_BYTES
        && file
            .seek(SeekFrom::End(-(SUMMARY_TAIL_BYTES as i64)))
            .is_ok()
    {
        let mut tail = Vec::new();
        if file.read_to_end(&mut tail).is_ok() {
            let tail = String::from_utf8_lossy(&tail);
            let mut tail_lines = tail.lines();
            // Drop the possibly-partial first line of the window.
            tail_lines.next();
            for line in tail_lines {
                if let Some(name) = name_from_line(line) {
                    summary.name = name;
                }
            }
        }
    }
    summary
}

/// Extract the name from a `{"kind":"fact","fact":"name","name":…}` line.
/// Returns `Some(None)` for an explicit `name: null` (the fact was cleared).
pub(super) fn name_from_line(line: &str) -> Option<Option<String>> {
    let value: serde_json::Value = serde_json::from_str(line).ok()?;
    if value.get("kind").and_then(|v| v.as_str()) != Some("fact") {
        return None;
    }
    if value.get("fact").and_then(|v| v.as_str()) != Some("name") {
        return None;
    }
    Some(match value.get("name") {
        Some(serde_json::Value::String(name)) => Some(name.clone()),
        _ => None,
    })
}

/// Fold one JSONL line into `summary`: record a name fact, or capture the first
/// user prompt as the preview.
pub(super) fn apply_summary_line(line: &str, summary: &mut SessionSummary) {
    if let Some(name) = name_from_line(line) {
        summary.name = name;
        return;
    }
    if summary.preview.is_some() {
        return;
    }
    let Ok(value) = serde_json::from_str::<serde_json::Value>(line) else {
        return;
    };
    if value.get("kind").and_then(|v| v.as_str()) != Some("entry") {
        return;
    }
    if value.get("type").and_then(|v| v.as_str()) != Some("message") {
        return;
    }
    let Some(message) = value.get("message") else {
        return;
    };
    if message.get("role").and_then(|v| v.as_str()) != Some("user") {
        return;
    }
    let text = match message.get("content") {
        Some(serde_json::Value::String(text)) => Some(text.as_str()),
        Some(serde_json::Value::Array(blocks)) => blocks.iter().find_map(|block| {
            (block.get("type").and_then(|v| v.as_str()) == Some("text"))
                .then(|| block.get("text").and_then(|v| v.as_str()))
                .flatten()
        }),
        _ => None,
    };
    let Some(text) = text else { return };
    let collapsed = text
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .collect::<Vec<_>>()
        .join(" ");
    if collapsed.is_empty() {
        return;
    }
    summary.preview = Some(collapsed.chars().take(SUMMARY_PREVIEW_CHARS).collect());
}

/// The human label for a session row: its recorded name, else the first user
/// prompt, else a marker that says the file has no transcript to show. Shared
/// by the startup picker and the in-TUI `/session` selector.
pub fn session_display_label(summary: &SessionSummary) -> String {
    if let Some(name) = summary.name.as_deref().map(str::trim) {
        if !name.is_empty() {
            return name.to_string();
        }
    }
    match summary.preview.as_deref().map(str::trim) {
        Some(preview) if !preview.is_empty() => preview.to_string(),
        _ => "(no messages)".to_string(),
    }
}

/// Compact byte count (1.2MB / 34KB / 512B), shared by the startup picker and
/// the in-TUI `/session` selector.
pub fn format_session_bytes(bytes: u64) -> String {
    if bytes >= 1_048_576 {
        format!("{:.1}MB", bytes as f64 / 1_048_576.0)
    } else if bytes >= 1024 {
        format!("{}KB", bytes / 1024)
    } else {
        format!("{bytes}B")
    }
}

/// The first 8 characters of a session id, enough to disambiguate two rows that
/// share a timestamp without shouting the whole UUID.
pub fn short_session_id(id: &str) -> &str {
    &id[..id.len().min(8)]
}

/// Synchronously list every JSONL session file under `dir`, newest-first by
/// modification time.
///
/// The repo's [`list_session_metadata`] is async and scans one cwd-encoded
/// subdirectory level; the in-TUI `/session` selector runs on the blocking key
/// thread and cannot await it, so this walks the same layout directly. Both
/// `.jsonl` files directly under `dir` and one level of subdirectories are
/// accepted.
pub fn list_session_files_sync(dir: &Path) -> Vec<PathBuf> {
    let mut files: Vec<(PathBuf, std::time::SystemTime)> = Vec::new();
    let mut visit = |path: PathBuf| {
        if path.extension().and_then(|e| e.to_str()) != Some("jsonl")
            || path.to_string_lossy().ends_with(".progress.jsonl")
        {
            return;
        }
        let modified = std::fs::metadata(&path)
            .and_then(|m| m.modified())
            .unwrap_or(std::time::UNIX_EPOCH);
        files.push((path, modified));
    };
    if let Ok(entries) = std::fs::read_dir(dir) {
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                if let Ok(inner) = std::fs::read_dir(&path) {
                    for child in inner.flatten() {
                        visit(child.path());
                    }
                }
            } else {
                visit(path);
            }
        }
    }
    files.sort_by(|a, b| b.1.cmp(&a.1));
    files.into_iter().map(|(path, _)| path).collect()
}

/// Pick the session `--continue`/`-c` should open: the newest session that has
/// content (a header-only session resumes to an empty transcript). Falls back to
/// the newest overall when every session is empty, and `None` only when the
/// list is empty.
pub(super) fn first_resumable_session(
    metas: &[evo_harness::session::jsonl::JsonlSessionMetadata],
) -> Option<&evo_harness::session::jsonl::JsonlSessionMetadata> {
    metas
        .iter()
        .find(|meta| !summarize_session_file(Path::new(&meta.path)).empty)
        .or_else(|| metas.first())
}

/// Open a session whose id matches exactly or by file-name containment
/// (so `--session 01a02…` / a partial id / a full file name all work). The
/// TUI `/session` hot-switch calls this with the selector's item value.
pub async fn open_session_by_id(id: &str, cwd: &str) -> Result<Session, OpenError> {
    let dir = default_session_dir(Path::new(cwd));
    open_session_by_id_in_dir(id, cwd, &dir)
        .await
        .map(|restored| restored.session)
}

pub(crate) async fn open_session_by_id_in_dir(
    id: &str,
    cwd: &str,
    dir: &Path,
) -> Result<RestoredSession, OpenError> {
    let meta = find_session_metadata(id, cwd, dir)
        .await
        .map_err(|e| OpenError::Other(e.to_string()))?;
    let Some(meta) = meta else {
        return Err(OpenError::NotFound {
            requested: format!("session {id}"),
        });
    };
    open_session(&meta, cwd, dir).await.map_err(|e| {
        OpenError::Other(match e {
            // `open_session` renders as "Could not open the saved session:
            // <reason>" via `BuildError`. Carry the bare reason so it is not
            // prefixed twice (once here, once by the CLI/TUI).
            BuildError::SessionOpen(reason) => reason,
            other => other.to_string(),
        })
    })
}

/// Publish the active session's id to plugins, on both channels that carry it.
///
/// Called on **every** activation of a session — the startup build AND every
/// in-process swap (`switch_to_session`, `fork_session`, and the plugin
/// `NewSession`/`Fork`/`SwitchSession` runtime actions all route through
/// [`set_active_session`]). Two things must stay in step:
///
/// - `ToolCallContext` — read per plugin **tool** call, which is why a stale
///   value there made a plugin's `todo`-style state follow the wrong session.
/// - `EVO_SESSION_ID` — read per **turn** by the provider hooks, which is the
///   only channel an observer gets for a pure-chat run. Process-global, which is
///   exactly the scope of "the session this process is serving".
///
/// The write overwrites unconditionally, deliberately. An inherited value is not
/// an override: `evo` spawning `evo` would otherwise hand the child the parent's
/// session id, and the child — which is *serving its own* session — would report
/// it forever. (Children no longer inherit the variable at all; see
/// `evo_tools::HOST_PRIVATE_ENV`. This overwrite is the second line of defence,
/// for any other way a value can arrive pre-set.)
///
/// An embedder that genuinely wants to pin the id can revert to the old
/// behaviour by setting the variable *after* this runs; there is no supported
/// way to pin it before, because a session that does not match its own id is
/// never what the caller wants.
pub(super) fn publish_session_identity(tool_context: &evo_extensions::ToolCallContext, id: &str) {
    std::env::set_var(evo_plugin_sdk::SESSION_ID_ENV, id);
    tool_context.set_session_id(id);
}

/// Swap the session the harness serves, republishing the identity to plugins.
///
/// The single funnel for an in-process session change. Prefer this over calling
/// `AgentHarness::set_session` directly: the harness holds no reference to the
/// plugin channels, so a bare `set_session` would leave every plugin reporting
/// the session it had before the swap.
///
/// `tool_context` is optional because not every caller has one (the harness's own
/// tests, a headless embedder); the env channel is always published, since the
/// provider hooks depend on it.
pub(crate) async fn set_active_session(
    harness: &AgentHarness,
    session: Session,
    tool_context: Option<&evo_extensions::ToolCallContext>,
) -> Result<(), String> {
    let metadata = session.get_metadata().await.ok();
    harness
        .set_session(session)
        .await
        .map_err(|e| e.to_string())?;
    if let Some(metadata) = metadata {
        std::env::set_var(evo_plugin_sdk::SESSION_ID_ENV, &metadata.id);
        if let Some(context) = tool_context {
            context.set_session_id(metadata.id);
        }
    }
    Ok(())
}

/// Fork the harness's current session into a new JSONL session (new id, parent
/// set to the source) and wrap it in a `Session`. Mirrors the TUI's
/// `fork_session` flow (`interactive_tui.rs`) — hoisted here so both the TUI
/// and the plugin `runtime_action(Fork)` host share one implementation.
/// Returns the new `Session` (NOT yet swapped onto the harness — the caller
/// does `harness.set_session(...)`).
pub(crate) async fn fork_session_storage(
    harness: &AgentHarness,
    cwd: &str,
    dir: &Path,
) -> Result<Session, String> {
    use evo_harness::session::jsonl::{JsonlSessionRepo, JsonlSessionRepoOptions};
    use evo_tools::FileSystem;

    let env = Arc::new(OsExecutionEnv::with_cwd(PathBuf::from(cwd)));
    let fs: Arc<dyn FileSystem> = env.clone();
    let repo = JsonlSessionRepo::with_env_cwd(JsonlSessionRepoOptions {
        fs,
        sessions_root: dir.to_string_lossy().into_owned(),
        clock: Arc::new(SystemClock),
        ids: Arc::new(DefaultIdGenerator::new()),
    });
    // The fork needs the rich JSONL metadata (with the on-disk path); resolve
    // it from the session list by the current session's id.
    let id = harness.session().storage().metadata().id.clone();
    let metas = list_session_metadata_in_dir(cwd, dir)
        .await
        .map_err(|e| e.to_string())?;
    let Some(source) = metas.iter().find(|m| m.id == id) else {
        return Err(format!("current session {id} not found on disk"));
    };
    let fork_storage = repo
        .fork_typed_with_value_initializer(
            source,
            &evo_harness::session::jsonl::JsonlSessionCreateOptions {
                id: None,
                parent_session_id: Some(source.id.clone()),
                cwd: cwd.to_string(),
                metadata: None,
            },
            &evo_harness::session::types::ForkOptions::default(),
            crate::resource_selection::fork_initial_values,
        )
        .await
        .map_err(|e| e.to_string())?;
    claim_session_lock(&fork_storage.jsonl_metadata().path)?;
    Ok(Session::new(Arc::new(fork_storage), None))
}

/// Validate a private copy before publishing it in the repo's normal cwd
/// directory. Keep the imported identity/history and never overwrite a saved
/// session (including when the source is already inside this repository).
pub async fn import_session_file(source: &Path, cwd: &str, dir: &Path) -> Result<Session, String> {
    use evo_harness::session::jsonl::{
        JsonlSessionCreateOptions, JsonlSessionRepo, JsonlSessionRepoOptions, JsonlSessionStorage,
    };
    use evo_harness::session::types::SessionStorage;
    use evo_tools::FileSystem;

    let dir = if dir.is_absolute() {
        dir.to_path_buf()
    } else {
        Path::new(cwd).join(dir)
    };
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    // External writers must be closed. This process deliberately retains locks
    // for previously opened sessions, so its own copies additionally verify a
    // stable history around the sidecar snapshot (bind/entry before retirement).
    let source_progress = PathBuf::from(format!("{}.progress.jsonl", source.display()));
    let source_lock_path = PathBuf::from(format!("{}.lock", source.display()));
    let canonical_lock = std::fs::canonicalize(&source_lock_path).ok();
    let owned_here = SESSION_LOCK_PATHS.get().is_some_and(|paths| {
        paths.lock().unwrap().iter().any(|path| {
            path == &source_lock_path
                || canonical_lock.as_ref().is_some_and(|canonical| {
                    std::fs::canonicalize(path).ok().as_ref() == Some(canonical)
                })
        })
    });
    let _source_lock = if !owned_here && source_progress.try_exists().map_err(|e| e.to_string())? {
        let lock = std::fs::OpenOptions::new()
            .create(true)
            .write(true)
            .open(format!("{}.lock", source.display()))
            .map_err(|e| format!("lock import source: {e}"))?;
        fs2::FileExt::try_lock_exclusive(&lock).map_err(|_| {
            "close the source session before importing its recovery pair".to_owned()
        })?;
        Some(lock)
    } else {
        None
    };
    let staging = tempfile::tempdir_in(&dir).map_err(|e| e.to_string())?;
    let staged = staging.path().join("history.stage");
    let staged_progress = PathBuf::from(format!("{}.progress.jsonl", staged.display()));
    let mut attempts = 0;
    let has_progress = loop {
        std::fs::copy(source, &staged).map_err(|e| format!("copy import: {e}"))?;
        let copied_history = std::fs::read(&staged).map_err(|e| e.to_string())?;
        let has_progress = match std::fs::copy(&source_progress, &staged_progress) {
            Ok(_) => true,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                let _ = std::fs::remove_file(&staged_progress);
                false
            }
            Err(error) => return Err(format!("copy progress import: {error}")),
        };
        if copied_history == std::fs::read(source).map_err(|e| e.to_string())? {
            break has_progress;
        }
        attempts += 1;
        if attempts >= 4 {
            return Err(
                "source history changed during import; retry when the session is idle".into(),
            );
        }
        tokio::task::yield_now().await;
    };
    let fs: Arc<dyn FileSystem> = Arc::new(OsExecutionEnv::with_cwd(PathBuf::from(cwd)));
    let validated = JsonlSessionStorage::load(
        fs.clone(),
        &staged.to_string_lossy(),
        Arc::new(SystemClock),
        Arc::new(DefaultIdGenerator::new()),
    )
    .await
    .map_err(|e| format!("invalid session import: {e}"))?;
    validated
        .read_progress("")
        .await
        .map_err(|e| format!("invalid recovery import: {e}"))?;
    let mut metadata = validated.jsonl_metadata().clone();
    drop(validated);
    let text = std::fs::read_to_string(&staged).map_err(|e| e.to_string())?;
    let (first, rest) = text
        .split_once('\n')
        .ok_or_else(|| "import has no complete header".to_owned())?;
    let mut header =
        evo_harness::session::jsonl::codec::parse_header(first).map_err(|e| e.to_string())?;
    if has_progress && header.progress_format.is_none() {
        return Err("history-only artifact has an undeclared recovery companion".into());
    }
    // An imported history-only artifact receives the destination's empty store.
    // Imports of live-format sessions retain their validated companion instead.
    header.progress_format = Some("assistant-progress-v1".into());
    std::fs::write(
        &staged,
        format!(
            "{}{}",
            evo_harness::session::jsonl::codec::encode_header(&header),
            rest
        ),
    )
    .map_err(|e| e.to_string())?;
    if list_session_metadata_in_dir(cwd, &dir)
        .await
        .map_err(|e| e.to_string())?
        .iter()
        .any(|saved| saved.id == metadata.id)
    {
        return Err(format!(
            "session {} already exists in {}",
            metadata.id,
            dir.display()
        ));
    }
    let repo = JsonlSessionRepo::with_env_cwd(JsonlSessionRepoOptions {
        fs,
        sessions_root: dir.to_string_lossy().into_owned(),
        clock: Arc::new(SystemClock),
        ids: Arc::new(DefaultIdGenerator::new()),
    });
    // Let the repository validate the id and choose its canonical destination.
    let destination = repo
        .create_typed(&JsonlSessionCreateOptions {
            id: Some(metadata.id.clone()),
            parent_session_id: metadata.parent_session_id.clone(),
            cwd: cwd.to_string(),
            metadata: metadata.metadata.clone(),
        })
        .await
        .map_err(|e| e.to_string())?;
    let path = destination.jsonl_metadata().path.clone();
    drop(destination);
    claim_session_lock(&path)?;
    let destination_progress = format!("{path}.progress.jsonl");
    let publish = (|| -> std::io::Result<()> {
        if has_progress {
            std::fs::rename(&staged_progress, &destination_progress)?;
        }
        std::fs::rename(&staged, &path)
    })();
    if let Err(error) = publish {
        let _ = std::fs::remove_file(&path);
        let _ = std::fs::remove_file(&destination_progress);
        return Err(format!("publish import: {error}"));
    }
    metadata.path = path;
    let storage = repo
        .open_by_jsonl_metadata(&metadata)
        .await
        .map_err(|e| e.to_string())?;
    Ok(Session::new(Arc::new(storage), None))
}

/// Session logs this process has claimed, so re-claiming is a no-op.
pub(super) static SESSION_LOCK_PATHS: OnceLock<Mutex<HashSet<PathBuf>>> = OnceLock::new();
/// The held lock handles. Kept alive for the process lifetime — dropping the
/// `File` would release the OS lock, so the guard is parked here.
pub(super) static SESSION_LOCKS: OnceLock<Mutex<Vec<std::fs::File>>> = OnceLock::new();

/// Claim the exclusive lock for a session log.
///
/// Two evo processes appending to one JSONL diverge their `sequence` counters
/// (duplicate / gapped seqs) and corrupt it. The lock is an OS advisory lock on
/// `<path>.lock`: the second process gets a clear "already open" error instead
/// of corrupting the log, and the OS releases it automatically when the holder
/// exits (no stale-lock cleanup). Re-claiming a path this process already holds
/// is a no-op, so the TUI's session hot-switch can re-open freely.
pub(super) fn claim_session_lock(session_path: &str) -> Result<(), String> {
    claim_session_lock_inner(session_path, true)
}
pub(super) fn claim_session_lock_inner(
    session_path: &str,
    allow_reentry: bool,
) -> Result<(), String> {
    let canonical =
        std::fs::canonicalize(session_path).unwrap_or_else(|_| PathBuf::from(session_path));
    let lock_path = PathBuf::from(format!("{}.lock", canonical.display()));
    let mut paths = SESSION_LOCK_PATHS
        .get_or_init(|| Mutex::new(HashSet::new()))
        .lock()
        .unwrap();
    if paths.contains(&lock_path) {
        return if allow_reentry {
            Ok(())
        } else {
            Err("transition session already has a writer in this process".into())
        };
    }
    let file = std::fs::OpenOptions::new()
        .create(true)
        .write(true)
        .open(&lock_path)
        .map_err(|e| format!("open session lock {}: {e}", lock_path.display()))?;
    if fs2::FileExt::try_lock_exclusive(&file).is_err() {
        return Err(format!(
            "session {session_path} is already open in another evo process"
        ));
    }
    SESSION_LOCKS
        .get_or_init(|| Mutex::new(Vec::new()))
        .lock()
        .unwrap()
        .push(file);
    paths.insert(lock_path);
    Ok(())
}

/// A restored session together with the working directory it was created in.
///
/// The recorded cwd is data for the host's notices, never a silent adoption:
/// the front end's launch path adopts the directory before any
/// resource loads (tools, extensions, system prompt, and trust all key off it),
/// and the `/session` hot-switch does not move the running tools at all. Either
/// way the user hears about the directory instead of the process quietly
/// working somewhere unexpected.
pub struct RestoredSession {
    pub session: Session,
    /// The directory recorded in the session header, when it still exists.
    /// `None` when the record is empty or the path is gone (or is a file).
    pub recorded_cwd: Option<PathBuf>,
}

/// Wrap an opened [`JsonlSessionStorage`] in the `Session` facade (shared by
/// startup restore + TUI hot-switch).
///
/// `sessions_root` is passed in rather than re-derived from `cwd`: after a
/// restore adopts the session's directory, `default_session_dir(cwd)` would
/// name the ADOPTED project's tree, which is not where this session was found.
pub(super) async fn open_session(
    meta: &evo_harness::session::jsonl::JsonlSessionMetadata,
    cwd: &str,
    sessions_root: &Path,
) -> Result<RestoredSession, BuildError> {
    use evo_harness::session::jsonl::{JsonlSessionRepo, JsonlSessionRepoOptions};
    use evo_harness::session::types::SessionStorage;
    use evo_tools::FileSystem;

    let dir = sessions_root;
    let env = Arc::new(OsExecutionEnv::with_cwd(PathBuf::from(cwd)));
    let fs: Arc<dyn FileSystem> = env.clone();
    let repo = JsonlSessionRepo::with_env_cwd(JsonlSessionRepoOptions {
        fs: fs.clone(),
        sessions_root: dir.to_string_lossy().into_owned(),
        clock: Arc::new(SystemClock),
        ids: Arc::new(DefaultIdGenerator::new()),
    });
    claim_session_lock(&meta.path).map_err(BuildError::SessionOpen)?;
    let storage = repo
        .open_by_jsonl_metadata(meta)
        .await
        .map_err(|e| BuildError::SessionOpen(format!("open {}: {e}", meta.path)))?;
    // Native saved sessions predating progressFormat remain read-only to plain
    // storage loaders. Only this locked, not-yet-shared restore opts into writes.
    let storage = storage
        .enable_progress_under_exclusive_lock()
        .await
        .map_err(|e| BuildError::SessionOpen(format!("upgrade {}: {e}", meta.path)))?;
    let storage_arc: Arc<dyn SessionStorage> = Arc::new(storage);
    Ok(RestoredSession {
        session: Session::new(storage_arc, None),
        recorded_cwd: crate::session_cwd::resolve_session_cwd(Path::new(&meta.cwd)),
    })
}

/// A fresh ephemeral in-memory session (no persistence). Used for `--no-session`
/// and for `/new` inside such a run — an ephemeral launch keeps swapping in
/// in-memory sessions, never a JSONL file.
pub(crate) fn ephemeral_session() -> Session {
    let storage = Arc::new(InMemorySessionStorage::new(
        SessionMetadata {
            id: "ephemeral".into(),
            created_at: 0,
            parent_session_id: None,
        },
        Arc::new(SystemClock),
        Arc::new(DefaultIdGenerator::new()),
    ));
    Session::new(storage, None).with_volatile_progress()
}

/// Create a fresh JSONL session file under `dir` and wrap it in a `Session`.
///
/// Uses the `JsonlSessionRepo` over an `OsExecutionEnv`-backed `FileSystem`
/// rooted at the cwd, so paths resolve consistently with the tools. Mirrors the
/// TS `SessionManager.create` flow (header write + `JsonlSessionStorage` open).
/// Create a fresh JSONL session file under `dir` and wrap it in a `Session`.
///
/// Uses the `JsonlSessionRepo` over an `OsExecutionEnv`-backed `FileSystem`
/// rooted at the cwd, so paths resolve consistently with the tools. Mirrors the
/// TS `SessionManager.create` flow (header write + `JsonlSessionStorage` open).
pub(crate) async fn create_jsonl_session(dir: &Path, cwd: &str) -> Result<Session, String> {
    create_jsonl_session_with_id(dir, cwd, None).await
}

/// `create_jsonl_session` with an explicit id (the `--session-id` fixed-id
/// contract: the file is named with the given id so later `--session-id`
/// launches restore the same session).
pub(crate) async fn create_jsonl_session_with_id(
    dir: &Path,
    cwd: &str,
    id: Option<String>,
) -> Result<Session, String> {
    use evo_harness::session::jsonl::{
        JsonlSessionCreateOptions, JsonlSessionRepo, JsonlSessionRepoOptions,
    };
    use evo_tools::FileSystem;

    // A dedicated OS env for session-file I/O, rooted at the cwd so the repo's
    // relative-path resolution matches the tool env.
    let env = Arc::new(OsExecutionEnv::with_cwd(PathBuf::from(cwd)));
    let fs: Arc<dyn FileSystem> = env.clone();

    let repo = JsonlSessionRepo::with_env_cwd(JsonlSessionRepoOptions {
        fs: fs.clone(),
        sessions_root: dir.to_string_lossy().into_owned(),
        clock: Arc::new(SystemClock),
        ids: Arc::new(DefaultIdGenerator::new()),
    });

    let opts = JsonlSessionCreateOptions {
        id, // fresh uuidv7 when None (--session-id passes the fixed id)
        parent_session_id: None,
        cwd: cwd.to_string(),
        metadata: None,
    };
    let storage = repo
        .create_typed(&opts)
        .await
        .map_err(|e| format!("create session: {e}"))?;
    claim_session_lock(&storage.jsonl_metadata().path)
        .map_err(|e| format!("create session: {e}"))?;
    // `JsonlSessionStorage` implements `SessionStorage`; wrap in the facade.
    let storage_arc: Arc<dyn evo_harness::session::types::SessionStorage> = Arc::new(storage);
    Ok(Session::new(storage_arc, None))
}
