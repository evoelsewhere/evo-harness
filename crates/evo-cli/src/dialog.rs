//! The engine's questions to the person: approvals, `ask_user` and plugins'
//! choices, as text (docs: `ui_dialog_request` in evo-protocol).

use serde_json::{json, Value};
use tokio::sync::mpsc;

use crate::pane::{self, Answer, Question};
use crate::ui::{self, Style};
use crate::{say, say_part, text};

/// What the person types: in the input box where there is one, or else one
/// line at a time.
pub enum Lines {
    /// Not reading yet.
    None,
    Typed(mpsc::UnboundedReceiver<String>),
    Pane,
}

impl Lines {
    /// Read standard input on its own thread. Once per process.
    pub fn read() -> Self {
        if pane::has_keyboard() {
            return Lines::Pane;
        }
        let (sender, receiver) = mpsc::unbounded_channel();
        std::thread::spawn(move || {
            for line in std::io::stdin().lines().map_while(Result::ok) {
                if sender.send(line).is_err() {
                    break;
                }
            }
        });
        Lines::Typed(receiver)
    }

    pub fn none() -> Self {
        Lines::None
    }

    /// Begin to read, unless it does already: a chat has several sessions
    /// after each other, but standard input only once.
    pub fn start(&mut self) {
        if matches!(self, Lines::None) {
            *self = Lines::read();
        }
    }

    /// The next line; `None` at the end of the input.
    pub async fn next(&mut self) -> Option<String> {
        match self {
            Lines::Typed(lines) => lines.recv().await,
            Lines::Pane => pane::next_line().await,
            Lines::None => None,
        }
    }

    /// Drop the lines that are there already: they were typed before what
    /// comes next was shown, so they cannot be meant for it (NFR-5). The
    /// input box keeps its messages apart from answers.
    async fn drop_typed_ahead(&mut self) {
        let Lines::Typed(lines) = self else {
            return;
        };
        // Lines pasted together arrive one by one.
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
        let mut dropped = 0;
        while lines.try_recv().is_ok() {
            dropped += 1;
        }
        if dropped > 0 {
            eprintln!("(ignored {dropped} line(s) typed before this question)");
        }
    }
}

/// The reply that says no: a refused approval, a dismissed question.
pub fn refuse(request: &Value) -> Value {
    json!({
        "type": "ui_dialog_response",
        "requestId": request["requestId"],
        "cancelled": true,
    })
}

/// The tool an approval is about; `None` when `request` is a question.
pub fn approval_of(request: &Value) -> Option<String> {
    let ui = &request["ui"];
    (ui["kind"] == "confirm").then(|| {
        let name = ui["approval"]["tool"].as_str().or(ui["title"].as_str());
        name.unwrap_or("unknown").to_string()
    })
}

/// Show `request` and read the person's answer to it; `None` when the input
/// ended or there is nothing to choose.
pub async fn ask(request: &Value, lines: &mut Lines) -> Option<Value> {
    let ui = &request["ui"];
    let answer = if ui["questions"].as_array().is_some_and(|q| !q.is_empty()) {
        ask_questions(ui, lines).await
    } else {
        ask_choice(ui, lines).await
    };
    Some(json!({
        "type": "ui_dialog_response",
        "requestId": request["requestId"],
        "answer": answer?,
        "cancelled": false,
    }))
}

