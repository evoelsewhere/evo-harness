//! Another model takes over when one's usage is used up
//! (docs/features/command-line/spec.md, US-13).

mod support;

use serde_json::json;
use support::{Live, World};

fn models(world: &World) -> Vec<String> {
    let requests = world.requests();
    let models = requests.iter().map(|r| r["model"].as_str().unwrap().into());
    models.collect()
}

#[test]
fn a_backup_finishes_the_task_in_order() {
    let world = World::with_limits();
    let done = world.run(&[
        "run",
        "--json",
        "--model",
        "fake/spent",
        "--fallback",
        "fake/spent,m2,fake/m1",
        "hello",
    ]);
    assert_eq!(done.code, Some(0), "{done:?}");
    assert_eq!(models(&world), ["spent", "m2"]);
    let said = done.json();
    assert_eq!(
        said["switched"],
        json!([{ "from": "fake/spent", "to": "fake/m2" }])
    );
    assert_eq!(said["usage"]["model"], "m2");
    // What was asked is there, once.
    let asked = world.requests()[1]["messages"].to_string();
    assert_eq!(asked.matches("hello").count(), 1, "{asked}");
}

#[test]
fn a_backup_goes_on_after_the_steps_already_done() {
    let world = World::with_limits();
    let args = [
        "run",
        "--json",
        "--approval",
        "auto",
        "--model",
        "fake/tired",
    ];
    let done = world.run(&[&args[..], &["--fallback", "fake/m1", "write the file"]].concat());
    assert_eq!(done.code, Some(0), "{done:?}");
    assert_eq!(models(&world), ["tired", "tired", "m1"]);
    assert!(world.work().join("made.txt").exists());
    let seen = world.requests()[2]["messages"].to_string();
    assert!(
        seen.contains("made.txt") && seen.contains("take over"),
        "{seen}"
    );
}

#[test]
fn a_busy_model_is_asked_again_before_another_takes_over() {
    let world = World::with_limits();
    let done = world.run(&[
        "run",
        "--json",
        "--model",
        "fake/busy",
        "--fallback",
        "m1",
        "hello",
    ]);
    assert_eq!(done.code, Some(0), "{done:?}");
    assert_eq!(models(&world), ["busy", "busy", "busy", "m1"]);
}

#[test]
fn without_a_backup_the_limit_is_told_with_what_to_do() {
    let world = World::with_limits();
    let done = world.run(&["run", "--model", "fake/spent", "hello"]);
    assert_eq!(done.code, Some(1), "{done:?}");
    assert!(done.err.contains("Weekly usage limit reached"), "{done:?}");
    assert!(done.err.contains("--save-fallback"), "{done:?}");
    assert_eq!(models(&world), ["spent"]);
}

#[test]
fn when_every_backup_is_used_up_the_task_fails() {
    let world = World::with_limits();
    let done = world.run(&[
        "run",
        "--json",
        "--model",
        "fake/spent",
        "--fallback",
        "fake/busy",
        "hello",
    ]);
    assert_eq!(done.code, Some(1), "{done:?}");
    assert_eq!(done.json()["ok"], false);
}

#[test]
fn a_chat_uses_the_saved_backups_and_stays_on_them() {
    let world = World::with_limits();
    let saved = world.run(&["models", "--save-fallback", "m2"]);
    assert_eq!(saved.code, Some(0), "{saved:?}");
    let mut live = Live::start(world.evo(&["--interactive", "--model", "fake/spent"]));
    live.wait_for("/help");
    live.say("hello");
    live.wait_for("fake/spent is out of usage. fake/m2 takes over");
    live.wait_for("you said:");
    live.say("and more");
    live.wait_for("you said: and more");
    assert_eq!(models(&world), ["spent", "m2", "m2"]);
}

#[test]
fn an_unknown_backup_is_refused_at_once() {
    let world = World::with_limits();
    for args in [
        &["models", "--save-fallback", "nope"][..],
        &["run", "--fallback", "nope", "hello"],
    ] {
        let done = world.run(args);
        assert_eq!(done.code, Some(2), "{done:?}");
        assert!(done.err.contains("nope"), "{done:?}");
    }
    assert!(world.requests().is_empty());
    assert!(!world.agent().join("evo-cli.json").exists());
}

#[test]
fn an_empty_list_turns_it_off() {
    let world = World::with_limits();
    world.run(&["models", "--save-fallback", "m2"]);
    let once = world.run(&["run", "--model", "fake/spent", "--fallback", "", "hello"]);
    assert_eq!(once.code, Some(1), "{once:?}");
    let off = world.run(&["models", "--save-fallback", ""]);
    assert!(off.out.contains("No backup models"), "{off:?}");
    let done = world.run(&["run", "--model", "fake/spent", "hello"]);
    assert_eq!(done.code, Some(1), "{done:?}");
}

#[test]
fn what_was_changed_before_the_takeover_can_be_undone() {
    let world = World::with_limits();
    world.commit_work();
    let made = world.work().join("made.txt");
    let args = [
        "--interactive",
        "--approval",
        "auto",
        "--model",
        "fake/tired",
    ];
    let mut live = Live::start(world.evo(&[&args[..], &["--fallback", "m1"]].concat()));
    live.wait_for("/help");
    live.say("write the file");
    live.wait_for("you said:");
    assert!(made.exists());
    live.say("/undo");
    live.wait_for("Put them back");
    std::thread::sleep(std::time::Duration::from_millis(300));
    live.say("1");
    live.wait_for("1 file put back");
    assert!(!made.exists());
}
