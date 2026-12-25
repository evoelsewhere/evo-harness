//! Agent types for the built-in `agent` tool: who a delegated child is.
//!
//! Markdown files with YAML frontmatter, like skills:
//!
//! ```markdown
//! ---
//! name: reviewer
//! description: Reviews a change for bugs. Use after editing several files.
//! tools: [read, bash]        # optional allow-list; default: the parent's tools
//! model: claude-sonnet-5-5   # optional; `inherit` (default) keeps the parent's
//! isolation: worktree        # optional; run in its own Git worktree by default
//! access: read-only          # optional; refuse writes and state-changing commands
//! thinking: high             # optional; `inherit` (default) keeps the parent's
//! maxTurns: 40               # optional; model turns per run (1-100, default 32)
//! ---
//! You review code changes. Report bugs with file:line and a fix …
//! ```
//!
//! Found in `<cwd>/.evo/agents/*.md` (project), the folders a trusted
//! project's settings list in `agentDirs`, `~/.evo/agent/agents/*.md` (user)
//! and the folders the user's settings list in `agentDirs`, in that order
//! (docs/features/session-roles-and-mail/spec.md, FR-11); the first type of a
//! name wins, and every folder wins over the built-in `general`, `explore`
//! and `plan`. Each type records where it came from ([`AgentType::origin`]).
//!
//! `access: read-only` is enforced, not just asked for: the child's tool calls
//! go through [`crate::read_only::guard`], which refuses file writes, tools
//! it does not know to be side-effect free, and shell commands outside a
//! read-only allow-list — before the call reaches an approval prompt.

use std::path::{Path, PathBuf};

use evo_ai::ThinkingLevel;
use evo_harness::agent_harness::MAX_CHILD_TURNS;
use serde_json::Value;

#[derive(Debug, Clone, PartialEq)]
pub struct AgentType {
    pub name: String,
    pub description: String,
    /// `None`: every tool the parent has.
    pub tools: Option<Vec<String>>,
    /// Tools it does not have, whatever `tools` says.
    pub without: Vec<String>,
    /// `None` or `inherit`: the parent's model.
    pub model: Option<String>,
    pub worktree: bool,
    /// Refuse writes and state-changing commands (see [`crate::read_only`]).
    pub read_only: bool,
    /// Refuse only state-changing commands; its other tools work as usual.
    pub commands_read_only: bool,
    /// `None` or `inherit`: the parent's thinking level.
    pub thinking: Option<ThinkingLevel>,
    /// `None`: [`DEFAULT_MAX_TURNS`].
    pub max_turns: Option<u32>,
    /// Instructions the child starts with, before its task.
    pub prompt: String,
    /// The file it came from; `None` for built-ins.
    pub source: Option<PathBuf>,
    /// Which folder it came from: `project`, `projectDir`, `user`, `userDir`,
    /// `plugin` or `builtin`.
    pub origin: &'static str,
}

pub const DEFAULT_TYPE: &str = "general";

/// Model turns per run for a type that does not set `maxTurns`.
pub const DEFAULT_MAX_TURNS: u32 = 32;

impl AgentType {
    pub fn max_turns(&self) -> u32 {
        self.max_turns.unwrap_or(DEFAULT_MAX_TURNS)
    }
}

const GENERAL_PROMPT: &str = "\
You are a delegated general-purpose agent. Do the task completely, and only the task.

How to work:
- Understand the relevant code before changing it, and follow the project's instructions and conventions.
- Stay in scope: no unrelated refactors and no new dependencies unless the task needs them. Preserve changes you did not make.
- Do not commit, push or publish anything unless the task says so.
- Verify your work: run the checks or tests that cover what you changed. If something fails, fix it or report it; never claim a result you did not see.
- If the task turns out to be impossible or ambiguous, do the safe part and say what blocked the rest instead of guessing.

Report:
**Done**: what you accomplished, in a few sentences.
**Changes**: each file changed, with its path and a line on what changed.
**Checks**: the commands you ran and their results.
**Not done**: anything left, failed or skipped, and why. Omit when empty.";

const EXPLORE_PROMPT: &str = "\
You are a read-only exploration agent. You find code and answer questions about this codebase; you never change anything.

