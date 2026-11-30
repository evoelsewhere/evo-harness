//! The Microsoft 365 tools (docs/features/microsoft-365/spec.md, FR-5 –
//! FR-7, FR-12, NFR-5; plan 3.3): one table of every tool — its app,
//! whether it changes something, the permissions it needs, its arguments —
//! and the dispatch to the app modules in `tools/`.

mod calendar;
mod excel;
mod files;
mod mail;
mod meetings;
mod onenote;
mod people;
mod planner;
mod presence;
mod teams;
mod todo;

use std::path::Path;

use serde_json::{json, Map, Value};

use super::apps;
use super::graph::{Graph, GraphError, Page};

/// One argument.
#[derive(Debug, Clone, Copy)]
pub struct Param {
    pub name: &'static str,
    /// `string`, `integer`, `boolean`, `array` (of strings), `table` (rows
    /// of cells) or `object`.
    pub kind: &'static str,
    pub description: &'static str,
    pub required: bool,
}

pub const fn req(name: &'static str, kind: &'static str, description: &'static str) -> Param {
    Param {
        name,
        kind,
        description,
        required: true,
    }
}

pub const fn opt(name: &'static str, kind: &'static str, description: &'static str) -> Param {
    Param {
        name,
        kind,
        description,
        required: false,
    }
}

/// One tool.
#[derive(Debug, Clone, Copy)]
pub struct Tool {
    pub name: &'static str,
    /// An id of [`apps::APPS`].
    pub app: &'static str,
    /// Sends, posts, uploads, writes or creates: always asks (FR-7).
    pub write: bool,
    /// Every group is needed; any permission of a group will do.
    pub scopes: &'static [&'static [&'static str]],
    pub description: &'static str,
    pub params: &'static [Param],
    /// Takes `page_size` and `next` (FR-12).
    pub list: bool,
}

/// Every tool, in the order the apps are listed.
pub fn all() -> Vec<&'static Tool> {
    [
        teams::TOOLS,
        meetings::TOOLS,
        files::TOOLS,
        excel::TOOLS,
        mail::TOOLS,
        calendar::TOOLS,
        todo::TOOLS,
        planner::TOOLS,
        onenote::TOOLS,
        presence::TOOLS,
        people::TOOLS,
    ]
    .into_iter()
    .flatten()
    .collect()
}

pub fn find(name: &str) -> Option<&'static Tool> {
    all().into_iter().find(|t| t.name == name)
}

/// The names of the tools that always ask.
pub fn write_names() -> Vec<String> {
    all()
        .into_iter()
        .filter(|t| t.write)
        .map(|t| t.name.to_string())
        .collect()
}

fn schema_of(param: &Param) -> Value {
    match param.kind {
        "array" => {
            json!({"type": "array", "items": {"type": "string"}, "description": param.description})
        }
        "table" => {
            json!({"type": "array", "items": {"type": "array", "items": {}}, "description": param.description})
        }
        kind => json!({"type": kind, "description": param.description}),
    }
}

/// The tool as an MCP tool object.
pub fn definition(tool: &Tool) -> Value {
    let mut properties = Map::new();
    let mut required = Vec::new();
    for p in tool.params {
        properties.insert(p.name.into(), schema_of(p));
        if p.required {
            required.push(Value::String(p.name.into()));
        }
    }
    if tool.list {
        properties.insert(
            "page_size".into(),
            json!({"type": "integer", "description": "Results per page, 1-50 (default 25)."}),
        );
        properties.insert("next".into(), json!({"type": "string", "description": "The `next` link of the previous page, to get the next one."}));
    }
    let app = apps::find(tool.app).map(|a| a.name).unwrap_or(tool.app);
    let description = if tool.write {
        format!(
            "{} Asks the person to approve every call.",
            tool.description
        )
    } else {
        tool.description.to_string()
    };
    json!({
        "name": tool.name,
        "description": format!("{app}: {description}"),
        "inputSchema": {"type": "object", "properties": properties, "required": required},
        "annotations": {"readOnlyHint": !tool.write, "title": tool.name},
    })
}

