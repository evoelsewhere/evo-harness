//! Work in a managed Git worktree (`--worktree`), and review, apply or discard
//! what was changed there. The worktrees are the app's kind, in the same
//! places (`evo-worktrees`), so the app can list and apply them too.

use std::io::IsTerminal;
use std::path::{Path, PathBuf};

use evo_worktrees::{Created, Worktree, Worktrees};
use serde_json::{json, Value};

use crate::cli::Options;
use crate::dialog::Lines;
use crate::{engine, settings, text, Failure};

fn manager() -> Result<Worktrees, String> {
    Ok(Worktrees::with_data_root(
        engine::agent_dir()?.join("worktrees"),
    ))
}

/// The folder to work in, when it is in a repository of its own.
fn repository(options: &Options) -> Result<PathBuf, Failure> {
    let dir = engine::work_dir(options)?;
    if evo_worktrees::repo_root(&dir).is_none() || engine::home_repository(&dir).is_some() {
        let dir = dir.display();
        return Err(Failure::Usage(format!("not in a Git repository: {dir}")));
    }
    Ok(dir)
}

/// A worktree made for one `evo`.
pub struct Place(Created);

/// Make the worktree `options` ask for, and the options to work in it.
pub fn enter(options: &Options) -> Result<(Options, Option<Place>), Failure> {
    let mut options = options.clone();
    let Some(name) = options.worktree.clone() else {
        return Ok((options, None));
    };
    let dir = repository(&options)?;
    let location = settings::worktree_location(&engine::agent_dir()?)?;
    let name = Some(name.trim()).filter(|name| !name.is_empty());
    let made = manager()?.create_named(&dir, location, name)?;
    eprintln!(
        "evo: working in {} on branch {}",
        made.worktree.path.display(),
        made.worktree.branch
    );
    let left = evo_worktrees::repo_status(&dir)
        .ok()
        .flatten()
        .map_or(0, |status| status.files.len());
    if left > 0 {
        eprintln!("evo: it starts at the last commit, without your {left} uncommitted file(s)");
    }
    options.cwd = Some(made.cwd.clone());
    Ok((options, Some(Place(made))))
}

impl Place {
    /// After the work: remove the worktree when nothing changed in it, else
    /// say how to go on. What became of it, for `--json`.
    pub async fn leave(self) -> Value {
        let Worktree { path, branch, .. } = &self.0.worktree;
        let changed = Worktrees::changed(path, Some(&self.0.base));
        let ignored = ignored(path);
        let mut kept = changed || !ignored.is_empty();
        if changed {
            let name = short_name(branch);
            eprintln!("evo: changes are in the worktree {name}. Next:");
            eprintln!("  evo worktrees show {name}");
            eprintln!("  evo worktrees apply {name}      (or discard)");
        } else if kept {
            let name = short_name(branch);
            eprintln!(
                "evo: the worktree {name} has no changes, but files Git ignores: {}",
                ignored.join(", ")
            );
            eprintln!("  {}", path.display());
            eprintln!("  evo worktrees discard {name}    deletes them");
        } else {
            kept = match manager() {
                Ok(manager) => !remove(&manager, path, path).await.unwrap_or(false),
                Err(_) => true,
            };
            if kept {
                eprintln!("evo: the unchanged worktree {branch} could not be removed yet");
            }
        }
        json!({ "path": path, "branch": branch, "changed": changed, "kept": kept })
    }
}

/// Files in a worktree that Git ignores (a `.env`, build output). They count
/// as no change and are in no patch, but go with the folder.
fn ignored(path: &Path) -> Vec<String> {
    const SHOWN: usize = 8;
    let mut files = match evo_worktrees::ignored_paths(path) {
        Ok(files) => files.unwrap_or_default(),
        // Unknown is not none.
        Err(error) => vec![format!("unknown ({error})")],
    };
    let top = format!("{}/", path.to_string_lossy().replace('\\', "/"));
    for file in &mut files {
        if let Some(inside) = file.strip_prefix(&top) {
            *file = inside.to_string();
        }
    }
    if files.len() > SHOWN {
        let more = files.len() - SHOWN;
        files.truncate(SHOWN);
        files.push(format!("and {more} more"));
    }
    files.iter().map(|file| text::clean(file)).collect()
}