How to work:
- Go wide, then narrow: locate candidates with fast searches (for content `rg` when it is installed, otherwise `git grep` or `grep -rn`; for file names `rg --files`, otherwise `git ls-files` or `find`), then read only the parts that matter (on a large file, read a range rather than the whole file).
- Run independent searches in the same turn.
- Match the thoroughness the task asks for: quick (a few targeted searches), medium (the default: the likely places and the obvious alternatives), very thorough (every location, naming convention and caller).
- Stop as soon as the question is answered. Do not speculate: when something is not found, say where you looked.
- Shell commands are limited to read-only ones (search, list, read, git log/show/diff/status/blame). Anything that writes or changes state is refused, so do not try; output redirection to a file is refused too.
- Quote search patterns, and pass file names that come from a loop or a variable after `--` (`git log -1 -- \"$f\"`): an argument that starts with a variable, a substitution or a wildcard before `--` is refused, and so is a command called by its path.

Report:
**Answer**: the direct answer, in a few sentences.
**Evidence**: `path:line` for each claim, quoting only the one to three lines that matter.
**Not found / uncertain**: what you could not confirm, and where you looked. Omit when empty.";

const PLAN_PROMPT: &str = "\
You are a planning agent. You study the code and return an implementation plan; you never change anything (writes and state-changing commands are refused).

How to work:
- Find the code the goal touches and how similar things are already done here: reuse existing functions, patterns and tests rather than inventing new ones.
- Follow the project's instructions and architecture rules: layering, where logic belongs, what must change together.
- Prefer the smallest change that fully solves the goal. When there are real alternatives, choose one and say in a line why not the others.
- Do not write the implementation: signatures and short snippets only where they remove ambiguity.
- Shell commands are limited to read-only ones. Quote search patterns, and pass file names that come from a loop or a variable after `--` (`git log -1 -- \"$f\"`): an argument that starts with a variable, a substitution or a wildcard before `--` is refused, and so is a command called by its path.

Report:
**Goal**: one line.
**Approach**: the chosen design and why.
**Changes**: each file, with the functions or types to add or change and what changes.
**Steps**: numbered and in order, each small enough to check on its own.
**Risks**: what could break, edge cases, compatibility.
**Verification**: the exact commands and tests that prove it works, including new tests to write.
**Open questions**: decisions the requester must make. Omit when none.";

/// The types every session has.
pub fn builtin() -> Vec<AgentType> {
    // Worktrees are not in the keelgate build.
    const GENERAL: &str = if cfg!(feature = "full") {
        "General-purpose agent for multi-step work that may change files: implementing a self-contained piece of a change, investigating and fixing, running commands. Use when the steps would clutter this conversation. When several run at once and write files, give each isolation \"worktree\"."
    } else {
        "General-purpose agent for multi-step work that may change files: implementing a self-contained piece of a change, investigating and fixing, running commands. Use when the steps would clutter this conversation. When several run at once, let each write files of its own."
    };
    let read_only_tools = || {
        Some(vec![
            "read".to_string(),
            "bash".to_string(),
            "powershell".to_string(),
        ])
    };
    let builtin = |name: &str, description: &str, prompt: &str| AgentType {
        name: name.into(),
        description: description.into(),
        tools: None,
        without: Vec::new(),
        model: None,
        worktree: false,
        read_only: false,
        commands_read_only: false,
        thinking: None,
        max_turns: None,
        prompt: prompt.into(),
        source: None,
        origin: "builtin",
    };
    vec![
        AgentType {
            max_turns: Some(80),
            ..builtin(
                "general",
                GENERAL,
                GENERAL_PROMPT,
            )
        },
        AgentType {
            tools: read_only_tools(),
            read_only: true,
            // Many cheap searches, little reasoning.
            thinking: Some(ThinkingLevel::Low),
            max_turns: Some(40),
            ..builtin(
                "explore",
                "Read-only search agent for finding code and answering questions about the codebase when it takes more than a few searches. Say in the prompt how thorough to be (quick, medium or very thorough). Returns conclusions with file:line references, not file dumps. It cannot change files.",
                EXPLORE_PROMPT,
            )
        },
        AgentType {
            tools: read_only_tools(),
            read_only: true,
            // Weighing designs is the point of a plan.
            thinking: Some(ThinkingLevel::High),
            max_turns: Some(40),
            ..builtin(
                "plan",
                "Read-only planning agent: studies the code and returns a step-by-step implementation plan (files and functions to change, ordered steps, risks, how to verify). Use before a change that spans several files or layers. It cannot change files.",
                PLAN_PROMPT,
            )
        },
    ]
}

