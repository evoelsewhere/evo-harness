//! Folder watching for the chat's Office files (`office.rs`).
//!
//! The operating system reports changes (ReadDirectoryChangesW on Windows,
//! FSEvents on macOS, inotify on Linux, through `notify`); the tree is walked
//! only when a change that can matter arrives, so an idle engine costs
//! nothing. There is no polling: where the system cannot watch a folder,
//! that chat's folder is not watched and the engine logs why.
//!
//! Until 2026-12-01 the tree was walked every 0.5 – 2 s, which kept every
//! idle engine at about a fifth of a core in a large folder.

use std::collections::HashMap;
use std::path::Path;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, SystemTime};

use notify::event::{AccessKind, AccessMode, ModifyKind};
use notify::{EventKind, RecursiveMode, Watcher as _};

/// A running watch; it ends when closed or dropped.
pub struct WatchHandle {
    join: tokio::task::JoinHandle<()>,
}

impl WatchHandle {}

impl Drop for WatchHandle {
    fn drop(&mut self) {
        self.join.abort();
    }
}

// ── Folder trees ─────────────────────────────────────────────────────────────

/// How a file in a watched tree changed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TreeChangeKind {
    Added,
    Modified,
    Deleted,
}

/// One changed file, relative to the watched root with `/` separators.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TreeChange {
    pub kind: TreeChangeKind,
    pub path: String,
}

/// The accepted files of a tree: relative path → (mtime, size).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct TreeSnapshot {
    files: HashMap<String, (Option<SystemTime>, u64)>,
    /// Folders the scan left out (package and build caches), relative paths.
    skipped: Vec<String>,
    /// The scan stopped at its entry budget; files it did not reach are not
    /// reported as deleted.
    truncated: bool,
}

impl TreeSnapshot {
    /// Whether `rel` lies where scans never look: a hidden segment, a
    /// package cache or a build cache the last scan skipped.
    fn excluded(&self, rel: &str) -> bool {
        has_hidden_segment(rel)
            || rel
                .split('/')
                .any(|segment| SKIPPED_DIRS.contains(&segment))
            || self.skipped.iter().any(|dir| within(rel, dir))
    }

    /// Whether a known file lies under the folder `rel`.
    fn holds_under(&self, rel: &str) -> bool {
        self.files
            .keys()
            .any(|path| within(path, rel) && path != rel)
    }
}

/// Whether `path` is `dir` or lies under it (relative `/` paths).
fn within(path: &str, dir: &str) -> bool {
    path.strip_prefix(dir)
        .is_some_and(|rest| rest.is_empty() || rest.starts_with('/'))
}

/// Folders never descended into besides those starting with `.`: package
/// caches that hold thousands of files and no documents of the person's.
const SKIPPED_DIRS: &[&str] = &["node_modules"];

/// The file a build cache marks its folder with (the Cache Directory Tagging
/// convention; Cargo writes one into every `target/`). Such a folder holds
/// build output, often tens of thousands of files, and no documents.
const CACHE_TAG: &str = "CACHEDIR.TAG";

/// Whether the scan leaves the folder `name` at `path` out.
fn skipped_dir(name: &str, path: &Path) -> bool {
    SKIPPED_DIRS.contains(&name) || path.join(CACHE_TAG).is_file()
}

/// Whether a relative path has a segment starting with `.` (v3's watch filter).
pub fn has_hidden_segment(rel: &str) -> bool {
    rel.split(['/', '\\'])
        .any(|segment| segment.starts_with('.'))
}

/// Walk `root` (not following links, skipping hidden folders, package caches
/// and tagged build caches) and keep the files whose relative path `accept`
/// takes. At most `max_entries` directory entries are looked at.
pub fn scan_tree(
    root: &Path,
    accept: &(dyn Fn(&str) -> bool + Send + Sync),
    max_entries: usize,
) -> TreeSnapshot {
    let mut snapshot = TreeSnapshot::default();
    let mut seen = 0usize;
    let mut stack = vec![(root.to_path_buf(), String::new())];
    while let Some((dir, prefix)) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            seen += 1;
            if seen > max_entries {
                snapshot.truncated = true;
                return snapshot;
            }
            let name = entry.file_name().to_string_lossy().into_owned();
            if name.starts_with('.') {
                continue;
            }
            let rel = if prefix.is_empty() {
                name.clone()
            } else {
                format!("{prefix}/{name}")
            };
            let Ok(kind) = entry.file_type() else {
                continue;
            };
            if kind.is_dir() {
                let path = entry.path();
                if skipped_dir(&name, &path) {
                    snapshot.skipped.push(rel);
                } else {
                    stack.push((path, rel));
                }
            } else if kind.is_file() && accept(&rel) {
                let meta = entry.metadata().ok();
                snapshot.files.insert(
                    rel,
                    (
                        meta.as_ref().and_then(|m| m.modified().ok()),
                        meta.map_or(0, |m| m.len()),
                    ),
                );
            }
        }
    }
    snapshot
}

