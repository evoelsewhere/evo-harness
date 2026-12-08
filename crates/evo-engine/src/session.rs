//! Harness construction + session-storage wiring. Mirrors the Rust-side
//! equivalent of the TS `packages/coding-agent/src/core/sdk.ts`
//! (`createAgentSession`) — build the env, tools, durable session storage, and
//! `AgentHarnessOptions`, then `AgentHarness::create`.
//!
//! v1 scope cuts vs the TS SDK (tracked in `docs/m6-cli-open-questions.md`):
//! - **Skill / prompt-template / context-file discovery IS wired**
//!   (`--no-skills`/`-ns`, `--no-prompt-templates`/`-np`, `--no-context-files`/
//!   `-nc` each suppress one channel; project `.evo/<sub>` + legacy
//!   `.evo/<sub>` + global
//!   `agent_dir()<sub>` discovery with project-wins dedupe via
//!   [`crate::resource_dirs`]; SYSTEM.md/APPEND_SYSTEM.md project-wins
//!   precedence). **Extension `resources_discover` (B5b) feeds the SAME loaders:
//!   a plugin's discovered skill/prompt paths merge with the static dirs and
//!   re-run through `load_skills`/`load_prompt_templates` (individual `.md` files
//!   load too — `load_skills` accepts both dirs and files). Package themes are
//!   parsed by the TUI when selected via settings or `--theme`.**
//!   Project resources load by default without a prompt. `--no-approve` or a
//!   stored negative `trust.json` decision disables them explicitly.
//! - **No `ModelRuntime`/multi-provider registry.** The resolver supports the
//!   built-in Anthropic/OpenAI-compatible providers and `models.json`, but
//!   runtime catalog mutation remains outside this layer.
//! - **Built-in tools**: `read`, `bash`, `edit`, `write`, and the read-only
//!   `docs` lookup tool. The former evo-only `grep`, `find`, `ls`, and
//!   `powershell` tools remain library modules but are not registered by the
//!   CLI.
//! - **Session restore (`-c`/`-r`/`--session`)** is *partially* supported: a
//!   fresh session is always created. The harness's `create` rejects sessions
//!   that already have records unless `allow_existing_session` is enabled.
//!   The interactive `-c`/`-r`/`--session` paths enable that mode and replay
//!   the existing branch before appending new messages. See [`SessionSelection`].

use std::collections::{BTreeMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex, OnceLock};

use evo_ai::Provider;
use evo_harness::agent_harness::AgentHarness;
use evo_harness::context_files::{format_project_context, load_project_context_files};
use evo_harness::session::memory::{InMemorySessionStorage, SystemClock};
use evo_harness::session::session::DefaultIdGenerator;
use evo_harness::session::types::SessionMetadata;
use evo_harness::session::Session;
use evo_harness::system_prompt::compose_system_prompt;
use evo_harness::types::{
    AgentHarnessOptions, AgentHarnessResources, AgentHarnessStreamOptions, DrivingMode,
    HarnessTool, HarnessToolExecution,
};
use evo_tools::{ExecutionToolContext, MutationQueueRegistry, OsExecutionEnv};

use crate::args::Args;
use crate::provider::ResolvedModel;
use crate::resource_dirs::{
    discover_append_system_prompt_file, discover_system_prompt_file, extension_dirs,
    global_extension_dirs, global_prompt_template_dirs, global_skill_dirs,
    load_prompt_templates_with_precedence, load_skills_with_precedence, project_extension_dirs,
    project_prompt_template_dirs, project_skill_dirs, prompt_template_dirs, skill_dirs,
};
use crate::startup_diagnostics::{Phase, StartupSpan};
use evo_extensions::{
    emit_resources_discover, ExtensionEmitter, ExtensionSession, NullDiagnostics,
    PluginDiagnostics, PluginToolAdapter, TeeEmitter, ToolPromptMetadata,
};

