//! Commands of the chat about the session itself: take a turn back, go back
//! to an earlier message, look at what fills the conversation, ask something
//! on the side. The engine does the work.

use std::time::Duration;

use serde_json::{json, Value};

use crate::dialog::{self, Lines};
use crate::engine::Engine;
use crate::markdown::Markdown;
use crate::ui::{self, Style};
use crate::{pane, say, say_part, text};

fn list<'a>(value: &'a Value, key: &str) -> &'a [Value] {
    value[key].as_array().map_or(&[], Vec::as_slice)
}

fn string<'a>(value: &'a Value, key: &str) -> &'a str {
    value[key].as_str().unwrap_or_default()
}

/// The turn `/undo` or `/redo` is about: the last one not undone, with `force`
/// also the one of which files were left; or the one undone last.
fn turn_for(turns: &[Value], force: bool, redo: bool) -> Option<&Value> {
    let left = |turn: &Value| {
        let undone = list(&turn["reverted"], "paths").len();
        match undone {
            0 => !list(turn, "files").is_empty(),
            some => force && some < list(turn, "files").len(),
        }
    };
    if redo {
        let undone = turns.iter().filter(|turn| !turn["reverted"].is_null());
        return undone.max_by_key(|turn| turn["reverted"]["at"].as_i64());
    }
    turns.iter().rev().find(|turn| left(turn))
}

/// `/undo` puts back the files the last turn changed, `/redo` changes them
/// again. `force`: also files that changed since.
pub async fn undo(
    engine: &mut Engine,
    force: bool,
    redo: bool,
    lines: &mut Lines,
) -> Result<(), String> {
    let answer = engine
        .request(json!({ "type": "list_checkpoints" }))
        .await?;
    let turn = turn_for(list(&answer, "checkpoints"), force, redo);
    let Some(turn) = turn else {
        return Err(match redo {
            true => "nothing was undone".into(),
            false => "no turn here changed files that can be put back \
                      (this needs a Git repository)"
                .into(),
        });
    };
    let undone = list(&turn["reverted"], "paths");
    // Those put back already stay as they are now, and the other way round.
    let files: Vec<&Value> = list(turn, "files")
        .iter()
        .filter(|file| undone.contains(&file["path"]) == redo)
        .collect();
    let paths: Vec<&Value> = files.iter().map(|file| &file["path"]).collect();
    for file in files {
        let path = text::clean(string(file, "path"));
        say!("  {:<9} {path}", text::clean(string(file, "status")));
    }
    let (title, yes) = match redo {
        true => ("Change these files again?", "Change them again"),
        false => (
            "Put these files back as they were before the turn?",
            "Put them back",
        ),
    };
    let rows = [yes.to_string(), "Leave them".to_string()];
    if dialog::pick(title, &rows, lines).await != Some(0) {
        return Ok(());
    }
    let checkpoint = match redo {
        true => turn["reverted"]["undo"].clone(),
        false => turn["id"].clone(),
    };
    let done = engine
        .request(json!({ "type": "revert_turn", "checkpoint": checkpoint,
            "force": force, "paths": paths }))
        .await?;
    let count = list(&done, "reverted").len();
    let word = if count == 1 { "file" } else { "files" };
    match (count, redo) {
        (0, _) => {}
        (_, true) => ui::done(&format!("{count} {word} changed again")),
        (_, false) => ui::done(&format!("{count} {word} put back (/redo reverses this)")),
    }
    let skipped = list(&done, "skipped");
    if !skipped.is_empty() {
        let paths: Vec<&str> = skipped.iter().map(|file| string(file, "path")).collect();
        let command = if redo { "/redo force" } else { "/undo force" };
        ui::warn(&format!(
            "left as they are, because they changed since: {}. {command} overwrites them",
            paths.join(", ")
        ));
    }
    Ok(())
}

/// `/rewind`: go on from before an earlier message, which comes back into the
/// input box. Files stay as they are.
pub async fn rewind(engine: &mut Engine, lines: &mut Lines) -> Result<(), String> {
    const MOST: usize = 50;
    let page = engine
        .request(json!({ "type": "get_messages", "limit": 1000 }))
        .await?;
    let messages: Vec<(&Value, String)> = list(&page, "messages")
        .iter()
        .rev()
        .filter(|message| message["role"] == "user" && message["entryId"].is_string())
        .map(|message| (message, text::clean(&text::of_message(message))))
        .filter(|(_, said)| !said.trim().is_empty() && !said.starts_with("<background-agents"))
        .take(MOST)
        .collect();
    if messages.is_empty() {
        return Err("there is no message to go back to".into());
    }
    let rows: Vec<String> = messages
        .iter()
        // A dash would split the row into a name and a word about it.
        .map(|(_, said)| text::short(said, 100).replace(" — ", " - "))
        .collect();
    let Some(at) = dialog::pick("Go back to before which message?", &rows, lines).await else {
        return Ok(());
    };
    let (message, said) = &messages[at];
    let mut command = json!({ "type": "navigate" });
    if let Some(parent) = message["parentId"].as_str() {
        command["targetId"] = json!(parent);
    }
    let done = engine.request(command).await?;
    if done["outcome"] != "completed" {
        let error = done["error"].as_str().unwrap_or("the engine refused");
        return Err(format!("could not go back: {error}"));
    }
    ui::done("Went back. Files stay as they are (/undo puts a turn's files back)");
    if !pane::set_input(said.trim()) {
        say!("The message was: {}", said.trim());
    }
    Ok(())
}

