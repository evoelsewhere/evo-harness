//! Saved messages (docs/features/evo-mates-team-work/spec.md, FR-1 – FR-3):
//! the window saves, removes and lists them; every change tells windows to
//! read them again (`mates://saved`).

use evo_store::saved::{self, NewSaved, SavedItem};
use serde_json::json;
use tauri::{AppHandle, Emitter, Manager};

use crate::db::Db;

/// The event a window reads saved messages again on.
pub const CHANGED: &str = "mates://saved";

fn changed(app: &AppHandle) {
    let _ = app.emit(CHANGED, json!({}));
}

#[tauri::command]
pub fn saved_list(app: AppHandle) -> Result<Vec<SavedItem>, String> {
    app.state::<Db>().with(|conn| saved::list(conn))
}

#[tauri::command]
pub fn saved_add(app: AppHandle, item: NewSaved) -> Result<SavedItem, String> {
    let out = app.state::<Db>().with(|conn| saved::save(conn, &item))?;
    changed(&app);
    Ok(out)
}

#[tauri::command]
pub fn saved_remove(app: AppHandle, chat: String, line: String) -> Result<bool, String> {
    let gone = app.state::<Db>().with(|conn| saved::remove(conn, &chat, &line))?;
    changed(&app);
    Ok(gone)
}
