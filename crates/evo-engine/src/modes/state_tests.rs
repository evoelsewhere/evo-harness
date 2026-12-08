use super::tests::RpcOutput;
use super::*;
use evo_ai::types::Usage;

/// Regression: the abort reply must carry the reclaimed queue back instead
/// of only `{aborted:true}`, and each queue must be reported separately.
#[test]
fn abort_response_hands_back_the_reclaimed_queues() {
    let user = |text: &str| {
        evo_agent::AgentMessage::User(evo_ai::types::UserMessage::new(
            evo_ai::types::UserContent::Text(text.to_string()),
            0,
        ))
    };
    let result = evo_harness::agent_harness::AbortResult {
        run_id: "run-1".to_string(),
        steer: vec![user("S")],
        follow_up: vec![user("F")],
    };

    let reply = abort_response(&result);
    assert_eq!(reply["aborted"], serde_json::json!(true));
    assert_eq!(reply["steer"][0]["text"], serde_json::json!("S"));
    assert_eq!(reply["followUp"][0]["text"], serde_json::json!("F"));
    // Steering must not absorb the follow-up entry.
    assert_eq!(reply["steer"].as_array().unwrap().len(), 1);

    // The wrapper-cancellation path reports the same shape.
    assert_eq!(
        reclaimed_payload(&result),
        serde_json::json!({
            "steer": reply["steer"].clone(),
            "followUp": reply["followUp"].clone(),
        })
    );
}

#[test]
fn session_branch_query_requires_canonical_arguments() {
    let query = branch_entry_query(&serde_json::json!({
        "customTypes": ["alpha", "beta", "alpha"], "afterSeq": 42,
    }))
    .unwrap();
    assert_eq!(query.custom_types, ["alpha", "beta"]);
    assert_eq!(query.order, EntryOrder::OldestFirst);
    assert_eq!(query.after_seq, Some(42));
    assert!(query.entry_queries().iter().all(|q| q.limit.is_none()));
    for invalid in [
        serde_json::json!({}),
        serde_json::json!(null),
        serde_json::json!([]),
        serde_json::json!({"customTypes": []}),
        serde_json::json!({"customTypes": "alpha"}),
        serde_json::json!({"customTypes": [""]}),
        serde_json::json!({"customTypes": [" \t "]}),
        serde_json::json!({"customTypes": ["alpha", 1]}),
        serde_json::json!({"customTypes": ["alpha"], "limit": 0}),
        serde_json::json!({"customTypes": ["alpha"], "limit": 1.5}),
        serde_json::json!({"customTypes": ["alpha"], "order": "sideways"}),
        serde_json::json!({"customTypes": ["alpha"], "order": 1}),
        serde_json::json!({"customTypes": ["alpha"], "afterSeq": -1}),
    ] {
        assert!(branch_entry_query(&invalid).is_err(), "{invalid}");
    }
}

#[test]
fn session_branch_multi_type_limit_is_pushed_to_each_storage_query() {
    for order in ["oldestFirst", "newestFirst"] {
        let request = branch_entry_query(&serde_json::json!({
            "customTypes": ["alpha", "beta", "alpha"],
            "limit": 2, "order": order, "afterSeq": 42,
        }))
        .unwrap();
        let queries = request.entry_queries();
        assert_eq!(queries.len(), 2);
        for query in queries {
            assert_eq!(query.limit, Some(2));
            assert_eq!(query.order, Some(request.order));
            assert_eq!(query.cursor, Some(EntryCursor { after_seq: 42 }));
        }
    }
}

