//! Microsoft To Do (FR-5); creating and changing tasks always ask (FR-7).

use serde_json::{json, Map, Value};

use super::{opt, page_result, req, s, unknown, Args, Tool};
use crate::microsoft365::graph::{seg, Graph, GraphError};

const LIST: &str = "The list's id (from todo_lists).";

pub const TOOLS: &[Tool] = &[
    Tool {
        name: "todo_lists",
        app: "todo",
        write: false,
        scopes: &[&["Tasks.Read"]],
        description: "The person's To Do lists.",
        params: &[],
        list: false,
    },
    Tool {
        name: "todo_tasks",
        app: "todo",
        write: false,
        scopes: &[&["Tasks.Read"]],
        description: "Tasks of a To Do list (open ones unless asked).",
        params: &[
            req("list_id", "string", LIST),
            opt("include_completed", "boolean", "Also completed tasks."),
        ],
        list: true,
    },
    Tool {
        name: "todo_create_task",
        app: "todo",
        write: true,
        scopes: &[&["Tasks.ReadWrite"]],
        description: "Add a task to a To Do list.",
        params: &[
            req("list_id", "string", LIST),
            req("title", "string", "The task."),
            opt("due", "string", "Due date, YYYY-MM-DD."),
            opt("note", "string", "A note."),
            opt("importance", "string", "low, normal or high."),
        ],
        list: false,
    },
    Tool {
        name: "todo_update_task",
        app: "todo",
        write: true,
        scopes: &[&["Tasks.ReadWrite"]],
        description: "Change a task: its title, due date, note, importance, or mark it completed.",
        params: &[
            req("list_id", "string", LIST),
            req("task_id", "string", "The task's id (from todo_tasks)."),
            opt("title", "string", "New title."),
            opt("status", "string", "notStarted, inProgress or completed."),
            opt("due", "string", "New due date, YYYY-MM-DD."),
            opt("note", "string", "New note."),
            opt("importance", "string", "low, normal or high."),
        ],
        list: false,
    },
];

fn task(t: &Value) -> Value {
    json!({
        "id": s(t, "/id"),
        "title": s(t, "/title"),
        "status": s(t, "/status"),
        "importance": s(t, "/importance"),
        "due": s(t, "/dueDateTime/dateTime"),
        "note": s(t, "/body/content"),
    })
}

fn fields(a: &Args<'_>) -> Map<String, Value> {
    let mut out = Map::new();
    if let Some(v) = a.opt("title") {
        out.insert("title".into(), json!(v));
    }
    if let Some(v) = a.opt("status") {
        out.insert("status".into(), json!(v));
    }
    if let Some(v) = a.opt("importance") {
        out.insert("importance".into(), json!(v));
    }
    if let Some(v) = a.opt("due") {
        let day = v.get(..10).unwrap_or(v);
        out.insert(
            "dueDateTime".into(),
            json!({"dateTime": format!("{day}T00:00:00"), "timeZone": "UTC"}),
        );
    }
    if let Some(v) = a.opt("note") {
        out.insert("body".into(), json!({"contentType": "text", "content": v}));
    }
    out
}

pub async fn run(name: &str, a: &Args<'_>, g: &Graph<'_>) -> Result<Value, GraphError> {
    match name {
        "todo_lists" => {
            let v = g.get("/me/todo/lists", &[]).await?;
            let items: Vec<Value> = v["value"]
                .as_array()
                .cloned()
                .unwrap_or_default()
                .iter()
                .map(|l| json!({"id": s(l, "/id"), "name": s(l, "/displayName"), "kind": s(l, "/wellknownListName")}))
                .collect();
            Ok(json!({"count": items.len(), "items": items}))
        }
        "todo_tasks" => {
            let path = format!("/me/todo/lists/{}/tasks", seg(a.str("list_id")?));
            let mut query = vec![];
            if !a.bool("include_completed") {
                query.push(("$filter", "status ne 'completed'".to_string()));
            }
            let page = g
                .page(&path, query, Some(a.page_size()), a.next(), &[])
                .await?;
            Ok(page_result(page, task))
        }
        "todo_create_task" => {
            a.str("title")?;
            let path = format!("/me/todo/lists/{}/tasks", seg(a.str("list_id")?));
            Ok(
                json!({"created": true, "task": task(&g.post(&path, &Value::Object(fields(a))).await?)}),
            )
        }
        "todo_update_task" => {
            let body = fields(a);
            if body.is_empty() {
                return Err(GraphError::Invalid("nothing to change".into()));
            }
            let path = format!(
                "/me/todo/lists/{}/tasks/{}",
                seg(a.str("list_id")?),
                seg(a.str("task_id")?)
            );
            Ok(
                json!({"updated": true, "task": task(&g.patch(&path, &Value::Object(body), &[]).await?)}),
            )
        }
        _ => Err(unknown(name)),
    }
}

#[cfg(test)]
mod tests {
    use crate::microsoft365::fake::Response;
    use crate::microsoft365::tools::testing::call;
    use serde_json::json;

    #[tokio::test]
    async fn tasks_are_listed_and_completed() {
        let (_, hits, _) = call("todo_tasks", json!({"list_id": "L1"}), |_| {
            Response::json(200, json!({"value": []}))
        })
        .await;
        assert_eq!(hits[0].query()["$filter"], "status ne 'completed'");
        let (done, hits, _) = call(
            "todo_update_task",
            json!({"list_id": "L1", "task_id": "T1", "status": "completed"}),
            |_| Response::json(200, json!({"id": "T1", "status": "completed"})),
        )
        .await;
        assert_eq!(done.unwrap()["task"]["status"], "completed");
        assert_eq!(hits[0].method, "PATCH");
        let (made, hits, _) = call(
            "todo_create_task",
            json!({"list_id": "L1", "title": "Call An", "due": "2026-12-03"}),
            |_| Response::json(201, json!({"id": "T2"})),
        )
        .await;
        assert!(made.is_ok());
        let body: serde_json::Value = serde_json::from_str(&hits[0].text()).unwrap();
        assert_eq!(body["dueDateTime"]["dateTime"], "2026-12-03T00:00:00");
    }
}
