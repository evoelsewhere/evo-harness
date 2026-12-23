//! A reply's Markdown as styled terminal text, line by line while it comes
//! (FR-24). Also the engine's `evo-ui` blocks, which the app draws: a table
//! is a table here too, and what needs a click is only named.

use serde_json::Value;
use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};

use crate::highlight::{self, Kind};
use crate::{theme, ui};

const BOLD: u16 = 1;
const ITALIC: u16 = 2;
const CODE: u16 = 4;
const DIM: u16 = 8;
const ACCENT: u16 = 16;
const GOOD: u16 = 32;
const WARN: u16 = 64;
const BAD: u16 = 128;
const KEYWORD: u16 = 256;
const STRING: u16 = 512;
const NUMBER: u16 = 1024;
const COMMENT: u16 = 2048;
const FUNCTION: u16 = 4096;
const BORDER: u16 = 8192;

/// Characters with their styles.
type Cells = Vec<(char, u16)>;

/// Longer lines, and marks nested deeper, stay as they are written.
const MAX_LINE: usize = 4_000;
const MAX_DEPTH: usize = 6;

#[derive(Default)]
pub struct Markdown {
    /// The line that has not ended.
    open: String,
    fence: Option<Fence>,
    /// Lines that may be a table.
    table: Vec<String>,
    /// Whether the last line shown was empty; at the start it counts as such.
    text_before: bool,
}

struct Fence {
    mark: String,
    language: String,
    /// The lines of an `evo-ui` block, drawn as a whole.
    block: Option<String>,
}

impl Markdown {
    /// Take in clean text; the lines that are complete, ready to print.
    pub fn push(&mut self, text: &str) -> String {
        self.open.push_str(text);
        // `open` never holds a line end: a long line is not searched again.
        if !text.contains('\n') {
            return String::new();
        }
        let mut shown = String::new();
        while let Some(end) = self.open.find('\n') {
            let line: String = self.open.drain(..=end).collect();
            self.line(line.trim_end(), &mut shown);
        }
        shown
    }

    /// The end of the text: what is left.
    pub fn finish(&mut self) -> String {
        let mut shown = String::new();
        let open = std::mem::take(&mut self.open);
        if !open.trim().is_empty() {
            self.line(open.trim_end(), &mut shown);
        }
        self.end_table(&mut shown);
        if let Some(Fence {
            block: Some(block), ..
        }) = self.fence.take()
        {
            shown.push_str(&draw(&block));
        }
        self.text_before = false;
        shown
    }

    /// The line that is written now, as it will look: at most the last
    /// `most` rows. Empty while it cannot be told what it becomes.
    pub fn preview(&self, most: usize) -> Vec<String> {
        // Drawn again with every piece: too slow for a line without an end.
        if self.open.len() > 16_000 {
            return Vec::new();
        }
        let open = self.open.trim_end().replace('\t', "    ");
        let shown = match &self.fence {
            _ if open.is_empty() => return Vec::new(),
            Some(fence) if fence.block.is_some() || open.trim_start().starts_with(&fence.mark) => {
                return Vec::new()
            }
            Some(fence) => code(&open, &fence.language),
            None if open.trim_start().starts_with(['|', '`', '~']) => return Vec::new(),
            None => paragraph(&open),
        };
        let rows: Vec<String> = shown.lines().map(str::to_string).collect();
        rows[rows.len().saturating_sub(most)..].to_vec()
    }

