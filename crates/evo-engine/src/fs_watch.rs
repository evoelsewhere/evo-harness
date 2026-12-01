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

impl WatchHandle {
    /// Stop the watch (and the system's watch of the folder) now.
    pub fn close(self) {
        self.join.abort();
    }
}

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
    pub fn len(&self) -> usize {
        self.files.len()
    }

    pub fn is_empty(&self) -> bool {
        self.files.is_empty()
    }

    pub fn contains(&self, path: &str) -> bool {
        self.files.contains_key(path)
    }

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

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::Mutex;

    fn office(rel: &str) -> bool {
        rel.ends_with(".pptx")
    }

    #[test]
    fn tree_scans_skip_hidden_folders_and_report_changes() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        std::fs::create_dir_all(root.join("sub")).unwrap();
        std::fs::create_dir_all(root.join(".git")).unwrap();
        std::fs::create_dir_all(root.join("node_modules")).unwrap();
        std::fs::write(root.join("a.pptx"), "1").unwrap();
        std::fs::write(root.join("sub/b.pptx"), "1").unwrap();
        std::fs::write(root.join(".git/c.pptx"), "1").unwrap();
        std::fs::write(root.join("node_modules/d.pptx"), "1").unwrap();
        std::fs::write(root.join("notes.txt"), "1").unwrap();
        let before = scan_tree(root, &office, 1000);
        assert_eq!(before.len(), 2);
        assert!(before.contains("sub/b.pptx"));
        std::fs::write(root.join("a.pptx"), "22").unwrap();
        std::fs::remove_file(root.join("sub/b.pptx")).unwrap();
        std::fs::write(root.join("c.pptx"), "1").unwrap();
        let after = scan_tree(root, &office, 1000);
        let changes = diff_trees(&before, &after);
        assert_eq!(
            changes,
            vec![
                TreeChange {
                    kind: TreeChangeKind::Modified,
                    path: "a.pptx".into()
                },
                TreeChange {
                    kind: TreeChangeKind::Added,
                    path: "c.pptx".into()
                },
                TreeChange {
                    kind: TreeChangeKind::Deleted,
                    path: "sub/b.pptx".into()
                },
            ]
        );
        // A truncated scan never reports what it did not reach as deleted.
        let partial = scan_tree(root, &office, 1);
        assert!(partial.truncated);
        assert!(diff_trees(&after, &partial)
            .iter()
            .all(|c| c.kind != TreeChangeKind::Deleted));
        assert!(has_hidden_segment("a/.b/c.pptx") && !has_hidden_segment("a/b.c/d.pptx"));
    }

    #[test]
    fn tree_scans_skip_tagged_cache_folders() {
        // A Rust `target/` holds tens of thousands of files and a
        // CACHEDIR.TAG; walking it kept each idle engine busy.
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        std::fs::create_dir_all(root.join("target/debug/deps")).unwrap();
        std::fs::write(
            root.join("target/CACHEDIR.TAG"),
            "Signature: 8a477f597d28d172789f06886806bc55\n",
        )
        .unwrap();
        std::fs::write(root.join("target/debug/deps/x.pptx"), "1").unwrap();
        // A folder of the person's that happens to be named `target` stays.
        std::fs::create_dir_all(root.join("sub/target")).unwrap();
        std::fs::write(root.join("sub/target/plan.pptx"), "1").unwrap();
        let snapshot = scan_tree(root, &office, 1000);
        assert!(!snapshot.contains("target/debug/deps/x.pptx"));
        assert!(snapshot.contains("sub/target/plan.pptx"));
        assert_eq!(snapshot.len(), 1);
        assert!(snapshot.excluded("target/debug/deps/x.pptx"));
        assert!(!snapshot.excluded("sub/target/plan.pptx"));
        assert!(!snapshot.excluded("targets/a.pptx"));
    }

    /// A watch of `root` whose batches land in the returned list; `scans`
    /// counts the walks (one `notes.txt` check per walk).
    struct Probe {
        batches: Arc<Mutex<Vec<Vec<TreeChange>>>>,
        scans: Arc<AtomicUsize>,
        handle: WatchHandle,
    }

    fn probe(root: &Path) -> Probe {
        let batches = Arc::new(Mutex::new(Vec::new()));
        let scans = Arc::new(AtomicUsize::new(0));
        let (sink, counter) = (batches.clone(), scans.clone());
        let options = TreeWatchOptions {
            debounce: Duration::from_millis(80),
            ..TreeWatchOptions::default()
        };
        let accept = move |rel: &str| {
            if rel == "notes.txt" {
                counter.fetch_add(1, Ordering::SeqCst);
            }
            office(rel)
        };
        let handle = watch_tree(root.to_path_buf(), accept, options, move |changes| {
            let sink = sink.clone();
            async move { sink.lock().unwrap().push(changes) }
        })
        .expect("the system watches a temporary folder");
        Probe {
            batches,
            scans,
            handle,
        }
    }

    /// Wait (up to 5 s) until `probe` has `count` batches.
    async fn batches(probe: &Probe, count: usize) -> Vec<Vec<TreeChange>> {
        for _ in 0..100 {
            if probe.batches.lock().unwrap().len() >= count {
                break;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        probe.batches.lock().unwrap().clone()
    }

    fn added(path: &str) -> TreeChange {
        TreeChange {
            kind: TreeChangeKind::Added,
            path: path.into(),
        }
    }

    fn runtime() -> tokio::runtime::Runtime {
        tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_time()
            .build()
            .unwrap()
    }

    #[test]
    fn tree_watch_reports_a_settled_change_once() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().to_path_buf();
        runtime().block_on(async {
            let probe = probe(&root);
            tokio::time::sleep(Duration::from_millis(150)).await;
            std::fs::write(root.join("deck.pptx"), "1").unwrap();
            std::fs::write(root.join("deck.pptx"), "12").unwrap();
            std::fs::write(root.join("skip.txt"), "1").unwrap();
            let seen = batches(&probe, 1).await;
            tokio::time::sleep(Duration::from_millis(300)).await;
            assert_eq!(seen, vec![vec![added("deck.pptx")]]);
            assert_eq!(probe.batches.lock().unwrap().len(), 1);
            probe.handle.close();
        });
    }

    #[test]
    fn an_idle_tree_and_a_busy_build_cache_cost_no_scans() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().to_path_buf();
        std::fs::write(root.join("notes.txt"), "1").unwrap();
        std::fs::create_dir_all(root.join("target/debug")).unwrap();
        std::fs::write(root.join("target/CACHEDIR.TAG"), "Signature: x\n").unwrap();
        runtime().block_on(async {
            let probe = probe(&root);
            tokio::time::sleep(Duration::from_millis(600)).await;
            // The baseline walk only: no polling while nothing changes.
            assert_eq!(probe.scans.load(Ordering::SeqCst), 1);
            // A build writing its cache, Office-looking files included.
            for n in 0..50 {
                std::fs::write(root.join(format!("target/debug/out{n}.o")), "1").unwrap();
            }
            std::fs::write(root.join("target/debug/fake.pptx"), "1").unwrap();
            tokio::time::sleep(Duration::from_millis(600)).await;
            assert_eq!(probe.scans.load(Ordering::SeqCst), 1);
            assert!(probe.batches.lock().unwrap().is_empty());
            // A real change is still seen.
            std::fs::write(root.join("deck.pptx"), "1").unwrap();
            assert_eq!(batches(&probe, 1).await, vec![vec![added("deck.pptx")]]);
            assert_eq!(probe.scans.load(Ordering::SeqCst), 2);
            probe.handle.close();
        });
    }

    #[test]
    fn folders_moved_in_or_removed_are_seen() {
        let outside = tempfile::tempdir().unwrap();
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().to_path_buf();
        std::fs::create_dir_all(outside.path().join("pack/inner")).unwrap();
        std::fs::write(outside.path().join("pack/inner/deck.pptx"), "1").unwrap();
        runtime().block_on(async {
            let probe = probe(&root);
            tokio::time::sleep(Duration::from_millis(150)).await;
            // Same volume (both in the temp folder): a rename, no per-file events.
            std::fs::rename(outside.path().join("pack"), root.join("pack")).unwrap();
            assert_eq!(
                batches(&probe, 1).await,
                vec![vec![added("pack/inner/deck.pptx")]]
            );
            std::fs::remove_dir_all(root.join("pack")).unwrap();
            let seen = batches(&probe, 2).await;
            assert_eq!(
                seen.get(1),
                Some(&vec![TreeChange {
                    kind: TreeChangeKind::Deleted,
                    path: "pack/inner/deck.pptx".into()
                }])
            );
            probe.handle.close();
        });
    }
}