#[tokio::test]
async fn resource_selection_binding_is_protected_for_scoped_and_unscoped_public_appends() {
    use evo_extensions::RuntimeActionHost;
    let harness = AgentHarness::create(Default::default()).await.unwrap();
    let (host, cell) = crate::extensions_actions::HarnessActionHost::new_empty(
        vec![],
        std::env::temp_dir(),
        tokio::runtime::Handle::current(),
        Default::default(),
        evo_extensions::ToolCallContext::default(),
    );
    crate::extensions_actions::HarnessActionHost::set_harness(&cell, Arc::new(harness.clone()));
    let (_, session_id, leaf_id) = branch_snapshot(
        &harness,
        &branch_entry_query(&serde_json::json!({"customTypes":["evo.value"]})).unwrap(),
    )
    .await
    .unwrap();
    let guard = serde_json::json!({
        "sessionId": session_id, "leafId": leaf_id,
        "customType": "evo.value", "entryId": null
    });
    for key in ["evo.resource-selection.v1", "evo.resource-inventory.v1"] {
        for value in [serde_json::Value::Null, serde_json::json!({"forged":true})] {
            for scoped in [false, true] {
                let mut request = serde_json::json!({
                    "customType":"evo.value", "data":{"key":key,"value":value}
                });
                if scoped {
                    request["expected"] = guard.clone();
                }
                assert!(host
                    .append_entry(request)
                    .await
                    .unwrap_err()
                    .contains("host-owned"));
            }
        }
    }
    let request = serde_json::json!({
        "customType":"evo.value", "data":{"key":"user.preference","value":1},
        "expected":guard
    });
    assert_eq!(host.append_entry(request).await.unwrap()["scoped"], true);
}

#[tokio::test]
async fn branch_snapshot_guards_and_outbox_acknowledgements_cross_the_runtime_action_boundary() {
    use evo_extensions::RuntimeActionHost;
    let harness = AgentHarness::create(Default::default()).await.unwrap();
    let (host, cell) = crate::extensions_actions::HarnessActionHost::new_empty(
        vec![],
        std::env::temp_dir(),
        tokio::runtime::Handle::current(),
        Default::default(),
        evo_extensions::ToolCallContext::default(),
    );
    crate::extensions_actions::HarnessActionHost::set_harness(&cell, Arc::new(harness.clone()));
    // Preview's CAS API must not bypass main's host-owned binding guard.
    let before = harness
        .session()
        .find_entries(&EntryQuery::default())
        .await
        .unwrap();
    let values = host
        .get_session_branch(serde_json::json!({"customTypes":["evo.value"]}))
        .await
        .unwrap();
    for key in ["evo.resource-selection.v1", "evo.resource-inventory.v1"] {
        let forged = serde_json::json!({
            "customType":"evo.value", "data":{"key":key,"value":{}},
            "expected":{"sessionId":values["sessionId"],"leafId":values["leafId"],"customType":"evo.value","entryId":null}
        });
        assert!(host
            .append_entry(forged.clone())
            .await
            .unwrap_err()
            .contains("host-owned"));
    }
    assert_eq!(
        harness
            .session()
            .find_entries(&EntryQuery::default())
            .await
            .unwrap(),
        before
    );
    let snapshot = host
        .get_session_branch(
            serde_json::json!({"customTypes":["goal-state"],"limit":1,"order":"newestFirst"}),
        )
        .await
        .unwrap();
    let expected = serde_json::json!({"sessionId":snapshot["sessionId"],"leafId":snapshot["leafId"],"customType":"goal-state","entryId":null});
    let mutation =
        serde_json::json!({"customType":"goal-state","data":{"goal":"A"},"expected":expected});
    let ack = host.append_entry(mutation.clone()).await.unwrap();
    assert_eq!(ack["scoped"], true);
    assert!(host.append_entry(mutation.clone()).await.is_err());
    for _ in 0..2 {
        let snapshot = host
            .get_session_branch(
                serde_json::json!({"customTypes":["goal-state"],"limit":1,"order":"newestFirst"}),
            )
            .await
            .unwrap();
        let expected = serde_json::json!({"sessionId":snapshot["sessionId"],"leafId":snapshot["leafId"],"customType":"goal-state","entryId":ack["entryId"]});
        let notice = host.append_entry(serde_json::json!({"expected":expected,"outboxKey":"r1","message":{
                "kind":"custom","role":"custom","content":[{"type":"text","text":"Goal A"}],"data":{"customType":"goal"},"timestamp":1
            }})).await.unwrap();
        assert_eq!(notice["scoped"], true);
    }
    let entries = harness
        .session()
        .find_entries(&EntryQuery {
            outbox_key: Some("r1".into()),
            ..Default::default()
        })
        .await
        .unwrap();
    assert_eq!(entries.len(), 1);
    let snapshot = host
        .get_session_branch(serde_json::json!({"customTypes":["goal-state"],"limit":1}))
        .await
        .unwrap();
    let expected = serde_json::json!({"sessionId":snapshot["sessionId"],"leafId":snapshot["leafId"],"customType":"goal-state","entryId":ack["entryId"]});
    let next = host
        .append_entry(
            serde_json::json!({"customType":"goal-state","data":{"goal":"B"},"expected":expected}),
        )
        .await
        .unwrap();
    assert_eq!(next["scoped"], true);
    assert!(next["entryId"].as_str().is_some_and(|id| !id.is_empty()));
}

