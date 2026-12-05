use super::*;

#[test]
fn timeout_diagnostic_does_not_attribute_the_stall_to_prompt_content() {
    let unstarted = response_timeout(false, true);
    assert!(unstarted.contains("timed out before any assistant text"));
    assert!(unstarted.contains("did not remove or shorten"));
    assert!(!response_timeout(false, false).contains("instructions"));
    assert!(response_timeout(true, true).contains("after receiving assistant text"));
}

#[test]
fn empty_turn_recovery_requires_tool_result_and_is_bounded_once() {
    assert!(should_recover_empty_turn(None, 0, 1, 0));
    // Visible text sent before the tool call must not suppress recovery
    // when the post-tool-result turn finishes with no new assistant text.
    assert!(should_recover_empty_turn(Some(0), 0, 1, 0));
    assert!(!should_recover_empty_turn(None, 0, 0, 0));
    assert!(!should_recover_empty_turn(Some(1), 0, 1, 0));
    assert!(!should_recover_empty_turn(None, 0, 1, 1));
}

#[test]
fn canonical_history_strips_known_thought_signature_placeholders_only() {
    let base = json!([{
        "role": "assistant",
        "content": "",
        "tool_calls": [{
            "id": "call_1",
            "type": "function",
            "function": {"name": "lookup", "arguments": "{\"key\":\"alpha\"}"}
        }]
    }]);
    for placeholder in [
        "c2tpcF90aG91Z2h0X3NpZ25hdHVyZV92YWxpZGF0b3I=",
        "skip_thought_signature_validator",
    ] {
        let mut with_placeholder = base.clone();
        with_placeholder[0]["tool_calls"][0]["extra_content"] = json!({
            "google": {"thought_signature": placeholder}
        });
        assert_eq!(
            canonical_history(with_placeholder.as_array().unwrap()),
            canonical_history(base.as_array().unwrap())
        );
    }
    let mut with_real_signature = base.clone();
    with_real_signature[0]["tool_calls"][0]["extra_content"] = json!({
        "google": {"thought_signature": "real-opaque-signature"}
    });
    assert_ne!(
        canonical_history(with_real_signature.as_array().unwrap()),
        canonical_history(base.as_array().unwrap())
    );
}

fn identity(id: &str, protocol: Protocol) -> Identity {
    Identity {
        account: request_pool::AccountRoute {
            id: id.into(),
            profile: PathBuf::new(),
        },
        model: "test".into(),
        system: String::new(),
        instructions_bytes: 0,
        tools: Vec::new(),
        protocol,
        caller: None,
    }
}

#[test]
fn expired_response_ids_cannot_claim_a_live_worker() {
    let sessions = Sessions::default();
    let (_events, receiver) = mpsc::sync_channel(1);
    let (commands, prompts) = mpsc::sync_channel(1);
    let cancel = Arc::new(AtomicBool::new(false));
    let identity = identity("same", Protocol::Responses);
    let live = Live {
        account_id: "same".into(),
        cancel: cancel.clone(),
        turn: Arc::new(Mutex::new(Session {
            receiver,
            commands,
            cancel,
            tool_result_generation: Arc::new(AtomicUsize::new(0)),
            pending: BTreeMap::new(),
            expected: Vec::new(),
            transcript: None,
            identity,
            expires: Instant::now() - POLL,
            supports_images: false,
        })),
    };
    let id = format!("resp_acp_{}", "0".repeat(48));
    sessions.0.lock().unwrap().insert(id.clone(), live);
    assert!(sessions.context(&id, None).is_err());
    assert!(prompts.try_recv().is_err());
}

#[test]
fn account_reset_cancels_and_forgets_pending_continuations() {
    let state = AcpState::default();
    let (_sender, receiver) = mpsc::sync_channel(1);
    let cancel = Arc::new(AtomicBool::new(false));
    let (commands, _) = mpsc::sync_channel(1);
    let turn = Live {
        account_id: "old".into(),
        cancel: cancel.clone(),
        turn: Arc::new(Mutex::new(Session {
            receiver,
            commands,
            cancel: cancel.clone(),
            tool_result_generation: Arc::new(AtomicUsize::new(0)),
            supports_images: false,
            pending: BTreeMap::new(),
            expected: Vec::new(),
            transcript: None,
            identity: identity("old", Protocol::Chat),
            expires: Instant::now() + TOOL_WAIT,
        })),
    };
    state
        .agents
        .0
        .lock()
        .unwrap()
        .insert("old-call".into(), turn);
    reset_account(&state).unwrap();
    assert!(cancel.load(Ordering::Acquire));
    assert!(state.agents.0.lock().unwrap().is_empty());
}

