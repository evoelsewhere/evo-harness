
use super::*;
use evo_ai::types::UserMessage;

fn user(text: &str) -> AgentMessage {
    AgentMessage::User(UserMessage::new(text, 0))
}

#[test]
fn queue_mode_one_at_a_time_preserves_entry_order() {
    let mut queue = MessageQueue::new(QueueMode::OneAtATime);
    queue.pending.push_back(QueuedMessage {
        entry_id: "a".into(),
        lane: "main".into(),
        message: user("first"),
    });
    queue.pending.push_back(QueuedMessage {
        entry_id: "b".into(),
        lane: "main".into(),
        message: user("second"),
    });
    assert_eq!(queue.drain_for_lane("main").len(), 1);
    assert_eq!(
        queue.pending.front().map(|item| item.entry_id.as_str()),
        Some("b")
    );
}

#[test]
fn queue_cancel_removes_only_the_requested_entry() {
    let mut queue = MessageQueue::new(QueueMode::All);
    queue.pending.push_back(QueuedMessage {
        entry_id: "a".into(),
        lane: "main".into(),
        message: user("first"),
    });
    queue.pending.push_back(QueuedMessage {
        entry_id: "b".into(),
        lane: "main".into(),
        message: user("second"),
    });
    assert!(queue.remove("a"));
    assert!(!queue.remove("missing"));
    assert_eq!(
        queue.pending.front().map(|item| item.entry_id.as_str()),
        Some("b")
    );
}

#[test]
fn queue_drain_isolated_by_lane() {
    let mut queue = MessageQueue::new(QueueMode::All);
    queue.pending.push_back(QueuedMessage {
        entry_id: "main-1".into(),
        lane: "main".into(),
        message: user("main"),
    });
    queue.pending.push_back(QueuedMessage {
        entry_id: "side-1".into(),
        lane: "side".into(),
        message: user("side"),
    });
    assert_eq!(queue.drain_for_lane("main").len(), 1);
    assert_eq!(
        queue.pending.front().map(|item| item.entry_id.as_str()),
        Some("side-1")
    );
    assert_eq!(queue.drain_for_lane("side").len(), 1);
    assert!(queue.pending.is_empty());
}

#[test]
fn queue_peek_reports_lane_messages_without_consuming() {
    let mut queue = MessageQueue::new(QueueMode::All);
    queue.pending.push_back(QueuedMessage {
        entry_id: "a".into(),
        lane: "main".into(),
        message: user("first"),
    });
    queue.pending.push_back(QueuedMessage {
        entry_id: "b".into(),
        lane: "side".into(),
        message: user("other"),
    });
    queue.pending.push_back(QueuedMessage {
        entry_id: "c".into(),
        lane: "main".into(),
        message: user("second"),
    });
    let peeked = queue.peek_for_lane("main");
    assert_eq!(
        peeked.iter().map(|m| m.text.as_str()).collect::<Vec<_>>(),
        vec!["first", "second"]
    );
    // Peeking must not change the queue.
    assert_eq!(queue.pending.len(), 3);
}

#[test]
fn queue_take_for_lane_drains_every_lane_entry() {
    let mut queue = MessageQueue::new(QueueMode::OneAtATime);
    queue.pending.push_back(QueuedMessage {
        entry_id: "a".into(),
        lane: "main".into(),
        message: user("first"),
    });
    queue.pending.push_back(QueuedMessage {
        entry_id: "b".into(),
        lane: "side".into(),
        message: user("other"),
    });
    queue.pending.push_back(QueuedMessage {
        entry_id: "c".into(),
        lane: "main".into(),
        message: user("second"),
    });
    // Unlike `drain_for_lane` (which honours `QueueMode`), the dequeue
    // action clears the lane completely regardless of mode. It returns items
    // (ids included) so the caller can record each cancellation.
    let taken: Vec<String> = queue
        .take_items_for_lane("main")
        .into_iter()
        .map(|item| queued_message_text(&item.message))
        .collect();
    assert_eq!(taken, vec!["first", "second"]);
    assert_eq!(queue.pending.len(), 1);
    assert_eq!(queue.pending[0].entry_id, "b");
}