/// The changes from `before` to `after`, sorted by path.
pub fn diff_trees(before: &TreeSnapshot, after: &TreeSnapshot) -> Vec<TreeChange> {
    let mut changes = Vec::new();
    for (path, stamp) in &after.files {
        match before.files.get(path) {
            None => changes.push(TreeChange {
                kind: TreeChangeKind::Added,
                path: path.clone(),
            }),
            Some(old) if old != stamp => changes.push(TreeChange {
                kind: TreeChangeKind::Modified,
                path: path.clone(),
            }),
            Some(_) => {}
        }
    }
    if !after.truncated {
        for path in before.files.keys() {
            if !after.files.contains_key(path) {
                changes.push(TreeChange {
                    kind: TreeChangeKind::Deleted,
                    path: path.clone(),
                });
            }
        }
    }
    changes.sort_by(|a, b| a.path.cmp(&b.path));
    changes
}

/// How [`watch_tree`] settles and scans.
#[derive(Debug, Clone, Copy)]
pub struct TreeWatchOptions {
    /// A batch is scanned once the changes that matter pause this long (v3's
    /// watcher debounced by 300 ms).
    pub debounce: Duration,
    /// Longest wait for a file that keeps changing before it is reported.
    pub max_settle: Duration,
    /// Directory entries looked at per scan.
    pub max_entries: usize,
}

impl Default for TreeWatchOptions {
    fn default() -> Self {
        Self {
            debounce: Duration::from_millis(300),
            max_settle: Duration::from_secs(10),
            max_entries: 100_000,
        }
    }
}

/// `path` relative to `root` with `/` separators; `None` outside it.
fn relative(root: &Path, path: &Path) -> Option<String> {
    let rest = path.strip_prefix(root).ok()?;
    Some(
        rest.components()
            .map(|part| part.as_os_str().to_string_lossy())
            .collect::<Vec<_>>()
            .join("/"),
    )
}

/// Whether a system report can change what the last scan saw: an accepted
/// file, a folder that held accepted files, or a folder that appeared or was
/// renamed (it may bring files with it). Reports inside skipped folders,
/// such as a build writing `target/`, never do.
fn matters(
    report: &notify::Result<notify::Event>,
    root: &Path,
    accept: &(dyn Fn(&str) -> bool + Send + Sync),
    known: &TreeSnapshot,
) -> bool {
    let Ok(event) = report else {
        // The system's watch hit an error (a lost buffer, say): look again.
        return true;
    };
    if event.need_rescan() {
        return true;
    }
    match event.kind {
        EventKind::Access(AccessKind::Close(AccessMode::Write)) => {}
        EventKind::Access(_) => return false,
        _ => {}
    }
    let named = matches!(
        event.kind,
        EventKind::Create(_) | EventKind::Remove(_) | EventKind::Modify(ModifyKind::Name(_))
    );
    event.paths.iter().any(|path| {
        let Some(rel) = relative(root, path) else {
            return true;
        };
        if rel.is_empty() {
            return true;
        }
        if known.excluded(&rel) {
            return false;
        }
        accept(&rel) || (named && (known.holds_under(&rel) || path.is_dir()))
    })
}

/// Watch the files under `root` that `accept` takes and call `on_change` with
/// each settled batch of changes. The first scan is the baseline (no call).
/// `None` when the system cannot watch `root` (logged).
pub fn watch_tree<A, F, Fut>(
    root: PathBuf,
    accept: A,
    options: TreeWatchOptions,
    on_change: F,
) -> Option<WatchHandle>
where
    A: Fn(&str) -> bool + Send + Sync + 'static,
    F: Fn(Vec<TreeChange>) -> Fut + Send + Sync + 'static,
    Fut: std::future::Future<Output = ()> + Send,
{
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    let mut watcher = match notify::recommended_watcher(move |report| {
        let _ = tx.send(report);
    }) {
        Ok(watcher) => watcher,
        Err(error) => {
            tracing::warn!(root = %root.display(), %error, "folder_watch_unavailable");
            return None;
        }
    };
    if let Err(error) = watcher.watch(&root, RecursiveMode::Recursive) {
        tracing::warn!(root = %root.display(), %error, "folder_watch_unavailable");
        return None;
    }
    let accept: Arc<dyn Fn(&str) -> bool + Send + Sync> = Arc::new(accept);
    let join = tokio::spawn(async move {
        // The system's watch lives as long as this task.
        let _watcher = watcher;
        let scan = |accept: Arc<dyn Fn(&str) -> bool + Send + Sync>, root: PathBuf| async move {
            tokio::task::spawn_blocking(move || scan_tree(&root, &*accept, options.max_entries))
                .await
                .ok()
        };
        let mut known = scan(accept.clone(), root.clone()).await.unwrap_or_default();
        while let Some(report) = rx.recv().await {
            if !matters(&report, &root, &*accept, &known) {
                continue;
            }
            // Settle: wait until the changes that matter pause, so a file
            // being written is read once it is whole.
            let started = tokio::time::Instant::now();
            let mut quiet = started + options.debounce;
            loop {
                let deadline = quiet.min(started + options.max_settle);
                tokio::select! {
                    next = rx.recv() => match next {
                        Some(report) => {
                            if matters(&report, &root, &*accept, &known) {
                                quiet = tokio::time::Instant::now() + options.debounce;
                            }
                        }
                        None => return,
                    },
                    _ = tokio::time::sleep_until(deadline) => break,
                }
            }
            let Some(next) = scan(accept.clone(), root.clone()).await else {
                continue;
            };
            let changes = diff_trees(&known, &next);
            known = next;
            if !changes.is_empty() {
                on_change(changes).await;
            }
        }
    });
    Some(WatchHandle { join })
}