#[test]
fn pending_tools_require_matching_history_identity_and_single_delivery() {
    let sessions = Sessions::default();
    let (events, receiver) = mpsc::sync_channel(4);
    let cancel = Arc::new(AtomicBool::new(false));
    let (result, delivered) = mpsc::sync_channel(1);
    let call = json!({"id":"call_test","type":"function","function":{"name":"lookup","arguments":"{ \"key\": \"alpha\" }"}});
    let expected = vec![
        json!({"role":"user","content":"lookup"}),
        json!({"role":"assistant","content":null,"tool_calls":[call]}),
    ];
    let first = identity("first", Protocol::Chat);
    let (commands, _) = mpsc::sync_channel(1);
    let turn = Live {
        account_id: "first".into(),
        cancel: cancel.clone(),
        turn: Arc::new(Mutex::new(Session {
            receiver,
            commands,
            cancel: cancel.clone(),
            tool_result_generation: Arc::new(AtomicUsize::new(0)),
            supports_images: false,
            pending: BTreeMap::from([("call_test".into(), result)]),
            expected: expected.clone(),
            transcript: None,
            identity: first.clone(),
            expires: Instant::now() + TOOL_WAIT,
        })),
    };
    sessions
        .0
        .lock()
        .unwrap()
        .insert("call_test".into(), turn.clone());
    let mut messages = expected.clone();
    messages.push(json!({"role":"tool","tool_call_id":"call_test","content":"RESULT"}));
    let mut request = bridge::Completion {
        policy: bridge::PromptProfile::Append,
        model: "test".into(),
        alias: "test".into(),
        prompt: Vec::new(),
        system: String::new(),
        instructions_bytes: 0,
        stream: false,
        ignored_parameters: Vec::new(),
        tools: Vec::new(),
        messages: messages.clone(),
        results: vec![messages.last().unwrap().clone()],
    };
    assert!(sessions
        .resume(&request, &identity("other", Protocol::Chat), None)
        .is_err());
    request.messages[0]["content"] = json!("changed");
    assert!(sessions.resume(&request, &first, None).is_err());
    assert!(delivered.try_recv().is_err());
    request.messages = messages;
    request.messages[1]
        .as_object_mut()
        .unwrap()
        .remove("content");
    request.messages[1]["tool_calls"][0]["function"]["arguments"] =
        json!("{\"key\":\"alpha\"}");
    request.messages[1]["tool_calls"][0]["extra_content"] = json!({
        "google":{"thought_signature":"c2tpcF90aG91Z2h0X3NpZ25hdHVyZV92YWxpZGF0b3I="}
    });
    assert!(sessions.resume(&request, &first, None).unwrap().is_some());
    assert_eq!(delivered.recv().unwrap()["content"][0]["text"], "RESULT");
    assert_eq!(
        turn.turn
            .lock()
            .unwrap()
            .tool_result_generation
            .load(Ordering::Acquire),
        1
    );
    assert!(sessions.resume(&request, &first, None).is_err());
    drop(events);
}

#[test]
fn abandon_account_only_drops_target_sessions_and_live_counts_deduplicate() {
    let sessions = Sessions::default();
    sessions.set_max_live(128);
    assert_eq!(sessions.max_live(), 128);
    let mk_live = |id: &str| {
        let (_s, receiver) = mpsc::sync_channel(1);
        let (commands, _) = mpsc::sync_channel(1);
        let cancel = Arc::new(AtomicBool::new(false));
        let live = Live {
            account_id: id.into(),
            cancel: cancel.clone(),
            turn: Arc::new(Mutex::new(Session {
                receiver,
                commands,
                cancel: cancel.clone(),
                tool_result_generation: Arc::new(AtomicUsize::new(0)),
                supports_images: false,
                pending: BTreeMap::new(),
                expected: Vec::new(),
                transcript: None,
                identity: identity(id, Protocol::Chat),
                expires: Instant::now() + TOOL_WAIT,
            })),
        };
        (live, cancel)
    };
    let (acc_a, cancel_a) = mk_live("acc-a");
    let (acc_b, cancel_b) = mk_live("acc-b");
    {
        let mut map = sessions.0.lock().unwrap();
        // Two tool IDs sharing one live session for acc-a should count as 1.
        map.insert("call-a1".into(), acc_a.clone());
        map.insert("call-a2".into(), acc_a);
        map.insert("call-b1".into(), acc_b);
    }
    let counts = sessions.live_counts_by_account();
    assert_eq!(counts.get("acc-a"), Some(&1));
    assert_eq!(counts.get("acc-b"), Some(&1));

    sessions.abandon_account("acc-a");
    assert!(cancel_a.load(Ordering::Acquire));
    assert!(!cancel_b.load(Ordering::Acquire));
    let counts_after = sessions.live_counts_by_account();
    assert_eq!(counts_after.get("acc-a"), None);
    assert_eq!(counts_after.get("acc-b"), Some(&1));
}
