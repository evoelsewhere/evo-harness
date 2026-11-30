//! Outlook Mail (FR-5, FR-9): reading as plain text, attachments into the
//! chat's folder; drafting, replying and sending always ask (FR-7).

use std::path::Path;

use serde_json::{json, Value};

use super::{opt, page_result, req, s, unknown, Args, Tool};
use crate::microsoft365::graph::{html_to_text, seg, Graph, GraphError};

const LIST: &[&[&str]] = &[&["Mail.ReadBasic", "Mail.Read"]];
const READ: &[&[&str]] = &[&["Mail.Read"]];
const SUMMARY: &str =
    "id,subject,from,receivedDateTime,isRead,bodyPreview,hasAttachments,importance";
const TEXT: &str = r#"outlook.body-content-type="text""#;

pub const TOOLS: &[Tool] = &[
    Tool {
        name: "list_mail",
        app: "mail",
        write: false,
        scopes: LIST,
        description: "Mail in a folder (the inbox by default), newest first.",
        params: &[
            opt(
                "folder",
                "string",
                "A folder: inbox, sentitems, drafts, archive, or a folder id.",
            ),
            opt("unread_only", "boolean", "Only unread mail."),
        ],
        list: true,
    },
    Tool {
        name: "search_mail",
        app: "mail",
        write: false,
        scopes: LIST,
        description: "Search the person's mail (subject, body, people).",
        params: &[req("query", "string", "Words to look for.")],
        list: true,
    },
    Tool {
        name: "read_mail",
        app: "mail",
        write: false,
        scopes: READ,
        description: "One mail in full as plain text, with its recipients and attachments.",
        params: &[req(
            "message_id",
            "string",
            "The mail's id (from list_mail or search_mail).",
        )],
        list: false,
    },
    Tool {
        name: "download_attachment",
        app: "mail",
        write: false,
        scopes: READ,
        description: "Save a mail attachment into the chat's folder and give its local path.",
        params: &[
            req("message_id", "string", "The mail's id."),
            req(
                "attachment_id",
                "string",
                "The attachment's id (from read_mail).",
            ),
        ],
        list: false,
    },
    Tool {
        name: "draft_mail",
        app: "mail",
        write: true,
        scopes: &[&["Mail.ReadWrite"]],
        description: "Save a new mail in Drafts without sending it.",
        params: &[
            req("to", "array", "Recipients' emails."),
            req("subject", "string", "The subject."),
            req("body", "string", "The exact text of the mail."),
            opt("cc", "array", "Cc emails."),
        ],
        list: false,
    },
    Tool {
        name: "reply_mail",
        app: "mail",
        write: true,
        scopes: &[&["Mail.Send"]],
        description: "Reply to a mail (to the sender, or to everyone).",
        params: &[
            req("message_id", "string", "The mail's id."),
            req("body", "string", "The exact text of the reply."),
            opt("reply_all", "boolean", "Reply to everyone."),
        ],
        list: false,
    },
    Tool {
        name: "send_mail",
        app: "mail",
        write: true,
        scopes: &[&["Mail.Send"]],
        description: "Send a new mail.",
        params: &[
            req("to", "array", "Recipients' emails."),
            req("subject", "string", "The subject."),
            req("body", "string", "The exact text of the mail."),
            opt("cc", "array", "Cc emails."),
        ],
        list: false,
    },
];

fn summary(m: &Value) -> Value {
    json!({
        "id": s(m, "/id"),
        "subject": s(m, "/subject"),
        "from": s(m, "/from/emailAddress/address"),
        "fromName": s(m, "/from/emailAddress/name"),
        "at": s(m, "/receivedDateTime"),
        "read": s(m, "/isRead"),
        "preview": s(m, "/bodyPreview"),
        "attachments": s(m, "/hasAttachments"),
    })
}

fn people(list: &Value) -> Value {
    Value::Array(
        list.as_array()
            .map(|l| l.iter().map(|r| s(r, "/emailAddress/address")).collect())
            .unwrap_or_default(),
    )
}

fn recipients(emails: Vec<String>) -> Value {
    Value::Array(
        emails
            .into_iter()
            .map(|e| json!({"emailAddress": {"address": e}}))
            .collect(),
    )
}

fn message(a: &Args<'_>) -> Result<Value, GraphError> {
    let to = a.list("to");
    if to.is_empty() {
        return Err(GraphError::Invalid("`to` needs at least one email".into()));
    }
    Ok(json!({
        "subject": a.str("subject")?,
        "body": {"contentType": "text", "content": a.str("body")?},
        "toRecipients": recipients(to),
        "ccRecipients": recipients(a.list("cc")),
    }))
}