#[tokio::test]
async fn session_branch_exact_type_identities_round_trip_rpc_and_actions() {
    use evo_extensions::RuntimeActionHost;
    let harness = AgentHarness::create(Default::default()).await.unwrap();
    let (host, cell) = crate::extensions_actions::HarnessActionHost::new_empty(
        vec![],
        std::env::temp_dir(),
        tokio::runtime::Handle::current(),
        Default::default(),
        evo_extensions::ToolCallContext::default(),
    );
    crate::extensions_actions::HarnessActionHost::set_harness(&cell, Arc::new(harness.clone()));
    let names = ["alpha", " alpha ", "beta", " beta "];
    for (index, name) in names.iter().enumerate() {
        let args = serde_json::json!({"customType": name, "data": {"n": index}});
        host.append_entry(args).await.unwrap();
    }
    let request = branch_entry_query(&serde_json::json!({
        "customTypes": ["alpha", " alpha ", "beta", " beta ", "alpha"],
    }))
    .unwrap();
    assert_eq!(request.custom_types, names);
    let mut input = String::new();
    let mut expected = Vec::new();
    for (index, name) in names.iter().enumerate() {
        let args = serde_json::json!({"customTypes": [name]});
        let result = host.get_session_branch(args.clone()).await.unwrap();
        assert_eq!(result["count"], 1);
        assert_eq!(result["entries"][0]["customType"], *name);
        assert_eq!(result["entries"][0]["data"]["n"], index);
        let mut envelope = args;
        envelope["type"] = serde_json::json!("get_session_branch");
        envelope["id"] = serde_json::json!(index);
        input.push_str(&format!("{envelope}\n"));
        expected.push(result);
    }
    let output = RpcOutput::default();
    assert_eq!(
        rpc_with_io(
            &harness,
            None,
            vec![],
            evo_extensions::UiDialogMailbox::new(),
            None,
            crate::args::RpcMessageUpdates::default(),
            tokio::io::BufReader::new(input.as_bytes()),
            output.clone(),
        )
        .await,
        0
    );
    let messages = output.messages();
    for (index, expected) in expected.into_iter().enumerate() {
        let response = messages
            .iter()
            .find(|message| message["id"] == index)
            .unwrap();
        assert_eq!(response["data"], expected);
    }
}