    fn line(&mut self, line: &str, shown: &mut String) {
        // A tab would move the cursor past the width that was counted.
        let line = &line.replace('\t', "    ");
        let trimmed = line.trim_start();
        if let Some(fence) = &mut self.fence {
            if trimmed.starts_with(&fence.mark) && trimmed.trim_matches(['`', '~']).is_empty() {
                if let Some(Fence {
                    block: Some(block), ..
                }) = self.fence.take()
                {
                    shown.push_str(&draw(&block));
                }
            } else if let Some(block) = &mut fence.block {
                block.push_str(line);
                block.push('\n');
            } else {
                shown.push_str(&code(line, &fence.language));
            }
            return;
        }
        if trimmed.starts_with('|') {
            self.table.push(trimmed.to_string());
            return;
        }
        self.end_table(shown);
        if trimmed.is_empty() {
            if std::mem::take(&mut self.text_before) {
                shown.push('\n');
            }
            return;
        }
        self.text_before = true;
        let tick = trimmed.chars().next().unwrap_or(' ');
        let marks = trimmed.chars().take_while(|c| *c == tick).count();
        if matches!(tick, '`' | '~') && marks >= 3 && !trimmed[marks..].contains('`') {
            let language = trimmed[marks..].trim();
            let block = (language == "evo-ui").then(String::new);
            if block.is_none() && !language.is_empty() {
                shown.push_str(&format!("  {}\n", styled(&plain(language, DIM))));
            }
            let mark = trimmed[..marks].to_string();
            let language = language.to_lowercase();
            self.fence = Some(Fence {
                mark,
                language,
                block,
            });
            return;
        }
        shown.push_str(&paragraph(line));
    }

    fn end_table(&mut self, shown: &mut String) {
        let lines = std::mem::take(&mut self.table);
        if lines.is_empty() {
            return;
        }
        self.text_before = true;
        let rows: Vec<Vec<String>> = lines.iter().map(|line| split_row(line)).collect();
        let is_rule = |cell: &String| {
            cell.contains('-') && cell.chars().all(|c| matches!(c, '-' | ':' | ' '))
        };
        if rows.len() < 2 || !rows[1].iter().all(is_rule) {
            for line in lines {
                shown.push_str(&paragraph(&line));
            }
            return;
        }
        let right = rows[1]
            .iter()
            .map(|cell| cell.trim().ends_with(':') && !cell.trim().starts_with(':'))
            .collect::<Vec<bool>>();
        let cells =
            |row: &Vec<String>, style| row.iter().map(|c| inline(c.trim(), style, 0)).collect();
        let head = cells(&rows[0], BOLD);
        let body: Vec<Vec<Cells>> = rows[2..].iter().map(|row| cells(row, 0)).collect();
        shown.push_str(&table(head, body, &right));
    }
}

/// The cells of `| a | b |`; `\|` and a mark inside code stay in a cell.
fn split_row(line: &str) -> Vec<String> {
    let line = line.trim().trim_start_matches('|');
    let mut cells = vec![String::new()];
    let (mut escaped, mut code) = (false, false);
    for c in line.chars() {
        let last = cells.len() - 1;
        match c {
            '|' if escaped => {
                cells[last].pop();
                cells[last].push('|');
            }
            '|' if !code => cells.push(String::new()),
            _ => cells[last].push(c),
        }
        code ^= c == '`' && !escaped;
        escaped = c == '\\' && !escaped;
    }
    if cells.len() > 1 && cells.last().is_some_and(|cell| cell.trim().is_empty()) {
        cells.pop();
    }
    cells
}

/// A line of text outside code and tables.
fn paragraph(line: &str) -> String {
    let trimmed = line.trim_start();
    let indent = (line.len() - trimmed.len()).min(12);
    let hashes = trimmed.chars().take_while(|c| *c == '#').count();
    if (1..=6).contains(&hashes) && trimmed[hashes..].starts_with(' ') {
        let title = trimmed[hashes..].trim().trim_end_matches('#').trim_end();
        return block(&inline(title, BOLD, 0), "", "");
    }
    let bare: String = trimmed.chars().filter(|c| *c != ' ').collect();
    if bare.len() >= 3
        && ["-", "*", "_"]
            .iter()
            .any(|m| bare.replace(m, "").is_empty())
    {
        return format!(
            "{}\n",
            styled(&plain(&"─".repeat(ui::width().min(40)), BORDER))
        );
    }
    if let Some(quoted) = trimmed.strip_prefix('>') {
        let bar = styled(&plain("│ ", BORDER));
        return block(&inline(quoted.trim_start(), DIM, 0), &bar, &bar);
    }
    let digits = trimmed.chars().take_while(char::is_ascii_digit).count();
    let (mark, rest) = if let Some(rest) = ["- ", "* ", "+ "]
        .iter()
        .find_map(|m| trimmed.strip_prefix(m))
    {
        match (rest.strip_prefix("[ ] "), rest.strip_prefix("[x] ")) {
            (Some(rest), _) => ("☐ ".to_string(), rest),
            (_, Some(rest)) => ("☑ ".to_string(), rest),
            _ => ("• ".to_string(), rest),
        }
    } else if (1..=9).contains(&digits)
        && [". ", ") "]
            .iter()
            .any(|m| trimmed[digits..].starts_with(m))
    {
        (trimmed[..digits + 2].to_string(), &trimmed[digits + 2..])
    } else {
        let space = " ".repeat(if indent >= 2 { indent } else { 0 });
        return block(&inline(trimmed, 0, 0), &space, &space);
    };
    let first = format!("{}{}", " ".repeat(indent), styled(&plain(&mark, DIM)));
    let rest_indent = " ".repeat(indent + mark.width());
    block(&inline(rest.trim_start(), 0, 0), &first, &rest_indent)
}

