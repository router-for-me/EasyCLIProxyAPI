use super::*;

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

fn mk_live(
    id: &str,
    protocol: Protocol,
    expires: Instant,
    pending: BTreeMap<String, mpsc::SyncSender<Value>>,
    expected: Vec<Value>,
) -> (Live, Arc<AtomicBool>, Arc<PromptSlot>) {
    let events = EventQueue::new(4);
    let commands = PromptSlot::new();
    let cancel = Arc::new(AtomicBool::new(false));
    let live = Live {
        account_id: id.into(),
        cancel: cancel.clone(),
        events: events.clone(),
        commands: commands.clone(),
        turn: Arc::new(Mutex::new(Session {
            events,
            commands: commands.clone(),
            cancel: cancel.clone(),
            tool_result_generation: Arc::new(AtomicUsize::new(0)),
            pending,
            expected,
            transcript: None,
            identity: identity(id, protocol),
            expires,
            supports_images: false,
        })),
    };
    (live, cancel, commands)
}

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
    for (vis, prev, cur, attempts, expected) in [
        (None, 0, 1, 0, true),
        (Some(0), 0, 1, 0, true),
        (None, 0, 0, 0, false),
        (Some(1), 0, 1, 0, false),
        (None, 0, 1, 1, false),
    ] {
        assert_eq!(should_recover_empty_turn(vis, prev, cur, attempts), expected);
    }
}

#[test]
fn canonical_history_strips_known_thought_signature_placeholders_only() {
    let base = json!([{"role":"assistant","content":"","tool_calls":[{"id":"call_1","type":"function","function":{"name":"lookup","arguments":"{\"key\":\"alpha\"}"}}]}]);
    let base_canon = canonical_history(base.as_array().unwrap());
    for (sig, same) in [
        ("c2tpcF90aG91Z2h0X3NpZ25hdHVyZV92YWxpZGF0b3I=", true),
        ("skip_thought_signature_validator", true),
        ("real-opaque-signature", false),
    ] {
        let mut msg = base.clone();
        msg[0]["tool_calls"][0]["extra_content"] = json!({"google":{"thought_signature":sig}});
        assert_eq!(canonical_history(msg.as_array().unwrap()) == base_canon, same);
    }
}

#[test]
fn expired_response_ids_cannot_claim_a_live_worker() {
    let sessions = Sessions::default();
    let (live, _, prompts) = mk_live("same", Protocol::Responses, Instant::now() - POLL, BTreeMap::new(), Vec::new());
    let id = format!("resp_acp_{}", "0".repeat(48));
    sessions.0.lock().unwrap().insert(id.clone(), live);
    assert!(sessions.context(&id, None).is_err());
    assert!(prompts.inner.lock().unwrap().0.is_none());
}

#[test]
fn account_reset_cancels_and_forgets_pending_continuations() {
    let state = AcpState::default();
    let (turn, cancel, _) = mk_live("old", Protocol::Chat, Instant::now() + TOOL_WAIT, BTreeMap::new(), Vec::new());
    state.agents.0.lock().unwrap().insert("old-call".into(), turn);
    reset_account(&state).unwrap();
    assert!(cancel.load(Ordering::Acquire));
    assert!(state.agents.0.lock().unwrap().is_empty());
}

#[test]
fn pending_tools_require_matching_history_identity_and_single_delivery() {
    let sessions = Sessions::default();
    let (result, delivered) = mpsc::sync_channel(1);
    let call = json!({"id":"call_test","type":"function","function":{"name":"lookup","arguments":"{ \"key\": \"alpha\" }"}});
    let expected = vec![
        json!({"role":"user","content":"lookup"}),
        json!({"role":"assistant","content":null,"tool_calls":[call]}),
    ];
    let first = identity("first", Protocol::Chat);
    let (turn, _, _) = mk_live(
        "first",
        Protocol::Chat,
        Instant::now() + TOOL_WAIT,
        BTreeMap::from([("call_test".into(), result)]),
        expected.clone(),
    );
    sessions.0.lock().unwrap().insert("call_test".into(), turn.clone());
    let mut messages = expected;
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
    assert!(sessions.resume(&request, &identity("other", Protocol::Chat), None).is_err());
    request.messages[0]["content"] = json!("changed");
    assert!(sessions.resume(&request, &first, None).is_err());
    assert!(delivered.try_recv().is_err());
    request.messages = messages;
    request.messages[1].as_object_mut().unwrap().remove("content");
    request.messages[1]["tool_calls"][0]["function"]["arguments"] = json!("{\"key\":\"alpha\"}");
    request.messages[1]["tool_calls"][0]["extra_content"] = json!({"google":{"thought_signature":"c2tpcF90aG91Z2h0X3NpZ25hdHVyZV92YWxpZGF0b3I="}});
    assert!(sessions.resume(&request, &first, None).unwrap().is_some());
    assert_eq!(delivered.recv().unwrap()["content"][0]["text"], "RESULT");
    assert_eq!(turn.turn.lock().unwrap().tool_result_generation.load(Ordering::Acquire), 1);
    assert!(sessions.resume(&request, &first, None).is_err());
}

#[test]
fn abandon_account_only_drops_target_sessions_and_live_counts_deduplicate() {
    let sessions = Sessions::default();
    sessions.set_max_live(128);
    assert_eq!(sessions.max_live(), 128);
    let (acc_a, cancel_a, _) = mk_live("acc-a", Protocol::Chat, Instant::now() + TOOL_WAIT, BTreeMap::new(), Vec::new());
    let (acc_b, cancel_b, _) = mk_live("acc-b", Protocol::Chat, Instant::now() + TOOL_WAIT, BTreeMap::new(), Vec::new());
    {
        let mut map = sessions.0.lock().unwrap();
        map.insert("call-a1".into(), acc_a.clone());
        map.insert("call-a2".into(), acc_a);
        map.insert("call-b1".into(), acc_b);
    }
    let counts = sessions.live_counts_by_account();
    assert_eq!((counts.get("acc-a"), counts.get("acc-b")), (Some(&1), Some(&1)));
    sessions.abandon_account("acc-a");
    assert!(cancel_a.load(Ordering::Acquire) && !cancel_b.load(Ordering::Acquire));
    let counts_after = sessions.live_counts_by_account();
    assert_eq!((counts_after.get("acc-a"), counts_after.get("acc-b")), (None, Some(&1)));
}
