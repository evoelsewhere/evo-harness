//! `tool_search`: find connector tools exposed On search and declare the
//! matches from the next model request (docs/features/code-mode/spec.md,
//! FR-33; pi's `extensions/tool-search/tool.ts`). The ranking is BM25 as
//! pi's, the same as a program's `searchTools()` (`code/prelude.js`).

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use async_trait::async_trait;
use evo_agent::agent_tool::AgentTool;
use evo_agent::error::AgentError;
use evo_agent::types::{AgentToolResult, ToolResultPartial};
use evo_ai::types::{Schema, Tool};
use serde_json::{json, Value};
use tokio_util::sync::CancellationToken;

use crate::code_mode::TOOL_SEARCH as NAME;
use crate::tools::code::declarations::{namespace_of, Namespace};

/// Results when the call does not say.
const DEFAULT_LIMIT: usize = 8;

const DESCRIPTION: &str = "# Tool discovery\n\
Find connector tools that are not loaded yet and load the best matches: they are available \
from your next call. Give a few words about what you need; `limit` sets how many to load \
(default 8). A run_code program finds tools with `searchTools()` instead.";

/// One tool to rank: its name, the words of its description and fields, and
/// its namespace's words.
pub struct Entry {
    pub name: String,
    pub local: String,
    pub text: String,
    pub namespace: Option<String>,
    pub namespace_text: String,
}

impl Entry {
    /// From a tool schema and the namespaces the app named.
    pub fn of(tool: &Tool, namespaces: &[Namespace]) -> Self {
        let space = namespace_of(&tool.name);
        let local = match &space {
            Some(space) => tool.name[space.len()..].trim_start_matches('_').to_owned(),
            None => tool.name.clone(),
        };
        let fields = tool.parameters.0["properties"]
            .as_object()
            .map(|properties| {
                properties
                    .iter()
                    .map(|(key, field)| {
                        format!("{key} {}", field["description"].as_str().unwrap_or(""))
                    })
                    .collect::<Vec<_>>()
                    .join(" ")
            })
            .unwrap_or_default();
        let namespace_text = space
            .as_ref()
            .map(|space| {
                let about = namespaces.iter().find(|n| &n.name == space);
                format!(
                    "{} {} {}",
                    space.trim_start_matches("mcp__"),
                    about.and_then(|n| n.description.as_deref()).unwrap_or(""),
                    about.and_then(|n| n.instructions.as_deref()).unwrap_or("")
                )
            })
            .unwrap_or_default();
        Self {
            name: tool.name.clone(),
            local,
            text: format!("{} {fields}", tool.description),
            namespace: space,
            namespace_text,
        }
    }
}

const STOP: &[&str] = &[
    "a", "an", "and", "are", "as", "at", "be", "by", "for", "from", "in", "into", "is", "it",
    "its", "of", "on", "or", "that", "the", "this", "to", "with",
];

fn stem(word: &str) -> String {
    let n = word.len();
    if n > 5 && word.ends_with("ing") {
        word[..n - 3].to_owned()
    } else if n > 4 && (word.ends_with("ed") || word.ends_with("es")) {
        word[..n - 2].to_owned()
    } else if n > 3 && word.ends_with('s') && !word.ends_with("ss") {
        word[..n - 1].to_owned()
    } else {
        word.to_owned()
    }
}

/// Lower-case words, camelCase split, stop words out, simple stems.
pub fn words(text: &str) -> Vec<String> {
    let mut spaced = String::with_capacity(text.len());
    let mut previous: Option<char> = None;
    for c in text.chars() {
        if c.is_ascii_uppercase()
            && previous.is_some_and(|p| p.is_ascii_lowercase() || p.is_ascii_digit())
        {
            spaced.push(' ');
        }
        spaced.push(c);
        previous = Some(c);
    }
    spaced
        .to_lowercase()
        .split(|c: char| !c.is_ascii_alphanumeric())
        .filter(|word| !word.is_empty() && !STOP.contains(word))
        .map(stem)
        .collect()
}