fn plain(text: &str, style: u16) -> Cells {
    text.chars().map(|c| (c, style)).collect()
}

/// The marks inside a line: emphasis, code and links.
fn inline(text: &str, style: u16, depth: usize) -> Cells {
    let chars: Vec<char> = text.chars().collect();
    if depth > MAX_DEPTH || chars.len() > MAX_LINE {
        return plain(text, style);
    }
    let mut cells = Cells::new();
    let mut at = 0;
    let part = |from: usize, to: usize| chars[from..to].iter().collect::<String>();
    // Where `mark` closes what opened before `from`.
    let close = |mark: &[char], from: usize| {
        (from + 1..=chars.len().saturating_sub(mark.len())).find(|&end| {
            chars[end..].starts_with(mark)
                && !chars[end - 1].is_whitespace()
                && (mark[0] == '`' || chars[end - 1] != '\\')
                && chars.get(end + mark.len()) != Some(&mark[0])
        })
    };
    while at < chars.len() {
        let c = chars[at];
        let next = chars.get(at + 1).copied().unwrap_or(' ');
        if c == '\\' && next.is_ascii_punctuation() {
            cells.push((next, style));
            at += 2;
            continue;
        }
        if c == '`' {
            let marks = chars[at..].iter().take_while(|c| **c == '`').count();
            if let Some(end) = close(&chars[at..at + marks], at + marks) {
                let code = part(at + marks, end);
                cells.extend(plain(code.trim(), style | CODE));
                at = end + marks;
                continue;
            }
        }
        let word_before = at > 0 && chars[at - 1].is_alphanumeric();
        if matches!(c, '*' | '_' | '~') && !(c == '_' && word_before) {
            let double = next == c;
            let marks = 1 + usize::from(double);
            let opens = chars.get(at + marks).is_some_and(|c| !c.is_whitespace());
            if opens && (double || c != '~') {
                if let Some(end) = close(&chars[at..at + marks], at + marks) {
                    let more = match (c, double) {
                        ('~', _) => DIM,
                        (_, true) => BOLD,
                        _ => ITALIC,
                    };
                    cells.extend(inline(&part(at + marks, end), style | more, depth + 1));
                    at = end + marks;
                    continue;
                }
            }
        }
        if c == '[' {
            // The bracket that closes this one, not a later link's.
            let mut open = 0;
            let middle = (at..chars.len())
                .find(|&i| {
                    open += i32::from(chars[i] == '[') - i32::from(chars[i] == ']');
                    open == 0
                })
                .filter(|&i| chars.get(i + 1) == Some(&'('));
            let end = middle.and_then(|m| (m + 2..chars.len()).find(|&i| chars[i] == ')'));
            if let (Some(middle), Some(end)) = (middle, end) {
                let (label, target) = (part(at + 1, middle), part(middle + 2, end));
                cells.extend(inline(&label, style | ACCENT, depth + 1));
                // Where a link goes is never hidden.
                if label != target {
                    cells.extend(plain(&format!(" ({target})"), DIM));
                }
                at = end + 1;
                continue;
            }
        }
        cells.push((c, style));
        at += 1;
    }
    cells
}

fn wide(cells: &[(char, u16)]) -> usize {
    cells.iter().map(|(c, _)| c.width().unwrap_or(0)).sum()
}

