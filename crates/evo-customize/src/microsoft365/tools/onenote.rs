//! OneNote (FR-5): pages read as plain text; creating a page always asks
//! (FR-7).

use serde_json::{json, Value};

use super::{opt, page_result, req, s, unknown, Args, Tool};
use crate::microsoft365::graph::{html_to_text, seg, Graph, GraphError};

const READ: &[&[&str]] = &[&["Notes.Read", "Notes.Read.All"]];

pub const TOOLS: &[Tool] = &[
    Tool {
        name: "onenote_notebooks",
        app: "onenote",
        write: false,
        scopes: READ,
        description: "The person's OneNote notebooks.",
        params: &[],
        list: false,
    },
    Tool {
        name: "onenote_sections",
        app: "onenote",
        write: false,
        scopes: READ,
        description: "Sections of a notebook, or every section.",
        params: &[opt(
            "notebook_id",
            "string",
            "The notebook's id (from onenote_notebooks).",
        )],
        list: false,
    },
    Tool {
        name: "onenote_pages",
        app: "onenote",
        write: false,
        scopes: READ,
        description: "Pages of a section (or the latest pages), newest first.",
        params: &[opt(
            "section_id",
            "string",
            "The section's id (from onenote_sections).",
        )],
        list: true,
    },
    Tool {
        name: "onenote_read_page",
        app: "onenote",
        write: false,
        scopes: READ,
        description: "A page's content as plain text.",
        params: &[req(
            "page_id",
            "string",
            "The page's id (from onenote_pages).",
        )],
        list: false,
    },
    Tool {
        name: "onenote_create_page",
        app: "onenote",
        write: true,
        scopes: &[&["Notes.Create"]],
        description: "Create a page in a section.",
        params: &[
            req("section_id", "string", "The section's id."),
            req("title", "string", "The page's title."),
            req(
                "text",
                "string",
                "The exact text of the page; blank lines start new paragraphs.",
            ),
        ],
        list: false,
    },
];

fn list(v: &Value) -> Value {
    let items: Vec<Value> = v["value"]
        .as_array()
        .cloned()
        .unwrap_or_default()
        .iter()
        .map(|x| json!({"id": s(x, "/id"), "name": s(x, "/displayName"), "modified": s(x, "/lastModifiedDateTime")}))
        .collect();
    json!({"count": items.len(), "items": items})
}

/// Text as escaped HTML paragraphs.
pub fn page_html(title: &str, text: &str) -> String {
    let escape = |t: &str| {
        t.replace('&', "&amp;")
            .replace('<', "&lt;")
            .replace('>', "&gt;")
            .replace('"', "&quot;")
    };
    let paragraphs: String = text
        .split("\n\n")
        .filter(|p| !p.trim().is_empty())
        .map(|p| format!("<p>{}</p>", escape(p.trim()).replace('\n', "<br/>")))
        .collect();
    format!(
        "<!DOCTYPE html><html><head><title>{}</title><meta charset=\"utf-8\"/></head><body>{paragraphs}</body></html>",
        escape(title)
    )
}

pub async fn run(name: &str, a: &Args<'_>, g: &Graph<'_>) -> Result<Value, GraphError> {
    match name {
        "onenote_notebooks" => Ok(list(&g.get("/me/onenote/notebooks", &[]).await?)),
        "onenote_sections" => {
            let path = match a.opt("notebook_id") {
                Some(n) => format!("/me/onenote/notebooks/{}/sections", seg(n)),
                None => "/me/onenote/sections".to_string(),
            };
            Ok(list(&g.get(&path, &[]).await?))
        }
        "onenote_pages" => {
            let path = match a.opt("section_id") {
                Some(sec) => format!("/me/onenote/sections/{}/pages", seg(sec)),
                None => "/me/onenote/pages".to_string(),
            };
            let query = vec![
                (
                    "$select",
                    "id,title,createdDateTime,lastModifiedDateTime".to_string(),
                ),
                ("$orderby", "lastModifiedDateTime desc".to_string()),
            ];
            let page = g
                .page(&path, query, Some(a.page_size()), a.next(), &[])
                .await?;
            Ok(page_result(
                page,
                |p| json!({"id": s(p, "/id"), "title": s(p, "/title"), "created": s(p, "/createdDateTime"), "modified": s(p, "/lastModifiedDateTime")}),
            ))
        }
        "onenote_read_page" => {
            let html = g
                .text(
                    &format!("/me/onenote/pages/{}/content", seg(a.str("page_id")?)),
                    &[],
                )
                .await?;
            Ok(json!({"text": html_to_text(&html)}))
        }
        "onenote_create_page" => {
            let path = format!("/me/onenote/sections/{}/pages", seg(a.str("section_id")?));
            let html = page_html(a.str("title")?, a.str("text")?);
            let v = g.post_raw(&path, "text/html", html).await?;
            Ok(
                json!({"created": true, "id": s(&v, "/id"), "webUrl": s(&v, "/links/oneNoteWebUrl/href")}),
            )
        }
        _ => Err(unknown(name)),
    }
}

#[cfg(test)]
mod tests {
    use super::page_html;
    use crate::microsoft365::fake::Response;
    use crate::microsoft365::tools::testing::call;
    use serde_json::json;

    #[tokio::test]
    async fn pages_are_written_as_escaped_html() {
        assert_eq!(
            page_html("A<b>", "one\ntwo\n\n<script>"),
            "<!DOCTYPE html><html><head><title>A&lt;b&gt;</title><meta charset=\"utf-8\"/></head><body><p>one<br/>two</p><p>&lt;script&gt;</p></body></html>"
        );
        let (made, hits, _) = call(
            "onenote_create_page",
            json!({"section_id": "s1", "title": "Notes", "text": "Hi"}),
            |_| Response::json(201, json!({"id": "p1"})),
        )
        .await;
        assert_eq!(made.unwrap()["id"], "p1");
        assert_eq!(hits[0].headers["content-type"], "text/html");
        assert!(hits[0].text().contains("<p>Hi</p>"));
        let (page, _, _) = call("onenote_read_page", json!({"page_id": "p1"}), |_| {
            Response::bytes(
                200,
                b"<html><body><p>Plan</p><img src='x'/></body></html>".to_vec(),
            )
        })
        .await;
        assert_eq!(page.unwrap()["text"], "Plan");
    }
}