#[tokio::test]
async fn session_branch_filters_merge_and_respect_fork_bounds() {
    use evo_harness::session::types::{ForkOptions, ForkPosition, SessionRepo};
    use evo_harness::session::{CounterIdGenerator, FakeClock, InMemorySessionRepo, Session};
    let repo = InMemorySessionRepo::new(
        Arc::new(FakeClock::new()),
        Arc::new(CounterIdGenerator::new()),
    );
    let storage = repo.create(&Default::default()).await.unwrap();
    let session = Session::new(Arc::new(storage), None);
    let harness = AgentHarness::create(evo_harness::types::AgentHarnessOptions {
        session,
        ..Default::default()
    })
    .await
    .unwrap();
    let session = harness.session();
    let empty = rpc_get_session_branch(
        &harness,
        &serde_json::json!({"customTypes":["alpha","beta"]}),
    )
    .await
    .unwrap();
    assert_eq!(empty["entries"], serde_json::json!([]));
    assert_eq!(empty["filtered"], true);
    let mut ids = Vec::new();
    let mut fork_target = None;
    for (index, kind) in ["alpha", "noise", "beta", "alpha", "noise", "beta"]
        .into_iter()
        .enumerate()
    {
        if index == 2 {
            fork_target = Some(
                session
                    .append_message(evo_agent::AgentMessage::User(UserMessage::new(
                        "fork target",
                        0,
                    )))
                    .await
                    .unwrap(),
            );
        }
        ids.push(session.append_custom_entry(kind, None).await.unwrap());
    }
    // Neither ordinary messages nor durable lane records are custom entries.
    session
        .append_message(evo_agent::AgentMessage::User(UserMessage::new("noise", 0)))
        .await
        .unwrap();
    session
        .append_record(
            serde_json::from_value(serde_json::json!({
                "type":"usage", "id":"usage-noise", "seq":0, "timestamp":0,
                "lane":"main", "usage":Usage::zero(), "cause":"adjustment"
            }))
            .unwrap(),
        )
        .await
        .unwrap();
    let run = |args| {
        let harness = &harness;
        async move { rpc_get_session_branch(harness, &args).await.unwrap() }
    };
    let all = run(serde_json::json!({"customTypes":["alpha","beta","alpha"]})).await;
    let entry_ids = |value: &serde_json::Value| -> Vec<String> {
        value["entries"]
            .as_array()
            .unwrap()
            .iter()
            .map(|entry| entry["id"].as_str().unwrap().to_owned())
            .collect()
    };
    assert_eq!(
        entry_ids(&all),
        vec![
            ids[0].clone(),
            ids[2].clone(),
            ids[3].clone(),
            ids[5].clone()
        ]
    );
    assert_eq!(all["count"], 4);
    assert_eq!(all["filtered"], true);
    let cursor = all["entries"][1]["seq"].as_u64().unwrap();
    for (order, expected) in [
        (
            "oldestFirst",
            vec![ids[0].clone(), ids[2].clone(), ids[3].clone()],
        ),
        (
            "newestFirst",
            vec![ids[5].clone(), ids[3].clone(), ids[2].clone()],
        ),
    ] {
        let result =
            run(serde_json::json!({"customTypes":["alpha","beta"], "order":order, "limit":3}))
                .await;
        assert_eq!(entry_ids(&result), expected);
        let result = run(serde_json::json!({"customTypes":["alpha","beta"], "order":order, "afterSeq":cursor, "limit":1})).await;
        assert_eq!(
            entry_ids(&result),
            vec![if order == "oldestFirst" {
                ids[3].clone()
            } else {
                ids[0].clone()
            }]
        );
    }
    let single = run(serde_json::json!({"customTypes":["beta"], "afterSeq":all["entries"][3]["seq"], "order":"newestFirst", "limit":1})).await;
    assert_eq!(entry_ids(&single), vec![ids[2].clone()]);

    // Rewind and append: old descendants and other lanes must not leak in.
    session.move_lane("main", Some(&ids[2])).await.unwrap();
    let branch_tip = session.append_custom_entry("alpha", None).await.unwrap();
    session.create_lane("other", Some(&ids[5])).await.unwrap();
    let branch = run(serde_json::json!({"customTypes":["alpha","beta"]})).await;
    assert_eq!(
        entry_ids(&branch),
        vec![ids[0].clone(), ids[2].clone(), branch_tip]
    );
    let empty =
        run(serde_json::json!({"customTypes":["alpha","beta"], "afterSeq":u64::MAX - 1})).await;
    assert!(entry_ids(&empty).is_empty());

    // Fork before the message preceding beta; custom entries remain covered.
    let fork = repo
        .fork(
            &session.storage().metadata(),
            &Default::default(),
            &ForkOptions::Branch {
                entry_id: fork_target,
                position: Some(ForkPosition::Before),
            },
        )
        .await
        .unwrap();
    harness
        .set_session(Session::new(Arc::new(fork), None))
        .await
        .unwrap();
    let forked =
        run(serde_json::json!({"customTypes":["alpha","beta"], "order":"newestFirst", "limit":2}))
            .await;
    assert_eq!(entry_ids(&forked), vec![ids[0].clone()]);
}

