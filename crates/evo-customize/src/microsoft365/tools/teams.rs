//! Teams chats, teams and channels (FR-5). Message bodies come back as
//! plain text (NFR-3); sending and posting always ask (FR-7).

use serde_json::{json, Value};

use super::{opt, page_result, req, s, unknown, Args, Tool};
use crate::microsoft365::graph::{html_to_text, seg, Graph, GraphError};

const CHAT: &str = "Chat id (from list_chats).";
const TEAM: &str = "Team id (from list_teams).";
const CHANNEL: &str = "Channel id (from list_channels).";
const TEXT: &str = "The exact text to send.";

pub const TOOLS: &[Tool] = &[
    Tool { name: "list_chats", app: "teams_chats", write: false, scopes: &[&["Chat.ReadBasic", "Chat.Read"]], description: "The person's recent Teams chats (1:1, group, meeting) with their members and last message, newest first.", params: &[], list: true },
    Tool { name: "read_chat", app: "teams_chats", write: false, scopes: &[&["Chat.Read"]], description: "Messages of one Teams chat, newest first, as plain text.", params: &[req("chat_id", "string", CHAT)], list: true },
    Tool { name: "search_messages", app: "teams_chats", write: false, scopes: &[&["Chat.Read"], &["ChannelMessage.Read.All"]], description: "Search the person's Teams chat and channel messages.", params: &[req("query", "string", "Words to look for.")], list: false },
    Tool { name: "send_chat_message", app: "teams_chats", write: true, scopes: &[&["ChatMessage.Send", "Chat.ReadWrite"]], description: "Send a message to a Teams chat.", params: &[req("chat_id", "string", CHAT), req("text", "string", TEXT)], list: false },
    Tool { name: "list_teams", app: "teams_channels", write: false, scopes: &[&["Team.ReadBasic.All"]], description: "The teams the person has joined.", params: &[], list: false },
    Tool { name: "list_channels", app: "teams_channels", write: false, scopes: &[&["Channel.ReadBasic.All"]], description: "The channels of a team.", params: &[req("team_id", "string", TEAM)], list: false },
    Tool { name: "read_channel", app: "teams_channels", write: false, scopes: &[&["ChannelMessage.Read.All"]], description: "Messages of a channel (thread starts), newest first, as plain text.", params: &[req("team_id", "string", TEAM), req("channel_id", "string", CHANNEL)], list: true },
    Tool { name: "read_replies", app: "teams_channels", write: false, scopes: &[&["ChannelMessage.Read.All"]], description: "Replies to one channel message.", params: &[req("team_id", "string", TEAM), req("channel_id", "string", CHANNEL), req("message_id", "string", "The thread's first message id.")], list: true },
    Tool { name: "post_channel_message", app: "teams_channels", write: true, scopes: &[&["ChannelMessage.Send"]], description: "Start a new thread in a channel.", params: &[req("team_id", "string", TEAM), req("channel_id", "string", CHANNEL), req("text", "string", TEXT), opt("subject", "string", "A subject line.")], list: false },
    Tool { name: "reply_channel_message", app: "teams_channels", write: true, scopes: &[&["ChannelMessage.Send"]], description: "Reply in a channel thread.", params: &[req("team_id", "string", TEAM), req("channel_id", "string", CHANNEL), req("message_id", "string", "The thread's first message id."), req("text", "string", TEXT)], list: false },
];

/// A message as plain text with who and when.
pub fn message(v: &Value) -> Value {
    let body = v
        .pointer("/body/content")
        .and_then(Value::as_str)
        .unwrap_or("");
    let html = v.pointer("/body/contentType").and_then(Value::as_str) == Some("html");
    let from = v
        .pointer("/from/user/displayName")
        .or_else(|| v.pointer("/from/application/displayName"))
        .cloned()
        .unwrap_or(Value::Null);
    let attachments: Vec<Value> = v["attachments"]
        .as_array()
        .map(|a| {
            a.iter()
                .filter_map(|x| x.get("name").cloned())
                .filter(|n| !n.is_null())
                .collect()
        })
        .unwrap_or_default();
    let mut out = json!({
        "id": s(v, "/id"),
        "from": from,
        "at": s(v, "/createdDateTime"),
        "text": if html { html_to_text(body) } else { body.trim().to_string() },
    });
    if v["messageType"].as_str().is_some_and(|t| t != "message") {
        out["type"] = s(v, "/messageType");
    }
    if let Some(subject) = v["subject"].as_str().filter(|x| !x.is_empty()) {
        out["subject"] = json!(subject);
    }
    if !attachments.is_empty() {
        out["attachments"] = json!(attachments);
    }
    out
}