/// `cells` in lines of at most `columns`, broken between words.
fn wrap(cells: &[(char, u16)], columns: usize) -> Vec<Cells> {
    let mut lines = vec![Cells::new()];
    let mut used = 0;
    for word in cells.split_inclusive(|(c, _)| *c == ' ') {
        let bare = wide(word) - usize::from(word.last().is_some_and(|(c, _)| *c == ' '));
        if used > 0 && used + bare > columns {
            lines.push(Cells::new());
            used = 0;
        }
        for cell in word {
            let size = cell.0.width().unwrap_or(0);
            if used + size > columns {
                if cell.0 == ' ' {
                    continue;
                }
                lines.push(Cells::new());
                used = 0;
            }
            used += size;
            lines.last_mut().expect("never empty").push(*cell);
        }
    }
    for line in &mut lines {
        while line.last().is_some_and(|(c, _)| *c == ' ') {
            line.pop();
        }
    }
    lines
}

/// Wrapped text whose first line starts with `first` and the others with
/// `rest`, which take as many columns.
fn block(cells: &[(char, u16)], first: &str, rest: &str) -> String {
    let indent = without_codes(rest).width();
    let lines = wrap(cells, ui::width().saturating_sub(indent).max(10));
    let mut shown = String::new();
    for (at, line) in lines.iter().enumerate() {
        shown.push_str(if at == 0 { first } else { rest });
        shown.push_str(&styled(line));
        shown.push('\n');
    }
    shown
}

/// `text` in lines of at most `columns`, broken between words.
pub fn lines(text: &str, columns: usize) -> Vec<String> {
    let text = text.replace('\t', "    ");
    let lines = text
        .lines()
        .flat_map(|line| wrap(&plain(line, 0), columns.max(1)));
    lines
        .map(|cells| cells.iter().map(|(c, _)| c).collect())
        .collect()
}

/// A line of code, after a bar that sets it apart.
fn code(line: &str, language: &str) -> String {
    let cells: Cells = highlight::parts(line, language)
        .into_iter()
        .map(|(c, kind)| {
            let style = match kind {
                Kind::Plain => 0,
                Kind::Keyword => KEYWORD,
                Kind::Text => STRING,
                Kind::Number => NUMBER,
                Kind::Comment => COMMENT,
                Kind::Function => FUNCTION,
            };
            (c, style)
        })
        .collect();
    format!("  {}\n", styled(&cells))
}

/// `text` without the terminal's codes.
pub fn without_codes(text: &str) -> String {
    let mut parts = text.split('\u{1b}');
    let first = parts.next().unwrap_or_default().to_string();
    parts.fold(first, |all, part| {
        all + part.split_once('m').map_or("", |(_, rest)| rest)
    })
}

/// `cells` with the terminal's codes.
fn styled(cells: &[(char, u16)]) -> String {
    let mut shown = String::new();
    for run in cells.chunk_by(|a, b| a.1 == b.1) {
        let style = run[0].1;
        let palette = theme::now();
        let mut codes = Vec::new();
        for (bit, code) in [(BOLD, "1"), (ITALIC, "3")] {
            if style & bit != 0 {
                codes.push(code.to_string());
            }
        }
        if style & CODE != 0 {
            codes.push(theme::behind(palette.surface));
            if style & !(CODE | BOLD | ITALIC) == 0 {
                codes.push(theme::text(palette.text));
            }
        }
        for (bit, color) in [
            (DIM, palette.muted),
            (ACCENT, palette.accent),
            (GOOD, palette.good),
            (WARN, palette.warn),
            (BAD, palette.bad),
            (KEYWORD, palette.keyword),
            (STRING, palette.string),
            (NUMBER, palette.number),
            (COMMENT, palette.comment),
            (FUNCTION, palette.function),
            (BORDER, palette.border),
        ] {
            if style & bit != 0 {
                codes.push(theme::text(color));
            }
        }
        let text = run.iter().map(|(c, _)| c);
        if codes.is_empty() {
            shown.extend(text);
        } else {
            shown.push_str(&format!("\u{1b}[{}m", codes.join(";")));
            shown.extend(text);
            shown.push_str("\u{1b}[0m");
        }
    }
    shown
}