async fn ask_choice(ui: &Value, lines: &mut Lines) -> Option<Value> {
    lines.drop_typed_ahead().await;
    let options = ui["options"].as_array()?;
    let title = ui["title"].as_str().unwrap_or("Allow this?");
    // The area shows a title of one line itself.
    let in_pane = matches!(lines, Lines::Pane);
    if !in_pane || text::clean(title).chars().count() + 4 > ui::width() {
        show_question(title);
    }
    for line in text::clean(ui["description"].as_str().unwrap_or_default()).lines() {
        say!("  {line}");
    }
    if let Some(change) = ui["change"].as_str() {
        say_part!("{}", ui::diff(change, "    "));
    }
    if options.is_empty() {
        say!("(there is nothing to choose: refused)");
        return None;
    }
    if in_pane {
        let names = named(options, "title");
        let deny = names
            .iter()
            .position(|(name, _)| name.to_lowercase().starts_with("deny"));
        let question = Question {
            title: title.to_string(),
            options: names,
            deny,
            ..Question::default()
        };
        return match pane::ask(question).await {
            Answer::Picks(picks) => {
                let pick = *picks.first()?;
                show_answer(options[pick]["title"].as_str().unwrap_or("?"));
                Some(json!({ "index": pick }))
            }
            _ => None,
        };
    }
    eprint!("{}", numbered(options, "title"));
    loop {
        show_hint(&format!("Choose 1 to {}", options.len()));
        if let Some(choice) = one_choice(&lines.next().await?, options.len()) {
            return Some(json!({ "index": choice }));
        }
    }
}

async fn ask_questions(ui: &Value, lines: &mut Lines) -> Option<Value> {
    let mut answers = Vec::new();
    for question in ui["questions"].as_array()? {
        lines.drop_typed_ahead().await;
        let options = question["options"].as_array().cloned().unwrap_or_default();
        let several = question["multi_select"] == true;
        show_question(question["question"].as_str().unwrap_or_default());
        if matches!(lines, Lines::Pane) {
            answers.push(answer_in_pane(&options, several).await?);
            continue;
        }
        eprint!("{}", numbered(&options, "label"));
        let hint = match (options.is_empty(), several) {
            (true, _) => "Your answer",
            (false, false) => "A number, or your own answer",
            (false, true) => "Numbers with commas, or your own answer",
        };
        let answer = loop {
            show_hint(hint);
            if let Some(answer) = to_answer(&lines.next().await?, &options, several) {
                break answer;
            }
        };
        answers.push(answer);
    }
    Some(json!({ "answers": answers }))
}

/// The options for the area at the bottom.
fn named(options: &[Value], name: &str) -> Vec<(String, String)> {
    let line = |value: &Value| text::short(value.as_str().unwrap_or_default(), 300);
    let row = |option: &Value| (line(&option[name]), line(&option["description"]));
    options.iter().map(row).collect()
}