/// The entries' indices, best first, at most `limit`: an exact name first,
/// then the most query terms covered, then the BM25 score (k1 1.2, b 0.75;
/// name terms weigh 3, namespace terms 0.5; a whole local name in the query
/// adds the query's IDFs). Entries matching nothing are left out.
pub fn rank(entries: &[Entry], query: &str, limit: usize) -> Vec<usize> {
    let docs: Vec<[Vec<String>; 3]> = entries
        .iter()
        .map(|e| [words(&e.local), words(&e.text), words(&e.namespace_text)])
        .collect();
    let total = docs.len() as f64;
    let averages: Vec<f64> = (0..3)
        .map(|f| {
            let sum: usize = docs.iter().map(|d| d[f].len()).sum();
            let average = sum as f64 / docs.len().max(1) as f64;
            if average > 0.0 {
                average
            } else {
                1.0
            }
        })
        .collect();
    let mut frequency: BTreeMap<&str, usize> = BTreeMap::new();
    for doc in &docs {
        let unique: BTreeSet<&str> = doc.iter().flatten().map(String::as_str).collect();
        for term in unique {
            *frequency.entry(term).or_default() += 1;
        }
    }
    let idf = |term: &str| {
        let df = *frequency.get(term).unwrap_or(&0) as f64;
        (1.0 + (total - df + 0.5) / (df + 0.5)).ln()
    };
    let mut terms: Vec<String> = Vec::new();
    for term in words(query) {
        if !terms.contains(&term) {
            terms.push(term);
        }
    }
    let asked = query.trim().to_lowercase();
    let weights = [3.0, 1.0, 0.5];
    let mut ranked: Vec<(usize, u8, usize, f64)> = Vec::new();
    for (at, doc) in docs.iter().enumerate() {
        let mut score = 0.0;
        let mut covered = 0;
        for term in &terms {
            let mut hit = 0.0;
            for f in 0..3 {
                let tf = doc[f].iter().filter(|w| *w == term).count() as f64;
                if tf == 0.0 {
                    continue;
                }
                let norm =
                    tf * 2.2 / (tf + 1.2 * (0.25 + 0.75 * doc[f].len() as f64 / averages[f]));
                hit += weights[f] * norm;
            }
            if hit > 0.0 {
                covered += 1;
                score += idf(term) * hit;
            }
        }
        if !doc[0].is_empty() && doc[0].iter().all(|w| terms.contains(w)) {
            score += terms.iter().map(|t| idf(t)).sum::<f64>();
        }
        let entry = &entries[at];
        let exact = [&entry.name, &entry.local]
            .iter()
            .any(|name| name.to_lowercase() == asked)
            || crate::tools::code::declarations::identifier(&entry.name).to_lowercase() == asked;
        if exact || covered > 0 {
            ranked.push((at, u8::from(exact), covered, score));
        }
    }
    ranked.sort_by(|a, b| {
        b.1.cmp(&a.1)
            .then(b.2.cmp(&a.2))
            .then(b.3.partial_cmp(&a.3).unwrap_or(std::cmp::Ordering::Equal))
            .then(entries[a.0].name.cmp(&entries[b.0].name))
    });
    ranked.into_iter().take(limit).map(|(at, ..)| at).collect()
}

/// The tool: it ranks the On-search tools not loaded yet.
pub struct ToolSearchTool {
    schema: Tool,
    candidates: Vec<Tool>,
}

/// `tool_search` over `candidates` (the session's On-search tools).
pub fn create_tool_search(candidates: Vec<Tool>) -> Arc<dyn AgentTool> {
    Arc::new(ToolSearchTool {
        schema: Tool {
            name: NAME.into(),
            description: DESCRIPTION.into(),
            parameters: Schema::new(json!({
                "type": "object",
                "properties": {
                    "query": { "type": "string", "description": "A few words about the tools you need." },
                    "limit": { "type": "integer", "minimum": 1, "description": "How many tools to load (default 8)." }
                },
                "required": ["query"],
                "additionalProperties": false
            })),
            constrained_sampling: None,
        },
        candidates,
    })
}