/// A table; its cells wrap when it is wider than the terminal.
fn table(head: Vec<Cells>, body: Vec<Vec<Cells>>, right: &[bool]) -> String {
    let columns = head.len();
    let mut widths: Vec<usize> = (0..columns)
        .map(|at| {
            let all = std::iter::once(&head).chain(&body);
            all.map(|row| row.get(at).map_or(0, |cell| wide(cell)))
                .max()
                .unwrap_or(0)
                .max(1)
        })
        .collect();
    let room = ui::width().saturating_sub(3 * columns.saturating_sub(1));
    while widths.iter().sum::<usize>() > room {
        let Some(widest) = widths.iter_mut().max().filter(|width| **width > 6) else {
            break;
        };
        *widest -= 1;
    }
    let bar = styled(&plain(" │ ", BORDER));
    let row = |cells: &[Cells]| {
        let empty = Cells::new();
        let wrapped: Vec<Vec<Cells>> = (0..columns)
            .map(|at| wrap(cells.get(at).unwrap_or(&empty), widths[at]))
            .collect();
        let height = wrapped.iter().map(Vec::len).max().unwrap_or(1);
        let mut shown = String::new();
        for line in 0..height {
            let parts: Vec<String> = wrapped
                .iter()
                .enumerate()
                .map(|(at, lines)| {
                    let cell = lines.get(line).unwrap_or(&empty);
                    let space = " ".repeat(widths[at].saturating_sub(wide(cell)));
                    match right.get(at) {
                        Some(true) => space + &styled(cell),
                        _ => styled(cell) + &space,
                    }
                })
                .collect();
            shown.push_str(parts.join(&bar).trim_end());
            shown.push('\n');
        }
        shown
    };
    let rule: Vec<String> = widths.iter().map(|width| "─".repeat(*width)).collect();
    let mut shown = row(&head);
    shown.push_str(&format!("{}\n", styled(&plain(&rule.join("─┼─"), BORDER))));
    let rows: Vec<String> = body.iter().map(|cells| row(cells)).collect();
    // Rows of several lines need something between them.
    let apart = rows.iter().any(|row| row.matches('\n').count() > 1);
    let between = if apart {
        format!("{}\n", styled(&plain(&rule.join("─┼─"), BORDER)))
    } else {
        String::new()
    };
    shown.push_str(&rows.join(&between));
    shown
}

// ── evo-ui blocks ────────────────────────────────────────────────────────────

