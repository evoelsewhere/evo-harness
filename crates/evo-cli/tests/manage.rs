//! What the app's Customize, Memory and Usage pages manage, from the command
//! line (docs/features/command-line/spec.md, US-11).

mod support;

use serde_json::{json, Value};
use support::World;

fn ok(world: &World, args: &[&str]) -> String {
    let done = world.run(args);
    assert_eq!(done.code, Some(0), "{args:?}: {done:?}");
    done.out
}

#[test]
fn a_memory_is_saved_used_and_forgotten() {
    let world = World::new();
    let add = ["memory", "add", "tabs", "--about", "How code is indented"];
    let done = world.run_with(&add, b"Always indent with tabs.\n");
    assert_eq!(done.code, Some(0), "{done:?}");
    let again = world.run_with(&add, b"No, spaces.\n");
    assert_eq!(again.code, Some(1), "{again:?}");
    assert!(ok(&world, &["memory", "show", "tabs"]).contains("Always indent with tabs."));
    assert!(ok(&world, &["memory", "list"]).contains("How code is indented"));

    ok(&world, &["run", "hello"]);
    let asked = |world: &World| world.requests().last().unwrap().to_string();
    assert!(asked(&world).contains("How code is indented"));
    ok(&world, &["run", "--no-memory", "hello"]);
    assert!(!asked(&world).contains("How code is indented"));

    // Nobody can be asked.
    let refused = world.run(&["memory", "forget", "tabs"]);
    assert_eq!(refused.code, Some(2), "{refused:?}");
    ok(&world, &["memory", "forget", "tabs", "--force"]);
    let gone = world.run(&["memory", "show", "tabs"]);
    assert_eq!(gone.code, Some(2), "{gone:?}");

    let changes = world.run(&["memory", "history", "--json"]).json();
    let last = changes["changes"][0]["id"].as_i64().unwrap().to_string();
    ok(&world, &["memory", "undo", &last]);
    assert!(ok(&world, &["memory", "show", "tabs"]).contains("Always indent"));
}

#[test]
fn memory_can_be_paused() {
    let world = World::new();
    ok(&world, &["memory", "off"]);
    assert_eq!(
        world.run(&["memory", "list", "--json"]).json()["enabled"],
        false
    );
    ok(&world, &["memory", "on"]);
    assert_eq!(
        world.run(&["memory", "list", "--json"]).json()["enabled"],
        true
    );
}

#[test]
fn instructions_are_saved_and_reach_the_agent() {
    let world = World::new();
    let done = world.run_with(
        &["instructions", "save", "personal"],
        b"Answer in French.\n",
    );
    assert_eq!(done.code, Some(0), "{done:?}");
    assert!(ok(&world, &["instructions", "show", "personal"]).contains("Answer in French."));
    assert!(ok(&world, &["instructions"]).contains("personal"));
    ok(&world, &["run", "hello"]);
    let asked = world.requests().last().unwrap().to_string();
    assert!(asked.contains("Answer in French."), "{asked}");
    // Nothing on standard input must not empty the file.
    let empty = world.run_with(&["instructions", "save", "personal"], b"");
    assert_eq!(empty.code, Some(2), "{empty:?}");
    assert!(ok(&world, &["instructions", "show", "personal"]).contains("French"));
    // There "project" would be the personal file.
    let agent = world.agent().to_string_lossy().into_owned();
    let same = ["instructions", "save", "project", "-C", &agent];
    let same = world.run_with(&same, b"Other.\n");
    assert_eq!(same.code, Some(2), "{same:?}");
    assert!(ok(&world, &["instructions", "show", "personal"]).contains("French"));
}

#[test]
fn a_skill_and_all_hooks_can_be_switched() {
    let world = World::new();
    let skill = world.agent().join("skills/brew");
    std::fs::create_dir_all(&skill).unwrap();
    let text = "---\nname: brew\ndescription: Makes tea\n---\nBoil water.\n";
    std::fs::write(skill.join("SKILL.md"), text).unwrap();
    let state = |world: &World| {
        let all = world.run(&["skills", "--json"]).json();
        let skills = all["skills"].as_array().unwrap().clone();
        let found = skills.iter().find(|s| s["name"] == "brew").cloned();
        found.unwrap_or(Value::Null)["state"].clone()
    };
    ok(&world, &["skills", "--off", "brew"]);
    assert_eq!(state(&world), "off");
    ok(&world, &["skills", "--on", "brew"]);
    assert_eq!(state(&world), "on");
    let unknown = world.run(&["skills", "--off", "nope"]);
    assert_eq!(unknown.code, Some(1), "{unknown:?}");

    ok(&world, &["hooks", "--off"]);
    assert_eq!(world.run(&["hooks", "--json"]).json()["disabled"], true);
    ok(&world, &["hooks", "--on"]);
    assert_eq!(world.run(&["hooks", "--json"]).json()["disabled"], false);
}

