use super::*;
use evo_ai::types::Schema;
use evo_harness::types::AgentHarnessOptions;
use serde_json::json;

struct Plain(Tool);

#[async_trait]
impl AgentTool for Plain {
    fn schema(&self) -> &Tool {
        &self.0
    }
    fn label(&self) -> &str {
        "plain"
    }
    async fn execute(
        &self,
        _: &str,
        _: Value,
        _: CancellationToken,
        _: Arc<dyn Fn(ToolResultPartial) + Send + Sync>,
    ) -> Result<AgentToolResult, AgentError> {
        Ok(AgentToolResult::text("ran"))
    }
}

fn plain(name: &str) -> HarnessTool {
    HarnessTool::new(Arc::new(Plain(Tool {
        name: name.into(),
        description: format!("The {name} tool."),
        parameters: Schema::new(json!({ "type": "object" })),
        constrained_sampling: None,
    })))
}

fn names(tools: &[HarnessTool]) -> Vec<String> {
    tools.iter().map(|t| t.tool.schema().name.clone()).collect()
}

fn find<'a>(tools: &'a [HarnessTool], name: &str) -> &'a HarnessTool {
    tools
        .iter()
        .find(|t| t.tool.schema().name == name)
        .unwrap_or_else(|| panic!("{name} missing"))
}

fn read_tool() -> HarnessTool {
    let env = std::sync::Arc::new(evo_tools::OsExecutionEnv::with_cwd(".".into()));
    let ctx = evo_tools::ExecutionToolContext::new(env.clone(), Some(env));
    HarnessTool::new(evo_tools::create_read_tool(&ctx, None))
}

// FR-1: off unless asked for on the command line.
#[test]
fn the_argument_turns_it_on() {
    assert!(!crate::args::parse_args(&[]).code_mode);
    assert!(crate::args::parse_args(&["--code-mode".to_string()]).code_mode);
}

// FR-2, FR-3, FR-24: on adds `run_code` and the line on what a call from
// code resolves to; off restores the tools as they were.
#[tokio::test]
async fn switching_adds_and_removes_the_code_tool() {
    let _lock = TEST_LOCK.lock().await;
    reset();
    let harness = AgentHarness::create(AgentHarnessOptions {
        tools: vec![read_tool()],
        active_tool_names: vec!["read".into()],
        ..Default::default()
    })
    .await
    .unwrap();
    let original = harness.get_tools().await.unwrap()[0]
        .tool
        .schema()
        .description
        .clone();
    set(true);
    apply(&harness).await.unwrap();
    let tools = harness.get_tools().await.unwrap();
    let with_code = ["read", "run_code", "model_list", "model_generate_images"];
    assert_eq!(names(&tools), with_code);
    assert_eq!(
        harness.lane("main").get_active_tools().await.unwrap(),
        with_code
    );
    let read = find(&tools, "read").tool.schema().description.clone();
    assert!(read.starts_with(original.trim_end()));
    assert!(read.ends_with("Codemode: `tools.read(args)` resolves to a string, or `{ type: \"image\", data, mimeType, note }` for an image."), "{read}");
    // Applying again changes nothing: the note is not added twice.
    apply(&harness).await.unwrap();
    let again = harness.get_tools().await.unwrap();
    assert_eq!(find(&again, "read").tool.schema().description, read);

    set(false);
    apply(&harness).await.unwrap();
    let tools = harness.get_tools().await.unwrap();
    assert_eq!(names(&tools), ["read"]);
    assert_eq!(tools[0].tool.schema().description, original);
    assert_eq!(
        harness.lane("main").get_active_tools().await.unwrap(),
        ["read"]
    );
    reset();
}

fn connector_set() -> (Vec<HarnessTool>, Vec<String>) {
    let tools: Vec<HarnessTool> = [
        "read",
        "ask_user",
        "mcp__gh__issue",
        "mcp__gh__find",
        "mcp__gh__drop",
        "mcp__gh__pick",
    ]
    .into_iter()
    .map(plain)
    .collect();
    let active = names(&tools);
    set_external(
        vec![
            ("mcp__gh__issue".into(), Exposure::Code),
            ("mcp__gh__find".into(), Exposure::OnSearch),
            ("mcp__gh__drop".into(), Exposure::Hidden),
            ("mcp__gh__pick".into(), Exposure::Direct),
        ],
        vec![Namespace {
            name: "mcp__gh".into(),
            description: Some("GitHub".into()),
            instructions: None,
        }],
    );
    (tools, active)
}

