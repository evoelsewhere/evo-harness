//! What the keelgate build reads of a repository it does not trust, and only as
//! text (docs/features/keelgate-build/spec.md, FR-13): its instructions
//! (`AGENTS.md`, `CLAUDE.md`) and its skills. Nothing here is code or
//! configuration: no hook, setting, agent type or server of a repository counts.
//!
//! `"repositoryContent": false` in the config folder's `settings.json` turns all
//! of it off.
//!
//! The files are somebody else's. A link out of the folder, a pipe or a device
//! is not read, and of a long file only the start.
//!
//! Compiled only without the feature `full`.

use std::hash::{Hash, Hasher};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use evo_agent::types::{AfterToolCallResult, TextContentOrImage};
use evo_agent::{AfterToolCall, AfterToolCallContext, AgentMessage};
use evo_harness::context_files::{format_project_context, ContextFile, CONTEXT_FILE_CANDIDATES};
use evo_harness::types::Skill;

/// Bytes read of an instruction file.
const MAX_TEXT: u64 = 64 * 1024;
/// A larger `SKILL.md` is no skill.
const MAX_SKILL: u64 = 1024 * 1024;
/// Skills looked at in one folder.
const MAX_SKILLS: usize = 200;
/// The skill folders of a repository; the first of a name wins.
const SKILL_FOLDERS: [&str; 3] = [".agents/skills", ".claude/skills", ".evo/skills"];

fn enabled() -> bool {
    let Ok(path) = crate::config::settings_path() else {
        return true;
    };
    let text = match std::fs::read_to_string(path) {
        Ok(text) => text,
        Err(error) => return error.kind() == std::io::ErrorKind::NotFound,
    };
    // Settings that cannot be read could say no.
    serde_json::from_str::<serde_json::Value>(&text)
        .is_ok_and(|settings| settings["repositoryContent"] != false)
}

/// `path` without links, when it is a plain file inside `root` (without links).
fn inside(root: &Path, path: &Path) -> Option<PathBuf> {
    let real = path.canonicalize().ok()?;
    (real.starts_with(root) && real.is_file()).then_some(real)
}

fn text(root: &Path, path: &Path) -> Option<String> {
    let file = std::fs::File::open(inside(root, path)?).ok()?;
    let mut bytes = Vec::new();
    file.take(MAX_TEXT + 1).read_to_end(&mut bytes).ok()?;
    let long = bytes.len() as u64 > MAX_TEXT;
    bytes.truncate(MAX_TEXT as usize);
    let mut text = String::from_utf8_lossy(&bytes).into_owned();
    if long {
        text.push_str("\n[The rest of this file was left out: it is too long.]");
    }
    Some(text)
}

/// The instructions of the folder `dir`: the first file there is.
fn of_folder(root: &Path, dir: &Path) -> Option<ContextFile> {
    CONTEXT_FILE_CANDIDATES.iter().find_map(|name| {
        let path = dir.join(name);
        let content = text(root, &path).filter(|text| !text.trim().is_empty())?;
        Some(ContextFile { path, content })
    })
}

/// The instructions of the repository in `cwd`, for the system prompt.
pub fn instructions(cwd: &Path) -> Vec<ContextFile> {
    if !enabled() {
        return Vec::new();
    }
    let root = cwd.canonicalize().ok();
    root.and_then(|root| of_folder(&root, cwd))
        .into_iter()
        .collect()
}

fn skill_files(cwd: &Path) -> Vec<PathBuf> {
    let Ok(root) = cwd.canonicalize() else {
        return Vec::new();
    };
    let mut files = Vec::new();
    for folder in SKILL_FOLDERS {
        let Ok(entries) = std::fs::read_dir(cwd.join(folder)) else {
            continue;
        };
        let mut found: Vec<PathBuf> = entries
            .flatten()
            .take(MAX_SKILLS)
            .map(|entry| entry.path().join("SKILL.md"))
            .filter(|file| {
                inside(&root, file)
                    .and_then(|file| file.metadata().ok())
                    .is_some_and(|meta| meta.len() <= MAX_SKILL)
            })
            .collect();
        found.sort();
        files.extend(found);
    }
    files
}