pub async fn run(
    name: &str,
    a: &Args<'_>,
    g: &Graph<'_>,
    folder: &Path,
) -> Result<Value, GraphError> {
    match name {
        "list_mail" => {
            let path = format!(
                "/me/mailFolders/{}/messages",
                seg(a.opt("folder").unwrap_or("inbox"))
            );
            let mut query = vec![
                ("$select", SUMMARY.to_string()),
                ("$orderby", "receivedDateTime desc".to_string()),
            ];
            if a.bool("unread_only") {
                query.push(("$filter", "isRead eq false".to_string()));
            }
            let page = g
                .page(&path, query, Some(a.page_size()), a.next(), &[])
                .await?;
            Ok(page_result(page, summary))
        }
        "search_mail" => {
            let query = vec![
                (
                    "$search",
                    format!("\"{}\"", a.str("query")?.replace('"', "")),
                ),
                ("$select", SUMMARY.to_string()),
            ];
            let page = g
                .page("/me/messages", query, Some(a.page_size()), a.next(), &[])
                .await?;
            Ok(page_result(page, summary))
        }
        "read_mail" => {
            let id = seg(a.str("message_id")?);
            let m = g
                .get_with(
                    &format!("/me/messages/{id}"),
                    &[("$select", "id,subject,from,toRecipients,ccRecipients,receivedDateTime,body,hasAttachments,webLink".into())],
                    &[("Prefer", TEXT)],
                )
                .await?;
            let body = m
                .pointer("/body/content")
                .and_then(Value::as_str)
                .unwrap_or("");
            let text = if m.pointer("/body/contentType").and_then(Value::as_str) == Some("html") {
                html_to_text(body)
            } else {
                body.trim().to_string()
            };
            let mut out = json!({
                "id": s(&m, "/id"),
                "subject": s(&m, "/subject"),
                "from": s(&m, "/from/emailAddress/address"),
                "to": people(&m["toRecipients"]),
                "cc": people(&m["ccRecipients"]),
                "at": s(&m, "/receivedDateTime"),
                "text": text,
                "webLink": s(&m, "/webLink"),
            });
            if m["hasAttachments"] == json!(true) {
                let list = g
                    .get(
                        &format!("/me/messages/{id}/attachments"),
                        &[("$select", "id,name,size,contentType,isInline".into())],
                    )
                    .await?;
                out["attachments"] = Value::Array(
                    list["value"]
                        .as_array()
                        .cloned()
                        .unwrap_or_default()
                        .iter()
                        .map(|x| json!({"id": s(x, "/id"), "name": s(x, "/name"), "size": s(x, "/size"), "type": s(x, "/contentType")}))
                        .collect(),
                );
            }
            Ok(out)
        }
        "download_attachment" => {
            let base = format!(
                "/me/messages/{}/attachments/{}",
                seg(a.str("message_id")?),
                seg(a.str("attachment_id")?)
            );
            let meta = g.get(&base, &[("$select", "id,name,size".into())]).await?;
            let name = meta["name"].as_str().unwrap_or("attachment").to_string();
            let saved = g.download(&format!("{base}/$value"), folder, &name).await?;
            Ok(json!({"path": saved.to_string_lossy(), "name": name, "size": s(&meta, "/size")}))
        }
        "draft_mail" => {
            let m = g.post("/me/messages", &message(a)?).await?;
            Ok(json!({"drafted": true, "id": s(&m, "/id"), "webLink": s(&m, "/webLink")}))
        }
        "reply_mail" => {
            let verb = if a.bool("reply_all") {
                "replyAll"
            } else {
                "reply"
            };
            g.post(
                &format!("/me/messages/{}/{verb}", seg(a.str("message_id")?)),
                &json!({"comment": a.str("body")?}),
            )
            .await?;
            Ok(json!({"sent": true}))
        }
        "send_mail" => {
            g.post(
                "/me/sendMail",
                &json!({"message": message(a)?, "saveToSentItems": true}),
            )
            .await?;
            Ok(json!({"sent": true}))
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
    async fn mail_reads_as_text_and_sends_exact_text() {
        let (m, hits, _) = call("read_mail", json!({"message_id": "AAMk="}), |r| {
            if r.path_only().ends_with("/attachments") {
                Response::json(200, json!({"value": [{"id": "att1", "name": "q4.pdf", "size": 9}]}))
            } else {
                Response::json(200, json!({"id": "AAMk=", "subject": "Q4", "body": {"contentType": "text", "content": "Numbers attached.\n"}, "hasAttachments": true, "toRecipients": [{"emailAddress": {"address": "me@x.com"}}]}))
            }
        })
        .await;
        let m = m.unwrap();
        assert_eq!(m["text"], "Numbers attached.");
        assert_eq!(m["to"], json!(["me@x.com"]));
        assert_eq!(m["attachments"][0]["name"], "q4.pdf");
        assert_eq!(
            hits[0].headers["prefer"],
            r#"outlook.body-content-type="text""#
        );

        let (sent, hits, _) = call(
            "send_mail",
            json!({"to": ["a@x.com"], "subject": "Hi", "body": "Exact words"}),
            |_| Response::json(202, json!({})),
        )
        .await;
        assert_eq!(sent.unwrap()["sent"], true);
        let body: serde_json::Value = serde_json::from_str(&hits[0].text()).unwrap();
        assert_eq!(body["message"]["body"]["content"], "Exact words");
        assert_eq!(
            body["message"]["toRecipients"][0]["emailAddress"]["address"],
            "a@x.com"
        );
        let (none, hits, _) = call("send_mail", json!({"subject": "Hi", "body": "x"}), |_| {
            Response::json(202, json!({}))
        })
        .await;
        assert!(none.is_err());
        assert!(hits.is_empty(), "nothing sent without a recipient");
    }

    #[tokio::test]
    async fn unread_mail_in_a_folder() {
        let (_, hits, _) = call(
            "list_mail",
            json!({"unread_only": true, "page_size": 10}),
            |_| Response::json(200, json!({"value": []})),
        )
        .await;
        let q = hits[0].query();
        assert_eq!(hits[0].path_only(), "/v1.0/me/mailFolders/inbox/messages");
        assert_eq!(q["$filter"], "isRead eq false");
        assert_eq!(q["$top"], "10");
    }
}