async fn answer_in_pane(options: &[Value], several: bool) -> Option<Value> {
    loop {
        let question = Question {
            title: if several {
                "Choose any"
            } else {
                "Choose, or write"
            }
            .into(),
            options: named(options, "label"),
            several,
            free: true,
            ..Question::default()
        };
        let answer = match pane::ask(question).await {
            Answer::Picks(picks) => {
                let labels: Vec<&Value> = picks.iter().map(|at| &options[*at]["label"]).collect();
                json!({ "selected": labels })
            }
            Answer::Text(line) => match to_answer(&line, options, several) {
                Some(answer) => answer,
                None => continue,
            },
            Answer::Cancelled => return None,
        };
        let mut words: Vec<&str> = answer["selected"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .collect();
        words.extend(answer["other"].as_str());
        show_answer(&words.join(", "));
        return Some(answer);
    }
}

fn show_answer(answer: &str) {
    say!(
        "{} {}",
        ui::paint(Style::Accent, "  →"),
        text::clean(answer)
    );
}

fn show_question(title: &str) {
    let title = ui::paint(Style::Bold, &text::clean(title));
    say!("\n{} {title}", ui::paint(Style::Warn, "?"));
}

fn show_hint(hint: &str) {
    eprint!("{}: ", ui::paint(Style::Dim, hint));
}

/// Let the person pick one of `rows` by its number; `None` for an empty line.
pub async fn pick(title: &str, rows: &[String], lines: &mut Lines) -> Option<usize> {
    if matches!(lines, Lines::Pane) {
        let split = |row: &String| {
            let (name, about) = row.split_once(" — ").unwrap_or((row, ""));
            (text::clean(name), text::clean(about))
        };
        let question = Question {
            title: title.to_string(),
            options: rows.iter().map(split).collect(),
            filter: rows.len() > 9,
            ..Question::default()
        };
        return match pane::ask(question).await {
            Answer::Picks(picks) => picks.first().copied(),
            _ => None,
        };
    }
    lines.drop_typed_ahead().await;
    show_question(title);
    let rows: Vec<Value> = rows.iter().map(|row| json!({ "title": row })).collect();
    eprint!("{}", numbered(&rows, "title"));
    loop {
        show_hint(&format!("Choose 1 to {}, or Enter to keep", rows.len()));
        let line = lines.next().await?;
        if line.trim().is_empty() {
            return None;
        }
        if let Some(choice) = one_choice(&line, rows.len()) {
            return Some(choice);
        }
    }
}

/// `options` with their numbers, ready to print.
fn numbered(options: &[Value], name: &str) -> String {
    let mut shown = String::new();
    for (at, option) in options.iter().enumerate() {
        let label = text::clean(option[name].as_str().unwrap_or("?"));
        let number = ui::paint(Style::Accent, &format!("{}.", at + 1));
        shown.push_str(&format!("  {number} {label}"));
        if let Some(description) = option["description"].as_str() {
            let description = format!(" — {}", text::clean(description));
            shown.push_str(&ui::paint(Style::Dim, &description));
        }
        shown.push('\n');
    }
    shown
}

/// The index of the option a line picks by its number.
fn one_choice(line: &str, count: usize) -> Option<usize> {
    let number: usize = line.trim().parse().ok()?;
    (1..=count).contains(&number).then(|| number - 1)
}

/// A line as the answer to a question of `ask_user`; `None`: ask again.
fn to_answer(line: &str, options: &[Value], several: bool) -> Option<Value> {
    let line = line.trim();
    if line.is_empty() {
        return None;
    }
    let picks: Option<Vec<usize>> = if several {
        line.split(',')
            .map(|part| one_choice(part, options.len()))
            .collect()
    } else {
        one_choice(line, options.len()).map(|pick| vec![pick])
    };
    match picks {
        Some(picks) => {
            let labels: Vec<&Value> = picks.iter().map(|&at| &options[at]["label"]).collect();
            Some(json!({ "selected": labels }))
        }
        // A number that is no option is a slip, not an answer.
        None if !options.is_empty()
            && line
                .chars()
                .all(|c| c.is_ascii_digit() || (several && matches!(c, ',' | ' '))) =>
        {
            None
        }
        None => Some(json!({ "selected": [], "other": line })),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_listed_number_is_a_choice() {
        assert_eq!(one_choice(" 3 ", 3), Some(2));
        for line in ["", "0", "4", "-1", "y", "1 2", "1.0"] {
            assert_eq!(one_choice(line, 3), None, "{line:?}");
        }
    }

    #[test]
    fn answers_are_labels_or_the_persons_own_words() {
        let options = [json!({"label": "A"}), json!({"label": "B"})];
        assert_eq!(
            to_answer("2", &options, false),
            Some(json!({"selected": ["B"]}))
        );
        assert_eq!(
            to_answer("1, 2", &options, true),
            Some(json!({"selected": ["A", "B"]}))
        );
        assert_eq!(
            to_answer("neither", &options, false),
            Some(json!({"selected": [], "other": "neither"}))
        );
        assert_eq!(to_answer("7", &options, false), None);
        for slip in ["1, 2, 9", "1,"] {
            assert_eq!(to_answer(slip, &options, true), None);
        }
        assert_eq!(to_answer("  ", &options, false), None);
        assert_eq!(
            to_answer("7", &[], false),
            Some(json!({"selected": [], "other": "7"}))
        );
    }

    #[test]
    fn refusals_name_the_tool_and_questions_do_not() {
        let approval = json!({"requestId": "r", "ui": {"kind": "confirm", "title": "Write file?",
            "approval": {"tool": "write"}}});
        assert_eq!(approval_of(&approval).as_deref(), Some("write"));
        assert_eq!(refuse(&approval)["cancelled"], true);
        assert_eq!(approval_of(&json!({"ui": {"kind": "questions"}})), None);
    }
}
