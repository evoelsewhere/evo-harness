//! The real `evo` binary against a scripted model
//! (docs/features/command-line/spec.md).

mod support;

use serde_json::{json, Value};
use support::{end_process, is_running, until, Live, World};

// ── evo run ──────────────────────────────────────────────────────────────────

#[test]
fn run_prints_only_the_reply_on_standard_output() {
    let done = World::new().run(&["run", "hello", "there"]);
    assert_eq!(done.code, Some(0), "{done:?}");
    assert_eq!(done.out, "you said: hello there\n");
}

#[test]
fn run_takes_the_task_from_a_pipe_without_its_mark_and_line_ends() {
    let done = World::new().run_with(&["run"], b"\xef\xbb\xbfhello\r\n");
    assert_eq!(done.out, "you said: hello\n", "{done:?}");
}

#[test]
fn run_adds_piped_text_to_the_task() {
    let done = World::new().run_with(&["run", "explain", "-"], b"line one\n");
    assert_eq!(done.out, "you said: explain\n\nline one\n", "{done:?}");
}

#[test]
fn run_json_is_one_value_with_the_result() {
    let done = World::new().run(&["run", "--json", "hello"]);
    let value = done.json();
    assert_eq!(value["ok"], true, "{value}");
    assert_eq!(value["outcome"], "completed");
    assert_eq!(value["reply"], "you said: hello");
    assert_eq!(value["refused"], json!([]));
    assert!(!value["sessionId"].as_str().unwrap().is_empty());
}

#[test]
fn an_empty_task_is_wrong_usage() {
    let world = World::new();
    assert_eq!(world.run_with(&["run"], b" \n").code, Some(2));
    assert_eq!(world.run(&["run", ""]).code, Some(2));
    assert_eq!(world.run(&["no-such-command"]).code, Some(2));
}

#[test]
fn errors_are_json_too() {
    let world = World::new();
    for args in [
        &["run", "--json", ""][..],
        &["run", "--json", "--model", "nope", "hi"],
        &["sessions", "show", "--json", "nope"],
        &["models", "--json", "--no-such-flag"],
    ] {
        let done = world.run(args);
        assert_ne!(done.code, Some(0), "{args:?}");
        let value = done.json();
        assert_eq!(value["ok"], false, "{args:?}");
        assert!(!value["error"].as_str().unwrap().is_empty());
    }
}

#[test]
fn without_a_model_run_fails_and_says_what_to_do() {
    let done = World::without_model().run(&["run", "hello"]);
    assert_eq!(done.code, Some(1), "{done:?}");
    assert!(done.err.contains("Settings"), "{done:?}");
}

// ── permissions and settings ─────────────────────────────────────────────────

#[test]
fn unattended_edits_are_refused_with_their_own_exit_code() {
    let world = World::new();
    let done = world.run(&["run", "--json", "write the file"]);
    assert_eq!(done.code, Some(3), "{done:?}");
    assert_eq!(done.json()["refused"], json!(["write"]));
    assert!(!world.work().join("made.txt").exists());
}

#[test]
fn approval_auto_allows_edits() {
    let world = World::new();
    let done = world.run(&["run", "--approval", "auto", "write the file"]);
    assert_eq!(done.code, Some(0), "{done:?}");
    let made = std::fs::read_to_string(world.work().join("made.txt")).unwrap();
    assert_eq!(made, "hi");
}

#[test]
fn the_apps_saved_approval_mode_is_not_used() {
    let world = World::new();
    world.save_setting("approvalMode", json!("auto"));
    assert_eq!(world.run(&["run", "write the file"]).code, Some(3));
}

#[test]
fn denied_files_stay_unread_by_default_and_as_saved() {
    let world = World::new();
    std::fs::write(world.work().join(".env"), "KEY=hunter2").unwrap();
    let read = || world.run(&["run", "--approval", "auto", "read the secret"]);
    let done = read();
    assert!(!done.out.contains("hunter2"), "{done:?}");
    // The person's own list replaces the default one, as in the app.
    world.save_setting("sandbox", json!({"deniedPatterns": []}));
    let done = read();
    assert!(done.out.contains("hunter2"), "{done:?}");
}

