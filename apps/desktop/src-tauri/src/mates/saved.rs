//! Saved messages (docs/features/evo-mates-team-work/spec.md, FR-1 – FR-3):
//! the window saves, removes and lists them; every change tells windows to
//! read them again (`mates://saved`). The commands are async so the
//! window's thread never waits on the database (review of part A, #6).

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
pub async fn saved_list(app: AppHandle) -> Result<Vec<SavedItem>, String> {
    app.state::<Db>().with(|conn| saved::list(conn))
}

#[tauri::command]
pub async fn saved_add(app: AppHandle, item: NewSaved) -> Result<SavedItem, String> {
    let out = app.state::<Db>().with(|conn| saved::save(conn, &item))?;
    changed(&app);
    Ok(out)
}

#[tauri::command]
pub async fn saved_remove(app: AppHandle, chat: String, line: String) -> Result<bool, String> {
    let gone = app.state::<Db>().with(|conn| saved::remove(conn, &chat, &line))?;
    changed(&app);
    Ok(gone)
}

/// A turn was edited or tried again: its saved lines move to the new turn.
#[tauri::command]
pub async fn saved_rekey(app: AppHandle, chat: String, from: String, to: String) -> Result<usize, String> {
    let moved = app.state::<Db>().with(|conn| saved::rekey(conn, &chat, &from, &to))?;
    if moved > 0 {
        changed(&app);
    }
    Ok(moved)
}
