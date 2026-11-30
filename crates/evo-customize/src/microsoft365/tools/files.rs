//! OneDrive and SharePoint files (FR-5, FR-9): files are read by
//! downloading them into the chat's folder; uploads take a local file the
//! shell already checked (a path in the chat's or mate's places).

use std::path::Path;

use serde_json::{json, Value};

use super::{odata, opt, page_result, req, s, unknown, Args, Tool};
use crate::microsoft365::graph::{seg, Graph, GraphError, MAX_DOWNLOAD};

const READ: &[&[&str]] = &[&["Files.Read", "Files.Read.All", "Sites.Read.All"]];
const WRITE: &[&[&str]] = &[&[
    "Files.ReadWrite",
    "Files.ReadWrite.All",
    "Sites.ReadWrite.All",
]];
const DRIVE: &str = "A SharePoint library's drive id (from site_libraries); leave out for the person's own OneDrive.";
const ITEM: &str = "The file's id (from list_files or search_files).";

pub const TOOLS: &[Tool] = &[
    Tool { name: "list_files", app: "onedrive", write: false, scopes: READ, description: "Files and folders in a OneDrive or SharePoint folder (the top folder by default).", params: &[opt("drive_id", "string", DRIVE), opt("folder_id", "string", "A folder's id."), opt("path", "string", "A folder's path from the top, like `Documents/Reports`.")], list: true },
    Tool { name: "search_files", app: "onedrive", write: false, scopes: READ, description: "Search files by name and content in OneDrive or a SharePoint library.", params: &[req("query", "string", "Words to look for."), opt("drive_id", "string", DRIVE)], list: true },
    Tool { name: "download_file", app: "onedrive", write: false, scopes: READ, description: "Download a file into the chat's folder (up to 100 MB) and give its local path, to read it there (for example with the Office skills).", params: &[req("item_id", "string", ITEM), opt("drive_id", "string", DRIVE)], list: false },
    Tool { name: "upload_file", app: "onedrive", write: true, scopes: WRITE, description: "Upload a local file (from the chat's folder or attached to the chat) to OneDrive or a SharePoint library, replacing a file of the same name.", params: &[req("path", "string", "The local file's full path."), opt("to", "string", "The destination path from the top, like `Documents/report.docx` (default: the top folder, the same name)."), opt("drive_id", "string", DRIVE)], list: false },
    Tool { name: "create_folder", app: "onedrive", write: true, scopes: WRITE, description: "Create a folder in OneDrive or a SharePoint library.", params: &[req("name", "string", "The new folder's name."), opt("parent_id", "string", "The parent folder's id (default: the top folder)."), opt("drive_id", "string", DRIVE)], list: false },
    Tool { name: "find_sites", app: "sharepoint", write: false, scopes: &[&["Sites.Read.All", "Sites.ReadWrite.All"]], description: "Find SharePoint sites by name.", params: &[req("query", "string", "Words in the site's name.")], list: false },
    Tool { name: "site_libraries", app: "sharepoint", write: false, scopes: &[&["Sites.Read.All", "Sites.ReadWrite.All"]], description: "A SharePoint site's document libraries (their drive ids, for the file tools).", params: &[req("site_id", "string", "The site's id (from find_sites).")], list: false },
];

/// The drive's base path.
pub fn drive(a: &Args<'_>) -> String {
    match a.opt("drive_id") {
        Some(d) => format!("/drives/{}", seg(d)),
        None => "/me/drive".to_string(),
    }
}

/// A path from the top as Graph's `root:/a/b:` form, each part encoded.
pub fn root_path(path: &str) -> Result<String, GraphError> {
    let parts: Vec<&str> = path.split(['/', '\\']).filter(|p| !p.is_empty()).collect();
    if parts.iter().any(|p| *p == "." || *p == "..") {
        return Err(GraphError::Invalid(
            "a path may not contain `.` or `..`".into(),
        ));
    }
    Ok(format!(
        "root:/{}:",
        parts.iter().map(|p| seg(p)).collect::<Vec<_>>().join("/")
    ))
}