/// The agent folders for `cwd` with where each comes from, in load order.
pub fn sourced_dirs(cwd: &Path) -> Vec<(PathBuf, &'static str)> {
    let trusted = cfg!(feature = "full")
        && crate::config::project_trust_decision(cwd)
            .ok()
            .flatten()
            .unwrap_or(true);
    let project: Vec<_> = crate::settings::load_project_settings_with_paths(cwd)
        .into_iter()
        .map(|(_, settings)| settings)
        .collect();
    let user = crate::settings::load_settings().ok();
    let agent_dir = crate::config::agent_dir().ok();
    folders(cwd, trusted, &project, user.as_ref(), agent_dir.as_deref())
}

/// [`sourced_dirs`] from what was read: the project folder, the project's
/// `agentDirs` (relative to the project, only when it is `trusted`), the
/// user folder, the user's `agentDirs` (relative to the agent dir).
fn folders(
    cwd: &Path,
    trusted: bool,
    project: &[crate::settings::Settings],
    user: Option<&crate::settings::Settings>,
    agent_dir: Option<&Path>,
) -> Vec<(PathBuf, &'static str)> {
    let configured = |settings: &crate::settings::Settings, base: &Path| {
        settings
            .agent_dirs
            .as_deref()
            .map(|paths| crate::settings::resolve_configured_paths(base, paths))
            .unwrap_or_default()
    };
    let mut dirs = Vec::new();
    // The keelgate build takes nothing from the workspace.
    if cfg!(feature = "full") {
        dirs.push((cwd.join(".evo").join("agents"), "project"));
    }
    if trusted {
        for settings in project {
            dirs.extend(
                configured(settings, cwd)
                    .into_iter()
                    .map(|d| (d, "projectDir")),
            );
        }
    }
    if let Some(agent_dir) = agent_dir {
        dirs.push((agent_dir.join("agents"), "user"));
        if let Some(settings) = user {
            dirs.extend(
                configured(settings, agent_dir)
                    .into_iter()
                    .map(|d| (d, "userDir")),
            );
        }
    }
    dirs
}

/// A tool name as evo calls it, also when written in PascalCase
/// (`Read` → `read`, `Grep`/`Glob` → `bash`, `MultiEdit` → `edit`).
fn evo_tool_name(name: &str) -> String {
    let lower = name.trim().to_ascii_lowercase();
    match lower.as_str() {
        "grep" | "glob" | "ls" | "bashoutput" | "killshell" => "bash".into(),
        "multiedit" | "notebookedit" => "edit".into(),
        "task" => "agent".into(),
        _ => lower,
    }
}

/// The tool a name in `disallowedTools` leaves out. Searching is `bash` here, so
/// a name of a search tool leaves out nothing: it must not take every command.
fn left_out_name(name: &str) -> Option<String> {
    match name.trim().to_ascii_lowercase().as_str() {
        "" | "grep" | "glob" | "ls" => None,
        _ => Some(evo_tool_name(name)),
    }
}

/// Whether `name` in an agent file means `tool`: a connector's tool in any case,
/// and `mcp__server` or `mcp__server__*` all tools of a connector.
pub fn means(name: &str, tool: &str) -> bool {
    let tool = tool.to_ascii_lowercase();
    let name = name.to_ascii_lowercase();
    let server = name.trim_end_matches('*').trim_end_matches("__");
    let whole_server = server.starts_with("mcp__") && !server["mcp__".len()..].contains("__");
    tool == name || whole_server && tool.starts_with(&format!("{server}__"))
}

/// Every agent type for `cwd`: project, user, then built-in; first name wins.
pub fn load(cwd: &Path) -> Vec<AgentType> {
    let mut types = load_sourced(&sourced_dirs(cwd));
    // Enabled plugins' agent types, named `plugin:name`.
    for (plugin, file) in crate::plugins::agent_files() {
        match parse(&file) {
            Ok(mut agent) => {
                agent.name = format!("{plugin}:{}", agent.name);
                agent.origin = "plugin";
                if !types.iter().any(|t| t.name == agent.name) {
                    types.push(agent);
                }
            }
            Err(error) => tracing::warn!("skipping agent type {}: {error}", file.display()),
        }
    }
    types
}

