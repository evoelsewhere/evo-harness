//! Text for a terminal.

use std::io::{IsTerminal, Write};

use serde_json::Value;

/// `text` without control characters, except line ends and tabs. What a model
/// or a tool wrote must not move the cursor, retitle the window or hide a
/// command that waits for approval (NFR-2).
pub fn clean(text: &str) -> String {
    text.chars()
        .filter(|c| matches!(c, '\n' | '\t') || !(c.is_control() || is_reordering(*c)))
        .collect()
}

/// Marks that show text in another order than it has.
fn is_reordering(c: char) -> bool {
    matches!(c, '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
}

/// The first `max` characters of `text` on one line.
pub fn short(text: &str, max: usize) -> String {
    let line = clean(text).split_whitespace().collect::<Vec<_>>().join(" ");
    if line.chars().count() <= max {
        return line;
    }
    let mut cut: String = line.chars().take(max.saturating_sub(1)).collect();
    cut.push('…');
    cut
}

/// An error without the JSON a provider answered with: its message, after what
/// stood before it (`http error 429: …`).
pub fn plain_error(error: &str) -> String {
    let said = error.find('{').and_then(|at| {
        let (before, body) = error.split_at(at);
        let body: Value = serde_json::from_str(body.trim()).ok()?;
        let places = ["/error/message", "/message", "/error"];
        let said = places
            .iter()
            .find_map(|place| body.pointer(place)?.as_str())
            .filter(|said| !said.trim().is_empty())?;
        Some(format!("{before}{said}"))
    });
    said.unwrap_or_else(|| error.to_string())
}

/// A command line or an address without the values that may be secret.
pub fn without_keys(summary: &str) -> String {
    let secret = |name: &str| {
        let name = name.to_lowercase();
        [
            "key",
            "token",
            "secret",
            "password",
            "auth",
            "bearer",
            "credential",
        ]
        .iter()
        .any(|word| name.contains(word))
    };
    // A long run of letters and digits is a key wherever it stands.
    let random = |word: &str| {
        word.len() >= 20
            && word
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '=' | '+' | '~'))
            && word.chars().any(|c| c.is_ascii_digit())
            && word.chars().any(|c| c.is_ascii_alphabetic())
    };
    let mut hide_next = false;
    let mut shown = Vec::new();
    for word in summary.split_whitespace() {
        let hide = std::mem::take(&mut hide_next);
        shown.push(if let Some((scheme, rest)) = word.split_once("://") {
            let (address, query) = rest
                .split_once(['?', '#'])
                .map_or((rest, ""), |(a, _)| (a, "?…"));
            let (host, path) = address.split_at(address.find('/').unwrap_or(address.len()));
            let host = host.rsplit('@').next().unwrap_or(host);
            let path: Vec<&str> = path
                .split('/')
                .map(|part| if random(part) { "…" } else { part })
                .collect();
            format!("{scheme}://{host}{}{query}", path.join("/"))
        } else if let Some((name, _)) = word.split_once('=').filter(|(name, _)| secret(name)) {
            format!("{name}=…")
        } else if (hide && !word.starts_with('-')) || random(word) {
            "…".to_string()
        } else {
            let header = word.eq_ignore_ascii_case("bearer");
            hide_next = header || word.starts_with('-') && secret(word);
            word.to_string()
        });
    }
    shown.join(" ")
}

/// The first `max` characters of `text`, with its line ends.
pub fn short_lines(text: &str, max: usize) -> String {
    match text.char_indices().nth(max) {
        Some((end, _)) => format!("{}…", &text[..end]),
        None => text.to_string(),
    }
}

/// `write a.txt`: a tool and what it works on.
pub fn tool_line(name: &str, args: &Value) -> String {
    let subject = [
        "command",
        "path",
        "file_path",
        "pattern",
        "query",
        "url",
        "description",
        "name",
    ]
    .iter()
    .find_map(|key| args[key].as_str())
    .unwrap_or_default();
    short(&format!("{name} {subject}"), 120)
}

/// Print to standard output. A reader that stopped reading (`evo models |
/// head`) is no error.
pub fn print(text: &str) {
    if std::io::stdout().is_terminal() && crate::pane::above(text) {
        return;
    }
    let mut out = std::io::stdout().lock();
    let _ = out.write_all(text.as_bytes());
    let _ = out.flush();
}

pub fn print_json(value: &Value) {
    print(&format!("{}\n", escaped(&value.to_string())));
}

/// JSON escapes only the first 32 control characters itself. The others can
/// only be inside its strings, where an escape means the same.
fn escaped(json: &str) -> String {
    let mut out = String::with_capacity(json.len());
    for c in json.chars() {
        if c.is_control() || is_reordering(c) {
            out.push_str(&format!("\\u{:04x}", c as u32));
        } else {
            out.push(c);
        }
    }
    out
}

/// A message's text: a string, or its text blocks.
pub fn of_message(message: &Value) -> String {
    match &message["content"] {
        Value::String(text) => text.clone(),
        Value::Array(blocks) => blocks
            .iter()
            .filter_map(|block| block["text"].as_str())
            .collect::<Vec<_>>()
            .join("\n"),
        _ => String::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_providers_json_error_becomes_its_message() {
        let error =
            r#"http error 429: {"type":"error","error":{"type":"x","message":"Limit reached."}}"#;
        assert_eq!(plain_error(error), "http error 429: Limit reached.");
        for same in ["plain", "odd {json", r#"no message {"a":1}"#] {
            assert_eq!(plain_error(same), same);
        }
    }

    #[test]
    fn control_and_reordering_characters_are_removed() {
        assert_eq!(
            clean("a\u{1b}[2Jb\r\nc\td\u{202e}e\u{9b}f"),
            "a[2Jb\nc\tdef"
        );
    }

    #[test]
    fn json_keeps_its_value_without_raw_control_characters() {
        let value = serde_json::json!({"a": "x\u{9b}31m\u{202e}\u{1b}\ny é"});
        let json = escaped(&value.to_string());
        assert!(!json.chars().any(|c| c.is_control() || is_reordering(c)));
        assert_eq!(serde_json::from_str::<Value>(&json).unwrap(), value);
    }

    #[test]
    fn a_tool_line_names_the_subject() {
        let args = serde_json::json!({"command": "ls\n-la"});
        assert_eq!(tool_line("bash", &args), "bash ls -la");
        assert_eq!(tool_line("x", &Value::Null), "x");
    }

    #[test]
    fn short_cuts_by_characters_on_one_line() {
        assert_eq!(short("one\n two", 20), "one two");
        assert_eq!(short("ééééé", 3), "éé…");
    }
}