/// An `evo-ui` block; what cannot be read is shown as written.
fn draw(source: &str) -> String {
    let as_written = || -> String { source.lines().map(|line| code(line, "json")).collect() };
    let Ok(ui) = serde_json::from_str::<Value>(source) else {
        return as_written();
    };
    let string = |value: &Value, key: &str| value[key].as_str().unwrap_or_default().to_string();
    let items = ui["items"].as_array().cloned().unwrap_or_default();
    let list = |value: &Value| value.as_array().cloned().unwrap_or_default();
    let mut shown = match ui["type"].as_str() {
        Some("table") => {
            let columns = list(&ui["columns"]);
            let head = columns
                .iter()
                .map(|c| {
                    plain(
                        c["label"].as_str().or(c["key"].as_str()).unwrap_or(""),
                        BOLD,
                    )
                })
                .collect();
            let right: Vec<bool> = columns.iter().map(|c| c["align"] == "right").collect();
            let row = |row: &Value| {
                let cell = |c: &Value| inline(&value(&row[string(c, "key")], &c["format"]), 0, 0);
                columns.iter().map(cell).collect()
            };
            table(head, list(&ui["rows"]).iter().map(row).collect(), &right)
        }
        Some("stats") => {
            let row = |item: &Value| {
                let mut note = string(item, "hint");
                if let Some(delta) = item["delta"].as_f64() {
                    let format = if item["deltaFormat"].is_null() {
                        &item["format"]
                    } else {
                        &item["deltaFormat"]
                    };
                    let sign = if delta > 0.0 { "+" } else { "" };
                    note = format!("{sign}{} {note}", value(&item["delta"], format));
                }
                vec![
                    plain(&string(item, "label"), DIM),
                    plain(&value(&item["value"], &item["format"]), BOLD),
                    plain(note.trim(), DIM),
                ]
            };
            aligned(items.iter().map(row).collect())
        }
        Some("bars") => {
            let number = |item: &Value| item["value"].as_f64().unwrap_or(0.0);
            let largest = items.iter().map(number).fold(0.0, f64::max);
            let full = ui["max"].as_f64().unwrap_or(largest).max(f64::MIN_POSITIVE);
            let row = |item: &Value| {
                let size = (number(item) / full * 24.0).clamp(0.0, 24.0).round() as usize;
                vec![
                    plain(&string(item, "label"), 0),
                    plain(&"█".repeat(size), ACCENT),
                    plain(&value(&item["value"], &ui["format"]), BOLD),
                ]
            };
            aligned(items.iter().map(row).collect())
        }
        Some("steps") => items
            .iter()
            .map(|item| {
                let (mark, style) = step(item["status"].as_str().unwrap_or("todo"));
                let mut line = inline(&string(item, "title"), 0, 0);
                let detail = string(item, "detail");
                if !detail.is_empty() {
                    line.extend(plain(&format!("  {detail}"), DIM));
                }
                block(&line, &format!("{} ", styled(&plain(mark, style))), "  ")
            })
            .collect(),
        Some("callout") => {
            let (mark, style) = match ui["tone"].as_str() {
                Some("success") => ("✓", GOOD),
                Some("warning") => ("!", WARN),
                Some("error") => ("✗", BAD),
                _ => ("i", ACCENT),
            };
            let mut line = plain(&string(&ui, "title"), BOLD | style);
            if !line.is_empty() {
                line.extend(plain(" ", 0));
            }
            line.extend(inline(&string(&ui, "text"), 0, 0));
            return block(&line, &format!("{} ", styled(&plain(mark, style))), "  ");
        }
        Some("chart") => {
            let x = list(&ui["x"]);
            let row = |series: &Value| {
                let numbers: Vec<Option<f64>> =
                    list(&series["values"]).iter().map(Value::as_f64).collect();
                let known = || numbers.iter().flatten().copied();
                let (low, high) = (
                    known().fold(0.0, f64::min),
                    known().fold(f64::MIN, f64::max),
                );
                let bar = |number: &Option<f64>| {
                    let level = |n: f64| (n - low) / (high - low).max(f64::MIN_POSITIVE) * 7.0;
                    number.map_or(' ', |n| {
                        ['▁', '▂', '▃', '▄', '▅', '▆', '▇', '█'][level(n).clamp(0.0, 7.0) as usize]
                    })
                };
                let line: String = numbers.iter().map(bar).collect();
                let most = if numbers.is_empty() {
                    String::new()
                } else {
                    format!("up to {}", value(&Value::from(high), &ui["format"]))
                };
                vec![
                    plain(&string(series, "name"), 0),
                    plain(&line, ACCENT),
                    plain(&most, DIM),
                ]
            };
            let mut shown = aligned(list(&ui["series"]).iter().map(row).collect());
            if let (Some(first), Some(last)) = (x.first(), x.last()) {
                let range = format!(
                    "{} – {}",
                    value(first, &Value::Null),
                    value(last, &Value::Null)
                );
                shown.push_str(&block(&plain(&range, DIM), "", ""));
            }
            shown
        }
        // Buttons: there is nothing to click here.
        Some("actions") => {
            let labels: Vec<String> = items.iter().map(|item| string(item, "label")).collect();
            return block(
                &plain(&format!("Next: {}", labels.join(" · ")), DIM),
                "",
                "",
            );
        }
        _ => return as_written(),
    };
    if let Some(title) = ui["title"].as_str() {
        shown = block(&plain(title, BOLD), "", "") + &shown;
    }
    if let Some(source) = ui["source"].as_str() {
        shown.push_str(&block(&plain(source, DIM), "", ""));
    }
    shown
}

/// The mark of a step or a to-do.
pub fn step(status: &str) -> (&'static str, u16) {
    match status {
        "done" | "completed" => ("✓", GOOD),
        "current" | "in_progress" => ("▸", ACCENT),
        "failed" => ("✗", BAD),
        "skipped" | "cancelled" => ("–", DIM),
        _ => ("○", DIM),
    }
}