fn sent(v: &Value) -> Value {
    json!({"sent": true, "id": s(v, "/id"), "at": s(v, "/createdDateTime"), "webUrl": s(v, "/webUrl")})
}

fn body(a: &Args<'_>) -> Result<Value, GraphError> {
    let mut b = json!({"body": {"contentType": "text", "content": a.str("text")?}});
    if let Some(subject) = a.opt("subject") {
        b["subject"] = json!(subject);
    }
    Ok(b)
}

pub async fn run(name: &str, a: &Args<'_>, g: &Graph<'_>) -> Result<Value, GraphError> {
    match name {
        "list_chats" => {
            let query = vec![
                ("$expand", "members,lastMessagePreview".to_string()),
                (
                    "$orderby",
                    "lastMessagePreview/createdDateTime desc".to_string(),
                ),
            ];
            let page = g
                .page("/me/chats", query, Some(a.page_size()), a.next(), &[])
                .await?;
            Ok(page_result(page, |c| {
                let members: Vec<Value> = c["members"]
                    .as_array()
                    .map(|m| m.iter().map(|x| s(x, "/displayName")).collect())
                    .unwrap_or_default();
                let preview = c
                    .pointer("/lastMessagePreview/body/content")
                    .and_then(Value::as_str)
                    .unwrap_or("");
                json!({
                    "id": s(c, "/id"),
                    "topic": s(c, "/topic"),
                    "type": s(c, "/chatType"),
                    "members": members,
                    "last": {
                        "from": c.pointer("/lastMessagePreview/from/user/displayName").cloned().unwrap_or(Value::Null),
                        "at": s(c, "/lastMessagePreview/createdDateTime"),
                        "text": html_to_text(preview),
                    },
                })
            }))
        }
        "read_chat" => {
            let path = format!("/chats/{}/messages", seg(a.str("chat_id")?));
            let page = g
                .page(&path, vec![], Some(a.page_size()), a.next(), &[])
                .await?;
            Ok(page_result(page, message))
        }
        "search_messages" => {
            let request = json!({"requests": [{
                "entityTypes": ["chatMessage"],
                "query": {"queryString": a.str("query")?},
                "from": 0,
                "size": 25,
            }]});
            let v = g.post("/search/query", &request).await?;
            let hits: Vec<Value> = v
                .pointer("/value/0/hitsContainers/0/hits")
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default()
                .iter()
                .map(|h| {
                    json!({
                        "id": s(h, "/resource/id"),
                        "chatId": s(h, "/resource/chatId"),
                        "teamId": s(h, "/resource/channelIdentity/teamId"),
                        "channelId": s(h, "/resource/channelIdentity/channelId"),
                        "from": s(h, "/resource/from/emailAddress/name"),
                        "at": s(h, "/resource/createdDateTime"),
                        "text": html_to_text(h["summary"].as_str().unwrap_or("")),
                    })
                })
                .collect();
            Ok(json!({"count": hits.len(), "items": hits}))
        }
        "send_chat_message" => {
            let path = format!("/chats/{}/messages", seg(a.str("chat_id")?));
            Ok(sent(&g.post(&path, &body(a)?).await?))
        }
        "list_teams" => {
            let v = g
                .get(
                    "/me/joinedTeams",
                    &[("$select", "id,displayName,description".into())],
                )
                .await?;
            let items: Vec<Value> = v["value"]
                .as_array()
                .cloned()
                .unwrap_or_default()
                .iter()
                .map(|t| json!({"id": s(t, "/id"), "name": s(t, "/displayName"), "description": s(t, "/description")}))
                .collect();
            Ok(json!({"count": items.len(), "items": items}))
        }
        "list_channels" => {
            let path = format!("/teams/{}/channels", seg(a.str("team_id")?));
            let v = g
                .get(
                    &path,
                    &[(
                        "$select",
                        "id,displayName,description,membershipType".into(),
                    )],
                )
                .await?;
            let items: Vec<Value> = v["value"]
                .as_array()
                .cloned()
                .unwrap_or_default()
                .iter()
                .map(|c| json!({"id": s(c, "/id"), "name": s(c, "/displayName"), "description": s(c, "/description"), "membership": s(c, "/membershipType")}))
                .collect();
            Ok(json!({"count": items.len(), "items": items}))
        }
        "read_channel" => {
            let path = format!(
                "/teams/{}/channels/{}/messages",
                seg(a.str("team_id")?),
                seg(a.str("channel_id")?)
            );
            let page = g
                .page(&path, vec![], Some(a.page_size()), a.next(), &[])
                .await?;
            Ok(page_result(page, message))
        }
        "read_replies" => {
            let path = format!(
                "/teams/{}/channels/{}/messages/{}/replies",
                seg(a.str("team_id")?),
                seg(a.str("channel_id")?),
                seg(a.str("message_id")?)
            );
            let page = g
                .page(&path, vec![], Some(a.page_size()), a.next(), &[])
                .await?;
            Ok(page_result(page, message))
        }
        "post_channel_message" => {
            let path = format!(
                "/teams/{}/channels/{}/messages",
                seg(a.str("team_id")?),
                seg(a.str("channel_id")?)
            );
            Ok(sent(&g.post(&path, &body(a)?).await?))
        }
        "reply_channel_message" => {
            let path = format!(
                "/teams/{}/channels/{}/messages/{}/replies",
                seg(a.str("team_id")?),
                seg(a.str("channel_id")?),
                seg(a.str("message_id")?)
            );
            Ok(sent(&g.post(&path, &body(a)?).await?))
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
    async fn chats_read_as_plain_text_and_send_exact_text() {
        let (chats, hits, _) = call("list_chats", json!({}), |_| {
            Response::json(200, json!({"value": [{
                "id": "19:abc@thread.v2", "chatType": "group", "topic": "Release",
                "members": [{"displayName": "An"}, {"displayName": "Binh"}],
                "lastMessagePreview": {"createdDateTime": "2026-11-30T01:00:00Z", "from": {"user": {"displayName": "An"}}, "body": {"content": "<p>Ship it</p>"}}
            }], "@odata.nextLink": "NEXT"}))
        })
        .await;
        let chats = chats.unwrap();
        assert_eq!(chats["items"][0]["members"], json!(["An", "Binh"]));
        assert_eq!(chats["items"][0]["last"]["text"], "Ship it");
        assert_eq!(chats["next"], "NEXT");
        assert_eq!(hits[0].query()["$top"], "25");

        let (messages, hits, _) = call("read_chat", json!({"chat_id": "19:abc@thread.v2"}), |_| {
            Response::json(200, json!({"value": [{"id": "1", "messageType": "message", "from": {"user": {"displayName": "An"}}, "body": {"contentType": "html", "content": "Hi <b>all</b><img src='https://x/y.png'>"}, "attachments": [{"name": "plan.docx"}]}]}))
        })
        .await;
        let first = messages.unwrap()["items"][0].clone();
        assert_eq!(first["text"], "Hi all");
        assert_eq!(first["attachments"], json!(["plan.docx"]));
        assert_eq!(hits[0].path_only(), "/v1.0/chats/19:abc@thread.v2/messages");

        let (sent, hits, _) = call(
            "send_chat_message",
            json!({"chat_id": "48:notes", "text": "Hello <there>"}),
            |_| {
                Response::json(
                    201,
                    json!({"id": "m1", "createdDateTime": "2026-11-30T02:00:00Z"}),
                )
            },
        )
        .await;
        assert_eq!(sent.unwrap()["sent"], true);
        let body: serde_json::Value = serde_json::from_str(&hits[0].text()).unwrap();
        assert_eq!(
            body["body"],
            json!({"contentType": "text", "content": "Hello <there>"})
        );
        assert_eq!(hits[0].method, "POST");
    }

    #[tokio::test]
    async fn channels_and_search() {
        let (_, hits, _) = call("reply_channel_message", json!({"team_id": "t", "channel_id": "19:c@thread.tacv2", "message_id": "m/1", "text": "ok"}), |_| {
            Response::json(201, json!({"id": "r1"}))
        })
        .await;
        assert_eq!(
            hits[0].path_only(),
            "/v1.0/teams/t/channels/19:c@thread.tacv2/messages/m%2F1/replies"
        );
        let (found, hits, _) = call("search_messages", json!({"query": "budget"}), |_| {
            Response::json(200, json!({"value": [{"hitsContainers": [{"hits": [{"summary": "the <c0>budget</c0> is", "resource": {"id": "m1", "chatId": "19:x"}}]}]}]}))
        })
        .await;
        assert_eq!(found.unwrap()["items"][0]["text"], "the budget is");
        assert_eq!(hits[0].path_only(), "/v1.0/search/query");
    }
}
