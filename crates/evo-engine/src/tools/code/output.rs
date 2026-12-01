//! What the agent reads from a `run_code` call, as pi's codemode shapes it
//! (docs/features/code-mode/spec.md, FR-28, FR-29; pi's
//! `packages/coding-agent/src/extensions/codemode/execute.ts`):
//!
//! ```text
//! Script completed | Script failed
//! Wall time 1.2 seconds
//! Output:
//! <items: texts (with "==> text N/M <==" when several), images with their file>
//! <console_output> … </console_output>
//! Script error: …           (on failure)
//! ```
//!
//! Long text keeps its start and end, and the whole of it goes to a file.
//! Files go to `<system temp>/evo-code/`, written by the engine, never by the
//! program (ADR 0025).

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use base64::Engine as _;
use evo_agent::types::TextContentOrImage;
use evo_ai::types::{ImageContent, ImageContentType};
use serde_json::Value;

use super::runtime::Item;

/// Pi counts a token as four characters.
const CHARS_PER_TOKEN: usize = 4;
/// `max_output_tokens` when the program does not set it.
pub const DEFAULT_MAX_OUTPUT_TOKENS: u64 = 10_000;
/// Temporary files older than this are removed when a run writes one.
const KEEP_FILES: Duration = Duration::from_secs(7 * 24 * 60 * 60);

/// What one run shows.
pub struct Render<'a> {
    pub ok: bool,
    pub wall: Duration,
    /// The program's output in order; console lines among them.
    pub items: &'a [Item],
    /// The returned value or last expression, shown like `text()`.
    pub value: Option<&'a Value>,
    /// The `Script error:` text without its heading (FR-28).
    pub error: Option<String>,
    /// `(name, status)` of each call, in start order.
    pub calls: Vec<(String, &'static str)>,
    pub max_output_tokens: u64,
    /// Lines the engine adds after the output, such as images that
    /// `models.generateImages` returned and the program did not show (FR-32).
    pub notes: Vec<String>,
}

/// The agent's content, and what `details` records about it.
pub struct Shown {
    pub content: Vec<TextContentOrImage>,
    /// The file holding the whole text when it was cut.
    pub output_path: Option<String>,
    /// The line shown before each image, in order.
    pub image_lines: Vec<String>,
}

enum Part {
    Text(String),
    Image { line: String, block: ImageContent },
}

/// A value as text: strings as they are, other values as JSON.
pub fn value_text(value: &Value) -> String {
    match value {
        Value::String(text) => text.clone(),
        other => other.to_string(),
    }
}

