//! The default system prompt and its parts: built-in tool snippets and guidelines, plugin tool prompts, appended prompt files.

use super::*;

/// The coding tools registered by the CLI by default.
pub const BUILTIN_TOOL_NAMES: &[&str] = crate::tools::info::DEFAULT_PROMPT_TOOLS;

/// The default coding system prompt for the CLI's built-in tools.
///
/// This retains the two-argument API for library callers. Session startup and
/// reload use [`default_system_prompt_with_tool_prompts`] with the actual active
/// tools and their winning extension metadata.
/// Appended texts joined the way the system prompt has always joined them.
pub(super) fn joined_texts(append: &[(String, String)]) -> Option<String> {
    if append.is_empty() {
        None
    } else {
        Some(
            append
                .iter()
                .map(|(_, text)| text.as_str())
                .collect::<Vec<_>>()
                .join("\n\n"),
        )
    }
}

/// The system prompt's named parts in the order they compose
/// (docs/features/prompt-cache/spec.md, FR-3; plan 3.2): the base rules, each
/// appended text by its key and each project instruction file by its path.
pub(crate) fn prompt_parts(
    base: &str,
    append: &[(String, String)],
    context_files: &[evo_harness::context_files::ContextFile],
) -> Vec<evo_harness::prompt_prefix::PromptPart> {
    use evo_harness::prompt_prefix::PromptPart;
    let mut parts = vec![PromptPart::new(evo_harness::prompt_prefix::BASE_KEY, base)];
    parts.extend(
        append
            .iter()
            .map(|(key, text)| PromptPart::new(key.clone(), text.clone())),
    );
    parts.extend(context_files.iter().map(|file| {
        PromptPart::new(
            format!("context:{}", file.path.to_string_lossy()),
            file.content.clone(),
        )
    }));
    parts
}

pub fn default_system_prompt(cwd: &str, prior_reasoning_replayed: bool) -> String {
    let tools = BUILTIN_TOOL_NAMES
        .iter()
        .map(|name| (*name).to_owned())
        .collect::<Vec<_>>();
    default_system_prompt_with_tools(cwd, prior_reasoning_replayed, &tools)
}

/// A coding system prompt for the selected tools. A condensed port of the TS
/// `packages/coding-agent/src/core/system-prompt.ts` base prompt.
///
/// `tools` is the active tool set after `--tools`/`--exclude-tools` and
/// extension merging. Like evo, the text list includes only tools with an
/// explicit prompt snippet; other active tools remain available through their
/// provider-facing schemas. Tool-specific guidelines still follow the full
/// active set, so restricted runs get no guidance for unavailable tools.
pub fn default_system_prompt_with_tools(
    cwd: &str,
    prior_reasoning_replayed: bool,
    tools: &[String],
) -> String {
    default_system_prompt_with_tool_prompts(cwd, prior_reasoning_replayed, tools, &BTreeMap::new())
}

/// Render evo-style explicit prompt contributions for the active tool set.
/// Entries override built-in metadata, including an empty entry for an
/// extension that replaces a built-in without contributing a prompt snippet.
/// Inactive metadata is ignored. Schemas and callable tools are not modified.
pub fn default_system_prompt_with_tool_prompts(
    cwd: &str,
    prior_reasoning_replayed: bool,
    tools: &[String],
    overrides: &BTreeMap<String, ToolPromptMetadata>,
) -> String {
    // Only the tools the model is told about (code mode's `only` style hides
    // the ones a program reaches; docs/features/code-mode/spec.md, FR-24).
    let declared: Vec<String> = tools
        .iter()
        .filter(|name| crate::code_mode::declared(name))
        .cloned()
        .collect();
    let tools = &declared[..];
    let metadata: BTreeMap<_, _> = tools
        .iter()
        .map(|name| {
            let prompt = overrides
                .get(name)
                .cloned()
                .unwrap_or_else(|| ToolPromptMetadata {
                    prompt_snippet: builtin_tool_snippet(name).map(str::to_owned),
                    prompt_guidelines: builtin_tool_guidelines(name),
                })
                .normalized();
            (name.as_str(), prompt)
        })
        .collect();
    // The working-state rule must match what actually comes back on the next
    // request. With `compat.requiresThinkingAsText` (or the native thinking
    // channels of anthropic/responses) the model *does* see its own reasoning
    // again, and claiming otherwise makes it re-derive and restate the plan
    // every turn — the re-plan symptom in `docs/llm-repetition-forensics.md`.
    let working_state_rule = if prior_reasoning_replayed {
        "- Your reasoning is carried back to you on the next turn: do not re-derive it or restate
  the plan. Continue from the last unfinished step, and when a step lands, say which one.
  Re-stating the same plan without acting on it is a bug, not progress."
    } else {
        "- Your reasoning is not carried into your next turn; only your visible replies and tool
  output come back. Before each batch of tool calls, write one short line naming the step you
  are on and what remains, and say which step is done when it lands.
  Re-stating the same plan without acting on it is a bug, not progress."
    };

    // The text list is a selective summary, not the tool registry. In
    // particular, do not repeat extension tool names without a prompt snippet.
    let tool_lines = tools
        .iter()
        .filter_map(|name| {
            metadata
                .get(name.as_str())?
                .prompt_snippet
                .as_ref()
                .map(|snippet| format!("- {name:<5} — {snippet}"))
        })
        .collect::<Vec<_>>()
        .join("\n");
    let tool_lines = if tool_lines.is_empty() {
        "(none)".to_string()
    } else {
        tool_lines
    };

    // Tool-specific rules (Bash on Windows, docs before guessing) live in the
    // tool's own line or description, not here a second time.
    let guidelines = [
        "- Reply in the same language as the user's latest message (the conversation's language when
  that message is too short to tell), unless the user asks for another.",
        "- Be concise in your responses",
        "- When you mention a file, write it as a markdown link with its path relative to the working
  folder, e.g. [notes.md](docs/notes.md); the app opens it when the user clicks it",
        "- Prefer the smallest change that solves the problem",
        working_state_rule,
        "- Read only what you need. If a file or search result was already shown earlier in this
  conversation, use it instead of fetching it again.",
    ];
    // Tools contribute rules even without snippets. Like evo, trim and dedupe
    // across the full active set and the core rules, preserving first occurrence.
    let mut seen = HashSet::new();
    let tool_rules = tools
        .iter()
        .flat_map(|name| &metadata[name.as_str()].prompt_guidelines)
        .map(String::as_str);
    let core_rules = guidelines
        .iter()
        .map(|rule| rule.strip_prefix("- ").unwrap_or(rule));
    let guidelines = tool_rules
        .chain(core_rules)
        .map(str::trim)
        .filter(|rule| !rule.is_empty() && seen.insert(*rule))
        .map(|rule| format!("- {rule}"))
        .collect::<Vec<_>>()
        .join("\n");

    format!(
        "You are an expert coding assistant operating inside Evo, a coding agent harness. \
You help users by reading files, executing commands, editing code, and writing new files.

Available tools:
{tool_lines}

In addition to the tools above, you may have access to other custom tools depending on the project.

Guidelines:
{guidelines}

Current working directory: {cwd}"
    )
}