/// `/context`: what fills the conversation.
pub async fn context(engine: &mut Engine) -> Result<(), String> {
    const CELLS: f64 = 30.0;
    let answer = engine
        .request(json!({ "type": "get_context_breakdown" }))
        .await?;
    let number = |value: &Value| value.as_f64().unwrap_or(0.0);
    say!(
        "{} of {} tokens ({:.1}%){}",
        ui::count(number(&answer["total"])),
        ui::count(number(&answer["window"])),
        number(&answer["percent"]),
        if answer["estimated"] == true {
            ", estimated"
        } else {
            ""
        }
    );
    for part in list(&answer, "categories") {
        let (tokens, percent) = (number(&part["tokens"]), number(&part["percent"]));
        if tokens <= 0.0 {
            continue;
        }
        let cells = (percent / 100.0 * CELLS).round().clamp(0.0, CELLS) as usize;
        let style = match string(part, "id") {
            "free" | "autocompact_buffer" => Style::Border,
            _ => Style::Accent,
        };
        let bar = format!("{:<30}", "█".repeat(cells));
        say!(
            "  {:<19} {} {:>7} {percent:>5.1}%",
            text::clean(string(part, "label")),
            ui::paint(style, &bar),
            ui::count(tokens)
        );
    }
    if let Some(left) = answer["untilCompact"].as_f64() {
        let line = format!(
            "  {} tokens until it is compacted by itself",
            ui::count(left)
        );
        say!("{}", ui::paint(Style::Dim, &line));
    }
    Ok(())
}

/// `/btw`: a question on the side, with what was said so far in mind. It is
/// not added to the conversation, and the model gets no tools for it.
pub async fn aside(engine: &mut Engine, question: &str) -> Result<(), String> {
    if question.is_empty() {
        return Err("what do you want to know? /btw <question>".into());
    }
    let ask = json!({ "type": "side_question", "op": "start", "question": question });
    let mut state = engine.request(ask).await?;
    pane::activity(Some("Answering on the side"));
    let done = loop {
        // The one asked now is the last.
        let last = list(&state, "turns").last().unwrap_or(&state);
        match string(last, "status") {
            "done" => break Ok(text::clean(string(last, "text"))),
            "failed" => {
                break Err(text::plain_error(
                    last["error"].as_str().unwrap_or("it failed"),
                ))
            }
            "cancelled" | "idle" => break Err("it was cancelled".to_string()),
            _ => {}
        }
        tokio::select! {
            () = tokio::time::sleep(Duration::from_millis(200)) => {}
            () = pane::stopped() => {
                let cancel = json!({ "type": "side_question", "op": "cancel" });
                let _ = engine.request(cancel).await;
                break Err(crate::STOPPED.to_string());
            }
        }
        state = match engine
            .request(json!({ "type": "side_question", "op": "status" }))
            .await
        {
            Ok(state) => state,
            Err(error) => break Err(error),
        };
    };
    pane::activity(None);
    let reply = done?;
    if ui::on() {
        let mut markdown = Markdown::default();
        let shown = markdown.push(&reply) + &markdown.finish();
        say_part!("\n{}\n", shown.trim_end());
    } else {
        say!("{}", reply.trim_end());
    }
    say!(
        "{}",
        ui::paint(Style::Dim, "(on the side: not part of the conversation)")
    );
    Ok(())
}

/// `/speed`: the model's faster or cheaper modes, for this chat.
pub async fn speed(engine: &mut Engine, name: &str, lines: &mut Lines) -> Result<(), String> {
    let state = engine.request(json!({ "type": "get_state" })).await?;
    let models = engine
        .request(json!({ "type": "get_available_models" }))
        .await?;
    let (provider, id) = (&state["provider"], &state["modelId"]);
    let model = list(&models, "models")
        .iter()
        .find(|model| model["id"] == *id && model["provider"] == *provider);
    let modes = model.map_or(&[][..], |model| list(model, "modes"));
    if modes.is_empty() {
        return Err(format!(
            "{} has only its standard speed",
            id.as_str().unwrap_or("this model")
        ));
    }
    let mut names = vec!["standard".to_string()];
    names.extend(modes.iter().map(|mode| text::clean(string(mode, "name"))));
    let at = if name.is_empty() {
        let now = state["mode"].as_str().unwrap_or("standard");
        dialog::pick(&format!("Which speed? Now: {now}"), &names, lines).await
    } else {
        let at = names
            .iter()
            .position(|known| known.eq_ignore_ascii_case(name));
        Some(at.ok_or_else(|| format!("choose {}", names.join(", ")))?)
    };
    let Some(at) = at else {
        return Ok(());
    };
    let mode = (at > 0).then(|| modes[at - 1]["name"].clone());
    let command = json!({ "type": "set_model", "provider": provider, "modelId": id, "mode": mode });
    engine.request(command).await?;
    ui::done(&format!("Speed: {}", names[at]));
    Ok(())
}