#[test]
fn unreadable_settings_stop_the_start() {
    let world = World::new();
    std::fs::write(world.agent().join("evo.db"), "not a database at all").unwrap();
    let done = world.run(&["run", "hello"]);
    assert_eq!(done.code, Some(1), "{done:?}");
    assert!(done.err.contains("settings"), "{done:?}");
    assert!(world.requests().is_empty());
}

#[test]
fn control_codes_from_the_model_do_not_reach_the_terminal() {
    let done = World::new().run(&["run", "escape codes"]);
    assert_eq!(done.out, "red [31mtext end\n");
}

// ── processes ────────────────────────────────────────────────────────────────

fn waiting(world: &World) -> (Live, u32) {
    let mut command = world.evo(&["run", "wait"]);
    command.env("EVO_CLI_DEBUG", "1");
    let live = Live::start(command);
    let pid = live.engine_pid();
    until(
        "model call",
        || !world.requests().is_empty(),
        || live.text(),
    );
    assert!(is_running(pid));
    (live, pid)
}

#[test]
fn the_engine_ends_with_evo() {
    let world = World::new();
    let (mut live, pid) = waiting(&world);
    live.child.kill().unwrap();
    live.child.wait().unwrap();
    until("engine exit", || !is_running(pid), String::new);
}

#[test]
fn an_engine_that_ends_early_is_an_error_not_a_hang() {
    let world = World::new();
    let (mut live, pid) = waiting(&world);
    end_process(pid);
    assert_eq!(live.exit_code(), Some(1));
    live.wait_for("engine");
}

#[test]
fn evo_inside_a_tool_of_evo_is_a_client() {
    let evo = env!("CARGO_BIN_EXE_evo").replace('\\', "/");
    let task = format!("run: \"{evo}\" --version");
    let done = World::new().run(&["run", "--approval", "auto", &task]);
    assert!(done.out.contains("tool said: evo "), "{done:?}");
}

/// A home folder kept in git is not the repository of every folder in it:
/// turn checkpoints would read the whole home folder and never finish.
#[test]
fn a_home_folder_in_git_is_not_the_projects_repository() {
    let world = World::new();
    let home = world.dir.path();
    let git = |args: &[&str]| {
        let output = std::process::Command::new("git")
            .args(args)
            .current_dir(home)
            .output()
            .unwrap();
        assert!(output.status.success(), "{output:?}");
        String::from_utf8(output.stdout).unwrap()
    };
    git(&["init", "-q"]);
    let run = |dir: &std::path::Path| {
        let mut command = world.evo(&["run", "hello"]);
        command
            .current_dir(dir)
            .env_remove("GIT_CEILING_DIRECTORIES")
            .env("USERPROFILE", home)
            .env("HOME", home);
        command.output().unwrap()
    };
    let done = run(&world.work());
    assert!(done.status.success(), "{done:?}");
    assert!(String::from_utf8_lossy(&done.stderr).contains("home folder"));
    assert_eq!(git(&["for-each-ref"]), "");
    // A repository of its own works as always.
    std::process::Command::new("git")
        .args(["init", "-q"])
        .current_dir(world.work())
        .status()
        .unwrap();
    let done = run(&world.work());
    assert!(!String::from_utf8_lossy(&done.stderr).contains("home folder"));
}

// ── sessions ─────────────────────────────────────────────────────────────────

fn asked(request: &Value) -> String {
    request["messages"].to_string()
}