pub fn item(v: &Value) -> Value {
    let mut out = json!({
        "id": s(v, "/id"),
        "name": s(v, "/name"),
        "modified": s(v, "/lastModifiedDateTime"),
        "modifiedBy": s(v, "/lastModifiedBy/user/displayName"),
        "webUrl": s(v, "/webUrl"),
        "driveId": s(v, "/parentReference/driveId"),
    });
    if v.get("folder").is_some() {
        out["folder"] = json!(true);
        out["children"] = s(v, "/folder/childCount");
    } else {
        out["size"] = s(v, "/size");
    }
    out
}

pub async fn run(
    name: &str,
    a: &Args<'_>,
    g: &Graph<'_>,
    folder: &Path,
) -> Result<Value, GraphError> {
    let select = (
        "$select",
        "id,name,size,folder,file,lastModifiedDateTime,lastModifiedBy,webUrl,parentReference"
            .to_string(),
    );
    match name {
        "list_files" => {
            let base = drive(a);
            let path = match (a.opt("folder_id"), a.opt("path")) {
                (Some(id), _) => format!("{base}/items/{}/children", seg(id)),
                (None, Some(p)) => format!("{base}/{}/children", root_path(p)?),
                (None, None) => format!("{base}/root/children"),
            };
            let page = g
                .page(&path, vec![select], Some(a.page_size()), a.next(), &[])
                .await?;
            Ok(page_result(page, item))
        }
        "search_files" => {
            let q = odata(a.str("query")?);
            let path = format!("{}/root/search(q='{}')", drive(a), seg(&q));
            let page = g
                .page(&path, vec![select], Some(a.page_size()), a.next(), &[])
                .await?;
            Ok(page_result(page, item))
        }
        "download_file" => {
            let base = format!("{}/items/{}", drive(a), seg(a.str("item_id")?));
            let meta = g
                .get(&base, &[("$select", "id,name,size,folder,webUrl".into())])
                .await?;
            if meta.get("folder").is_some() {
                return Err(GraphError::Invalid(
                    "that is a folder; list it with list_files".into(),
                ));
            }
            let size = meta["size"].as_u64().unwrap_or(0);
            if size > MAX_DOWNLOAD {
                return Err(GraphError::Invalid(format!(
                    "too large to download ({} MB); open it in Microsoft 365: {}",
                    size / (1024 * 1024),
                    meta["webUrl"].as_str().unwrap_or("")
                )));
            }
            let name = meta["name"].as_str().unwrap_or("file").to_string();
            let saved = g
                .download(&format!("{base}/content"), folder, &name)
                .await?;
            Ok(
                json!({"path": saved.to_string_lossy(), "name": name, "size": size, "webUrl": s(&meta, "/webUrl")}),
            )
        }
        "upload_file" => {
            let local = std::path::PathBuf::from(a.str("path")?);
            let file_name = local
                .file_name()
                .and_then(|n| n.to_str())
                .ok_or_else(|| GraphError::Invalid("`path` names no file".into()))?
                .to_string();
            let to = a.opt("to").map(str::to_string).unwrap_or(file_name);
            let read_from = local.clone();
            let bytes = tokio::task::spawn_blocking(move || std::fs::read(read_from))
                .await
                .map_err(|e| GraphError::Other(e.to_string()))?
                .map_err(|e| {
                    GraphError::Invalid(format!("could not read {}: {e}", local.display()))
                })?;
            let target = format!("{}/{}", drive(a), root_path(&to)?);
            let done = g.upload(&target, bytes).await?;
            Ok(json!({"uploaded": true, "item": item(&done)}))
        }
        "create_folder" => {
            let parent = match a.opt("parent_id") {
                Some(id) => format!("{}/items/{}/children", drive(a), seg(id)),
                None => format!("{}/root/children", drive(a)),
            };
            let body = json!({"name": a.str("name")?, "folder": {}, "@microsoft.graph.conflictBehavior": "rename"});
            Ok(json!({"created": true, "item": item(&g.post(&parent, &body).await?)}))
        }
        "find_sites" => {
            let v = g
                .get("/sites", &[("search", a.str("query")?.to_string())])
                .await?;
            let items: Vec<Value> = v["value"]
                .as_array()
                .cloned()
                .unwrap_or_default()
                .iter()
                .map(|x| json!({"id": s(x, "/id"), "name": s(x, "/displayName"), "webUrl": s(x, "/webUrl")}))
                .collect();
            Ok(json!({"count": items.len(), "items": items}))
        }
        "site_libraries" => {
            let v = g
                .get(
                    &format!("/sites/{}/drives", seg(a.str("site_id")?)),
                    &[("$select", "id,name,webUrl,driveType".into())],
                )
                .await?;
            let items: Vec<Value> = v["value"]
                .as_array()
                .cloned()
                .unwrap_or_default()
                .iter()
                .map(|x| json!({"driveId": s(x, "/id"), "name": s(x, "/name"), "webUrl": s(x, "/webUrl")}))
                .collect();
            Ok(json!({"count": items.len(), "items": items}))
        }
        _ => Err(unknown(name)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::microsoft365::fake::Response;
    use crate::microsoft365::tools::testing::call;

    #[test]
    fn paths_are_encoded_part_by_part() {
        assert_eq!(
            root_path("Documents/Q4 plan.docx").unwrap(),
            "root:/Documents/Q4%20plan.docx:"
        );
        assert_eq!(root_path("\\a\\b").unwrap(), "root:/a/b:");
        assert!(root_path("a/../b").is_err());
    }

    #[tokio::test]
    async fn files_list_download_and_upload() {
        let (listed, hits, _) = call("list_files", json!({"drive_id": "b!x", "path": "Shared/Plans"}), |_| {
            Response::json(200, json!({"value": [{"id": "1", "name": "Plans", "folder": {"childCount": 2}}, {"id": "2", "name": "a.xlsx", "size": 10}]}))
        })
        .await;
        let listed = listed.unwrap();
        assert_eq!(listed["items"][0]["folder"], true);
        assert_eq!(listed["items"][1]["size"], 10);
        assert_eq!(
            hits[0].path_only(),
            "/v1.0/drives/b!x/root:/Shared/Plans:/children"
        );

        let (saved, hits, dir) = call("download_file", json!({"item_id": "9"}), |r| {
            if r.path_only().ends_with("/content") {
                Response::bytes(200, b"PK..".to_vec())
            } else {
                Response::json(
                    200,
                    json!({"id": "9", "name": "budget.xlsx", "size": 4, "webUrl": "https://x"}),
                )
            }
        })
        .await;
        let saved = saved.unwrap();
        let path = std::path::PathBuf::from(saved["path"].as_str().unwrap());
        assert_eq!(path, dir.path().join("budget.xlsx"));
        assert_eq!(std::fs::read(path).unwrap(), b"PK..");
        assert_eq!(hits[1].path_only(), "/v1.0/me/drive/items/9/content");

        let (big, _, _) = call("download_file", json!({"item_id": "9"}), |_| {
            Response::json(200, json!({"id": "9", "name": "big.mp4", "size": 500u64 * 1024 * 1024, "webUrl": "https://x/big"}))
        })
        .await;
        assert!(big.unwrap_err().message().contains("https://x/big"));

        let local = tempfile::tempdir().unwrap();
        let file = local.path().join("notes.txt");
        std::fs::write(&file, b"hi").unwrap();
        let (up, hits, _) = call(
            "upload_file",
            json!({"path": file.to_string_lossy(), "to": "Docs/notes.txt"}),
            |_| Response::json(201, json!({"id": "n1", "name": "notes.txt", "size": 2})),
        )
        .await;
        assert_eq!(up.unwrap()["item"]["id"], "n1");
        assert_eq!(hits[0].method, "PUT");
        assert_eq!(
            hits[0].path_only(),
            "/v1.0/me/drive/root:/Docs/notes.txt:/content"
        );
        assert_eq!(hits[0].body, b"hi");
    }
}