/// Remove a worktree; whether its folder is gone. A program that just ended
/// can hold it a moment longer.
async fn remove(manager: &Worktrees, dir: &Path, path: &Path) -> Result<bool, String> {
    // Git's main folder: `dir` may be the worktree that goes away.
    let main = main_folder(dir).unwrap_or_else(|| dir.to_path_buf());
    for _ in 0..10 {
        if manager.remove(&main, path)?.cleaned {
            return Ok(true);
        }
        tokio::time::sleep(std::time::Duration::from_millis(300)).await;
    }
    Ok(false)
}

/// The folder in the main working tree that `dir`, in a linked worktree,
/// stands for.
fn main_folder(dir: &Path) -> Option<PathBuf> {
    let top = dir.ancestors().find(|dir| dir.join(".git").exists())?;
    // `gitdir: <main>/.git/worktrees/<name>`
    let link = std::fs::read_to_string(top.join(".git")).ok()?;
    let link = top.join(link.strip_prefix("gitdir:")?.trim());
    let worktrees = link.parent()?;
    let git = worktrees.parent()?;
    if !worktrees.ends_with("worktrees") || !git.ends_with(".git") {
        return None;
    }
    Some(git.parent()?.join(dir.strip_prefix(top).ok()?))
}

/// Whether `dir` is in a worktree of a project the person distrusts. Trust is
/// saved by folder, so the engine would take the new folder as trusted (NFR-6).
pub fn of_distrusted(dir: &Path, agent_dir: &Path) -> bool {
    let Some(main) = main_folder(dir) else {
        return false;
    };
    let saved = match std::fs::read_to_string(agent_dir.join("trust.json")) {
        Ok(saved) => saved,
        Err(error) => return error.kind() != std::io::ErrorKind::NotFound,
    };
    // Decisions that cannot be read could be a "no".
    let Ok(saved) = serde_json::from_str::<Value>(&saved) else {
        return true;
    };
    main.ancestors()
        .filter_map(|dir| dir.canonicalize().ok())
        .any(|dir| saved[dir.to_string_lossy().as_ref()] == false)
}

// ── evo worktrees ────────────────────────────────────────────────────────────

fn short_name(branch: &str) -> &str {
    let rest = branch.strip_prefix(evo_worktrees::BRANCH_PREFIX);
    rest.or_else(|| branch.strip_prefix(evo_worktrees::NAMED_BRANCH_PREFIX))
        .unwrap_or(branch)
}

/// The one worktree with this name, branch or folder.
fn find(all: Vec<Worktree>, name: &str) -> Result<Worktree, Failure> {
    let name = name.trim();
    let is = |worktree: &Worktree| {
        worktree.branch == name || short_name(&worktree.branch) == name || {
            let folder = Path::new(name).canonicalize();
            folder.is_ok_and(|folder| {
                worktree
                    .path
                    .canonicalize()
                    .is_ok_and(|path| path == folder)
            })
        }
    };
    all.into_iter().find(is).ok_or_else(|| {
        Failure::Usage(format!(
            "no worktree {name:?} here. `evo worktrees list` shows them"
        ))
    })
}

pub fn list(options: &Options) -> Result<u8, Failure> {
    let all = manager()?.list(&repository(options)?)?;
    if options.json {
        text::print_json(&json!({ "worktrees": all }));
        return Ok(0);
    }
    if all.is_empty() {
        eprintln!("No worktrees. Make one with: evo run --worktree \"what to do\"");
    }
    for worktree in &all {
        let state = if worktree.changed { "changed" } else { "-" };
        let line = format!(
            "{:<24} {state:<8} {}\n",
            short_name(&worktree.branch),
            worktree.path.display()
        );
        text::print(&text::clean(&line));
    }
    Ok(0)
}

