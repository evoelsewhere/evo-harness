//! `evo-engine` — the headless evo application engine.
//!
//! Everything a front end needs to run an agent session without a terminal:
//! argument/option model ([`args`]), provider and model resolution
//! ([`provider`], [`config`]), credentials and OAuth
//! ([`auth`], [`credentials`]), settings ([`settings`]), project resources and
//! extension packages ([`resource_dirs`], [`resource_selection`],
//! [`resource_management`], [`packages`], [`install`]), harness construction and
//! session lifecycle ([`session`]), extension host actions
//! ([`extensions_actions`]), and the headless run modes including the
//! JSONL/RPC server ([`modes`], [`rpc`]).
//!
//! Front ends (the desktop app, and the transitional terminal UI in
//! `evo-cli`) talk to the engine over the wire contract in `evo-protocol`, and
//! supply their own built-in command list through [`builtin_commands`].
//!
//! Without the feature `full` this is the engine keelgate runs
//! (`keelgate`, `absent`; ADR 0033).
//!
//! Resources load from `.evo/` and `~/.evo/agent/`; extensions are Rust
//! `cdylib` plugins.

// The keelgate build has code that only the full one reaches; the linker
// leaves it out.
#![cfg_attr(not(feature = "full"), allow(dead_code, unused_imports))]

/// The on-device application database (see the `evo-store` crate).
pub use evo_store as app_db;
#[cfg(not(feature = "full"))]
mod absent;
#[cfg(not(feature = "full"))]
pub(crate) use absent::{
    channel, checkpoints, learning, mates, memory, models_dev, office, plugins, provider_login,
    provider_usage,
};
pub(crate) mod agents;
pub(crate) mod approval;
pub mod args;
pub(crate) mod auth;
pub(crate) mod builtin_commands;
#[cfg(feature = "full")]
pub mod channel;
#[cfg(feature = "full")]
pub(crate) mod checkpoints;
pub(crate) mod child_agents;
pub(crate) mod code_mode;
#[cfg(feature = "full")]
pub(crate) mod commit_message;
pub(crate) mod config;
pub(crate) mod context_breakdown;
pub(crate) mod credentials;
pub(crate) mod customize;
pub(crate) mod extensions_actions;
#[cfg(feature = "full")]
pub(crate) mod fs_watch;
pub(crate) mod hooks;
pub mod host;
pub(crate) mod instructions;
#[cfg(not(feature = "full"))]
pub mod keelgate;
#[cfg(feature = "full")]
pub mod learning;
#[cfg(feature = "full")]
pub(crate) mod mates;
#[cfg(feature = "full")]
pub mod memory;
#[cfg(feature = "full")]
pub mod memory_index;
pub(crate) mod mesh;
#[cfg(feature = "full")]
pub(crate) mod models_dev;
pub(crate) mod modes;
#[cfg(not(feature = "full"))]
pub(crate) mod nested_calls;
#[cfg(feature = "full")]
pub(crate) mod office;
pub(crate) mod own_endpoints;
pub(crate) mod packages;
#[cfg(feature = "full")]
pub(crate) mod plugin_ai;
#[cfg(feature = "full")]
pub(crate) mod plugins;
pub(crate) mod prompt_cache;
pub mod provider;
#[cfg(feature = "full")]
pub(crate) mod provider_login;
pub(crate) mod provider_settings;
#[cfg(feature = "full")]
pub(crate) mod provider_usage;
pub(crate) mod read_only;
#[cfg(not(feature = "full"))]
pub(crate) mod repository;
pub(crate) mod resource_commands;
pub(crate) mod resource_dirs;
pub(crate) mod resource_management;
pub(crate) mod resource_selection;
pub(crate) mod rpc;
pub(crate) mod saved_session_read;
pub(crate) mod self_kill;
pub(crate) mod session;
pub(crate) mod session_cwd;
pub mod session_roles;
pub(crate) mod settings;
pub(crate) mod side_questions;
pub(crate) mod skill_runtime;
pub(crate) mod startup_diagnostics;
pub(crate) mod timings;
pub mod tools;
pub(crate) mod ui_blocks;
pub(crate) mod usage_log;
pub(crate) mod worktrees;

/// The wire contract, re-exported under the module name the engine has always
/// used for it.
pub mod remote {
    pub use evo_protocol::{mesh, protocol};
}

/// Engine version. Aliases [`evo_plugin_sdk::HOST_VERSION`] so the version a
/// front end reports and the version handed to plugins can never disagree.
pub const VERSION: &str = evo_plugin_sdk::HOST_VERSION;

/// The application name. Aliases [`evo_plugin_sdk::HOST_NAME`] — the plugin
/// contract owns the identity, so extensions can label their output without
/// hardcoding a brand.
pub const APP_NAME: &str = evo_plugin_sdk::HOST_NAME;

/// For the `main` of a program that starts the engine, before it does anything
/// else: the exit code when this process is the interpreter of a `run_code`
/// program (`tools/code/process.rs`).
pub fn run_as_interpreter() -> Option<i32> {
    tools::code::process::offer()
}