#[test]
fn a_session_is_listed_shown_and_resumed() {
    let world = World::new();
    let id = world.run(&["run", "--json", "first question"]).json()["sessionId"]
        .as_str()
        .unwrap()
        .to_string();

    let list = world.run(&["sessions", "list", "--json"]).json();
    assert_eq!(list["sessions"].as_array().unwrap().len(), 1, "{list}");
    assert_eq!(list["sessions"][0]["id"], id.as_str());
    assert_eq!(list["sessions"][0]["title"], "first question");

    let shown = world.run(&["sessions", "show", &id]);
    assert!(shown.out.contains("first question"), "{shown:?}");
    assert!(shown.out.contains("you said: first question"), "{shown:?}");

    let part = &id[..id.len() - 2];
    let done = world.run(&["run", "--json", "--resume", part, "second question"]);
    assert_eq!(done.json()["sessionId"], id.as_str());
    assert!(asked(world.requests().last().unwrap()).contains("first question"));

    let done = world.run(&["run", "--json", "--continue", "third question"]);
    assert_eq!(done.json()["sessionId"], id.as_str());
    assert!(asked(world.requests().last().unwrap()).contains("second question"));
}

#[test]
fn a_session_resumed_from_another_folder_keeps_its_messages_and_folder() {
    let world = World::new();
    let first = world.run(&["run", "--json", "first question"]).json();
    let id = first["sessionId"].as_str().unwrap();
    let other = world.dir.path().join("other");
    std::fs::create_dir(&other).unwrap();
    let args = [
        "run",
        "--approval",
        "auto",
        "--resume",
        id,
        "write the file",
    ];
    let output = world.evo(&args).current_dir(&other).output().unwrap();
    assert!(output.status.success(), "{output:?}");
    assert!(asked(&world.requests()[1]).contains("first question"));
    assert!(world.work().join("made.txt").exists());
    assert!(!other.join("made.txt").exists());
    let list = world.run(&["sessions", "list", "--json"]).json();
    assert_eq!(list["sessions"].as_array().unwrap().len(), 1, "{list}");

    let output = world
        .evo(&["sessions", "show", id])
        .current_dir(&other)
        .output();
    assert!(String::from_utf8(output.unwrap().stdout)
        .unwrap()
        .contains("first question"));

    // Its folder is gone: say so, do not work somewhere else.
    std::fs::remove_dir_all(world.work()).unwrap();
    let output = world.evo(&args).current_dir(&other).output().unwrap();
    assert_eq!(output.status.code(), Some(1), "{output:?}");
}

#[test]
fn an_id_must_name_one_session() {
    let world = World::new();
    world.run(&["run", "one"]);
    world.run(&["run", "two"]);
    let several = world.run(&["run", "--resume", "0", "again"]);
    assert_eq!(several.code, Some(2), "{several:?}");
    assert!(several.err.contains("several"), "{several:?}");
    let none = world.run(&["run", "--resume", "zzz", "again"]);
    assert_eq!(none.code, Some(2), "{none:?}");
    assert_eq!(world.requests().len(), 2);
}

#[test]
fn ephemeral_leaves_no_session() {
    let world = World::new();
    assert_eq!(world.run(&["run", "--ephemeral", "hello"]).code, Some(0));
    let list = world.run(&["sessions", "list", "--json"]).json();
    assert_eq!(list["sessions"], json!([]));
}

// ── information ──────────────────────────────────────────────────────────────

#[test]
fn models_and_providers_come_from_the_engine() {
    let world = World::new();
    let models = world.run(&["models", "--json"]).json();
    let models = models["models"].as_array().unwrap();
    assert!(models
        .iter()
        .any(|m| m["id"] == "m1" && m["provider"] == "fake" && m["contextWindow"] == 100000));
    assert!(world.run(&["models"]).out.contains("fake/m1"));
    let providers = world.run(&["providers", "--json"]).json();
    assert!(!providers["providers"].as_array().unwrap().is_empty());
    // Nothing that looks like a key is printed.
    assert!(!world.run(&["providers"]).out.contains("apiKey"));
}

