//! Window material: Mica on Windows 11, sidebar vibrancy on macOS.
//!
//! The window is created transparent; the UI paints every surface except the
//! sidebar, which shows the system material. When the platform cannot apply a
//! material (Windows 10, Linux) the UI falls back to an opaque sidebar, so the
//! result of [`apply`] is reported to it through [`window_material`].

use std::collections::HashMap;
use std::sync::Mutex;

use serde::Serialize;
use tauri::{State, Webview, Window};

#[derive(Clone, Copy, Serialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
// Each platform constructs only its own variant.
#[allow(dead_code)]
pub enum Material {
    Mica,
    Vibrancy,
    None,
}

/// The material each window got, by label. Each window's UI reads its own:
/// a window whose material did not take paints an opaque sidebar instead of
/// a see-through one.
#[derive(Default)]
pub struct MaterialState(Mutex<HashMap<String, Material>>);

impl MaterialState {
    fn get(&self, label: &str) -> Option<Material> {
        self.0.lock().expect("material lock").get(label).copied()
    }

    fn set(&self, label: &str, material: Material) {
        self.0.lock().expect("material lock").insert(label.to_string(), material);
    }
}

/// [`apply`] the platform material to `window` and record what it got for
/// [`window_material`].
pub fn dress(window: &Window) -> Material {
    use tauri::Manager;
    let material = apply(window, None);
    window.state::<MaterialState>().set(window.label(), material);
    material
}

/// Apply the platform material to `window`. `dark` forces the Mica tint;
/// `None` follows the system theme.
#[allow(unused_variables)]
pub fn apply(window: &Window, dark: Option<bool>) -> Material {
    #[cfg(target_os = "windows")]
    {
        clear_surface(window);
        if window_vibrancy::apply_mica(window, dark).is_ok() {
            return Material::Mica;
        }
    }
    #[cfg(target_os = "macos")]
    if vibrancy_on_main_thread(window) {
        return Material::Vibrancy;
    }
    Material::None
}

/// Put the sidebar vibrancy under `window`; true when it took.
///
/// AppKit builds the blur view on the main thread only, and
/// `apply_vibrancy` fails anywhere else. The Mates window and chat windows
/// are built off it (a window built on the event loop's thread deadlocks on
/// Windows), so their sidebar had no material: the UI, told "vibrancy" by
/// the main window, left it see-through and the desktop showed through it
/// under the sidebar's text. The runtime runs the closure at once when
/// called on the main thread, so this never waits on itself.
#[cfg(target_os = "macos")]
fn vibrancy_on_main_thread(window: &Window) -> bool {
    use window_vibrancy::{apply_vibrancy, NSVisualEffectMaterial, NSVisualEffectState};
    let (sent, applied) = std::sync::mpsc::channel();
    let target = window.clone();
    let queued = window.run_on_main_thread(move || {
        let result = apply_vibrancy(
            &target,
            NSVisualEffectMaterial::Sidebar,
            Some(NSVisualEffectState::FollowsWindowActiveState),
            None,
        );
        let _ = sent.send(result.is_ok());
    });
    queued.is_ok() && applied.recv_timeout(std::time::Duration::from_secs(5)).unwrap_or(false)
}

/// Paint the window's own surface transparent whenever Windows erases it.
///
/// A transparent window shows its surface wherever the page is transparent
/// (the sidebar, the title bar strip). A surface nobody painted composes as
/// opaque white, not as the material behind it. The runtime paints it from
/// `RedrawRequested`, but the main window is shown from `setup`, while the
/// event loop is busy: a `WM_PAINT` then went through without a redraw, and
/// some launches showed a white sidebar under dark-theme text until something
/// painted the window again. With a background colour the runtime fills the
/// surface on every `WM_ERASEBKGND` itself; black is fully transparent under
/// the blur-behind the runtime sets up (the colour's alpha is ignored on
/// Windows).
#[cfg(target_os = "windows")]
fn clear_surface(window: &Window) {
    let _ = window.set_background_color(Some(tauri::window::Color(0, 0, 0, 0)));
}

// ── Webview size ────────────────────────────────────────────────────────────
//
// With the `unstable` feature (child webviews for browser tabs and plugin
// views) a window's own webview is a child too, and the runtime scales it with
// every `Resized`. Minimizing on Windows reports the iconic window's size, so
// the page was laid out at about 144×19: the sidebar became its mobile sheet,
// every breakpoint flipped, and restoring rendered and laid out the whole UI
// again (1–2 s before it showed on a long chat). The shell sizes the webview
// itself and leaves it alone while the window is minimized.

/// Stop the runtime scaling `window`'s own webview; [`on_resized`] sizes it.
pub fn own_webview_size(window: &Window) {
    use tauri::Manager;
    if let Some(webview) = window.get_webview(window.label()) {
        let _ = webview.set_auto_resize(false);
    }
}

/// Keep `window`'s own webview filling it, except while it is minimized.
pub fn on_resized(window: &Window, size: tauri::PhysicalSize<u32>) {
    use tauri::Manager;
    if size.width == 0 || size.height == 0 || window.is_minimized().unwrap_or(false) {
        return;
    }
    if let Some(webview) = window.get_webview(window.label()) {
        let _ = webview.set_bounds(tauri::Rect {
            position: tauri::PhysicalPosition::new(0, 0).into(),
            size: size.into(),
        });
    }
}

