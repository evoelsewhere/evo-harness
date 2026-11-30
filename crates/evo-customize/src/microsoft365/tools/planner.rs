//! Planner (FR-5); creating and changing tasks always ask (FR-7).

use serde_json::{json, Map, Value};

use super::{opt, page_result, req, s, unknown, Args, Tool};
use crate::microsoft365::graph::{seg, Graph, GraphError};

pub const TOOLS: &[Tool] = &[
    Tool {
        name: "planner_plans",
        app: "planner",
        write: false,
        scopes: &[&["Tasks.Read", "Group.Read.All"]],
        description: "The Planner plans the person can see.",
        params: &[],
        list: false,
    },
    Tool {
        name: "planner_tasks",
        app: "planner",
        write: false,
        scopes: &[&["Tasks.Read", "Group.Read.All"]],
        description: "Tasks of a plan, or the tasks assigned to the person when no plan is given.",
        params: &[opt(
            "plan_id",
            "string",
            "The plan's id (from planner_plans).",
        )],
        list: true,
    },
    Tool {
        name: "planner_create_task",
        app: "planner",
        write: true,
        scopes: &[&["Tasks.ReadWrite", "Group.ReadWrite.All"]],
        description: "Create a task in a plan.",
        params: &[
            req("plan_id", "string", "The plan's id."),
            req("title", "string", "The task."),
            opt("bucket_id", "string", "A bucket of the plan."),
            opt("due", "string", "Due date, YYYY-MM-DD."),
            opt("assign_to", "array", "User ids to assign it to."),
        ],
        list: false,
    },
    Tool {
        name: "planner_update_task",
        app: "planner",
        write: true,
        scopes: &[&["Tasks.ReadWrite", "Group.ReadWrite.All"]],
        description: "Change a task's title, progress (0, 50 or 100) or due date.",
        params: &[
            req("task_id", "string", "The task's id (from planner_tasks)."),
            opt("title", "string", "New title."),
            opt(
                "percent_complete",
                "integer",
                "0 not started, 50 in progress, 100 done.",
            ),
            opt("due", "string", "New due date, YYYY-MM-DD."),
        ],
        list: false,
    },
];

fn task(t: &Value) -> Value {
    json!({
        "id": s(t, "/id"),
        "planId": s(t, "/planId"),
        "bucketId": s(t, "/bucketId"),
        "title": s(t, "/title"),
        "percentComplete": s(t, "/percentComplete"),
        "due": s(t, "/dueDateTime"),
        "assignedTo": t["assignments"].as_object().map(|m| m.keys().cloned().collect::<Vec<_>>()).unwrap_or_default(),
    })
}

fn due(day: &str) -> Value {
    json!(format!("{}T00:00:00Z", day.get(..10).unwrap_or(day)))
}

pub async fn run(name: &str, a: &Args<'_>, g: &Graph<'_>) -> Result<Value, GraphError> {
    match name {
        "planner_plans" => {
            let v = g.get("/me/planner/plans", &[]).await?;
            let items: Vec<Value> = v["value"]
                .as_array()
                .cloned()
                .unwrap_or_default()
                .iter()
                .map(|p| json!({"id": s(p, "/id"), "title": s(p, "/title"), "groupId": s(p, "/container/containerId")}))
                .collect();
            Ok(json!({"count": items.len(), "items": items}))
        }
        "planner_tasks" => {
            let path = match a.opt("plan_id") {
                Some(plan) => format!("/planner/plans/{}/tasks", seg(plan)),
                None => "/me/planner/tasks".to_string(),
            };
            let page = g
                .page(&path, vec![], Some(a.page_size()), a.next(), &[])
                .await?;
            Ok(page_result(page, task))
        }
        "planner_create_task" => {
            let mut body = Map::new();
            body.insert("planId".into(), json!(a.str("plan_id")?));
            body.insert("title".into(), json!(a.str("title")?));
            if let Some(b) = a.opt("bucket_id") {
                body.insert("bucketId".into(), json!(b));
            }
            if let Some(d) = a.opt("due") {
                body.insert("dueDateTime".into(), due(d));
            }
            let people = a.list("assign_to");
            if !people.is_empty() {
                let mut assignments = Map::new();
                for id in people {
                    assignments.insert(id, json!({"@odata.type": "#microsoft.graph.plannerAssignment", "orderHint": " !"}));
                }
                body.insert("assignments".into(), Value::Object(assignments));
            }
            Ok(
                json!({"created": true, "task": task(&g.post("/planner/tasks", &Value::Object(body)).await?)}),
            )
        }
        "planner_update_task" => {
            let mut body = Map::new();
            if let Some(v) = a.opt("title") {
                body.insert("title".into(), json!(v));
            }
            if let Some(v) = a.int("percent_complete") {
                body.insert("percentComplete".into(), json!(v.clamp(0, 100)));
            }
            if let Some(d) = a.opt("due") {
                body.insert("dueDateTime".into(), due(d));
            }
            if body.is_empty() {
                return Err(GraphError::Invalid("nothing to change".into()));
            }
            let path = format!("/planner/tasks/{}", seg(a.str("task_id")?));
            // Planner changes need the task's current version.
            let current = g.get(&path, &[]).await?;
            let etag = current["@odata.etag"].as_str().unwrap_or("*").to_string();
            g.patch(
                &path,
                &Value::Object(body),
                &[("If-Match", &etag), ("Prefer", "return=representation")],
            )
            .await?;
            Ok(json!({"updated": true}))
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
    async fn planner_updates_carry_the_version() {
        let (done, hits, _) = call(
            "planner_update_task",
            json!({"task_id": "pt1", "percent_complete": 100}),
            |r| {
                if r.method == "GET" {
                    Response::json(200, json!({"id": "pt1", "@odata.etag": "W/\"abc\""}))
                } else {
                    Response::json(200, json!({"id": "pt1"}))
                }
            },
        )
        .await;
        assert_eq!(done.unwrap()["updated"], true);
        assert_eq!(hits[1].method, "PATCH");
        assert_eq!(hits[1].headers["if-match"], "W/\"abc\"");
        let (_, hits, _) = call("planner_tasks", json!({}), |_| {
            Response::json(200, json!({"value": []}))
        })
        .await;
        assert_eq!(hits[0].path_only(), "/v1.0/me/planner/tasks");
    }
}