#[test]
fn doctor_tells_a_working_setup_from_a_broken_one() {
    let good = World::new().run(&["doctor", "--json"]);
    assert_eq!(good.code, Some(0), "{good:?}");
    assert_eq!(good.json()["ok"], true);
    let bad = World::without_model().run(&["doctor", "--json"]);
    assert_eq!(bad.code, Some(1), "{bad:?}");
    let checks = bad.json()["checks"].clone();
    let model = checks
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["name"] == "model")
        .unwrap();
    assert_eq!(model["status"], "fail");
}

// ── chat ─────────────────────────────────────────────────────────────────────

fn chat(world: &World) -> Live {
    let live = Live::start(world.evo(&["--interactive"]));
    live.wait_for("/help");
    live
}

#[test]
fn chat_without_a_terminal_points_to_run() {
    let done = World::new().run(&[]);
    assert_eq!(done.code, Some(2), "{done:?}");
    assert!(done.err.contains("evo run"), "{done:?}");
}

#[test]
fn chat_answers_keeps_context_and_quits() {
    let world = World::new();
    let mut live = chat(&world);
    live.say("hello");
    live.wait_for("you said: hello");
    live.say("more");
    live.wait_for("you said: more");
    assert!(asked(world.requests().last().unwrap()).contains("you said: hello"));
    live.say("/quit");
    assert_eq!(live.exit_code(), Some(0));
}

#[test]
fn chat_asks_and_does_what_the_person_says() {
    let world = World::new();
    let mut live = chat(&world);
    live.say("write the file");
    live.wait_for("made.txt");
    live.wait_for("Deny");
    live.say("maybe");
    live.wait_for("1 to 3");
    assert!(!world.work().join("made.txt").exists());
    live.say("1");
    live.wait_for("tool said");
    assert!(world.work().join("made.txt").exists());
}

#[test]
fn text_typed_ahead_never_answers_a_question() {
    let world = World::new();
    let mut live = chat(&world);
    live.say("write the file\n1");
    live.wait_for("Deny");
    live.wait_for("ignored");
    assert!(!world.work().join("made.txt").exists());
    // Nobody is there any more: refused.
    drop(live.child.stdin.take());
    assert_eq!(live.exit_code(), Some(0));
    assert!(!world.work().join("made.txt").exists());
}

#[test]
fn chat_answers_the_agents_questions() {
    let world = World::new();
    let mut live = chat(&world);
    live.say("ask me");
    live.wait_for("Postgres");
    live.say("2");
    assert!(live.wait_for("tool said").contains("Postgres"));
    until("the answer", || world.requests().len() == 2, || live.text());
    let messages = world.requests()[1]["messages"].clone();
    let answer = messages.as_array().unwrap().last().unwrap().to_string();
    assert!(
        answer.contains("Postgres") && !answer.contains("SQLite"),
        "{answer}"
    );
}

#[test]
fn chat_commands_change_the_session() {
    let world = World::new();
    let mut live = chat(&world);
    live.say("/tools");
    live.wait_for("web_fetch");
    live.say("/approval auto");
    live.wait_for("Approval: auto");
    live.say("/model nope");
    live.wait_for("nope");
    live.say("write the file");
    live.wait_for("tool said");
    assert!(world.work().join("made.txt").exists());
}

#[test]
fn a_question_about_a_file_shows_what_changes() {
    let world = World::new();
    let mut live = chat(&world);
    live.say("write the file");
    let text = live.wait_for("Deny");
    assert!(text.contains("+ hi"), "{text}");
}

#[test]
fn a_model_is_picked_by_a_part_of_its_name() {
    let world = World::new();
    let mut live = chat(&world);
    live.say("/model");
    live.wait_for("Which model?");
    live.wait_for("or Enter to keep");
    std::thread::sleep(std::time::Duration::from_millis(300));
    live.say("1");
    live.wait_for("Model: ");
    live.say("/status");
    live.wait_for("context");
}