/// The material of the window asking. A window's page can load before the
/// shell has dressed the window (the Mates and chat windows are dressed right
/// after they are built), so this waits for it a little.
#[tauri::command]
pub async fn window_material(window: Window) -> Material {
    use tauri::Manager;
    for _ in 0..40 {
        if let Some(material) = window.state::<MaterialState>().get(window.label()) {
            return material;
        }
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    Material::None
}

/// Follow the app theme in the native window: set the window's theme, which
/// macOS vibrancy and the title bar draw from, and re-tint Mica on Windows.
/// With `system` the window goes back to following the OS appearance, so the
/// webview's `prefers-color-scheme` keeps tracking it.
///
/// On Windows the theme must be set too, not only the Mica tint: a window
/// without a theme of its own follows the OS, and on every `WM_SETTINGCHANGE`
/// (wallpaper, network, any setting broadcast) the runtime re-applied the OS
/// dark mode to it. With the app light and Windows dark, the sidebar's Mica
/// turned dark under light-theme text.
#[tauri::command]
// `Window`, not `WebviewWindow`: with browser tabs (child webviews) open the
// window holds several webviews and is no longer a `WebviewWindow`.
#[allow(unused_variables)]
pub fn window_set_theme(
    window: Window,
    state: State<'_, MaterialState>,
    dark: bool,
    system: Option<bool>,
) {
    #[cfg(any(target_os = "macos", target_os = "windows"))]
    {
        let theme = if system.unwrap_or(false) {
            None
        } else if dark {
            Some(tauri::Theme::Dark)
        } else {
            Some(tauri::Theme::Light)
        };
        let _ = window.set_theme(theme);
    }
    // The quick entry box is a transparent window around its card: a
    // material would fill its margin (quick-entry FR-10).
    if window.label() == crate::quick_entry::LABEL {
        return;
    }
    if state.get(window.label()) == Some(Material::Mica) {
        state.set(window.label(), apply(&window, Some(dark)));
    }
}

/// Open or close the web inspector (the app menu's Developer › Toggle
/// developer tools). `open` forces a state; without it the inspector toggles.
#[tauri::command]
pub fn window_devtools(webview: Webview, open: Option<bool>) {
    let show = open.unwrap_or(!webview.is_devtools_open());
    if show {
        webview.open_devtools();
    } else {
        webview.close_devtools();
    }
}

// ── Chat windows ────────────────────────────────────────────────────────────
//
// "Open in › New window" shows one chat in a window of its own. A chat is
// shown in one window at a time: that window views the chat's engine, the
// main window lets go of it and focuses that window instead of showing the
// chat itself. The shell owns the engine: closing the window only detaches it
// and the chat's work goes on (`supervisor::window_gone`;
// docs/features/shell-hosted-engines/spec.md, FR-2).

/// Window labels allow `a-zA-Z0-9-/:_`; chat ids are UUIDs or `chat-…`.
pub fn chat_window_label(chat: &str) -> String {
    let safe: String = chat
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() || c == '-' || c == '_' { c } else { '_' })
        .collect();
    format!("{CHAT_WINDOW_PREFIX}{safe}")
}

pub const CHAT_WINDOW_PREFIX: &str = "chat-";

/// Focus `chat`'s window when it has one; false otherwise.
#[tauri::command]
pub fn chat_window_focus(app: tauri::AppHandle, chat: String) -> bool {
    use tauri::Manager;
    match app.get_webview_window(&chat_window_label(&chat)) {
        Some(window) => {
            let _ = window.unminimize();
            let _ = window.set_focus();
            true
        }
        None => false,
    }
}

/// Show `chat` in a window of its own (or focus the one it has). Async: on
/// Windows a window built from a synchronous command deadlocks.
/// The name windows and the tray show. A debug build (`tauri dev`, `build:dev`)
/// says "Dev", so it is not mistaken for the installed app.
pub fn app_name() -> &'static str {
    if cfg!(debug_assertions) {
        "Evo Harness Dev"
    } else {
        "Evo Harness"
    }
}

#[tauri::command]
pub async fn chat_window_open(app: tauri::AppHandle, chat: String, title: String) -> Result<(), String> {
    use tauri::{WebviewUrl, WebviewWindowBuilder};
    if chat_window_focus(app.clone(), chat.clone()) {
        return Ok(());
    }
    let id = serde_json::to_string(&chat).map_err(|e| e.to_string())?;
    let window = WebviewWindowBuilder::new(&app, chat_window_label(&chat), WebviewUrl::App("index.html".into()))
        .title(if title.trim().is_empty() { app_name().to_string() } else { format!("{title} — {}", app_name()) })
        .inner_size(960.0, 780.0)
        .min_inner_size(520.0, 420.0)
        .decorations(false)
        .transparent(true)
        .shadow(true)
        // Tells the UI which chat this window shows (`src/lib/windows.ts`).
        .initialization_script(format!("window.__EVO_CHAT_WINDOW__ = {id};"))
        .build()
        .map_err(|e| format!("could not open a window: {e}"))?;
    // Same material as the main window; `window_material` reports it.
    use tauri::Manager;
    if let Some(window) = app.get_window(window.label()) {
        dress(&window);
        own_webview_size(&window);
    }
    Ok(())
}

/// Close `chat`'s window, if it has one (the chat was archived or deleted).
#[tauri::command]
pub fn chat_window_close(app: tauri::AppHandle, chat: String) {
    use tauri::Manager;
    if let Some(window) = app.get_webview_window(&chat_window_label(&chat)) {
        let _ = window.destroy();
    }
}