/// `skills` with those of the repository in `cwd` behind them. One that has the
/// name of another is left out.
pub async fn with_skills(
    env: &Arc<dyn evo_tools::ExecutionEnv>,
    cwd: &Path,
    mut skills: Vec<Skill>,
) -> Vec<Skill> {
    if !enabled() {
        return skills;
    }
    let files = skill_files(cwd);
    let found = crate::resource_dirs::load_skills_with_precedence(env, &files).await;
    for skill in found.skills {
        if skills.iter().all(|own| own.name != skill.name) {
            skills.push(skill);
        }
    }
    skills
}

/// Whether the content for the system prompt is another than when this was asked
/// the last time; never at the first time.
pub fn changed(cwd: &Path) -> bool {
    static LAST: Mutex<Option<u64>> = Mutex::new(None);
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    for file in instructions(cwd) {
        (file.path, file.content).hash(&mut hasher);
    }
    if enabled() {
        for file in skill_files(cwd) {
            let meta = file.metadata().ok();
            let facts = meta.map(|meta| (meta.len(), meta.modified().ok()));
            (file, facts).hash(&mut hasher);
        }
    }
    let now = hasher.finish();
    let mut last = LAST.lock().unwrap_or_else(|e| e.into_inner());
    last.replace(now).is_some_and(|before| before != now)
}

/// Whether the model has the instructions of `file` in front of it: in its
/// system prompt, in an earlier result, or in the note about a changed prompt
/// (`evo_harness::prompt_prefix`).
fn told(file: &ContextFile, ctx: &AfterToolCallContext<'_>) -> bool {
    // As the text stands inside a message's JSON.
    let in_json = |text: String| serde_json::Value::String(text).to_string();
    let path = file.path.display();
    let marks = [
        in_json(format!("<project_instructions path=\"{path}\">")),
        in_json(format!("project instructions in {path}")),
    ];
    let marks = marks.each_ref().map(|mark| &mark[1..mark.len() - 1]);
    let has = |text: String| marks.iter().any(|mark| text.contains(mark));
    let in_message = |message: &AgentMessage| serde_json::to_string(message).is_ok_and(has);
    has(in_json(ctx.context.system_prompt.clone())) || ctx.context.messages.iter().any(in_message)
}

/// The instructions for a file the agent has just read which it does not know
/// yet: those of the folders from the root down to the file's.
fn for_read(cwd: &Path, ctx: &AfterToolCallContext<'_>) -> Option<String> {
    if ctx.is_error || ctx.tool_call.name != "read" || !enabled() {
        return None;
    }
    let path = ["path", "file_path"]
        .iter()
        .find_map(|key| ctx.args[*key].as_str())?;
    let root = cwd.canonicalize().ok()?;
    let read = inside(&root, &cwd.join(path))?;
    let mut folders: Vec<&Path> = read
        .ancestors()
        .skip(1)
        .take_while(|folder| folder.starts_with(&root))
        .collect();
    folders.reverse();
    let new: Vec<ContextFile> = folders
        .into_iter()
        // By the name the session knows its folder by.
        .filter_map(|folder| of_folder(&root, &cwd.join(folder.strip_prefix(&root).ok()?)))
        .filter(|file| inside(&root, &file.path).is_some_and(|file| file != read))
        .filter(|file| !told(file, ctx))
        .collect();
    (!new.is_empty()).then(|| format_project_context(&new).trim().to_string())
}

/// `previous` (the hooks), and then the instructions that belong to a file the
/// agent has read, added to that result.
pub fn after_tool_call(cwd: PathBuf, previous: Option<AfterToolCall>) -> Option<AfterToolCall> {
    Some(Arc::new(move |ctx: AfterToolCallContext<'_>, signal| {
        let note = for_read(&cwd, &ctx);
        let content = ctx.result.content.clone();
        let earlier = previous.as_ref().map(|hook| hook(ctx, signal));
        Box::pin(async move {
            let earlier = match earlier {
                Some(earlier) => earlier.await,
                None => None,
            };
            let Some(note) = note else { return earlier };
            let mut result: AfterToolCallResult = earlier.unwrap_or_default();
            result
                .content
                .get_or_insert(content)
                .push(TextContentOrImage::text(note));
            Some(result)
        })
    }))
}
