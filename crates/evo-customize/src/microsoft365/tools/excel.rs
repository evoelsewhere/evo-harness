//! Excel workbooks on OneDrive or SharePoint (FR-5).

use serde_json::{json, Value};

use super::{odata, opt, req, s, unknown, Args, Tool};
use crate::microsoft365::graph::{seg, Graph, GraphError};

const READ: &[&[&str]] = &[&["Files.Read", "Files.Read.All", "Sites.Read.All"]];
const WRITE: &[&[&str]] = &[&[
    "Files.ReadWrite",
    "Files.ReadWrite.All",
    "Sites.ReadWrite.All",
]];
const ITEM: &str = "The workbook's file id (from list_files or search_files).";
const DRIVE: &str = "A SharePoint library's drive id; leave out for OneDrive.";
const SHEET: &str = "The worksheet's name (from excel_sheets).";
/// The most rows a range read returns.
const MAX_ROWS: usize = 500;

pub const TOOLS: &[Tool] = &[
    Tool { name: "excel_sheets", app: "excel", write: false, scopes: READ, description: "A workbook's worksheets.", params: &[req("item_id", "string", ITEM), opt("drive_id", "string", DRIVE)], list: false },
    Tool { name: "excel_tables", app: "excel", write: false, scopes: READ, description: "A workbook's tables.", params: &[req("item_id", "string", ITEM), opt("drive_id", "string", DRIVE)], list: false },
    Tool { name: "excel_read_range", app: "excel", write: false, scopes: READ, description: "Cell values of a range (like `A1:D20`), or of the sheet's used range when no address is given (at most 500 rows).", params: &[req("item_id", "string", ITEM), req("sheet", "string", SHEET), opt("address", "string", "The range, like `A1:D20`."), opt("drive_id", "string", DRIVE)], list: false },
    Tool { name: "excel_write_range", app: "excel", write: true, scopes: WRITE, description: "Write values into a range; `values` has exactly the range's rows and columns.", params: &[req("item_id", "string", ITEM), req("sheet", "string", SHEET), req("address", "string", "The range, like `B2:C3`."), req("values", "table", "Rows of cell values."), opt("drive_id", "string", DRIVE)], list: false },
    Tool { name: "excel_add_rows", app: "excel", write: true, scopes: WRITE, description: "Add rows at the end of a table.", params: &[req("item_id", "string", ITEM), req("table", "string", "The table's name or id (from excel_tables)."), req("values", "table", "Rows of cell values, one per new row."), opt("drive_id", "string", DRIVE)], list: false },
];

fn workbook(a: &Args<'_>) -> Result<String, GraphError> {
    let drive = match a.opt("drive_id") {
        Some(d) => format!("/drives/{}", seg(d)),
        None => "/me/drive".to_string(),
    };
    Ok(format!("{drive}/items/{}/workbook", seg(a.str("item_id")?)))
}

fn values(a: &Args<'_>) -> Result<Value, GraphError> {
    match a.value("values") {
        Some(Value::Array(rows)) if rows.iter().all(Value::is_array) && !rows.is_empty() => {
            Ok(Value::Array(rows.clone()))
        }
        _ => Err(GraphError::Invalid(
            "`values` must be rows of cell values".into(),
        )),
    }
}

fn list(v: &Value, shape: impl Fn(&Value) -> Value) -> Value {
    let items: Vec<Value> = v["value"]
        .as_array()
        .cloned()
        .unwrap_or_default()
        .iter()
        .map(shape)
        .collect();
    json!({"count": items.len(), "items": items})
}

pub async fn run(name: &str, a: &Args<'_>, g: &Graph<'_>) -> Result<Value, GraphError> {
    let book = workbook(a)?;
    match name {
        "excel_sheets" => {
            let v = g.get(&format!("{book}/worksheets"), &[]).await?;
            Ok(list(
                &v,
                |x| json!({"name": s(x, "/name"), "position": s(x, "/position"), "visibility": s(x, "/visibility")}),
            ))
        }
        "excel_tables" => {
            let v = g.get(&format!("{book}/tables"), &[]).await?;
            Ok(list(
                &v,
                |x| json!({"id": s(x, "/id"), "name": s(x, "/name"), "showHeaders": s(x, "/showHeaders")}),
            ))
        }
        "excel_read_range" => {
            let sheet = format!("{book}/worksheets/{}", seg(a.str("sheet")?));
            let path = match a.opt("address") {
                Some(address) => format!("{sheet}/range(address='{}')", seg(&odata(address))),
                None => format!("{sheet}/usedRange(valuesOnly=true)"),
            };
            let v = g
                .get(
                    &path,
                    &[("$select", "address,rowCount,columnCount,values".into())],
                )
                .await?;
            let mut rows = v["values"].as_array().cloned().unwrap_or_default();
            let cut = rows.len() > MAX_ROWS;
            rows.truncate(MAX_ROWS);
            Ok(
                json!({"address": s(&v, "/address"), "rows": s(&v, "/rowCount"), "columns": s(&v, "/columnCount"), "values": rows, "cut": cut}),
            )
        }
        "excel_write_range" => {
            let path = format!(
                "{book}/worksheets/{}/range(address='{}')",
                seg(a.str("sheet")?),
                seg(&odata(a.str("address")?))
            );
            let v = g.patch(&path, &json!({"values": values(a)?}), &[]).await?;
            Ok(json!({"written": true, "address": s(&v, "/address")}))
        }
        "excel_add_rows" => {
            let path = format!("{book}/tables/{}/rows", seg(a.str("table")?));
            let v = g.post(&path, &json!({"values": values(a)?})).await?;
            Ok(json!({"added": true, "index": s(&v, "/index")}))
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
    async fn ranges_read_and_write() {
        let (read, hits, _) = call("excel_read_range", json!({"item_id": "w1", "sheet": "Q4 Plan", "address": "A1:B2"}), |_| {
            Response::json(200, json!({"address": "'Q4 Plan'!A1:B2", "rowCount": 2, "columnCount": 2, "values": [["a", 1], ["b", 2]]}))
        })
        .await;
        assert_eq!(read.unwrap()["values"][1][1], 2);
        assert_eq!(
            hits[0].path_only(),
            "/v1.0/me/drive/items/w1/workbook/worksheets/Q4%20Plan/range(address='A1:B2')"
        );
        let (written, hits, _) = call(
            "excel_write_range",
            json!({"item_id": "w1", "sheet": "S", "address": "B2", "values": [[5]]}),
            |_| Response::json(200, json!({"address": "S!B2"})),
        )
        .await;
        assert_eq!(written.unwrap()["written"], true);
        assert_eq!(hits[0].method, "PATCH");
        let (bad, _, _) = call(
            "excel_add_rows",
            json!({"item_id": "w1", "table": "T", "values": "x"}),
            |_| Response::json(200, json!({})),
        )
        .await;
        assert!(bad.is_err());
    }
}
