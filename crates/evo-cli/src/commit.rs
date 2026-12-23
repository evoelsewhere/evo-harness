//! `evo commit`: the model writes a message for what is staged, the person
//! agrees to it.

use std::io::IsTerminal;
use std::path::Path;
use std::process::{Command, Stdio};

use serde_json::json;

use crate::cli::{CommitArgs, Options};
use crate::dialog::{self, Lines};
use crate::engine::{self, Engine, Session};
use crate::{login, say, text, Failure};

fn git(folder: &Path, args: &[&str]) -> Result<String, Failure> {
    let output = Command::new("git")
        .args(args)
        .current_dir(folder)
        .stdin(Stdio::null())
        .output()
        .map_err(|error| format!("could not run git: {error}"))?;
    if !output.status.success() {
        let error = String::from_utf8_lossy(&output.stderr);
        return Err(Failure::Failed(format!(
            "git: {}",
            text::clean(error.trim())
        )));
    }
    Ok(String::from_utf8_lossy(&output.stdout).into_owned())
}

pub async fn commit(options: &Options, args: CommitArgs) -> Result<u8, Failure> {
    let folder = engine::work_dir(options)?;
    let staged = || {
        git(
            &folder,
            &["diff", "--cached", "--no-ext-diff", "--no-color"],
        )
    };
    let diff = staged()?;
    if diff.trim().is_empty() {
        return Err(Failure::Usage(
            "nothing is staged. Stage what belongs to the commit first: git add <files>".into(),
        ));
    }
    // A repository without commits has no log.
    let subjects = git(&folder, &["log", "-20", "--format=%s"]).unwrap_or_default();
    let subjects: Vec<&str> = subjects.lines().collect();

    let mut engine = Engine::start(options, &Session::None, &[]).await?;
    if engine.has_no_model() {
        engine.stop().await;
        let how = login::HOW_TO_CONNECT;
        return Err(Failure::Failed(format!("no model is connected. {how}")));
    }
    // The engine reads at most 64 KiB of it.
    let end = (0..=diff.len().min(200_000))
        .rev()
        .find(|at| diff.is_char_boundary(*at))
        .unwrap_or(0);
    let draft = json!({ "type": "draft_commit_message", "diff": diff[..end],
        "subjects": subjects });
    let answer = engine.request(draft).await;
    engine.stop().await;
    let answer = answer?;
    let message = text::clean(answer["message"].as_str().unwrap_or_default().trim());
    if message.is_empty() {
        return Err(Failure::Failed("the model wrote no message".into()));
    }

    let person = !options.json && (options.interactive || std::io::stdin().is_terminal());
    let agreed = if args.yes {
        if !options.json {
            eprintln!("{message}\n");
        }
        true
    } else if person && !args.print {
        say!("\n{message}\n");
        let rows = ["Commit".to_string(), "Do not commit".to_string()];
        dialog::pick("Commit with this message?", &rows, &mut Lines::read()).await == Some(0)
    } else {
        false
    };
    if agreed {
        if staged()? != diff {
            return Err(Failure::Failed(
                "what is staged changed meanwhile: nothing was committed".into(),
            ));
        }
        git(&folder, &["commit", "-m", &message])?;
    }
    if options.json {
        text::print_json(&json!({ "ok": true, "message": message, "committed": agreed }));
    } else if agreed {
        let line = git(&folder, &["log", "-1", "--format=%h %s"])?;
        text::print(&format!("Committed {}\n", text::clean(line.trim())));
    } else if person && !args.print {
        eprintln!("Nothing was committed.");
    } else {
        text::print(&format!("{message}\n"));
    }
    Ok(0)
}
