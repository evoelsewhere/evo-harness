//! What the engine asks the person, as an ACP permission request, and the
//! answer back (plan 3.4).

use agent_client_protocol::v1::schema::{
    ContentBlock, PermissionOption, PermissionOptionId, PermissionOptionKind,
    RequestPermissionOutcome, RequestPermissionRequest, SessionId, TextContent, ToolCallContent,
    ToolCallUpdate,
};
use serde_json::{json, Value};

/// The request for `question`, a `ui_dialog_request` or what
/// [`crate::connectors::Tool::question`] gives; `None` when it has no choices.
pub fn request(
    session: &SessionId,
    mut call: ToolCallUpdate,
    question: &Value,
) -> Option<RequestPermissionRequest> {
    let ui = question.get("ui")?;
    let options = ui.get("options")?.as_array()?;
    if options.is_empty() {
        return None;
    }
    if call.fields.title.is_none() {
        if let Some(title) = ui.get("title").and_then(Value::as_str) {
            call.fields.title = Some(without_control(title));
        }
    }
    if call.fields.content.as_ref().is_none_or(Vec::is_empty) {
        if let Some(description) = ui.get("description").and_then(Value::as_str) {
            let description = without_control_keep_ws(description);
            if !description.is_empty() {
                call.fields.content = Some(vec![ToolCallContent::from(ContentBlock::Text(
                    TextContent::new(description),
                ))]);
            }
        }
    }
    let options = options
        .iter()
        .enumerate()
        .map(|(index, option)| {
            PermissionOption::new(
                PermissionOptionId::new(index.to_string()),
                option_name(option, index),
                option_kind(option),
            )
        })
        .collect();
    Some(RequestPermissionRequest::new(
        session.clone(),
        call,
        options,
    ))
}

/// The index of the choice the person took; `None` for everything that is not
/// one of the choices of `question`.
pub fn choice(question: &Value, outcome: Option<&RequestPermissionOutcome>) -> Option<usize> {
    let selected = match outcome? {
        RequestPermissionOutcome::Selected(selected) => selected,
        _ => return None,
    };
    let id = selected.option_id.0.as_ref();
    let count = match question.get("ui").and_then(|ui| ui.get("options")) {
        Some(Value::Array(options)) => options.len(),
        _ => 0,
    };
    (0..count).find(|index| index.to_string() == id)
}

/// Whether the person said yes, once or for longer.
pub fn allows(question: &Value, outcome: Option<&RequestPermissionOutcome>) -> bool {
    choice(question, outcome).is_some_and(|index| {
        matches!(
            option_kind(&question["ui"]["options"][index]),
            PermissionOptionKind::AllowOnce | PermissionOptionKind::AllowAlways
        )
    })
}

/// The engine's `ui_dialog_response`: without a choice a refusal.
pub fn reply(question: &Value, outcome: Option<&RequestPermissionOutcome>) -> Value {
    let request_id = question.get("requestId").cloned().unwrap_or(Value::Null);
    match choice(question, outcome) {
        Some(index) => json!({
            "type": "ui_dialog_response",
            "requestId": request_id,
            "answer": { "index": index },
            "cancelled": false,
        }),
        None => json!({
            "type": "ui_dialog_response",
            "requestId": request_id,
            "answer": null,
            "cancelled": true,
        }),
    }
}

fn option_name(option: &Value, index: usize) -> String {
    match option.get("title").and_then(Value::as_str) {
        Some(title) => {
            let title = without_control(title);
            if title.is_empty() {
                format!("Option {}", index + 1)
            } else {
                title
            }
        }
        None => format!("Option {}", index + 1),
    }
}

fn option_kind(option: &Value) -> PermissionOptionKind {
    match option.get("permission").and_then(Value::as_str) {
        Some("reject") => return PermissionOptionKind::RejectOnce,
        Some("allow-chat") => return PermissionOptionKind::AllowAlways,
        _ => {}
    }
    let title = option
        .get("title")
        .and_then(Value::as_str)
        .map(without_control)
        .map(|title| title.trim().to_string())
        .filter(|title| !title.is_empty());
    let Some(title) = title else {
        return PermissionOptionKind::RejectOnce;
    };
    for word in ["deny", "reject", "no", "cancel", "stop"] {
        if starts_with_word(&title, word) {
            return PermissionOptionKind::RejectOnce;
        }
    }
    if starts_with_ci(&title, "always allow") {
        return PermissionOptionKind::AllowAlways;
    }
    if title.eq_ignore_ascii_case("allow") {
        return PermissionOptionKind::AllowOnce;
    }
    if starts_with_ci(&title, "allow once") {
        return PermissionOptionKind::AllowOnce;
    }
    if starts_with_word(&title, "allow") {
        return PermissionOptionKind::AllowAlways;
    }
    PermissionOptionKind::RejectOnce
}

