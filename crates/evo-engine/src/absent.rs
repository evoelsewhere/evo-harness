//! What the keelgate build leaves out (ADR 0033,
//! docs/features/keelgate-build): the parts of the engine that other modules
//! call, with the same names and nothing behind them. So the callers stay as
//! they are, and none of the code, prompts or files of these parts is in the
//! binary.
//!
//! Compiled only without the feature `full`.

/// Office documents, the bundled skills and their environment.
pub(crate) mod office {
    pub fn shell_env_provider() -> evo_tools::ShellEnvProvider {
        std::sync::Arc::new(Default::default)
    }

    pub fn bundled_skill_dirs() -> Vec<std::path::PathBuf> {
        Vec::new()
    }

    /// The chat of a memory: there are none.
    pub fn chat_id() -> Option<&'static str> {
        None
    }
}

/// Installed plugins: none.
pub(crate) mod plugins {
    use std::path::{Path, PathBuf};
    use std::sync::Arc;

    use evo_harness::types::Skill;

    pub fn reload() {}

    pub fn apply_bin_path() {}

    pub async fn skills(_env: &Arc<dyn evo_tools::ExecutionEnv>) -> Vec<Skill> {
        Vec::new()
    }

    pub fn commands() -> Vec<Skill> {
        Vec::new()
    }

    pub fn agent_files() -> Vec<(String, PathBuf)> {
        Vec::new()
    }

    pub fn plugin_of(_path: &Path) -> Option<String> {
        None
    }
}

/// Hooks: none run, whoever configures them.
pub(crate) mod hooks {
    use std::path::{Path, PathBuf};
    use std::sync::OnceLock;

    use serde_json::Value;
    use tokio_util::sync::CancellationToken;

    static CWD: OnceLock<PathBuf> = OnceLock::new();

    pub fn cwd() -> Option<PathBuf> {
        CWD.get().cloned()
    }

    pub fn trusted() -> bool {
        false
    }

    pub fn init(cwd: &Path, _trusted: bool) {
        let _ = CWD.set(cwd.to_path_buf());
    }

    pub fn reload() {}

    pub fn set_session_id(_id: &str) {}

    pub fn session_start(_source: &str) {}

    pub async fn prompt_submit(_text: &str) -> Result<Vec<String>, String> {
        Ok(Vec::new())
    }

    pub fn context_block(_context: &[String]) -> Option<String> {
        None
    }

    pub fn stop(_outcome: &str) {}

    pub fn subagent_stop(_snapshot: &Value, _report: &str) {}

    pub async fn session_end(_reason: &str) {}

    /// Nobody is ever asked, so what would be asked is refused.
    pub(crate) async fn confirm(
        _ui_dialog: &evo_extensions::UiDialogMailbox,
        _call: &str,
        _tool: &str,
        _reason: &str,
        _signal: &CancellationToken,
    ) -> bool {
        false
    }

    pub fn before_tool_call(
        previous: Option<evo_agent::BeforeToolCall>,
        _ui_dialog: evo_extensions::UiDialogMailbox,
    ) -> Option<evo_agent::BeforeToolCall> {
        previous
    }

    pub fn after_tool_call() -> Option<evo_agent::AfterToolCall> {
        None
    }
}

/// Memories, and the skills learned from them.
pub(crate) mod memory {
    pub fn prompt_block(_cwd: &std::path::Path) -> Option<String> {
        None
    }
}

pub(crate) mod learning {
    pub mod skills {
        use std::path::{Path, PathBuf};

        pub fn learned_dir() -> Option<PathBuf> {
            None
        }

        pub fn is_learned(_file: &Path) -> bool {
            false
        }

        pub fn switched_off(_file: &Path) -> bool {
            false
        }
    }
}

/// Code mode: always off.
pub(crate) mod code_mode {
    use evo_harness::agent_harness::AgentHarness;
    use evo_harness::types::HarnessTool;
    use serde_json::Value;

    #[derive(Clone, Copy)]
    pub struct Style;

    impl Style {
        pub fn as_str(self) -> &'static str {
            "on"
        }
    }

    pub fn enabled() -> bool {
        false
    }

    pub fn style() -> Style {
        Style
    }

    pub fn inline_budget() -> usize {
        0
    }

    pub fn declared(_name: &str) -> bool {
        true
    }

    pub fn set_host(_cell: crate::tools::agent::HarnessCell) {}

    pub fn shape(tools: Vec<HarnessTool>, active: Vec<String>) -> (Vec<HarnessTool>, Vec<String>) {
        (tools, active)
    }

    pub fn split_external(tools: &Value) -> (Value, (), ()) {
        (tools.clone(), (), ())
    }

    pub fn set_external(_exposure: (), _namespaces: ()) {}

    pub async fn tell_connectors(_harness: &AgentHarness) {}
}