#[test]
fn a_language_server_can_be_switched_off() {
    let world = World::new();
    let find = |world: &World| {
        let all = world.run(&["lsp", "list", "--json"]).json();
        all["servers"][0].clone()
    };
    let id = find(&world)["id"].as_str().unwrap().to_string();
    ok(&world, &["lsp", "disable", &id]);
    assert_eq!(find(&world)["enabled"], false);
    ok(&world, &["lsp", "enable", &id]);
    assert_eq!(find(&world)["enabled"], true);
    let unknown = world.run(&["lsp", "install", "nope"]);
    assert_eq!(unknown.code, Some(1), "{unknown:?}");
}

#[test]
fn usage_counts_what_was_spent() {
    let world = World::new();
    let nothing = world.run(&["usage", "--json"]);
    assert_eq!(nothing.code, Some(0), "{nothing:?}");
    ok(&world, &["run", "hello"]);
    let used = world.run(&["usage", "--json"]).json();
    assert_eq!(used["totals"]["output"], 2, "{used}");
    assert!(ok(&world, &["usage"]).contains("Last 30 days"));
}

#[test]
fn a_commit_is_made_only_when_it_is_agreed_to() {
    let world = World::new();
    world.commit_work();
    let none = world.run(&["commit"]);
    assert_eq!(none.code, Some(2), "{none:?}");
    std::fs::write(world.work().join("a.txt"), "two\n").unwrap();
    world.git(&["add", "a.txt"]);
    let count = |world: &World| {
        world
            .git(&["rev-list", "--count", "HEAD"])
            .trim()
            .to_string()
    };

    // A script gets the message only.
    let value = world.run(&["commit", "--json"]).json();
    assert_eq!(value["committed"], false, "{value}");
    assert!(!value["message"].as_str().unwrap().is_empty());
    assert_eq!(count(&world), "1");

    world.git(&["config", "user.name", "t"]);
    world.git(&["config", "user.email", "t@example.com"]);
    ok(&world, &["commit", "--yes"]);
    assert_eq!(count(&world), "2");
}

#[test]
fn a_session_is_copied_and_deleted() {
    let world = World::new();
    let first = world.run(&["run", "--json", "one"]).json()["sessionId"].clone();
    let first = first.as_str().unwrap();
    let copy = world.run(&["run", "--json", "--fork", first, "two"]).json();
    let copy = copy["sessionId"].as_str().unwrap().to_string();
    assert_ne!(copy, first);
    let asked = world.requests().last().unwrap().to_string();
    assert!(asked.contains("you said: one"), "{asked}");
    // The first one does not get the new message.
    let shown = ok(&world, &["sessions", "show", first]);
    assert!(!shown.contains("two"), "{shown}");

    let refused = world.run(&["sessions", "delete", first]);
    assert_eq!(refused.code, Some(2), "{refused:?}");
    ok(&world, &["sessions", "delete", first, "--force"]);
    let left = world.run(&["sessions", "list", "--json"]).json();
    let left = left["sessions"].as_array().unwrap();
    assert_eq!(left.len(), 1, "{left:?}");
    assert_eq!(left[0]["id"], copy.as_str());
}

#[test]
fn the_tools_and_the_prompt_can_be_narrowed() {
    let world = World::new();
    ok(
        &world,
        &[
            "run",
            "--tools",
            "read,grep",
            "--append-system-prompt",
            "Be a pirate.",
            "hello",
        ],
    );
    let request = world.requests().last().unwrap().clone();
    let names: Vec<&str> = request["tools"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|tool| tool["function"]["name"].as_str())
        .collect();
    assert!(
        names.contains(&"read") && !names.contains(&"bash"),
        "{names:?}"
    );
    assert!(request["messages"][0].to_string().contains("Be a pirate."));
}

