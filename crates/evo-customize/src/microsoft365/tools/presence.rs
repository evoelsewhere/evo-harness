//! Presence: the person's and colleagues' availability (FR-5).

use serde_json::{json, Value};

use super::{req, s, unknown, Args, Tool};
use crate::microsoft365::graph::{Graph, GraphError};

pub const TOOLS: &[Tool] = &[
    Tool {
        name: "my_presence",
        app: "presence",
        write: false,
        scopes: &[&["Presence.Read", "Presence.Read.All"]],
        description: "The person's own availability and activity in Teams.",
        params: &[],
        list: false,
    },
    Tool {
        name: "presence_of",
        app: "presence",
        write: false,
        scopes: &[&["Presence.Read.All"]],
        description:
            "Colleagues' availability in Teams, by user id (find ids with find_people or get_user).",
        params: &[req("user_ids", "array", "Up to 50 user ids.")],
        list: false,
    },
];

fn shape(v: &Value) -> Value {
    json!({"id": s(v, "/id"), "availability": s(v, "/availability"), "activity": s(v, "/activity")})
}

pub async fn run(name: &str, a: &Args<'_>, g: &Graph<'_>) -> Result<Value, GraphError> {
    match name {
        "my_presence" => Ok(shape(&g.get("/me/presence", &[]).await?)),
        "presence_of" => {
            let ids: Vec<String> = a.list("user_ids").into_iter().take(50).collect();
            if ids.is_empty() {
                return Err(GraphError::Invalid("`user_ids` is required".into()));
            }
            let v = g
                .post("/communications/getPresencesByUserId", &json!({"ids": ids}))
                .await?;
            let items: Vec<Value> = v["value"]
                .as_array()
                .cloned()
                .unwrap_or_default()
                .iter()
                .map(shape)
                .collect();
            Ok(json!({"count": items.len(), "items": items}))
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
    async fn presence_tools_read_availability() {
        let (mine, hits, _) = call("my_presence", json!({}), |_| {
            Response::json(
                200,
                json!({"id": "u1", "availability": "Busy", "activity": "InAMeeting"}),
            )
        })
        .await;
        assert_eq!(mine.unwrap()["availability"], "Busy");
        assert_eq!(hits[0].path_only(), "/v1.0/me/presence");
        let (others, hits, _) = call("presence_of", json!({"user_ids": ["a", "b"]}), |_| {
            Response::json(200, json!({"value": [{"id": "a", "availability": "Away"}]}))
        })
        .await;
        assert_eq!(others.unwrap()["items"][0]["availability"], "Away");
        assert_eq!(hits[0].method, "POST");
        let (empty, _, _) =
            call("presence_of", json!({}), |_| Response::json(200, json!({}))).await;
        assert!(empty.is_err());
    }
}