#[test]
fn a_terminal_gets_a_look_and_nothing_else_does() {
    let world = World::new();
    let styled = |args: &[&str], no_color: &str| {
        let mut command = world.evo(args);
        command.env("CLICOLOR_FORCE", "1").env("NO_COLOR", no_color);
        support::Done::of(command.output().unwrap())
    };
    // Its reply is on standard output only when that takes styles.
    let text = "**bold** and `code`";
    let done = styled(&["run", text], "");
    assert!(done.err.contains("\u{1b}["), "{done:?}");
    for plain in [styled(&["run", text], "1"), world.run(&["run", text])] {
        assert!(!plain.err.contains('\u{1b}'), "{plain:?}");
        assert!(plain.out.contains(text), "{plain:?}");
    }
    let json = styled(&["run", "--json", text], "");
    assert!(!json.out.contains('\u{1b}'), "{json:?}");
    assert!(json.json()["reply"].as_str().unwrap().contains(text));

    let mut command = world.evo(&["--interactive"]);
    command.env("CLICOLOR_FORCE", "1");
    let mut live = Live::start(command);
    live.wait_for("/quit to leave");
    live.say("some **bold** text");
    live.wait_for("\u{1b}[1mbold\u{1b}[0m text");
    live.say("/quit");
    assert_eq!(live.exit_code(), Some(0));
}

#[test]
fn every_question_ignores_what_was_typed_before_it() {
    let world = World::new();
    let mut live = chat(&world);
    live.say("ask me twice");
    live.wait_for("First?");
    live.say("1\n1");
    live.wait_for("Second?");
    live.wait_for("ignored");
    live.say("2");
    live.wait_for("tool said");
    let request = world.requests()[1].clone();
    let messages = request["messages"].as_array().unwrap();
    let answer = messages.last().unwrap()["content"].to_string();
    assert!(answer.contains("Postgres"), "{answer}");
}

#[test]
fn an_approval_nobody_answers_counts_as_refused() {
    let world = World::new();
    let mut live = Live::start(world.evo(&["run", "--interactive", "write the file"]));
    live.wait_for("Deny");
    drop(live.child.stdin.take());
    assert_eq!(live.exit_code(), Some(3), "{}", live.text());
}

#[test]
fn compact_reports_how_it_ended() {
    let world = World::new();
    let mut live = chat(&world);
    live.say("hello");
    live.wait_for("you said: hello");
    live.say("/compact");
    live.wait_for("ompact");
    live.say("still there");
    live.wait_for("you said: still there");
    assert!(!live.text().contains("the turn ended"), "{}", live.text());
}

#[test]
fn a_model_nobody_chose_is_told_until_one_is_saved() {
    let world = World::new();
    let file = world.agent().join("models.json");
    let mut models: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&file).unwrap()).unwrap();
    let list = models["providers"]["fake"]["models"]
        .as_array_mut()
        .unwrap();
    let mut second = list[0].clone();
    second["id"] = "m2".into();
    list.push(second);
    std::fs::write(&file, models.to_string()).unwrap();

    let told = "no model was chosen: using fake/m1";
    let done = world.run(&["run", "--json", "hello"]);
    assert!(done.err.contains(told), "{done:?}");
    assert_eq!(done.json()["ok"], true);
    let done = world.run(&["run", "--model", "fake/m2", "hello"]);
    assert!(!done.err.contains(told), "{done:?}");
    let doctor = world.run(&["doctor"]);
    assert_eq!(doctor.code, Some(0), "{doctor:?}");
    assert!(doctor.out.contains(told), "{doctor:?}");

    assert_eq!(world.run(&["models", "--default", "nope"]).code, Some(1));
    let saved = world.run(&["models", "--default", "fake/m2"]);
    assert_eq!(saved.code, Some(0), "{saved:?}");
    let done = world.run(&["run", "--json", "hello"]);
    assert!(!done.err.contains(told), "{done:?}");
    assert_eq!(done.json()["usage"]["model"], "m2");
}
