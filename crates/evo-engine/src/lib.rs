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
//! Resources load from `.evo/` and `~/.evo/agent/`; extensions are Rust
//! `cdylib` plugins.

/// The on-device application database (see the `evo-store` crate).
pub use evo_store as app_db;
pub(crate) mod agents;
pub(crate) mod approval;
pub mod args;
pub(crate) mod auth;
pub(crate) mod builtin_commands;
pub mod channel;
pub(crate) mod checkpoints;
pub(crate) mod child_agents;
pub(crate) mod code_mode;
pub(crate) mod commit_message;
pub(crate) mod config;
pub(crate) mod context_breakdown;
pub(crate) mod credentials;
pub(crate) mod customize;
pub(crate) mod extensions_actions;
pub(crate) mod fs_watch;
pub(crate) mod hooks;
pub mod host;
pub(crate) mod instructions;
pub mod learning;
pub(crate) mod mates;
pub mod memory;
pub mod memory_index;
pub(crate) mod mesh;
pub(crate) mod models_dev;
pub(crate) mod modes;
pub(crate) mod office;
pub(crate) mod packages;
pub(crate) mod plugin_ai;
pub(crate) mod plugins;
pub(crate) mod prompt_cache;
pub mod provider;
pub(crate) mod provider_login;
pub(crate) mod provider_settings;
pub(crate) mod provider_usage;
pub(crate) mod read_only;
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