pub fn render(run: Render<'_>) -> Shown {
    let mut parts = Vec::new();
    let mut console = Vec::new();
    let mut saved: HashMap<String, String> = HashMap::new();
    let mut image_lines = Vec::new();
    let mut texts = Vec::new();
    for item in run.items {
        match item {
            Item::Text(text) => {
                texts.push(parts.len());
                parts.push(Part::Text(text.clone()));
            }
            Item::Image { data, mime_type } => {
                let line = saved
                    .entry(data.clone())
                    .or_insert_with(|| save_image(data, mime_type))
                    .clone();
                image_lines.push(line.clone());
                parts.push(Part::Image {
                    line,
                    block: ImageContent {
                        kind: ImageContentType,
                        data: data.as_str().into(),
                        mime_type: mime_type.clone(),
                    },
                });
            }
            Item::Console { line, .. } => console.push(line.as_str()),
        }
    }
    if let Some(value) = run.value {
        texts.push(parts.len());
        parts.push(Part::Text(value_text(value)));
    }
    if texts.len() > 1 {
        let total = texts.len();
        for (index, at) in texts.iter().enumerate() {
            if let Part::Text(text) = &mut parts[*at] {
                *text = format!("==> text {}/{total} <==\n{text}", index + 1);
            }
        }
    }
    if !console.is_empty() {
        parts.push(Part::Text(format!(
            "<console_output>\n{}\n</console_output>",
            console.join("\n")
        )));
    }
    for note in &run.notes {
        parts.push(Part::Text(note.clone()));
    }

    let mut output_path = None;
    let budget = (run.max_output_tokens as usize).saturating_mul(CHARS_PER_TOKEN);
    let combined = parts
        .iter()
        .filter_map(|part| match part {
            Part::Text(text) => Some(text.as_str()),
            Part::Image { .. } => None,
        })
        .collect::<Vec<_>>()
        .join("\n");
    let length = combined.chars().count();
    if length > budget {
        let head: String = combined.chars().take(budget / 2).collect();
        let tail: String = combined
            .chars()
            .skip(length - (budget - budget / 2))
            .collect();
        let mut text = format!(
            "Warning: truncated output (original token count: {})\nTotal output lines: {}\n\n{head}…{} tokens truncated…{tail}",
            length.div_ceil(CHARS_PER_TOKEN),
            combined.split('\n').count(),
            (length - budget).div_ceil(CHARS_PER_TOKEN),
        );
        match write_file("output.txt", combined.as_bytes()) {
            Ok(path) => {
                text.push_str(&format!(
                    "\n\n[Full output: {} (read with offset/limit)]",
                    path.display()
                ));
                output_path = Some(path.display().to_string());
            }
            Err(error) => text.push_str(&format!("\n\n[Could not save the full output: {error}]")),
        }
        let images: Vec<Part> = parts
            .into_iter()
            .filter(|part| matches!(part, Part::Image { .. }))
            .collect();
        parts = std::iter::once(Part::Text(text)).chain(images).collect();
    }

    if let Some(error) = run.error {
        let calls = if run.calls.is_empty() {
            "No tool calls were made.".to_owned()
        } else {
            format!(
                "Tool calls made before the failure (they are not undone): {}",
                run.calls
                    .iter()
                    .map(|(name, status)| format!("{name} ({status})"))
                    .collect::<Vec<_>>()
                    .join(", ")
            )
        };
        parts.push(Part::Text(format!("Script error:\n{error}\n\n{calls}")));
    }

    let mut content = vec![TextContentOrImage::text(format!(
        "{}\nWall time {:.1} seconds\nOutput:\n",
        if run.ok {
            "Script completed"
        } else {
            "Script failed"
        },
        run.wall.as_secs_f64()
    ))];
    for part in parts {
        match part {
            Part::Text(text) => content.push(TextContentOrImage::text(text)),
            Part::Image { line, block } => {
                content.push(TextContentOrImage::text(line));
                content.push(TextContentOrImage::Image(block));
            }
        }
    }
    Shown {
        content,
        output_path,
        image_lines,
    }
}

/// Save an image and give the line shown before it.
fn save_image(data: &str, mime_type: &str) -> String {
    let bytes = match base64::engine::general_purpose::STANDARD.decode(data.trim()) {
        Ok(bytes) => bytes,
        Err(error) => return format!("[Image ({mime_type}) could not be saved: {error}]"),
    };
    let kind = format!("{mime_type}, {}", format_size(bytes.len()));
    let extension = match mime_type {
        "image/png" => "png",
        "image/jpeg" => "jpg",
        "image/gif" => "gif",
        "image/webp" => "webp",
        _ => "bin",
    };
    match write_file(&format!("image.{extension}"), &bytes) {
        Ok(path) => format!("[Image saved to {} ({kind})]", path.display()),
        Err(error) => format!("[Image ({kind}) could not be saved: {error}]"),
    }
}

/// Pi's `formatSize`: `12B`, `3.4KB`, `5.6MB`.
pub fn format_size(bytes: usize) -> String {
    if bytes < 1024 {
        format!("{bytes}B")
    } else if bytes < 1024 * 1024 {
        format!("{:.1}KB", bytes as f64 / 1024.0)
    } else {
        format!("{:.1}MB", bytes as f64 / (1024.0 * 1024.0))
    }
}

/// The folder temporary files go to.
pub fn folder() -> PathBuf {
    std::env::temp_dir().join("evo-code")
}

/// Write `bytes` to a new file named `<unique>-<name>` in [`folder`],
/// removing files older than a week first.
fn write_file(name: &str, bytes: &[u8]) -> Result<PathBuf, String> {
    static NEXT: AtomicU64 = AtomicU64::new(1);
    let dir = folder();
    std::fs::create_dir_all(&dir).map_err(|error| error.to_string())?;
    prune(&dir);
    let millis = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_millis());
    let path = dir.join(format!(
        "{millis:x}-{}-{:x}-{name}",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    ));
    std::fs::write(&path, bytes).map_err(|error| error.to_string())?;
    Ok(path)
}

fn prune(dir: &std::path::Path) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let old = entry
            .metadata()
            .and_then(|meta| meta.modified())
            .ok()
            .and_then(|modified| modified.elapsed().ok())
            .is_some_and(|age| age > KEEP_FILES);
        if old {
            let _ = std::fs::remove_file(entry.path());
        }
    }
}