/// A marketplace folder with one plugin that needs `permissions`.
fn market(world: &World, permissions: Value) -> String {
    let root = world.dir.path().join("market");
    let plugin = root.join("tea");
    std::fs::create_dir_all(plugin.join(".evo-plugin")).unwrap();
    std::fs::create_dir_all(plugin.join("skills/brew")).unwrap();
    std::fs::create_dir_all(root.join(".evo-plugin")).unwrap();
    let write = |path: std::path::PathBuf, value: Value| {
        std::fs::write(path, value.to_string()).unwrap();
    };
    write(
        root.join(".evo-plugin/marketplace.json"),
        json!({ "name": "shop", "owner": { "name": "t" },
            "plugins": [{ "name": "tea", "source": "./tea", "description": "Makes tea" }] }),
    );
    write(
        plugin.join(".evo-plugin/plugin.json"),
        json!({ "name": "tea", "version": "1.0.0", "description": "Makes tea",
            "permissions": permissions }),
    );
    std::fs::write(
        plugin.join("skills/brew/SKILL.md"),
        "---\nname: brew\ndescription: Boils water\n---\nBoil.\n",
    )
    .unwrap();
    root.to_string_lossy().into_owned()
}

#[test]
fn a_plugin_is_used_only_after_its_permissions_are_approved() {
    let world = World::new();
    let asks = json!([{ "id": "network:https://tea.test", "reason": "To order tea" }]);
    ok(
        &world,
        &["plugins", "marketplaces", "--add", &market(&world, asks)],
    );
    let installed = world.run(&["plugins", "install", "tea@shop"]);
    assert_eq!(installed.code, Some(0), "{installed:?}");
    assert!(installed.err.contains("To order tea"), "{installed:?}");
    let skills = |world: &World| ok(world, &["skills"]);
    assert!(!skills(&world).contains("Boils water"));
    let refused = world.run(&["plugins", "enable", "tea"]);
    assert_eq!(refused.code, Some(1), "{refused:?}");
    let refused = world.run(&["plugins", "approve", "tea"]);
    assert_eq!(refused.code, Some(2), "{refused:?}");
    assert!(!skills(&world).contains("Boils water"));
    ok(&world, &["plugins", "approve", "tea", "--force"]);
    assert!(skills(&world).contains("Boils water"));
}

#[test]
fn a_plugin_is_installed_switched_and_uninstalled() {
    let world = World::new();
    let root = market(&world, json!([]));
    ok(&world, &["plugins", "marketplaces", "--add", &root]);
    assert!(ok(&world, &["plugins", "available", "tea"]).contains("tea@shop"));
    ok(&world, &["plugins", "install", "tea@shop"]);
    let skills = |world: &World| ok(world, &["skills"]);
    assert!(skills(&world).contains("Boils water"));
    ok(&world, &["plugins", "disable", "tea"]);
    assert!(!skills(&world).contains("Boils water"));
    ok(&world, &["plugins", "enable", "tea"]);
    assert!(skills(&world).contains("Boils water"));
    let refused = world.run(&["plugins", "uninstall", "tea"]);
    assert_eq!(refused.code, Some(2), "{refused:?}");
    ok(&world, &["plugins", "uninstall", "tea", "--force"]);
    let left = world.run(&["plugins", "list", "--json"]).json();
    assert_eq!(left["plugins"], json!([]));
}

/// Another name for the folder `to`.
fn link_folder(link: &std::path::Path, to: &std::path::Path) {
    #[cfg(unix)]
    std::os::unix::fs::symlink(to, link).unwrap();
    #[cfg(windows)]
    {
        // A junction needs no special right.
        let made = std::process::Command::new("cmd")
            .args(["/C", "mklink", "/J"])
            .args([link, to])
            .output()
            .unwrap();
        assert!(made.status.success(), "{made:?}");
    }
}

#[test]
fn personal_instructions_are_safe_under_another_name_of_their_folder() {
    let world = World::new();
    let file = world.agent().join("AGENTS.md");
    std::fs::write(&file, "Mine.\n").unwrap();
    let other = world.dir.path().join("other-name");
    link_folder(&other, &world.agent());
    let other = other.to_string_lossy();
    let done = world.run_with(
        &["instructions", "save", "project", "-C", &other],
        b"Other.\n",
    );
    assert_eq!(done.code, Some(2), "{done:?}");
    assert_eq!(std::fs::read_to_string(&file).unwrap(), "Mine.\n");
}