/// A to-do list of the agent's.
pub fn todos(items: &[Value]) -> String {
    items
        .iter()
        .map(|item| {
            let status = item["status"].as_str().unwrap_or("pending");
            let (mark, style) = step(status);
            let text = crate::text::short(item["content"].as_str().unwrap_or_default(), 200);
            let style_of_text = if matches!(status, "done" | "completed") {
                DIM
            } else {
                0
            };
            block(
                &plain(&text, style_of_text),
                &format!("  {} ", styled(&plain(mark, style))),
                "    ",
            )
        })
        .collect()
}

/// Rows in columns, without lines between them.
fn aligned(rows: Vec<Vec<Cells>>) -> String {
    let columns = rows.iter().map(Vec::len).max().unwrap_or(0);
    let widest = |at: usize| rows.iter().map(|row| wide(&row[at])).max().unwrap_or(0);
    let widths: Vec<usize> = (0..columns).map(widest).collect();
    rows.iter()
        .map(|row| {
            let cells: Vec<String> = row
                .iter()
                .zip(&widths)
                .map(|(cell, width)| styled(cell) + &" ".repeat(width - wide(cell)))
                .collect();
            format!("{}\n", cells.join("  ").trim_end())
        })
        .collect()
}

/// A raw value in one of the engine's formats (`ui_guide/formats.md`).
fn value(raw: &Value, format: &Value) -> String {
    let Some(number) = raw.as_f64() else {
        return match raw {
            Value::String(text) => text.clone(),
            Value::Null => String::new(),
            other => other.to_string(),
        };
    };
    if let Some(currency) = format["currency"].as_str() {
        let sign = if number < 0.0 { "-" } else { "" };
        let mark = match currency {
            "USD" => "$".to_string(),
            "EUR" => "€".to_string(),
            "GBP" => "£".to_string(),
            other => format!("{other} "),
        };
        return format!("{sign}{mark}{}", grouped(number.abs(), 2));
    }
    match format.as_str() {
        Some("percent") => format!("{}%", grouped(number, 1)),
        Some("compact") => ui::count(number),
        Some("bytes") => match number.abs() {
            n if n >= 1024f64.powi(3) => format!("{:.1} GB", number / 1024f64.powi(3)),
            n if n >= 1024f64.powi(2) => format!("{:.1} MB", number / 1024f64.powi(2)),
            n if n >= 1024.0 => format!("{:.1} KB", number / 1024.0),
            _ => format!("{number:.0} B"),
        },
        Some("duration") if number.abs() < 1.0 => format!("{:.0}ms", number * 1000.0),
        Some("duration") if number.abs() < 60.0 => format!("{}s", grouped(number, 1)),
        Some("duration") => ui::seconds(std::time::Duration::from_secs_f64(number.abs().min(1e12))),
        _ => grouped(number, 2),
    }
}