// FR-23, FR-33: Code tools stay callable but undeclared; On-search tools are
// declared once loaded; Hidden tools are gone. Connectors at Code leave the
// description alone.
#[tokio::test]
async fn exposure_decides_what_the_model_is_told() {
    let _lock = TEST_LOCK.lock().await;
    reset();
    set(true);
    let (tools, active) = connector_set();
    let (shaped, active) = shape(tools, active);
    assert_eq!(
        names(&shaped),
        [
            "read",
            "ask_user",
            "mcp__gh__issue",
            "mcp__gh__find",
            "mcp__gh__pick",
            "run_code",
            "tool_search",
            "model_list",
            "model_generate_images"
        ]
    );
    assert!(!active.contains(&"mcp__gh__drop".to_string()));
    let told = |name: &str| find(&shaped, name).tool.declared();
    assert!(told("read") && told("ask_user") && told("mcp__gh__pick") && told("run_code"));
    assert!(!told("mcp__gh__issue"));
    assert!(!told("mcp__gh__find"));
    load(&["mcp__gh__find".to_string()]);
    assert!(told("mcp__gh__find"));
    let code = find(&shaped, NAME).tool.schema().description.clone();
    assert!(!code.contains("Nested tools:"), "{code}");
    assert!(!find(&shaped, "ask_user")
        .tool
        .schema()
        .description
        .contains("Codemode:"));
    assert!(find(&shaped, "mcp__gh__pick")
        .tool
        .schema()
        .description
        .contains("Codemode: `tools.mcp__gh__pick(args)` resolves to `{ content, structuredContent?, isError }`."));

    // A direct call to a code-only tool fails before it runs.
    let error = find(&shaped, "mcp__gh__issue")
        .tool
        .prepare_arguments(json!({}))
        .unwrap_err();
    assert_eq!(
        error.to_string(),
        "tool error: mcp__gh__issue can only be called from run_code"
    );
    assert!(find(&shaped, "read")
        .tool
        .prepare_arguments(json!({}))
        .is_ok());
    reset();
}

// FR-33: `tool_search` comes with On-search tools; the connectors reached
// through code are named in a notice, not in the tools.
#[tokio::test]
async fn on_search_tools_bring_tool_search_and_connectors_are_named() {
    let _lock = TEST_LOCK.lock().await;
    reset();
    set(true);
    let (tools, active) = connector_set();
    let (shaped, active) = shape(tools, active);
    assert!(names(&shaped).contains(&TOOL_SEARCH.to_string()));
    assert!(active.contains(&TOOL_SEARCH.to_string()));
    assert!(find(&shaped, TOOL_SEARCH).tool.declared());
    let notice = connectors_notice(&active).unwrap();
    assert!(
        notice.contains("- mcp__gh (from code, on search): GitHub"),
        "{notice}"
    );
    assert!(notice.starts_with("<mcp_servers>\n"));
    // Reshaping keeps one tool_search.
    let (again, _) = shape(shaped, active.clone());
    assert_eq!(
        names(&again).iter().filter(|n| *n == TOOL_SEARCH).count(),
        1
    );
    // Without On-search tools there is no tool_search.
    set_external(vec![("mcp__gh__issue".into(), Exposure::Code)], Vec::new());
    let (none, active) = shape(again, active);
    assert!(!names(&none).contains(&TOOL_SEARCH.to_string()));
    assert!(!active.contains(&TOOL_SEARCH.to_string()));
    set(false);
    assert!(connectors_notice(&active).is_none());
    reset();
}

// FR-24: `only` hides what a program can call and lists it in run_code;
// tools a program cannot call stay direct.
#[tokio::test]
async fn the_only_style_moves_tools_into_run_code() {
    let _lock = TEST_LOCK.lock().await;
    reset();
    set(true);
    set_style(Style::Only);
    let (tools, active) = connector_set();
    let (shaped, _) = shape(tools, active);
    let told = |name: &str| find(&shaped, name).tool.declared();
    assert!(!told("read") && !told("mcp__gh__pick") && !told("mcp__gh__issue"));
    assert!(told("ask_user") && told(NAME));
    let code = find(&shaped, NAME).tool.schema().description.clone();
    assert!(code.contains("Nested tools:\n\n### `read`"), "{code}");
    assert!(
        code.contains("## mcp__gh\nGitHub\n\n### `mcp__gh__pick`"),
        "{code}"
    );
    assert!(!code.contains("mcp__gh__issue"));
    assert!(!find(&shaped, "read")
        .tool
        .schema()
        .description
        .contains("Codemode:"));

    // Off: everything as it was.
    set(false);
    let (plain_again, active) = shape(shaped, names(&connector_set().0));
    assert!(!names(&plain_again).contains(&NAME.to_string()));
    assert!(!active.contains(&NAME.to_string()));
    assert!(plain_again.iter().all(|t| t.tool.declared()));
    assert!(plain_again.iter().all(|t| t.tool.view_of().is_none()));
    reset();
}