/// `/code-mode`: the agent calls many tools from one small program.
pub async fn code_mode(engine: &mut Engine, word: &str) -> Result<(), String> {
    let on = match word {
        "" => {
            let state = engine.request(json!({ "type": "get_state" })).await?;
            let now = if state["codeMode"] == true {
                "on"
            } else {
                "off"
            };
            say!("{now} (/code-mode on | off, for this chat)");
            return Ok(());
        }
        "on" => true,
        "off" => false,
        _ => return Err("choose on or off".into()),
    };
    engine
        .request(json!({ "type": "set_code_mode", "enabled": on }))
        .await?;
    ui::done(&format!("Code mode: {word}"));
    Ok(())
}

/// `/usage`: how much of the provider's plan is used.
pub async fn limits(engine: &mut Engine) -> Result<(), String> {
    let state = engine.request(json!({ "type": "get_state" })).await?;
    let provider = string(&state, "provider").to_string();
    match engine
        .request(json!({ "type": "get_provider_usage", "provider": provider }))
        .await
    {
        Ok(usage) => say_part!("{}", limit_rows(&usage)),
        Err(error) => say!("{}", text::clean(&format!("{provider}: {error}"))),
    }
    Ok(())
}

/// `3d 4h`, `2h 05m`, `12m`.
fn long(time: Duration) -> String {
    let minutes = time.as_secs().div_ceil(60);
    match (minutes / (24 * 60), minutes / 60 % 24, minutes % 60) {
        (0, 0, minutes) => format!("{minutes}m"),
        (0, hours, minutes) => format!("{hours}h {minutes:02}m"),
        (days, hours, _) => format!("{days}d {hours}h"),
    }
}

/// The limits of a plan, one a line.
pub fn limit_rows(usage: &Value) -> String {
    let mut shown = text::clean(string(usage, "provider"));
    if let Some(plan) = usage["plan"].as_str() {
        shown.push_str(&format!(" · {}", text::clean(plan)));
    }
    shown.push('\n');
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |time| time.as_secs() as i64);
    for limit in list(usage, "limits") {
        let mut used = match (limit["usedPercent"].as_f64(), limit["used"].as_f64()) {
            _ if limit["unlimited"] == true => "no limit".to_string(),
            (Some(percent), _) => format!("{percent:.0}% used"),
            (None, Some(used)) => match limit["total"].as_f64() {
                Some(total) => format!("{used:.0} of {total:.0} used"),
                None => format!("{used:.0} used"),
            },
            (None, None) => "unknown".to_string(),
        };
        if let Some(at) = limit["resetsAt"].as_i64().filter(|at| *at > now) {
            let left = Duration::from_secs((at - now) as u64);
            used.push_str(&format!(", resets in {}", long(left)));
        }
        if limit["reached"] == true {
            used.push_str(" (reached)");
        }
        shown.push_str(&format!(
            "  {:<22} {used}\n",
            text::clean(string(limit, "name"))
        ));
    }
    shown
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn undo_and_redo_find_their_turn() {
        let turn = |id: u64, files: &[&str], undone: &[&str], at: u64| {
            let files: Vec<Value> = files.iter().map(|f| json!({ "path": f })).collect();
            let reverted = match undone {
                [] => Value::Null,
                paths => json!({ "at": at, "paths": paths }),
            };
            json!({ "id": id, "files": files, "reverted": reverted })
        };
        let turns = [
            turn(1, &["a"], &[], 0),
            turn(2, &["a"], &["a"], 9),
            turn(3, &["a", "b"], &["a"], 5),
            turn(4, &[], &[], 0),
        ];
        let id = |force, redo| turn_for(&turns, force, redo).map(|turn| turn["id"].clone());
        assert_eq!(id(false, false), Some(json!(1)));
        assert_eq!(id(true, false), Some(json!(3)), "b was left");
        assert_eq!(id(false, true), Some(json!(2)), "undone last");
        assert!(turn_for(&turns[3..], true, false).is_none());
    }

    #[test]
    fn limits_say_what_is_used() {
        let shown = limit_rows(&json!({ "provider": "p", "plan": "Pro", "limits": [
            { "name": "Week", "usedPercent": 41.6 },
            { "name": "Credits", "used": 3.0, "total": 10.0, "reached": true },
            { "name": "Chat", "unlimited": true, "usedPercent": 1.0 },
        ] }));
        let rows: Vec<&str> = shown.lines().collect();
        assert_eq!(rows[0], "p · Pro");
        assert!(rows[1].ends_with("42% used"), "{shown}");
        assert!(rows[2].ends_with("3 of 10 used (reached)"), "{shown}");
        assert!(rows[3].ends_with("no limit"), "{shown}");
    }
}