/// `1,234.5`: at most `digits` after the point, without zeros at the end.
fn grouped(number: f64, digits: usize) -> String {
    let text = format!("{:.digits$}", number.abs());
    let (whole, part) = text.split_once('.').unwrap_or((&text, ""));
    let mut shown = String::from(if number < 0.0 { "-" } else { "" });
    for (at, digit) in whole.chars().enumerate() {
        if at > 0 && (whole.len() - at) % 3 == 0 {
            shown.push(',');
        }
        shown.push(digit);
    }
    let part = part.trim_end_matches('0');
    if !part.is_empty() {
        shown.push_str(&format!(".{part}"));
    }
    shown
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui::Style;

    /// The styles that [`ui`] has too: the two must look alike.
    const SHARED: [(u16, Style); 5] = [
        (DIM, Style::Dim),
        (ACCENT, Style::Accent),
        (GOOD, Style::Good),
        (WARN, Style::Warn),
        (BAD, Style::Bad),
    ];

    /// What is shown, without the codes.
    fn shown(text: &str) -> String {
        let mut markdown = Markdown::default();
        let all = markdown.push(text) + &markdown.finish();
        without_codes(&all)
    }

    #[test]
    fn marks_become_styles() {
        assert_eq!(
            shown("## A **b** `c`\n\n\n- one\n1. two"),
            "A b c\n\n• one\n1. two\n"
        );
        assert_eq!(styled(&inline("a **b**", 0, 0)), "a \u{1b}[1mb\u{1b}[0m");
        for (bit, style) in SHARED {
            assert_eq!(styled(&plain("x", bit)), ui::paint_if(true, style, "x"));
        }
    }

    #[test]
    fn text_that_only_looks_like_marks_stays() {
        for text in [
            "2 * 3 * 4",
            "snake_case_name",
            "a ** b",
            "`open",
            "[x] y",
            "~/dir",
            "**",
            "*",
        ] {
            assert_eq!(shown(text), format!("{text}\n"), "{text}");
        }
        assert_eq!(shown("`a*b*c` and \\*d\\*"), "a*b*c and *d*\n");
    }

    #[test]
    fn a_link_shows_where_it_goes() {
        assert_eq!(
            shown("[bank](https://evil.test)"),
            "bank (https://evil.test)\n"
        );
        assert_eq!(shown("([1, 2] = 3) in [a](b)"), "([1, 2] = 3) in a (b)\n");
    }

    #[test]
    fn code_is_kept_as_written() {
        assert_eq!(
            shown("```py\n# **x**\n  y | z\n```\nend"),
            "  py\n  # **x**\n    y | z\nend\n"
        );
        // A block that never ends, and one in pieces.
        assert_eq!(shown("```\nlast"), "  last\n");
        let mut markdown = Markdown::default();
        let parts: String = ["`", "``\na", "\n``", "`\n**b", "**\n"]
            .iter()
            .map(|p| markdown.push(p))
            .collect();
        assert_eq!(without_codes(&parts), "  a\nb\n");
    }

    #[test]
    fn tables_line_up() {
        let table = "| Name | N |\n|---|---:|\n| `a|b` | 10 |\n| 日本 | 2 |\n";
        assert_eq!(shown(table), "Name │  N\n─────┼───\na|b  │ 10\n日本 │  2\n");
        assert_eq!(shown("| not a table"), "| not a table\n");
        let long = format!("|a|b|\n|-|-|\n|{}|x|\n", "word ".repeat(60));
        assert!(shown(&long).lines().all(|line| line.width() <= ui::width()));
    }

    #[test]
    fn long_text_wraps_under_its_mark() {
        let text = shown(&format!("- {}", "word ".repeat(40)));
        let lines: Vec<&str> = text.lines().collect();
        assert!(lines.len() > 1 && lines[1].starts_with("  word"), "{text}");
        assert!(
            lines.iter().all(|line| line.width() <= ui::width()),
            "{text}"
        );
        assert_eq!(shown(&"x".repeat(300)).replace('\n', "").len(), 300);
    }

    #[test]
    fn hostile_text_ends_soon() {
        let start = std::time::Instant::now();
        for text in [
            "*".repeat(50_000),
            "[".repeat(50_000),
            "**a ".repeat(900),
            "`".repeat(3_999),
            "[](".repeat(1_300),
        ] {
            shown(&text);
        }
        assert!(start.elapsed().as_secs() < 5);
    }

    #[test]
    fn every_block_of_the_engines_guide_is_drawn() {
        let guide = concat!(
            include_str!("../../evo-engine/src/tools/ui_guide/stats.md"),
            include_str!("../../evo-engine/src/tools/ui_guide/bars.md"),
            include_str!("../../evo-engine/src/tools/ui_guide/chart.md"),
            include_str!("../../evo-engine/src/tools/ui_guide/table.md"),
            include_str!("../../evo-engine/src/tools/ui_guide/steps.md"),
            include_str!("../../evo-engine/src/tools/ui_guide/callout.md"),
            include_str!("../../evo-engine/src/tools/ui_guide/actions.md"),
        );
        let all = shown(guide);
        assert!(!all.contains("\"type\""), "{all}");
        for part in [
            "$1,172.98",
            "3.2B",
            "-12.5%",
            "1m 14s",
            "✓ Build",
            "! Missing data",
            "up to 41.0k",
            "Next: ",
        ] {
            assert!(all.contains(part), "{part} in {all}");
        }
        assert!(shown("```evo-ui\n{oops\n```").contains("{oops"));
    }
}