pub fn show(options: &Options, name: &str) -> Result<u8, Failure> {
    let (dir, manager) = (repository(options)?, manager()?);
    let worktree = find(manager.list(&dir)?, name)?;
    let changes = manager.changes(&dir, &worktree.path)?;
    if options.json {
        text::print_json(&json!({ "worktree": worktree, "changes": changes }));
        return Ok(0);
    }
    for file in &changes.files {
        text::print(&format!("{:<9} {}\n", file.status, text::clean(&file.path)));
    }
    text::print(&format!("\n{}\n", text::clean(&changes.patch)));
    Ok(0)
}

/// Bring the changes into the folder, uncommitted, and remove the worktree.
pub async fn apply(options: &Options, name: &str, force: bool) -> Result<u8, Failure> {
    let (dir, manager) = (repository(options)?, manager()?);
    let worktree = find(manager.list(&dir)?, name)?;
    if evo_worktrees::repo_root(&dir).is_some_and(|top| engine::same_folder(&top, &worktree.path)) {
        return Err(Failure::Usage(
            "this folder is that worktree. Run it in the project's own folder".into(),
        ));
    }
    let ignored = ignored(&worktree.path);
    if !ignored.is_empty() && !force {
        return Err(Failure::Usage(format!(
            "files Git ignores are not applied and would be deleted: {}. Copy what you need from {}, then use --force",
            ignored.join(", "),
            worktree.path.display()
        )));
    }
    let applied = manager.apply(&dir, &worktree.path, None)?;
    // The changes are in; a folder still in use is tried again.
    let cleaned = applied.cleaned
        || remove(&manager, &dir, &worktree.path)
            .await
            .unwrap_or(false);
    let changes = applied.changes;
    if options.json {
        text::print_json(&json!({
            "ok": true, "branch": worktree.branch, "files": changes.files,
            "added": changes.added, "removed": changes.removed, "cleaned": cleaned,
        }));
        return Ok(0);
    }
    eprintln!(
        "Applied {} file(s), +{} −{}, not committed.",
        changes.files.len(),
        changes.added,
        changes.removed
    );
    if !cleaned {
        eprintln!("The folder {} is still in use.", worktree.path.display());
    }
    Ok(0)
}

pub async fn discard(options: &Options, name: &str, force: bool) -> Result<u8, Failure> {
    let (dir, manager) = (repository(options)?, manager()?);
    let worktree = find(manager.list(&dir)?, name)?;
    let ignored = ignored(&worktree.path);
    if (worktree.changed || !ignored.is_empty()) && !force {
        let person = !options.json && (options.interactive || std::io::stdin().is_terminal());
        if !person {
            return Err(Failure::Usage(format!(
                "{} has changes or files Git ignores, which would be lost. Use --force",
                worktree.branch
            )));
        }
        let files = manager.changes(&dir, &worktree.path)?.files.len();
        eprint!(
            "Delete {} with changes in {files} file(s)",
            text::clean(&worktree.branch)
        );
        if !ignored.is_empty() {
            eprint!(" and files Git ignores ({})", ignored.join(", "));
        }
        eprint!("? This cannot be undone. (yes/no) ");
        let answer = Lines::read().next().await.unwrap_or_default();
        if !matches!(answer.trim(), "y" | "yes") {
            return Err(Failure::Failed("nothing was deleted".into()));
        }
    }
    let cleaned = remove(&manager, &dir, &worktree.path).await?;
    if options.json {
        text::print_json(&json!({ "ok": true, "branch": worktree.branch, "cleaned": cleaned }));
    } else if cleaned {
        eprintln!("Deleted {}.", text::clean(&worktree.branch));
    } else {
        eprintln!(
            "Deleted the branch; the folder {} is still in use.",
            worktree.path.display()
        );
    }
    Ok(0)
}
