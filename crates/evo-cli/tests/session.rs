//! The chat's commands about its own session, and pictures
//! (docs/features/command-line/spec.md, US-12).

mod support;

use support::{until, Live, World};

fn chat(world: &World, flags: &[&str]) -> Live {
    let mut args = vec!["--interactive"];
    args.extend(flags);
    let live = Live::start(world.evo(&args));
    live.wait_for("/help");
    live
}

fn asked(world: &World) -> String {
    world.requests().last().unwrap().to_string()
}

#[test]
fn a_turns_files_are_put_back_and_changed_again() {
    let world = World::new();
    world.commit_work();
    let made = world.work().join("made.txt");
    let mut live = chat(&world, &["--approval", "auto"]);
    live.say("write the file");
    live.wait_for("tool said");
    assert!(made.exists());
    live.say("/undo");
    live.wait_for("Put them back");
    std::thread::sleep(std::time::Duration::from_millis(300));
    live.say("1");
    live.wait_for("1 file put back");
    assert!(!made.exists());
    live.say("/redo");
    live.wait_for("Change them again");
    std::thread::sleep(std::time::Duration::from_millis(300));
    live.say("1");
    live.wait_for("1 file changed again");
    assert!(made.exists());
    live.say("/redo");
    live.wait_for("nothing was undone");
}

#[test]
fn a_chat_goes_back_to_before_a_message() {
    let world = World::new();
    let mut live = chat(&world, &[]);
    live.say("first thing");
    live.wait_for("you said: first thing");
    live.say("second thing");
    live.wait_for("you said: second thing");
    live.say("/rewind");
    live.wait_for("Go back to before which message?");
    std::thread::sleep(std::time::Duration::from_millis(300));
    // The latest is the first of the list.
    live.say("1");
    live.wait_for("The message was: second thing");
    live.say("third thing");
    live.wait_for("you said: third thing");
    let asked = asked(&world);
    assert!(
        asked.contains("first thing") && !asked.contains("second thing"),
        "{asked}"
    );
}

#[test]
fn a_side_question_stays_out_of_the_conversation() {
    let world = World::new();
    let mut live = chat(&world, &[]);
    live.say("hello");
    live.wait_for("you said: hello");
    live.say("/btw what is a monad");
    live.wait_for("not part of the conversation");
    live.say("more");
    live.wait_for("you said: more");
    assert!(!asked(&world).contains("monad"), "{}", asked(&world));
}

#[test]
fn a_chat_starts_a_new_session_and_goes_back_to_the_first() {
    let world = World::new();
    let mut live = chat(&world, &[]);
    live.say("first thing");
    live.wait_for("you said: first thing");
    live.say("/new");
    live.wait_for("go on with: evo --resume");
    live.say("other thing");
    live.wait_for("you said: other thing");
    assert!(!asked(&world).contains("first thing"));
    live.say("/resume");
    live.wait_for("Go on with which session?");
    std::thread::sleep(std::time::Duration::from_millis(300));
    live.say("1");
    until(
        "the end of the second session",
        || live.text().matches("go on with: evo --resume").count() == 2,
        || live.text(),
    );
    live.say("back again");
    live.wait_for("you said: back again");
    let asked = asked(&world);
    assert!(
        asked.contains("first thing") && !asked.contains("other thing"),
        "{asked}"
    );
    live.say("/quit");
    assert_eq!(live.exit_code(), Some(0));
}

#[test]
fn a_chat_tells_what_fills_it_and_what_there_is() {
    let world = World::new();
    let mut live = chat(&world, &[]);
    live.say("/context");
    live.wait_for("System");
    live.say("/usage");
    live.wait_for("fake: ");
    live.say("/speed");
    live.wait_for("only its standard speed");
    live.say("/agents");
    live.wait_for("explore");
    live.say("/code-mode on");
    live.wait_for("Code mode: on");
    live.say("/nonsense word");
    live.wait_for("you said: /nonsense word");
}

#[test]
fn a_picture_needs_a_model_that_sees() {
    let world = World::new();
    std::fs::write(world.work().join("a.png"), "not one").unwrap();
    let done = world.run(&["run", "--image", "a.png", "look"]);
    assert_eq!(done.code, Some(1), "{done:?}");
    assert!(done.err.contains("cannot see pictures"), "{done:?}");
    // Only named: the message still goes out.
    let done = world.run(&["run", "look at @a.png"]);
    assert_eq!(done.code, Some(0), "{done:?}");
    assert!(done.err.contains("only the names"), "{done:?}");
    let missing = world.run(&["run", "--image", "none.png", "look"]);
    assert_eq!(missing.code, Some(2), "{missing:?}");
}