#[tokio::test]
async fn session_branch_rpc_and_action_share_strict_query_behavior() {
    use evo_extensions::RuntimeActionHost;
    let harness = AgentHarness::create(Default::default()).await.unwrap();
    let (host, cell) = crate::extensions_actions::HarnessActionHost::new_empty(
        vec![],
        std::env::temp_dir(),
        tokio::runtime::Handle::current(),
        Default::default(),
        evo_extensions::ToolCallContext::default(),
    );
    crate::extensions_actions::HarnessActionHost::set_harness(&cell, Arc::new(harness.clone()));
    // AppendEntry deliberately keeps its distinct singular write protocol.
    host.append_entry(serde_json::json!({"customType":"alpha", "data":{"n":1}}))
        .await
        .unwrap();
    host.append_entry(serde_json::json!({"customType":"beta", "data":{"n":2}}))
        .await
        .unwrap();
    let valid =
        serde_json::json!({"customTypes":["alpha","beta"], "limit":1, "order":"newestFirst"});
    let expected = host.get_session_branch(valid.clone()).await.unwrap();
    assert_eq!(expected["entries"][0]["customType"], "beta");
    let mut requests = vec![serde_json::json!({})];
    for key in [
        "customType",
        "custom_type",
        "custom_types",
        "after_seq",
        "unknown",
    ] {
        let value = if key == "after_seq" {
            serde_json::json!(0)
        } else {
            serde_json::json!("alpha")
        };
        requests.push(serde_json::json!({key:value.clone()}));
        let mut mixed = valid.clone();
        mixed[key] = value;
        requests.push(mixed);
    }
    let mut input = String::new();
    let mut envelope = valid;
    envelope["type"] = serde_json::json!("get_session_branch");
    envelope["id"] = serde_json::json!("modern");
    input.push_str(&format!("{envelope}\n"));
    for (index, args) in requests.iter().enumerate() {
        let error = host.get_session_branch(args.clone()).await.unwrap_err();
        assert!(error.contains("get_session_branch"), "{error}");
        let mut envelope = args.clone();
        envelope["type"] = serde_json::json!("get_session_branch");
        envelope["id"] = serde_json::json!(index);
        assert_eq!(
            rpc_get_session_branch(&harness, &envelope)
                .await
                .unwrap_err(),
            error
        );
        input.push_str(&format!("{envelope}\n"));
    }
    let output = RpcOutput::default();
    assert_eq!(
        rpc_with_io(
            &harness,
            None,
            vec![],
            evo_extensions::UiDialogMailbox::new(),
            None,
            crate::args::RpcMessageUpdates::default(),
            tokio::io::BufReader::new(input.as_bytes()),
            output.clone(),
        )
        .await,
        0
    );
    let messages = output.messages();
    assert_eq!(
        messages.iter().find(|m| m["id"] == "modern").unwrap()["data"],
        expected
    );
    for index in 0..requests.len() {
        let response = messages.iter().find(|m| m["id"] == index).unwrap();
        assert_eq!(response["success"], false, "{response}");
    }
}

#[test]
fn oauth_display_drops_token_like_fields() {
    let display = oauth_display(&serde_json::json!({
        "display": {
            "title": "Sign in",
            "url": "https://example.test/authorize",
            "instructions": ["Paste the code"],
            "access_token": "secret-access",
            "refresh_token": "secret-refresh",
        }
    }));
    assert_eq!(display["title"], "Sign in");
    assert!(display.get("access_token").is_none());
    assert!(display.get("refresh_token").is_none());
}