/// How the user asked to select a session. v1 honors `NoSession` (ephemeral
/// `InMemorySessionStorage`), `New` (a fresh JSONL file), and — new this pass —
/// `Latest` / `ById`, which **restore** an existing JSONL session on launch
/// (`--continue`/`-c`, `--resume`/`-r`, `--session <id|path>`). The restored
/// transcript renders into the TUI on startup and the run continues appending
/// to the same file.
#[derive(Debug, Clone)]
pub enum SessionSelection {
    /// `--no-session`: ephemeral, in-memory, nothing persisted.
    Ephemeral,
    /// Fresh durable JSONL session under `--session-dir` (or the default dir).
    New { dir: PathBuf, name: Option<String> },
    /// `-c` / `-r`: restore the most recent session in the default dir.
    Latest { dir: PathBuf },
    /// `--session <id|path>`: restore the session whose id matches, or whose
    /// file name contains the id.
    ById { id: String, dir: PathBuf },
    /// `--session-id <id>`: use the EXACT session id, creating it if missing.
    ByExactId { id: String, dir: PathBuf },
    /// `--fork <path|id>`: fork the given session into a new one and start in
    /// the fork.
    Fork { source: String, dir: PathBuf },
    /// `--session-db <file> [--session-id <id>]`: the session lives in a
    /// SQLite file through evo-harness's `SqliteSessionRepo` — the chat's own
    /// transcript file when the desktop starts the engine
    /// (`<agent dir>/transcripts/<chat id>.db`), or the app database `evo.db`
    /// as older desktops passed it. Opened when `id` exists, else created
    /// with that id. `dir` is still the configured session directory for the
    /// features that write files next to sessions.
    Database {
        db: PathBuf,
        id: String,
        dir: PathBuf,
    },
}

/// Decide the session selection from parsed args + the resolved cwd.
pub fn select_session(args: &Args, cwd: &Path) -> SessionSelection {
    select_session_in_dir(args, configured_session_dir(args, cwd))
}

/// Resolve the root once at startup; runtime actions retain this selection.
pub(crate) fn configured_session_dir(args: &Args, cwd: &Path) -> PathBuf {
    let dir = args
        .session_dir
        .clone()
        .or_else(|| {
            crate::settings::load_settings()
                .ok()
                .and_then(|settings| settings.session_dir)
        })
        .unwrap_or_else(|| default_session_dir(cwd));
    // Relative roots belong to the launch project, even if an extension later
    // changes the process working directory.
    if dir.is_relative() && !dir.has_root() {
        cwd.join(dir)
    } else {
        dir
    }
}

pub(crate) fn select_session_in_dir(args: &Args, dir: PathBuf) -> SessionSelection {
    if args.no_session {
        return SessionSelection::Ephemeral;
    }
    if let Some(db) = &args.session_db {
        return SessionSelection::Database {
            db: db.clone(),
            id: args.session_id.clone().unwrap_or_else(|| {
                evo_harness::session::types::IdGenerator::next(&DefaultIdGenerator::new())
            }),
            dir,
        };
    }
    // `--session-dir` wins; then the saved `sessionDir` (upstream's key, same
    // format as the flag); then the built-in default. Keep this directory on
    // restore selections too, not only on fresh sessions.
    if args.continue_session || args.resume {
        return SessionSelection::Latest { dir };
    }
    if let Some(s) = &args.fork {
        return SessionSelection::Fork {
            source: s.clone(),
            dir,
        };
    }
    if let Some(s) = &args.session_id {
        return SessionSelection::ByExactId { id: s.clone(), dir };
    }
    if let Some(s) = &args.session {
        return SessionSelection::ById { id: s.clone(), dir };
    }
    SessionSelection::New {
        dir,
        name: args.name.clone(),
    }
}

/// The default session directory: `EVO_CODING_AGENT_SESSION_DIR` when set,
/// else `sessions/` in the user's agent directory (`~/.evo/agent/sessions`;
/// the JSONL store files each project under its own `--<cwd>--` folder there).
/// Transcripts are user data: they never go into the project folder, so a
/// workspace (often a Git repository) stays clean. Only when no agent
/// directory can be resolved (no home folder) does it fall back to
/// `<cwd>/.evo/sessions`.
pub fn default_session_dir(cwd: &Path) -> PathBuf {
    if let Some(dir) = std::env::var_os("EVO_CODING_AGENT_SESSION_DIR") {
        return PathBuf::from(dir);
    }
    crate::config::agent_dir()
        .map(|agent| agent.join("sessions"))
        .unwrap_or_else(|_| cwd.join(".evo").join("sessions"))
}

mod build;
mod extensions;
#[cfg(test)]
mod goal_outbox_smoke_tests;
#[cfg(test)]
mod memory_flags_tests;
mod reload;
#[cfg(test)]
mod runtime_session_tests;
mod storage;
mod system_prompt;

pub use build::*;
pub use extensions::*;
pub use reload::*;
pub use storage::*;
pub use system_prompt::*;
#[cfg(test)]
mod transcript_file_tests;

#[cfg(test)]
mod storage_tests;
#[cfg(test)]
mod system_prompt_tests;
#[cfg(test)]
mod tests;