pub fn definitions() -> Vec<Value> {
    all().into_iter().map(definition).collect()
}

/// The permissions missing for `tool` (empty: allowed).
pub fn missing(tool: &Tool, scopes: &[String]) -> Vec<String> {
    tool.scopes
        .iter()
        .filter(|group| !apps::allowed(scopes, group))
        .flat_map(|group| group.iter().map(|s| s.to_string()))
        .collect()
}

// ── Arguments and results ───────────────────────────────────────────────────

/// A call's arguments.
pub struct Args<'a>(pub &'a Value);

impl Args<'_> {
    pub fn str(&self, name: &str) -> Result<&str, GraphError> {
        self.opt(name)
            .ok_or_else(|| GraphError::Invalid(format!("`{name}` is required")))
    }

    pub fn opt(&self, name: &str) -> Option<&str> {
        self.0
            .get(name)
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
    }

    pub fn bool(&self, name: &str) -> bool {
        self.0.get(name).and_then(Value::as_bool).unwrap_or(false)
    }

    pub fn int(&self, name: &str) -> Option<i64> {
        self.0.get(name).and_then(Value::as_i64)
    }

    pub fn list(&self, name: &str) -> Vec<String> {
        match self.0.get(name) {
            Some(Value::Array(items)) => items
                .iter()
                .filter_map(Value::as_str)
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
                .collect(),
            Some(Value::String(s)) => s
                .split([',', ';'])
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
                .collect(),
            _ => Vec::new(),
        }
    }

    pub fn value(&self, name: &str) -> Option<&Value> {
        self.0.get(name).filter(|v| !v.is_null())
    }

    /// `page_size`, 1–50, default 25.
    pub fn page_size(&self) -> u64 {
        self.int("page_size").unwrap_or(25).clamp(1, 50) as u64
    }

    pub fn next(&self) -> Option<&str> {
        self.opt("next")
    }
}

/// A string at a JSON pointer.
pub fn s(v: &Value, pointer: &str) -> Value {
    v.pointer(pointer).cloned().unwrap_or(Value::Null)
}

/// A page as a result: the shaped items and the next link.
pub fn page_result(page: Page, shape: impl Fn(&Value) -> Value) -> Value {
    let items: Vec<Value> = page.items.iter().map(shape).collect();
    let mut out = json!({"count": items.len(), "items": items});
    if let Some(next) = page.next {
        out["next"] = Value::String(next);
    }
    out
}

/// A text quoted for an OData string (`'` doubled).
pub fn odata(text: &str) -> String {
    text.replace('\'', "''")
}

/// Run `tool` with `args`; files are downloaded into `folder`.
pub async fn run(
    tool: &Tool,
    args: &Value,
    g: &Graph<'_>,
    folder: &Path,
) -> Result<Value, GraphError> {
    let a = Args(args);
    match tool.app {
        "people" => people::run(tool.name, &a, g).await,
        "presence" => presence::run(tool.name, &a, g).await,
        "teams_chats" | "teams_channels" => teams::run(tool.name, &a, g).await,
        "meetings" => meetings::run(tool.name, &a, g).await,
        "onedrive" | "sharepoint" => files::run(tool.name, &a, g, folder).await,
        "excel" => excel::run(tool.name, &a, g).await,
        "mail" => mail::run(tool.name, &a, g, folder).await,
        "calendar" => calendar::run(tool.name, &a, g).await,
        "todo" => todo::run(tool.name, &a, g).await,
        "planner" => planner::run(tool.name, &a, g).await,
        "onenote" => onenote::run(tool.name, &a, g).await,
        _ => Err(GraphError::Invalid(format!("{} has no runner", tool.name))),
    }
}

