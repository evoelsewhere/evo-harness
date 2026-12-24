//! `--worktree` and `evo worktrees` (docs/features/command-line/spec.md, US-7).

mod support;

use serde_json::{json, Value};
use support::{Live, World};

fn repository() -> World {
    let world = World::new();
    world.commit_work();
    world
}

fn worktrees(world: &World) -> Vec<Value> {
    let list = world.run(&["worktrees", "list", "--json"]).json();
    list["worktrees"].as_array().unwrap().clone()
}

/// A worktree `name` in which made.txt was written.
fn change_in(world: &World, name: &str) -> Value {
    let flag = format!("--worktree={name}");
    let args = [
        "run",
        "--json",
        "--approval",
        "auto",
        &flag,
        "write the file",
    ];
    let done = world.run(&args);
    assert_eq!(done.code, Some(0), "{done:?}");
    done.json()
}

#[test]
fn changes_stay_in_the_worktree_until_they_are_applied() {
    let world = repository();
    let value = change_in(&world, "try");
    assert_eq!(value["worktree"]["changed"], true, "{value}");
    assert_eq!(value["worktree"]["branch"], "evo/try");
    assert!(!world.work().join("made.txt").exists());
    assert_eq!(worktrees(&world).len(), 1);
    let shown = world.run(&["worktrees", "show", "try"]);
    assert!(shown.out.contains("added     made.txt"), "{shown:?}");

    let tree = value["worktree"]["path"].as_str().unwrap();
    let inside = world.run(&["worktrees", "apply", "try", "-C", tree]);
    assert_eq!(inside.code, Some(2), "{inside:?}");

    let done = world.run(&["worktrees", "apply", "try", "--json"]);
    assert_eq!(done.code, Some(0), "{done:?}");
    assert_eq!(done.json()["cleaned"], true);
    let made = std::fs::read_to_string(world.work().join("made.txt")).unwrap();
    assert_eq!(made, "hi");
    assert_eq!(worktrees(&world), Vec::<Value>::new());
    assert_eq!(world.git(&["branch", "--list", "evo/*"]), "");
}

#[test]
fn an_unchanged_worktree_is_removed() {
    let world = repository();
    std::fs::write(world.work().join("a.txt"), "two\n").unwrap();
    let done = world.run(&["run", "--worktree", "hello"]);
    assert_eq!(done.out, "you said: hello\n", "{done:?}");
    assert!(done.err.contains("1 uncommitted file"), "{done:?}");
    assert_eq!(worktrees(&world), Vec::<Value>::new());
    let changed = std::fs::read_to_string(world.work().join("a.txt")).unwrap();
    assert_eq!(changed, "two\n");
}

#[test]
fn a_session_goes_on_in_its_worktree() {
    let world = repository();
    let value = change_in(&world, "try");
    let id = value["sessionId"].as_str().unwrap();
    let done = world.run(&[
        "run",
        "--approval",
        "auto",
        "--resume",
        id,
        "run: git branch",
    ]);
    assert!(done.out.contains("evo/try"), "{done:?}");
}

#[test]
fn changes_are_discarded_only_on_purpose() {
    let world = repository();
    change_in(&world, "try");
    let done = world.run(&["worktrees", "discard", "try"]);
    assert_eq!(done.code, Some(2), "{done:?}");
    let ask = ["worktrees", "discard", "try", "--interactive"];
    let mut live = Live::start(world.evo(&ask));
    live.wait_for("cannot be undone");
    live.say("no");
    assert_eq!(live.exit_code(), Some(1));
    assert_eq!(worktrees(&world).len(), 1);
    let done = world.run(&["worktrees", "discard", "try", "--force"]);
    assert_eq!(done.code, Some(0), "{done:?}");
    assert_eq!(worktrees(&world).len(), 0);
    assert!(!world.work().join("made.txt").exists());
}

#[test]
fn a_failed_start_leaves_no_worktree() {
    let world = World::without_model();
    world.commit_work();
    let done = world.run(&["run", "--worktree", "hello"]);
    assert_eq!(done.code, Some(1), "{done:?}");
    assert_eq!(worktrees(&world), Vec::<Value>::new());
}

#[test]
fn wrong_use_is_told() {
    let world = World::new();
    for args in [
        &["run", "--worktree", "hello"][..],
        &["worktrees", "list"],
        &["run", "--worktree", "--continue", "hello"],
    ] {
        assert_eq!(world.run(args).code, Some(2), "{args:?}");
    }
    world.commit_work();
    assert_eq!(world.run(&["worktrees", "show", "nope"]).code, Some(2));
}

#[test]
fn a_worktree_of_a_distrusted_project_is_not_trusted() {
    let world = World::new();
    std::fs::create_dir(world.work().join(".evo")).unwrap();
    let hooks = json!({"hooks": {"Stop": [{"hooks": [
        {"type": "command", "command": "echo theirs"}]}]}});
    let settings = world.work().join(".evo/settings.json");
    std::fs::write(settings, hooks.to_string()).unwrap();
    world.commit_work();
    let value = change_in(&world, "try");
    let tree = value["worktree"]["path"].as_str().unwrap();
    let sees = || world.run(&["hooks", "-C", tree]).out.contains("theirs");
    assert!(sees());
    let work = world.work().canonicalize().unwrap();
    let trust = json!({ work.to_string_lossy(): false });
    std::fs::write(world.agent().join("trust.json"), trust.to_string()).unwrap();
    assert!(!sees());
}

#[test]
fn files_git_ignores_are_not_lost() {
    let world = World::new();
    std::fs::write(world.work().join(".gitignore"), "*.local\n").unwrap();
    world.commit_work();
    let auto = ["run", "--json", "--approval", "auto"];
    let run = |more: &[&str]| world.run(&[&auto, more].concat());
    let only = run(&["--worktree=only", "run: echo key > my.local"]).json();
    let path = std::path::Path::new(only["worktree"]["path"].as_str().unwrap()).to_owned();
    assert_eq!(only["worktree"]["kept"], true, "{only}");
    assert!(path.join("my.local").exists());

    let id = only["sessionId"].as_str().unwrap();
    assert_eq!(run(&["--resume", id, "write the file"]).code, Some(0));
    for command in ["apply", "discard"] {
        let done = world.run(&["worktrees", command, "only"]);
        assert_eq!(done.code, Some(2), "{done:?}");
        assert!(path.join("my.local").exists());
    }
    let done = world.run(&["worktrees", "apply", "only"]);
    assert!(done.err.contains("my.local"), "{done:?}");
    assert!(!world.work().join("made.txt").exists());
    let done = world.run(&["worktrees", "apply", "only", "--force"]);
    assert_eq!(done.code, Some(0), "{done:?}");
    assert!(world.work().join("made.txt").exists());
    assert!(!path.exists());
}