/// Whether `s` starts with `word` (any case) as a whole word.
fn starts_with_word(s: &str, word: &str) -> bool {
    let Some(head) = s.get(..word.len()) else {
        return false;
    };
    let Some(tail) = s.get(word.len()..) else {
        return false;
    };
    if !head.eq_ignore_ascii_case(word) {
        return false;
    }
    match tail.chars().next() {
        Some(next) => !next.is_alphanumeric(),
        None => true,
    }
}

fn starts_with_ci(s: &str, phrase: &str) -> bool {
    s.get(..phrase.len())
        .is_some_and(|head| head.eq_ignore_ascii_case(phrase))
}

fn without_control(s: &str) -> String {
    s.chars().filter(|c| !c.is_control()).collect()
}

fn without_control_keep_ws(s: &str) -> String {
    s.chars()
        .filter(|c| !c.is_control() || *c == '\n' || *c == '\t')
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use agent_client_protocol::v1::schema::{
        SelectedPermissionOutcome, ToolCallId, ToolCallUpdateFields,
    };
    use serde_json::{json, Value};

    fn session() -> SessionId {
        SessionId::new("s1")
    }

    fn empty_call() -> ToolCallUpdate {
        ToolCallUpdate::new(ToolCallId::new("c1"), ToolCallUpdateFields::new())
    }

    fn question(ui: Value) -> Value {
        json!({"type": "ui_dialog_request", "requestId": "r1", "toolCallId": "c1", "ui": ui})
    }

    fn selected(id: &str) -> RequestPermissionOutcome {
        RequestPermissionOutcome::Selected(SelectedPermissionOutcome::new(PermissionOptionId::new(
            id,
        )))
    }

    fn content_text(req: &RequestPermissionRequest) -> Vec<String> {
        req.tool_call
            .fields
            .content
            .as_ref()
            .map(|content| {
                content
                    .iter()
                    .map(|block| match block {
                        ToolCallContent::Content(c) => match &c.content {
                            ContentBlock::Text(t) => t.text.clone(),
                            _ => String::new(),
                        },
                        _ => String::new(),
                    })
                    .collect()
            })
            .unwrap_or_default()
    }

    fn kinds(req: &RequestPermissionRequest) -> Vec<PermissionOptionKind> {
        req.options.iter().map(|o| o.kind).collect()
    }

    fn names(req: &RequestPermissionRequest) -> Vec<String> {
        req.options.iter().map(|o| o.name.clone()).collect()
    }

    fn ids(req: &RequestPermissionRequest) -> Vec<String> {
        req.options
            .iter()
            .map(|o| o.option_id.0.to_string())
            .collect()
    }

    fn edit_question(title: &str, description: &str) -> Value {
        json!({
            "type": "ui_dialog_request",
            "requestId": "approve:c1",
            "toolCallId": "c1",
            "ui": {
                "kind": "confirm",
                "title": title,
                "description": description,
                "approval": {"kind": "edit", "tool": "edit"},
                "options": [
                    {"title": "Allow"},
                    {"title": "Allow edits for this chat", "permission": "allow-chat"},
                    {"title": "Deny", "permission": "reject"}
                ]
            }
        })
    }

    fn assert_allow_allow_always_reject(q: &Value, title: &str, description: &str) {
        let req = request(&session(), empty_call(), q).unwrap();
        assert_eq!(
            kinds(&req),
            vec![
                PermissionOptionKind::AllowOnce,
                PermissionOptionKind::AllowAlways,
                PermissionOptionKind::RejectOnce,
            ]
        );
        assert_eq!(ids(&req), vec!["0", "1", "2"]);
        assert_eq!(
            names(&req),
            vec!["Allow", "Allow edits for this chat", "Deny"]
        );
        assert_eq!(req.tool_call.fields.title.as_deref(), Some(title));
        let text = content_text(&req);
        assert_eq!(text, vec![description.to_string()]);
    }

    #[test]
    fn the_edit_file_question_is_mapped() {
        assert_allow_allow_always_reject(
            &edit_question("Edit file?", "a.txt (+1 −1)"),
            "Edit file?",
            "a.txt (+1 −1)",
        );
    }

    #[test]
    fn the_write_file_question_is_mapped() {
        assert_allow_allow_always_reject(
            &edit_question("Write file?", "a.txt (1 line)"),
            "Write file?",
            "a.txt (1 line)",
        );
    }

    #[test]
    fn the_write_file_question_for_a_new_path_is_mapped() {
        assert_allow_allow_always_reject(
            &edit_question("Write file?", "b/new.txt (1 line)"),
            "Write file?",
            "b/new.txt (1 line)",
        );
    }

    #[test]
    fn the_connector_question_is_mapped() {
        let q = json!({
            "requestId": "r1",
            "ui": {
                "title": "Allow docs to run search?",
                "description": "{...}",
                "options": [
                    {"title": "Allow once"},
                    {"title": "Always allow (also in the app)"},
                    {"title": "Deny"}
                ]
            }
        });
        let req = request(&session(), empty_call(), &q).unwrap();
        assert_eq!(
            kinds(&req),
            vec![
                PermissionOptionKind::AllowOnce,
                PermissionOptionKind::AllowAlways,
                PermissionOptionKind::RejectOnce,
            ]
        );
        assert_eq!(
            names(&req),
            vec!["Allow once", "Always allow (also in the app)", "Deny"]
        );
        assert_eq!(
            req.tool_call.fields.title.as_deref(),
            Some("Allow docs to run search?")
        );
    }

    #[test]
    fn an_allow_title_is_allow_once() {
        let req = request(
            &session(),
            empty_call(),
            &question(json!({"options": [{"title": "Allow"}]})),
        )
        .unwrap();
        assert_eq!(kinds(&req), vec![PermissionOptionKind::AllowOnce]);
    }

    #[test]
    fn an_allow_once_title_is_allow_once() {
        let req = request(
            &session(),
            empty_call(),
            &question(json!({"options": [{"title": "Allow once"}]})),
        )
        .unwrap();
        assert_eq!(kinds(&req), vec![PermissionOptionKind::AllowOnce]);
    }

    #[test]
    fn an_allow_with_more_text_is_allow_always() {
        let req = request(
            &session(),
            empty_call(),
            &question(json!({"options": [{"title": "Allow for this session"}]})),
        )
        .unwrap();
        assert_eq!(kinds(&req), vec![PermissionOptionKind::AllowAlways]);
    }

    #[test]
    fn an_always_allow_title_is_allow_always() {
        let req = request(
            &session(),
            empty_call(),
            &question(json!({"options": [{"title": "Always allow (also in the app)"}]})),
        )
        .unwrap();
        assert_eq!(kinds(&req), vec![PermissionOptionKind::AllowAlways]);
    }

    #[test]
    fn an_allow_chat_permission_is_allow_always() {
        let req = request(
            &session(),
            empty_call(),
            &question(json!({"options": [{"title": "Allow edits for this chat", "permission": "allow-chat"}]})),
        )
        .unwrap();
        assert_eq!(kinds(&req), vec![PermissionOptionKind::AllowAlways]);
    }

    #[test]
    fn a_reject_permission_is_reject_once() {
        let req = request(
            &session(),
            empty_call(),
            &question(json!({"options": [{"title": "Deny", "permission": "reject"}]})),
        )
        .unwrap();
        assert_eq!(kinds(&req), vec![PermissionOptionKind::RejectOnce]);
    }

    #[test]
    fn the_permission_field_wins_over_the_title() {
        let req = request(
            &session(),
            empty_call(),
            &question(json!({"options": [{"title": "Allow", "permission": "reject"}]})),
        )
        .unwrap();
        assert_eq!(kinds(&req), vec![PermissionOptionKind::RejectOnce]);
    }

    #[test]
    fn a_deny_like_title_is_reject_once() {
        for title in [
            "Deny",
            "deny all",
            "Reject",
            "reject this",
            "No",
            "no thanks",
            "Cancel",
            "cancel now",
            "Stop",
            "STOP now",
        ] {
            let req = request(
                &session(),
                empty_call(),
                &question(json!({"options": [{"title": title}]})),
            )
            .unwrap();
            assert_eq!(
                kinds(&req),
                vec![PermissionOptionKind::RejectOnce],
                "{title}"
            );
        }
    }

    #[test]
    fn an_unrecognized_label_is_reject_once() {
        let req = request(
            &session(),
            empty_call(),
            &question(json!({"options": [{"title": "Do whatever you like"}]})),
        )
        .unwrap();
        assert_eq!(kinds(&req), vec![PermissionOptionKind::RejectOnce]);
    }

    #[test]
    fn a_longer_word_starting_with_allow_is_reject_once() {
        let req = request(
            &session(),
            empty_call(),
            &question(json!({"options": [{"title": "Allowed"}]})),
        )
        .unwrap();
        assert_eq!(kinds(&req), vec![PermissionOptionKind::RejectOnce]);
    }

    #[test]
    fn request_returns_none_when_there_are_no_options() {
        let q = question(json!({"title": "Edit?", "options": []}));
        assert!(request(&session(), empty_call(), &q).is_none());
    }

    #[test]
    fn request_returns_none_when_options_are_not_a_list() {
        for options in [json!("nope"), json!(42), json!({}), json!(null)] {
            let q = question(json!({"title": "Edit?", "options": options}));
            assert!(request(&session(), empty_call(), &q).is_none());
        }
        let q = question(json!({"title": "Edit?"}));
        assert!(request(&session(), empty_call(), &q).is_none());
    }

    #[test]
    fn an_option_without_a_title_is_named_option_n() {
        let q = question(json!({"options": [{"title": "Allow"}, {}, {"title": "Deny"}]}));
        let req = request(&session(), empty_call(), &q).unwrap();
        assert_eq!(names(&req), vec!["Allow", "Option 2", "Deny"]);
    }

    #[test]
    fn an_option_whose_title_is_not_text_is_named_option_n() {
        let q = question(json!({"options": [{"title": 42}, {"title": true}, {"title": null}]}));
        let req = request(&session(), empty_call(), &q).unwrap();
        assert_eq!(names(&req), vec!["Option 1", "Option 2", "Option 3"]);
    }

    #[test]
    fn control_characters_are_removed_from_option_names() {
        let q = question(json!({"options": [{"title": "Den\u{0000}y"}]}));
        let req = request(&session(), empty_call(), &q).unwrap();
        assert_eq!(names(&req), vec!["Deny"]);
        assert_eq!(kinds(&req), vec![PermissionOptionKind::RejectOnce]);
    }

    #[test]
    fn the_call_keeps_its_own_title_when_it_has_one() {
        let call = ToolCallUpdate::new(
            ToolCallId::new("c1"),
            ToolCallUpdateFields::new().title(Some("Edit".to_string())),
        );
        let q = question(json!({"title": "Write file?", "options": [{"title": "Allow"}]}));
        let req = request(&session(), call, &q).unwrap();
        assert_eq!(req.tool_call.fields.title.as_deref(), Some("Edit"));
    }

    #[test]
    fn the_description_keeps_newlines_and_tabs_but_drops_other_control_characters() {
        let q = question(json!({
            "options": [{"title": "Allow"}],
            "description": "line1\r\nline2\tend\u{0007}"
        }));
        let req = request(&session(), empty_call(), &q).unwrap();
        assert_eq!(content_text(&req), vec!["line1\nline2\tend"]);
    }

    #[test]
    fn the_description_is_not_added_when_the_call_has_content() {
        let call = ToolCallUpdate::new(
            ToolCallId::new("c1"),
            ToolCallUpdateFields::new().content(Some(vec![ToolCallContent::from("existing")])),
        );
        let q = question(json!({
            "title": "Edit?",
            "description": "a description",
            "options": [{"title": "Allow"}]
        }));
        let req = request(&session(), call, &q).unwrap();
        assert_eq!(content_text(&req), vec!["existing"]);
    }

    #[test]
    fn choice_is_none_for_no_outcome() {
        let q = question(json!({"options": [{"title": "Allow"}, {"title": "Deny"}]}));
        assert_eq!(choice(&q, None), None);
    }

    #[test]
    fn choice_is_none_for_a_cancelled_outcome() {
        let q = question(json!({"options": [{"title": "Allow"}]}));
        assert_eq!(choice(&q, Some(&RequestPermissionOutcome::Cancelled)), None);
    }

    #[test]
    fn choice_returns_the_index_for_a_selected_option() {
        let q = question(
            json!({"options": [{"title": "Allow"}, {"title": "Allow once"}, {"title": "Deny"}]}),
        );
        for (id, want) in [("0", Some(0)), ("1", Some(1)), ("2", Some(2))] {
            assert_eq!(choice(&q, Some(&selected(id))), want, "{id}");
        }
    }

    #[test]
    fn choice_is_none_for_an_id_that_is_not_an_existing_option() {
        let q = question(json!({"options": [{"title": "Allow"}, {"title": "Deny"}]}));
        for id in ["01", "+1", " 1", "7", "2", "3", "-1", "0x0", "one"] {
            assert_eq!(choice(&q, Some(&selected(id))), None, "{id}");
        }
    }

    #[test]
    fn choice_is_none_when_there_are_no_options() {
        let q = question(json!({"options": []}));
        assert_eq!(choice(&q, Some(&selected("0"))), None);
    }

    #[test]
    fn reply_refuses_when_there_is_no_choice() {
        let q = json!({"type": "ui_dialog_request", "requestId": "approve:c1", "ui": {"options": [{"title": "Allow"}]}});
        assert_eq!(
            reply(&q, Some(&RequestPermissionOutcome::Cancelled)),
            json!({"type": "ui_dialog_response", "requestId": "approve:c1", "answer": null, "cancelled": true})
        );
    }

    #[test]
    fn reply_answers_with_the_chosen_index() {
        let q = json!({"type": "ui_dialog_request", "requestId": "r1", "ui": {"options": [{"title": "Allow"}, {"title": "Deny"}]}});
        assert_eq!(
            reply(&q, Some(&selected("1"))),
            json!({"type": "ui_dialog_response", "requestId": "r1", "answer": {"index": 1}, "cancelled": false})
        );
    }
}
