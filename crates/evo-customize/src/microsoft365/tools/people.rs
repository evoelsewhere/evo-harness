//! People: who the person is, colleagues, groups (FR-5).

use serde_json::{json, Value};

use super::{opt, page_result, req, s, unknown, Args, Tool};
use crate::microsoft365::graph::{seg, Graph, GraphError};

const PROFILE: &str = "id,displayName,mail,userPrincipalName,jobTitle,department,officeLocation,businessPhones,mobilePhone";

pub const TOOLS: &[Tool] = &[
    Tool {
        name: "me",
        app: "people",
        write: false,
        scopes: &[&["User.Read"]],
        description: "The signed-in person: name, email, job title, department, office.",
        params: &[],
        list: false,
    },
    Tool {
        name: "find_people",
        app: "people",
        write: false,
        scopes: &[&["People.Read", "People.Read.All"]],
        description: "Find colleagues by name or email, most relevant to the person first.",
        params: &[req("query", "string", "A name or email to look for.")],
        list: true,
    },
    Tool {
        name: "get_user",
        app: "people",
        write: false,
        scopes: &[&["User.ReadBasic.All", "User.Read.All", "Directory.Read.All"]],
        description: "A colleague's profile by id or email.",
        params: &[req(
            "user",
            "string",
            "The user's id or email (user principal name).",
        )],
        list: false,
    },
    Tool {
        name: "my_groups",
        app: "people",
        write: false,
        scopes: &[&[
            "GroupMember.Read.All",
            "Group.Read.All",
            "Directory.Read.All",
        ]],
        description: "The groups and teams the person belongs to.",
        params: &[opt(
            "query",
            "string",
            "Only groups whose name contains this.",
        )],
        list: true,
    },
];

fn profile(v: &Value) -> Value {
    json!({
        "id": s(v, "/id"),
        "name": s(v, "/displayName"),
        "email": v.get("mail").filter(|m| !m.is_null()).cloned().unwrap_or_else(|| s(v, "/userPrincipalName")),
        "jobTitle": s(v, "/jobTitle"),
        "department": s(v, "/department"),
        "office": s(v, "/officeLocation"),
        "phones": s(v, "/businessPhones"),
        "mobile": s(v, "/mobilePhone"),
    })
}

pub async fn run(name: &str, a: &Args<'_>, g: &Graph<'_>) -> Result<Value, GraphError> {
    match name {
        "me" => Ok(profile(
            &g.get("/me", &[("$select", PROFILE.into())]).await?,
        )),
        "find_people" => {
            let query = vec![(
                "$search",
                format!("\"{}\"", a.str("query")?.replace('"', "")),
            )];
            let page = g
                .page("/me/people", query, Some(a.page_size()), a.next(), &[])
                .await?;
            Ok(page_result(page, |p| {
                json!({
                    "id": s(p, "/id"),
                    "name": s(p, "/displayName"),
                    "email": s(p, "/scoredEmailAddresses/0/address"),
                    "jobTitle": s(p, "/jobTitle"),
                    "department": s(p, "/department"),
                })
            }))
        }
        "get_user" => {
            let user = a.str("user")?;
            let v = g
                .get(
                    &format!("/users/{}", seg(user)),
                    &[("$select", PROFILE.into())],
                )
                .await?;
            Ok(profile(&v))
        }
        "my_groups" => {
            let page = g
                .page(
                    "/me/memberOf",
                    vec![("$select", "id,displayName,mail,description".into())],
                    Some(a.page_size()),
                    a.next(),
                    &[],
                )
                .await?;
            let filter = a.opt("query").map(str::to_lowercase);
            let mut result = page_result(
                page,
                |v| json!({"id": s(v, "/id"), "name": s(v, "/displayName"), "email": s(v, "/mail"), "description": s(v, "/description")}),
            );
            if let (Some(filter), Some(items)) = (filter, result["items"].as_array_mut()) {
                items.retain(|i| {
                    i["name"]
                        .as_str()
                        .unwrap_or("")
                        .to_lowercase()
                        .contains(&filter)
                });
                result["count"] = json!(items.len());
            }
            Ok(result)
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
    async fn people_tools_call_their_own_endpoints() {
        let (me, hits, _) = call("me", json!({}), |_| {
            Response::json(200, json!({"id": "u1", "displayName": "Hung", "userPrincipalName": "hung@x.com", "mail": null}))
        })
        .await;
        let me = me.unwrap();
        assert_eq!(me["email"], "hung@x.com");
        assert_eq!(hits[0].path_only(), "/v1.0/me");

        let (found, hits, _) = call("find_people", json!({"query": "An", "page_size": 3}), |_| {
            Response::json(200, json!({"value": [{"id": "p1", "displayName": "An", "scoredEmailAddresses": [{"address": "an@x.com"}]}]}))
        })
        .await;
        assert_eq!(found.unwrap()["items"][0]["email"], "an@x.com");
        assert_eq!(hits[0].query()["$search"], "\"An\"");
        assert_eq!(hits[0].query()["$top"], "3");

        let (_, hits, _) = call("get_user", json!({"user": "a/b@x.com"}), |_| {
            Response::json(200, json!({}))
        })
        .await;
        assert_eq!(hits[0].path_only(), "/v1.0/users/a%2Fb@x.com");
    }
}