/// Turn checkpoints. They run `git` in the workspace from this process, past
/// `EVO_SHELL_PATH`, where the repository's own settings could name a program.
pub(crate) mod checkpoints {
    use std::sync::Arc;

    use evo_harness::agent_harness::AgentHarness;
    use serde_json::Value;

    /// There is never one.
    pub enum Checkpoints {}

    #[derive(Default)]
    pub struct Gate;

    pub enum Turn {}

    pub fn global() -> &'static Arc<Gate> {
        static GATE: std::sync::OnceLock<Arc<Gate>> = std::sync::OnceLock::new();
        GATE.get_or_init(Default::default)
    }

    pub fn before_tool_call(
        previous: Option<evo_agent::BeforeToolCall>,
        _gate: Arc<Gate>,
    ) -> Option<evo_agent::BeforeToolCall> {
        previous
    }

    impl Checkpoints {
        pub async fn recover(&self, _harness: &AgentHarness) {
            match *self {}
        }

        pub fn begin(self: &Arc<Self>, _harness: &AgentHarness) -> Option<Turn> {
            match **self {}
        }

        pub async fn finish(
            &self,
            _turn: Turn,
            _harness: &AgentHarness,
            _run_id: Option<&str>,
            _since: (Option<String>, u64),
        ) -> Option<Value> {
            match *self {}
        }
    }
}

/// Provider sign-ins (OAuth). Keys come from `models.json`.
pub(crate) mod provider_login {
    use std::collections::BTreeMap;
    use std::sync::Arc;

    use evo_runtime::credentials::{OAuthRefresher, RefreshedOAuth};

    /// There is never one.
    pub struct BuiltinOAuthRefresher(std::convert::Infallible);

    impl BuiltinOAuthRefresher {
        pub fn new(_fallback: Option<Arc<dyn OAuthRefresher>>) -> Option<Self> {
            None
        }
    }

    impl OAuthRefresher for BuiltinOAuthRefresher {
        fn supports(&self, _provider: &str) -> bool {
            match self.0 {}
        }

        fn refresh(&self, _provider: &str) -> Result<RefreshedOAuth, String> {
            match self.0 {}
        }
    }

    pub fn snapshot() -> BTreeMap<String, ()> {
        BTreeMap::new()
    }

    pub(crate) async fn fresh_codex_token() -> Result<String, String> {
        Err("this build has no sign-ins".into())
    }

    pub(crate) async fn copilot_account_api(_token: &str) -> Option<String> {
        None
    }
}

pub(crate) mod provider_usage {
    pub fn supported(_provider: &str) -> bool {
        false
    }
}

/// models.dev: neither the bundled copy nor its updates. A model is what
/// `models.json` says about it.
pub(crate) mod models_dev {
    use std::sync::Arc;

    use evo_runtime::models_dev::ModelsDev;

    pub fn current() -> Arc<ModelsDev> {
        Arc::new(ModelsDev::default())
    }

    pub fn status() {}
}

/// Channels of Evo Mates.
pub(crate) mod channel {
    pub mod coordinator {
        use std::sync::Arc;

        use evo_harness::agent_harness::AgentHarness;
        use serde_json::Value;
        use tokio_util::sync::CancellationToken;

        pub const SEGMENT_BREAK: &str = "\n\n";
        pub const NOT_A_STEER: &str = "no channel";

        /// There is never one.
        pub enum Coordinator {}

        pub fn active() -> Option<Arc<Coordinator>> {
            None
        }

        impl Coordinator {
            pub async fn on_mail(
                &self,
                _harness: &AgentHarness,
                _envelope: &crate::mesh::Envelope,
            ) -> Option<Value> {
                match *self {}
            }

            pub async fn turn(
                &self,
                _harness: &AgentHarness,
                _text: String,
                _cancel: CancellationToken,
            ) -> Result<Value, String> {
                match *self {}
            }

            pub async fn steer(
                self: &Arc<Self>,
                _harness: &AgentHarness,
                _text: String,
            ) -> Result<Value, String> {
                match **self {}
            }
        }

        pub fn prompt_text(_content: &crate::rpc::prompt_content::ParsedPrompt) -> String {
            String::new()
        }
    }
}

pub(crate) mod mates {
    pub mod brief {
        use std::path::{Path, PathBuf};

        pub struct Entry {
            pub at: i64,
            pub session: String,
            pub place: String,
            pub text: String,
        }

        pub fn log_path(memory_dir: &Path) -> PathBuf {
            memory_dir.to_path_buf()
        }

        pub fn place_of(_prompt: &str) -> String {
            String::new()
        }

        pub fn summary(_reply: &str) -> Option<String> {
            None
        }

        pub fn record(_path: &Path, _entry: &Entry) -> std::io::Result<()> {
            Ok(())
        }

        pub fn read(_path: &Path) -> Vec<Entry> {
            Vec::new()
        }

        pub fn brief(_entries: &[Entry], _session: &str, _now: i64) -> Option<String> {
            None
        }
    }
}