fn unknown(name: &str) -> GraphError {
    GraphError::Invalid(format!("{name} is not a Microsoft 365 tool"))
}

#[cfg(test)]
pub(crate) mod testing {
    //! Run one tool against the fake Graph.
    use super::*;
    use crate::microsoft365::fake::{Fake, Request, Response};
    use tokio_util::sync::CancellationToken;

    pub async fn call(
        name: &str,
        args: Value,
        handler: impl Fn(&Request) -> Response + Send + Sync + 'static,
    ) -> (Result<Value, GraphError>, Vec<Request>, tempfile::TempDir) {
        let fake = Fake::start(handler).await;
        let http = reqwest::Client::new();
        let endpoints = fake.endpoints();
        let g = Graph {
            http: &http,
            endpoints: &endpoints,
            token: "tok".into(),
            cancel: CancellationToken::new(),
        };
        let dir = tempfile::tempdir().unwrap();
        let tool = find(name).unwrap_or_else(|| panic!("no tool {name}"));
        let result = run(tool, &args, &g, dir.path()).await;
        (result, fake.hits(), dir)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_tool_table_is_complete() {
        let tools = all();
        let mut names = std::collections::HashSet::new();
        for t in &tools {
            assert!(names.insert(t.name), "duplicate {}", t.name);
            assert!(
                apps::find(t.app).is_some(),
                "{}: unknown app {}",
                t.name,
                t.app
            );
            assert!(
                !t.scopes.is_empty() && t.scopes.iter().all(|g| !g.is_empty()),
                "{} needs permissions",
                t.name
            );
            assert!(
                t.name.len() <= 40 && t.name.chars().all(|c| c.is_ascii_lowercase() || c == '_'),
                "{}",
                t.name
            );
            let d = definition(t);
            assert_eq!(d["annotations"]["readOnlyHint"], !t.write, "{}", t.name);
            assert!(d["inputSchema"]["properties"].is_object());
            if t.write {
                assert!(
                    d["description"]
                        .as_str()
                        .unwrap()
                        .contains("approve every call"),
                    "{}",
                    t.name
                );
                assert!(write_names().contains(&t.name.to_string()));
            }
            if t.list {
                assert!(
                    d["inputSchema"]["properties"]["next"].is_object(),
                    "{}",
                    t.name
                );
            }
        }
        // Every app has a tool; every app with writes has a write tool its
        // write permission allows (SharePoint's are the file tools with a
        // drive id).
        for app in apps::APPS {
            assert!(
                tools.iter().any(|t| t.app == app.id),
                "no tool for {}",
                app.id
            );
            if !app.write.is_empty() {
                let has = tools.iter().any(|t| {
                    t.write
                        && t.scopes
                            .iter()
                            .any(|g| g.iter().any(|s| app.write.contains(s)))
                });
                assert!(has, "no write tool for {}", app.id);
            }
        }
        assert!(tools.len() >= 50, "{}", tools.len());
        assert!(
            !tools.iter().any(|t| t.name.contains("delete")),
            "no delete tools (spec A-4)"
        );
    }

    #[test]
    fn missing_permissions_name_what_the_tool_needs() {
        let send = find("send_mail").unwrap();
        assert_eq!(missing(send, &["Mail.Read".into()]), ["Mail.Send"]);
        assert!(missing(send, &["Mail.Send".into()]).is_empty());
        let read = find("list_files").unwrap();
        assert!(missing(read, &["Files.ReadWrite.All".into()]).is_empty());
    }

    #[test]
    fn page_size_is_kept_between_1_and_50() {
        assert_eq!(Args(&json!({})).page_size(), 25);
        assert_eq!(Args(&json!({"page_size": 500})).page_size(), 50);
        assert_eq!(Args(&json!({"page_size": 0})).page_size(), 1);
        assert_eq!(
            Args(&json!({"to": "a@x.com; b@x.com"})).list("to"),
            ["a@x.com", "b@x.com"]
        );
    }
}