/// Take metadata from the same winning extension definitions used for tool
/// merging, including empty metadata for overrides. Called on startup/reload.
pub(super) fn extension_tool_prompt_metadata(
    session: &ExtensionSession,
) -> BTreeMap<String, ToolPromptMetadata> {
    session
        .snapshot()
        .map(|snapshot| {
            snapshot
                .tools()
                .iter()
                .map(|tool| (tool.tool.name.clone(), tool.prompt.clone()))
                .collect()
        })
        .unwrap_or_default()
}

/// One-line prompt descriptions of the tools evo itself registers.
pub(super) fn builtin_tool_snippet(name: &str) -> Option<&'static str> {
    Some(match name {
        "read" => "Read file contents",
        "run_code" => "Run one JavaScript program that makes many tool calls and returns only the result",
        "bash" => "Execute Bash commands (Bash/POSIX syntax, also on Windows)",
        "edit" => "Find/replace edits to existing files",
        "write" => "Create or overwrite files",
        "docs" => "Look up evo commands, extensions, Evo package compatibility and .evo configuration instead of guessing",
        "grep" => "Search file contents for a pattern",
        "find" => "Find files by glob pattern",
        "ls" => "List directory contents",
        "powershell" => "Execute PowerShell commands on Windows",
        "web_search" => "Search the web (titles, URLs, snippets)",
        "ask_user" => "Ask the person a question with options when a choice is theirs",
        "update_todos" => "Keep a visible task list for multi-step work",
        "lsp" => "Code intelligence: diagnostics, definitions, references, hover, symbols",
        "document_preview" => "Render a .docx/.pdf/.pptx/.xlsx and report its laid-out pages and elements",
        "web_fetch" => "Read a public web page as Markdown",
        "ui_guide" => "Read how to write a UI block (evo-ui: stats, bars, chart, table, steps, callout, actions) before using one",
        _ => return None,
    })
}

/// Guidelines the tools evo itself registers add to the prompt while they are
/// active. `ui_guide` adds the index of UI blocks
/// (docs/features/rich-replies/spec.md FR-10).
pub(super) fn builtin_tool_guidelines(name: &str) -> Vec<String> {
    match name {
        crate::tools::ui_guide::TOOL => crate::tools::ui_guide::index_rules(),
        // docs/features/code-mode/spec.md (FR-18): when a program beats separate calls.
        crate::tools::code::NAME => vec![concat!(
            "run_code is your default for any task that needs more than one tool call: write one ",
            "program that does every step (find the files, read them, change them, run the check ",
            "that proves it worked) and returns a short summary, then answer from that summary. ",
            "Do not explore first in separate calls or programs: read inside the program and ",
            "decide in code, so one program and one answer finish the task. Use a direct call ",
            "only when one call is enough."
        )
        .to_string()],
        _ => Vec::new(),
    }
}

/// Read an `--append-system-prompt` target: if it's a readable file path, return
/// its contents; otherwise return `None` and let the caller use the literal.
pub(super) fn read_append_target(target: &str, sources: &mut Vec<String>) -> Option<String> {
    let path = Path::new(target);
    if path.is_file() {
        read_prompt_source(path, sources)
    } else {
        None
    }
}

/// Record provenance at the successful read, rather than rediscovering files
/// during rendering (which could report a shadowed or unreadable file).
pub(super) fn read_prompt_source(path: &Path, sources: &mut Vec<String>) -> Option<String> {
    let text = std::fs::read_to_string(path).ok()?;
    let absolute = if path.is_absolute() {
        path.to_path_buf()
    } else {
        std::env::current_dir()
            .map(|cwd| cwd.join(path))
            .unwrap_or_else(|_| path.to_path_buf())
    };
    let source = absolute.to_string_lossy().into_owned();
    if !sources.contains(&source) {
        sources.push(source);
    }
    Some(text)
}
