//! Agents, skills, hooks and subagents (docs/features/command-line/spec.md,
//! US-6).

mod support;

use serde_json::{json, Value};
use support::{Live, World};

fn write(path: std::path::PathBuf, text: &str) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, text).unwrap();
}

fn named<'a>(list: &'a Value, name: &str) -> &'a Value {
    let mut rows = list.as_array().unwrap().iter();
    rows.find(|row| row["name"] == name)
        .unwrap_or_else(|| panic!("no {name} in {list}"))
}

#[test]
fn agents_and_skills_of_the_project_are_listed() {
    let world = World::new();
    let evo = world.work().join(".evo");
    write(
        evo.join("agents/checker.md"),
        "---\nname: checker\ndescription: Checks things\n---\nCheck it.\n",
    );
    write(
        evo.join("skills/greet/SKILL.md"),
        "---\nname: greet\ndescription: Says hello\n---\nSay hello.\n",
    );
    let agents = world.run(&["agents", "--json"]).json();
    assert_eq!(named(&agents["agents"], "explore")["readOnly"], true);
    let checker = named(&agents["agents"], "checker");
    assert_eq!(checker["description"], "Checks things");
    assert!(world.run(&["agents"]).out.contains("checker"));

    let skills = world.run(&["skills", "--json"]).json();
    assert_eq!(named(&skills["skills"], "greet")["kind"], "skill");
    assert!(world.run(&["skills"]).out.contains("Says hello"));
}

#[test]
fn hooks_are_listed_without_their_tokens() {
    let world = World::new();
    let hooks = json!({"hooks": {"PreToolUse": [{"matcher": "bash", "hooks": [
        {"type": "command", "command": "check-it"},
        {"type": "http", "url": "http://127.0.0.1:9/hook", "headers": {"Authorization": "tok-1"}}
    ]}]}});
    write(world.work().join(".evo/settings.json"), &hooks.to_string());
    let done = world.run(&["hooks", "--json"]);
    let listed = done.json();
    assert_eq!(listed["hooks"].as_array().unwrap().len(), 2, "{listed}");
    assert!(!done.out.contains("tok-1"), "{done:?}");
    let shown = world.run(&["hooks"]).out;
    assert!(shown.contains("PreToolUse") && shown.contains("check-it"));
}

#[test]
fn a_subagents_steps_show_as_progress() {
    let world = World::new();
    write(world.work().join("notes.txt"), "remember the milk");
    let done = world.run(&["run", "delegate now"]);
    assert_eq!(done.code, Some(0), "{done:?}");
    assert!(done.err.contains("[Look around] read"), "{done:?}");
    assert!(done.out.contains("remember the milk"), "{done:?}");
}

#[test]
fn run_waits_for_background_agents_and_their_reports() {
    let world = World::new();
    write(world.work().join("notes.txt"), "remember the milk");
    let done = world.run(&["run", "--json", "delegate in the background"]);
    assert_eq!(done.code, Some(0), "{done:?}");
    let value = done.json();
    assert_eq!(value["reply"], "I read the report", "{value}");
    let requests = world.requests();
    let last = requests.last().unwrap()["messages"].to_string();
    assert!(last.contains("remember the milk"), "{last}");
    // Both turns and the agent are counted.
    assert!(value["usage"]["input"].as_u64().unwrap() >= 30, "{value}");
}

#[test]
fn the_chat_tells_when_a_background_agent_is_done() {
    let world = World::new();
    write(world.work().join("notes.txt"), "remember the milk");
    let mut live = Live::start(world.evo(&["--interactive"]));
    live.wait_for("/quit to leave");
    live.say("delegate in the background");
    live.wait_for("Enter goes on with its report");
    live.say("");
    live.wait_for("I read the report");
    live.say("/quit");
    assert_eq!(live.exit_code(), Some(0));
}

#[test]
fn an_agent_started_by_the_last_report_still_finishes() {
    let world = World::new();
    write(world.work().join("notes.txt"), "remember the milk");
    let done = world.run(&["run", "delegate forever"]);
    assert_eq!(done.code, Some(0), "{done:?}");
    assert!(done.err.contains("reports were not read"), "{done:?}");
    // The first turn and five for reports each started one.
    let ended = done.err.matches("ended: done").count();
    assert_eq!(ended, 6, "{done:?}");
}