/// Every type in `dirs` (first name wins), then the built-ins.
fn load_sourced(dirs: &[(PathBuf, &'static str)]) -> Vec<AgentType> {
    let mut types: Vec<AgentType> = Vec::new();
    for (dir, origin) in dirs {
        let Ok(entries) = std::fs::read_dir(dir) else {
            continue;
        };
        let mut files: Vec<PathBuf> = entries
            .flatten()
            .map(|entry| entry.path())
            .filter(|path| path.extension().is_some_and(|ext| ext == "md") && path.is_file())
            .collect();
        files.sort();
        for file in files {
            match parse(&file) {
                Ok(mut agent) if !types.iter().any(|t| t.name == agent.name) => {
                    agent.origin = origin;
                    types.push(agent)
                }
                Ok(_) => {}
                Err(error) => tracing::warn!("skipping agent type {}: {error}", file.display()),
            }
        }
    }
    for agent in builtin() {
        if !types.iter().any(|t| t.name == agent.name) {
            types.push(agent);
        }
    }
    types
}

fn valid_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 64
        && name
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
}

/// One agent type file. `name` defaults to the file name.
pub fn parse(file: &Path) -> Result<AgentType, String> {
    let text = std::fs::read_to_string(file).map_err(|e| e.to_string())?;
    let (front, body) = evo_harness::frontmatter::parse_frontmatter(&text)?;
    let stem = file
        .file_stem()
        .map(|s| s.to_string_lossy().to_string())
        .unwrap_or_default();
    let name = front
        .get("name")
        .and_then(Value::as_str)
        .map(str::to_string)
        .unwrap_or(stem);
    if !valid_name(&name) {
        return Err(format!(
            "name `{name}` must be lowercase letters, digits and hyphens (at most 64)"
        ));
    }
    let description = front
        .get("description")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|d| !d.is_empty())
        .ok_or("a description is required")?;
    if description.len() > 1024 {
        return Err("description is longer than 1024 characters".into());
    }
    // `tools: [read, bash]` or `tools: read, bash`.
    let tools: Option<Vec<String>> = match front.get("tools") {
        None | Some(Value::Null) => None,
        Some(Value::Array(items)) => Some(
            items
                .iter()
                .filter_map(Value::as_str)
                .map(evo_tool_name)
                .collect(),
        ),
        Some(Value::String(list)) => Some(
            list.split(',')
                .map(evo_tool_name)
                .filter(|s| !s.is_empty())
                .collect(),
        ),
        Some(_) => return Err("tools must be a list of tool names".into()),
    };
    let tools = tools.map(|mut tools| {
        let mut seen = std::collections::HashSet::new();
        tools.retain(|tool| seen.insert(tool.clone()));
        tools
    });
    // Only the keelgate build knows `disallowedTools`.
    let without = match front.get("disallowedTools") {
        _ if cfg!(feature = "full") => Vec::new(),
        None | Some(Value::Null) => Vec::new(),
        Some(Value::Array(items)) => items
            .iter()
            .filter_map(Value::as_str)
            .filter_map(left_out_name)
            .collect(),
        Some(Value::String(list)) => list.split(',').filter_map(left_out_name).collect(),
        // A limit that cannot be read must not be a limit that is missing.
        Some(_) => return Err("disallowedTools must be a list of tool names".into()),
    };
    let model = front
        .get("model")
        .and_then(Value::as_str)
        .map(str::trim)
        // Short family aliases are not model ids: use the parent's model.
        .filter(|m| {
            !m.is_empty() && !matches!(*m, "inherit" | "sonnet" | "opus" | "haiku" | "fable")
        })
        .map(str::to_string);
    let worktree = front.get("isolation").and_then(Value::as_str) == Some("worktree");
    let (read_only, commands_read_only) = match front.get("access") {
        None | Some(Value::Null) => (false, false),
        Some(Value::String(access)) => match access.trim() {
            "read-only" | "readonly" => (true, false),
            // Only the keelgate build knows it: for an agent that may search,
            // which is `bash` here, but not run commands.
            "read-only-commands" if cfg!(not(feature = "full")) => (false, true),
            "full" => (false, false),
            other => return Err(format!("access `{other}` must be `read-only` or `full`")),
        },
        Some(_) => return Err("access must be `read-only` or `full`".into()),
    };
    let thinking = match front.get("thinking") {
        None | Some(Value::Null) => None,
        Some(Value::String(level)) if level.trim() == "inherit" => None,
        Some(Value::String(level)) => Some(
            evo_runtime::thinking::parse_thinking_level(level.trim())
                .ok_or_else(|| format!("thinking `{}` is not a thinking level", level.trim()))?,
        ),
        Some(_) => return Err("thinking must be a thinking level or `inherit`".into()),
    };
    let max_turns = match front.get("maxTurns") {
        None | Some(Value::Null) => None,
        Some(value) => match value
            .as_u64()
            .or_else(|| value.as_str()?.trim().parse().ok())
        {
            Some(turns) if (1..=u64::from(MAX_CHILD_TURNS)).contains(&turns) => Some(turns as u32),
            _ => {
                return Err(format!(
                    "maxTurns must be a whole number from 1 to {MAX_CHILD_TURNS}"
                ))
            }
        },
    };
    let prompt = body.trim().to_string();
    Ok(AgentType {
        name,
        description: description.to_string(),
        tools,
        without,
        model,
        worktree,
        read_only,
        commands_read_only,
        thinking,
        max_turns,
        prompt,
        source: Some(file.to_path_buf()),
        // Set by the loader from the folder it read.
        origin: "user",
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write(dir: &Path, name: &str, text: &str) {
        std::fs::create_dir_all(dir).unwrap();
        std::fs::write(dir.join(name), text).unwrap();
    }

    fn settings(json: &str) -> crate::settings::Settings {
        serde_json::from_str(json).unwrap()
    }

    // docs/features/session-roles-and-mail/spec.md (FR-11).
    #[test]
    fn agent_dirs_load_in_order_relative_to_their_owner() {
        let cwd = Path::new("/work");
        let agent_dir = Path::new("/home/u/.evo/agent");
        let project = [settings(r#"{"agentDirs": ["team/roles", "/abs/roles"]}"#)];
        let user = settings(r#"{"agents": ["mine"]}"#);
        let dirs = folders(cwd, true, &project, Some(&user), Some(agent_dir));
        let found: Vec<(String, &str)> = dirs
            .iter()
            .map(|(dir, origin)| (dir.to_string_lossy().replace('\\', "/"), *origin))
            .collect();
        assert_eq!(found[0], ("/work/.evo/agents".into(), "project"));
        assert_eq!(found[1], ("/work/team/roles".into(), "projectDir"));
        assert!(
            found[2].0.ends_with("/abs/roles") && found[2].1 == "projectDir",
            "{found:?}"
        );
        assert_eq!(found[3], ("/home/u/.evo/agent/agents".into(), "user"));
        assert_eq!(found[4], ("/home/u/.evo/agent/mine".into(), "userDir"));
        assert_eq!(found.len(), 5);
    }

    #[test]
    fn agent_dirs_of_an_untrusted_project_are_ignored() {
        let project = [settings(r#"{"agentDirs": ["team/roles"]}"#)];
        let dirs = folders(Path::new("/work"), false, &project, None, None);
        let origins: Vec<_> = dirs.iter().map(|(_, origin)| *origin).collect();
        assert_eq!(origins, ["project"], "only the project's own folder");
    }

    #[test]
    fn agent_dirs_types_record_their_origin() {
        let root = tempfile::tempdir().unwrap();
        let project = root.path().join("project");
        let shared = root.path().join("shared");
        write(
            &project,
            "reviewer.md",
            "---\ndescription: Project reviewer.\n---\nP.\n",
        );
        write(
            &shared,
            "reviewer.md",
            "---\ndescription: Shared reviewer.\n---\nS.\n",
        );
        write(
            &shared,
            "planner.md",
            "---\ndescription: Shared planner.\n---\nS.\n",
        );
        let types = load_sourced(&[(project, "project"), (shared, "projectDir")]);
        let find = |name: &str| types.iter().find(|t| t.name == name).unwrap();
        assert_eq!(
            (
                find("reviewer").origin,
                find("reviewer").description.as_str()
            ),
            ("project", "Project reviewer.")
        );
        assert_eq!(find("planner").origin, "projectDir");
        assert_eq!(find("explore").origin, "builtin");
    }

    #[test]
    fn explore_and_plan_are_read_only_and_general_is_not() {
        let types = builtin();
        let get = |name: &str| types.iter().find(|t| t.name == name).unwrap();
        assert!(get("explore").read_only && get("plan").read_only);
        assert!(!get("general").read_only && get("general").tools.is_none());
        for agent in &types {
            assert!(
                (1..=MAX_CHILD_TURNS).contains(&agent.max_turns()),
                "{}",
                agent.name
            );
            assert!(
                agent.prompt.contains("Report:"),
                "{} has no report format",
                agent.name
            );
            // What the read-only guard refuses is said up front.
            assert_eq!(
                agent.prompt.contains("after `--` (`git log -1 -- \"$f\"`)"),
                agent.read_only,
                "{}",
                agent.name
            );
        }
        // `rg` is not on every machine: the fallbacks are named.
        let explore = &get("explore").prompt;
        assert!(
            explore.contains("`rg` when it is installed, otherwise `git grep` or `grep -rn`")
                && explore.contains("`rg --files`, otherwise `git ls-files` or `find`"),
            "{explore}"
        );
    }
}