#[async_trait]
impl AgentTool for ToolSearchTool {
    fn schema(&self) -> &Tool {
        &self.schema
    }
    fn label(&self) -> &str {
        "Tool search"
    }
    async fn execute(
        &self,
        _tool_call_id: &str,
        params: Value,
        _signal: CancellationToken,
        _on_update: Arc<dyn Fn(ToolResultPartial) + Send + Sync>,
    ) -> Result<AgentToolResult, AgentError> {
        let query = params["query"].as_str().unwrap_or_default();
        let limit = params["limit"]
            .as_u64()
            .map_or(DEFAULT_LIMIT, |n| n.max(1) as usize);
        let namespaces = crate::code_mode::namespaces();
        let open: Vec<&Tool> = self
            .candidates
            .iter()
            .filter(|tool| !crate::code_mode::declared(&tool.name))
            .collect();
        let entries: Vec<Entry> = open.iter().map(|t| Entry::of(t, &namespaces)).collect();
        let found: Vec<&Tool> = rank(&entries, query, limit)
            .into_iter()
            .map(|at| open[at])
            .collect();
        if found.is_empty() {
            return Ok(AgentToolResult::text("No matching tools found."));
        }
        let names: Vec<String> = found.iter().map(|t| t.name.clone()).collect();
        crate::code_mode::load(&names);
        let lines: Vec<String> = found
            .iter()
            .map(|t| {
                format!(
                    "- {}: {}",
                    t.name,
                    t.description.lines().next().unwrap_or("").trim()
                )
            })
            .collect();
        Ok(AgentToolResult {
            added_tool_names: names,
            ..AgentToolResult::text(format!(
                "Loaded {} tool(s). They are available from your next call:\n{}",
                found.len(),
                lines.join("\n")
            ))
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tool(name: &str, description: &str) -> Tool {
        Tool {
            name: name.into(),
            description: description.into(),
            parameters: Schema::new(json!({ "type": "object", "properties": {
                "repo": { "type": "string", "description": "owner/name" }
            } })),
            constrained_sampling: None,
        }
    }

    // FR-26, FR-33: the same ranking as a program's searchTools().
    #[test]
    fn ranking_puts_exact_names_then_coverage_first() {
        let tools = [
            tool("mcp__gh__create_issue", "Create an issue in a repository."),
            tool("mcp__gh__list_issues", "List the issues of a repository."),
            tool(
                "mcp__db__run_query",
                "Run a SQL query against the database.",
            ),
        ];
        let entries: Vec<Entry> = tools.iter().map(|t| Entry::of(t, &[])).collect();
        assert_eq!(rank(&entries, "create issue", 8)[0], 0);
        assert_eq!(rank(&entries, "sql database", 8), [2]);
        assert_eq!(rank(&entries, "list_issues", 8)[0], 1);
        assert_eq!(rank(&entries, "issues", 1).len(), 1);
        assert!(rank(&entries, "weather", 8).is_empty());
        assert_eq!(
            words("createIssue for Repositories"),
            ["create", "issue", "repositori"]
        );
    }

    // FR-33: a search loads its matches, which are declared from the next
    // request; nothing found says so.
    #[tokio::test]
    async fn a_search_loads_its_matches() {
        let _lock = crate::code_mode::TEST_LOCK.lock().await;
        crate::code_mode::reset();
        crate::code_mode::set(true);
        crate::code_mode::set_external(
            vec![
                (
                    "mcp__gh__create_issue".into(),
                    crate::code_mode::Exposure::OnSearch,
                ),
                (
                    "mcp__gh__list_issues".into(),
                    crate::code_mode::Exposure::OnSearch,
                ),
            ],
            Vec::new(),
        );
        let search = create_tool_search(vec![
            tool("mcp__gh__create_issue", "Create an issue.\nMore."),
            tool("mcp__gh__list_issues", "List issues."),
        ]);
        let run = |query: &str| {
            let search = search.clone();
            let query = query.to_owned();
            async move {
                search
                    .execute(
                        "c",
                        json!({ "query": query, "limit": 1 }),
                        CancellationToken::new(),
                        Arc::new(|_| {}),
                    )
                    .await
                    .unwrap()
            }
        };
        assert!(!crate::code_mode::declared("mcp__gh__create_issue"));
        let found = run("create issue").await;
        assert_eq!(found.added_tool_names, ["mcp__gh__create_issue"]);
        let text = match &found.content[0] {
            evo_agent::types::TextContentOrImage::Text(t) => t.text.clone(),
            _ => unreachable!(),
        };
        assert_eq!(
            text,
            "Loaded 1 tool(s). They are available from your next call:\n- mcp__gh__create_issue: Create an issue."
        );
        assert!(crate::code_mode::declared("mcp__gh__create_issue"));
        assert!(!crate::code_mode::declared("mcp__gh__list_issues"));
        let none = run("weather").await;
        assert!(none.added_tool_names.is_empty());
        crate::code_mode::reset();
    }
}
