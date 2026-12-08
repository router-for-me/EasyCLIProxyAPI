//! Holds the owned ACP process across tool barriers and explicitly linked turns.
use super::tool_transport::{Event, EventQueue, Transport, TOOL_WAIT};
use super::*;
use std::sync::{atomic::AtomicUsize, mpsc, Condvar};
use std::time::{Duration, Instant};

pub(super) const DEFAULT_MAX_LIVE: usize = 64;
pub(super) const MIN_MAX_LIVE: usize = 4;
pub(super) const MAX_MAX_LIVE: usize = 256;
const IDLE: Duration = Duration::from_secs(180);
const POLL: Duration = Duration::from_millis(50);
const MAX_EMPTY_TOOL_RESULT_RECOVERIES: usize = 1;

fn should_recover_empty_turn(visible_gen: Option<usize>, prev_gen: usize, cur_gen: usize, attempts: usize) -> bool {
    cur_gen != prev_gen && visible_gen != Some(cur_gen) && attempts < MAX_EMPTY_TOOL_RESULT_RECOVERIES
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Protocol { Chat, Responses }

#[derive(Clone, PartialEq)]
pub(super) struct Identity {
    pub account: request_pool::AccountRoute,
    pub model: String,
    pub system: String,
    // Prefix of the session instructions supplied in the Responses top-level field.
    pub instructions_bytes: usize,
    pub tools: Vec<Value>,
    pub protocol: Protocol,
    pub caller: Option<String>,
}

pub(super) struct Context {
    pub identity: Identity,
    pub pending: Option<Value>,
}

/// Event-driven single-item handoff for persistent Responses follow-up prompts (0 idle wakeups/s).
struct PromptSlot {
    inner: Mutex<(Option<Vec<bridge::PromptBlock>>, bool)>,
    notify: Condvar,
}

impl PromptSlot {
    fn new() -> Arc<Self> {
        Arc::new(Self { inner: Mutex::new((None, false)), notify: Condvar::new() })
    }

    fn try_send(&self, prompt: Vec<bridge::PromptBlock>) -> Result<(), ()> {
        let mut g = self.inner.lock().map_err(|_| ())?;
        if g.1 || g.0.is_some() { return Err(()); }
        g.0 = Some(prompt);
        self.notify.notify_one();
        Ok(())
    }

    fn recv_until(&self, cancel: &AtomicBool, deadline: Instant) -> Option<Vec<bridge::PromptBlock>> {
        let mut g = self.inner.lock().ok()?;
        loop {
            if let Some(prompt) = g.0.take() { return Some(prompt); }
            if g.1 || cancel.load(Ordering::Acquire) { return None; }
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() { return None; }
            g = self.notify.wait_timeout(g, remaining).ok()?.0;
        }
    }

    fn close(&self) {
        if let Ok(mut g) = self.inner.lock() { g.1 = true; }
        self.notify.notify_all();
    }

    fn wake_all(&self) { self.notify.notify_all(); }
}

struct CountingWriter { len: usize, limit: usize }

impl std::io::Write for CountingWriter {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.len = self.len.saturating_add(buf.len());
        if self.len > self.limit {
            return Err(std::io::Error::new(std::io::ErrorKind::WriteZero, "limit exceeded"));
        }
        Ok(buf.len())
    }
    fn flush(&mut self) -> std::io::Result<()> { Ok(()) }
}

pub(super) struct Sessions(Arc<Mutex<BTreeMap<String, Live>>>, Arc<AtomicUsize>, Arc<AtomicUsize>);

impl Default for Sessions {
    fn default() -> Self {
        Self(Arc::new(Mutex::new(BTreeMap::new())), Arc::new(AtomicUsize::new(0)), Arc::new(AtomicUsize::new(DEFAULT_MAX_LIVE)))
    }
}

#[derive(Clone)]
pub(super) struct Live {
    account_id: String,
    turn: Arc<Mutex<Session>>,
    cancel: Arc<AtomicBool>,
    events: Arc<EventQueue>,
    commands: Arc<PromptSlot>,
}

impl Live {
    fn cancel_and_wake(&self) {
        self.cancel.store(true, Ordering::Release);
        self.events.wake_all();
        self.commands.wake_all();
    }
}

pub(super) struct Session {
    events: Arc<EventQueue>,
    cancel: Arc<AtomicBool>,
    tool_result_generation: Arc<AtomicUsize>,
    commands: Arc<PromptSlot>,
    pending: BTreeMap<String, mpsc::SyncSender<Value>>,
    expected: Vec<Value>,
    transcript: Option<Vec<Value>>,
    identity: Identity,
    expires: Instant,
    supports_images: bool,
}

impl Drop for Session {
    fn drop(&mut self) {
        self.cancel.store(true, Ordering::Release);
        self.events.close();
        self.commands.close();
    }
}

struct Capacity(Arc<AtomicUsize>);
impl Drop for Capacity {
    fn drop(&mut self) { self.0.fetch_sub(1, Ordering::AcqRel); }
}

impl Sessions {
    pub fn set_max_live(&self, limit: usize) { self.2.store(limit.clamp(MIN_MAX_LIVE, MAX_MAX_LIVE), Ordering::Release); }
    #[cfg(test)]
    pub fn max_live(&self) -> usize { self.2.load(Ordering::Acquire) }
    pub fn total_live(&self) -> usize { self.1.load(Ordering::Acquire) }

    pub fn live_counts_by_account(&self) -> BTreeMap<String, usize> {
        let mut counts = BTreeMap::new();
        let Ok(sessions) = self.0.lock() else { return counts };
        let (mut seen, now) = (std::collections::HashSet::new(), Instant::now());
        for live in sessions.values() {
            if !seen.insert(Arc::as_ptr(&live.turn) as usize) || live.cancel.load(Ordering::Acquire) { continue; }
            if live.turn.try_lock().map(|t| now < t.expires).unwrap_or(true) {
                *counts.entry(live.account_id.clone()).or_insert(0) += 1;
            }
        }
        counts
    }

    pub fn abandon_account(&self, account_id: &str) {
        if let Ok(mut sessions) = self.0.lock() {
            sessions.retain(|_, live| {
                if live.account_id == account_id { live.cancel_and_wake(); false } else { true }
            });
        }
    }

    pub fn clear(&self) {
        if let Ok(mut sessions) = self.0.lock() {
            sessions.values().for_each(Live::cancel_and_wake);
            sessions.clear();
        }
    }

    pub fn context(&self, id: &str, caller: Option<&str>) -> Result<Context, String> {
        if !id.strip_prefix("resp_acp_").is_some_and(|t| t.len() == 48 && t.bytes().all(|b| b.is_ascii_hexdigit())) {
            return Err("Unknown or expired ACP previous_response_id".into());
        }
        let sessions = self.0.lock().map_err(|_| "Agent sessions unavailable")?;
        let live = sessions.get(id).ok_or("Unknown or expired ACP previous_response_id")?;
        let turn = live.turn.lock().map_err(|_| "Agent session unavailable")?;
        if turn.identity.protocol != Protocol::Responses
            || turn.identity.caller.as_deref() != caller
            || live.cancel.load(Ordering::Acquire)
            || Instant::now() >= turn.expires
        {
            return Err("Unknown or expired ACP previous_response_id".into());
        }
        Ok(Context { identity: turn.identity.clone(), pending: turn.expected.last().cloned() })
    }

    pub fn chat_identity(&self, id: &str) -> Result<request_pool::AccountRoute, String> {
        let sessions = self.0.lock().map_err(|_| "Agent sessions unavailable")?;
        let live = sessions.get(id).ok_or("Unknown or expired ACP tool call; restart this agent turn")?;
        let turn = live.turn.lock().map_err(|_| "Agent session unavailable")?;
        if turn.identity.protocol != Protocol::Chat || live.cancel.load(Ordering::Acquire) || Instant::now() >= turn.expires {
            return Err("Unknown or expired ACP tool call; restart this agent turn".into());
        }
        Ok(turn.identity.account.clone())
    }

    pub fn history_match(
        &self,
        request: &bridge::Completion,
        caller: &str,
    ) -> Result<Option<(String, request_pool::AccountRoute, usize)>, String> {
        let sessions = self.0.lock().map_err(|_| "Agent sessions unavailable")?;
        if sessions.is_empty() { return Ok(None); }
        let (mut history, mut matched, now) = (None, None, Instant::now());
        for (id, live) in sessions.iter().filter(|(id, _)| id.starts_with("resp_acp_")) {
            let Ok(turn) = live.turn.try_lock() else { continue };
            if turn.identity.caller.as_deref() != Some(caller)
                || turn.identity.model != request.model
                || turn.identity.instructions_bytes != request.instructions_bytes
                || turn.identity.system != request.system
                || turn.identity.tools != request.tools
                || live.cancel.load(Ordering::Acquire)
                || now >= turn.expires
            {
                continue;
            }
            let Some(expected) = &turn.transcript else { continue };
            let hist = history.get_or_insert_with(|| responses_history(&request.messages));
            let Some(suffix) = hist.strip_prefix(expected.as_slice()).filter(|s| !s.is_empty()) else { continue };
            let valid = if turn.pending.is_empty() {
                suffix.iter().all(|m| m["role"] == "user")
            } else {
                suffix.len() == request.results.len()
                    && suffix.len() == turn.pending.len()
                    && suffix.iter().all(|m| m["role"] == "tool" && m["tool_call_id"].as_str().is_some_and(|c| turn.pending.contains_key(c)))
            };
            if !valid { continue; }
            if matched.is_some() { return Ok(None); }
            matched = Some((id.clone(), turn.identity.account.clone(), expected.len()));
        }
        Ok(matched)
    }

    pub fn resume(
        &self,
        request: &bridge::Completion,
        identity: &Identity,
        previous: Option<&str>,
    ) -> Result<Option<Live>, String> {
        let id = match (previous, request.results.first()) {
            (Some(id), _) => id,
            (None, Some(first)) => first["tool_call_id"].as_str().ok_or("Missing tool_call_id")?,
            (None, None) => return Ok(None),
        };
        let mut sessions = self.0.lock().map_err(|_| "Agent sessions unavailable")?;
        let live = sessions.get(id).cloned().ok_or("Unknown or expired ACP continuation; restart this agent turn")?;
        let mut turn = live.turn.lock().map_err(|_| "Agent session unavailable")?;
        if live.cancel.load(Ordering::Acquire) || Instant::now() >= turn.expires {
            return Err("ACP continuation expired; restart this agent turn".into());
        }
        if &turn.identity != identity {
            return Err("ACP continuation does not match its account, model, instructions or tools".into());
        }
        if previous.is_none()
            && canonical_history(&request.messages[..request.messages.len() - request.results.len()])
                != canonical_history(&turn.expected)
        {
            return Err("ACP tool result history does not match the pending agent turn".into());
        }
        if request.results.len() != turn.pending.len() {
            return Err("Return all pending ACP tool results in one request".into());
        }
        let (mut ids, mut results) = (BTreeSet::new(), Vec::with_capacity(request.results.len()));
        for result in &request.results {
            let id = result["tool_call_id"].as_str().ok_or("Missing tool_call_id")?;
            if !ids.insert(id) || !turn.pending.contains_key(id) {
                return Err("Unknown or duplicate ACP tool result".into());
            }
            results.push((id, bridge::tool_text(result)?));
        }
        if results.is_empty() && !turn.supports_images && bridge::has_images(&request.prompt) {
            return Err(bridge::IMAGE_UNSUPPORTED.into());
        }
        sessions.retain(|_, entry| !Arc::ptr_eq(&entry.turn, &live.turn));
        let prev_gen = (!results.is_empty()).then(|| turn.tool_result_generation.fetch_add(1, Ordering::AcqRel));
        let delivery = if results.is_empty() {
            turn.commands.try_send(request.prompt.clone())
        } else {
            results.into_iter().try_for_each(|(id, content)| {
                turn.pending.remove(id).unwrap().try_send(json!({"content":[{"type":"text","text":content}]})).map_err(|_| ())
            })
        };
        if delivery.is_err() {
            if let Some(prev) = prev_gen { turn.tool_result_generation.store(prev, Ordering::Release); }
            live.cancel_and_wake();
            return Err("ACP continuation has ended".into());
        }
        drop(turn);
        Ok(Some(live))
    }

    pub fn start(&self, request: &bridge::Completion, identity: Identity, mut client: rpc::Client) -> Result<Live, String> {
        let max_live = self.2.load(Ordering::Acquire);
        if self.1.fetch_update(Ordering::AcqRel, Ordering::Acquire, |n| (n < max_live).then_some(n + 1)).is_err() {
            return Err("Too many live ACP agent sessions; wait for an idle session to expire".into());
        }
        let capacity = Capacity(self.1.clone());
        let (account_id, profile, persistent) = (identity.account.id.clone(), identity.account.profile.clone(), identity.protocol == Protocol::Responses);
        let (events, commands, cancel, tool_gen) = (EventQueue::new(128), PromptSlot::new(), Arc::new(AtomicBool::new(false)), Arc::new(AtomicUsize::new(0)));
        let live = Live {
            account_id,
            turn: Arc::new(Mutex::new(Session {
                events: events.clone(),
                commands: commands.clone(),
                cancel: cancel.clone(),
                tool_result_generation: tool_gen.clone(),
                pending: BTreeMap::new(),
                expected: Vec::new(),
                transcript: None,
                identity,
                expires: Instant::now() + TOOL_WAIT,
                supports_images: client.supports_prompt_images(),
            })),
            cancel: cancel.clone(),
            events: events.clone(),
            commands: commands.clone(),
        };
        let (tools, mut instructions, mut prompt, model) = (request.tools.clone(), request.system.clone(), request.prompt.clone(), request.model.clone());
        let (registry, session_ref) = (Arc::downgrade(&self.0), Arc::downgrade(&live.turn));
        std::thread::spawn(move || {
            let _capacity = capacity;
            let result: Result<(), bridge::RunError> = (|| {
                let transport = if tools.is_empty() {
                    None
                } else {
                    client.allow_api_tools(&tools);
                    instructions.push_str("\n\nThe API client provides tools through the api_client MCP server. For a client tool named X, use its MCP tool mcp_api_client_X (or call_mcp_tool with ServerName \"api_client\" and ToolName \"X\" when tools are lazy-loaded), even when Antigravity has a built-in tool named X. For example, if the client declares run_command, call mcp_api_client_run_command. Do not use local built-in tools. Their results will arrive from the API client; wait for each result before continuing.");
                    Some(Transport::start(&tools, events.clone(), cancel.clone())?)
                };
                let servers: Vec<_> = transport.iter().map(|t| t.config.clone()).collect();
                let session = client.api_session(&profile, &instructions, &servers, &cancel)?;
                let session_id = session["sessionId"].as_str().filter(|id| !id.is_empty()).ok_or_else(|| "ACP did not return a session ID".to_owned())?;
                client.model(&session, &model, &cancel)?;
                let mut last_tool_gen = 0_usize;
                loop {
                    let mut recovery_attempts = 0;
                    loop {
                        let (mut bytes, mut visible_gen) = (0_usize, None);
                        let res = client.agent_prompt(json!({"sessionId":session_id,"prompt":prompt}), &cancel, true, |u| {
                            if u["sessionUpdate"] == "agent_message_chunk" && u["content"]["type"] == "text" {
                                if let Some(text) = u["content"]["text"].as_str() {
                                    bytes = bytes.saturating_add(text.len());
                                    if !text.trim().is_empty() { visible_gen = Some(tool_gen.load(Ordering::Acquire)); }
                                    if bytes > 1024 * 1024 || events.send_blocking(Event::Text(text.into()), &cancel).is_err() {
                                        cancel.store(true, Ordering::Release);
                                    }
                                }
                            }
                        })?;
                        if res["stopReason"] != "end_turn" {
                            if client.cancelled_permission() {
                                return Err(bridge::RunError::PermissionDeniedByBridge(format!(
                                    "ACP agent turn stopped ({}) after the bridge rejected a disallowed tool permission request",
                                    res["stopReason"]
                                )));
                            }
                            return Err(format!("ACP agent turn stopped: {}", res["stopReason"]).into());
                        }
                        let cur_gen = tool_gen.load(Ordering::Acquire);
                        let has_visible = visible_gen == Some(cur_gen);
                        if !has_visible && client.cancelled_permission() {
                            return Err(bridge::RunError::PermissionDeniedByBridge(
                                "ACP session/prompt returned end_turn without assistant text or a client tool call after the bridge rejected a disallowed tool permission request".into(),
                            ));
                        }
                        let recover = should_recover_empty_turn(visible_gen, last_tool_gen, cur_gen, recovery_attempts);
                        last_tool_gen = cur_gen;
                        if recover {
                            recovery_attempts += 1;
                            prompt = vec![bridge::PromptBlock::Text {
                                text: "A tool result was just returned, but this turn ended without a user-facing answer. Summarize the result and next step. If you cannot continue, explain the blocker without repeating completed tool calls.".into(),
                            }];
                            continue;
                        }
                        if !has_visible && recovery_attempts > 0 {
                            return Err("ACP returned an empty end_turn after one bounded continuation following a client tool result".to_owned().into());
                        }
                        break;
                    }
                    if !persistent { return Ok(()); }
                    events.send_blocking(Event::Done(Ok(())), &cancel).map_err(|_| "ACP response receiver closed".to_owned())?;
                    let Some(next) = commands.recv_until(&cancel, Instant::now() + IDLE + POLL) else { return Ok(()) };
                    prompt = next;
                }
            })();
            if !persistent || result.is_err() {
                let _ = events.send_blocking(Event::Done(result), &cancel);
            }
            events.close();
            commands.close();
            if let (Some(reg), Some(turn)) = (registry.upgrade(), session_ref.upgrade()) {
                if let Ok(mut sessions) = reg.lock() {
                    sessions.retain(|_, r| !Arc::ptr_eq(&r.turn, &turn));
                }
            }
        });
        Ok(live)
    }

    pub fn collect<F: FnMut(&str)>(
        &self, live: &Live, request: &bridge::Completion,
        disconnected: &Arc<AtomicBool>, preserve_transcript: bool, mut chunk: F,
    ) -> Result<bridge::Output, bridge::RunError> {
        let mut turn = live.turn.lock().map_err(|_| "Agent session unavailable".to_owned())?;
        let result = (|| {
            let (mut text, mut calls, mut arg_bytes) = (String::new(), Vec::new(), 0_usize);
            let deadline = Instant::now() + Duration::from_secs(150);
            loop {
                if disconnected.load(Ordering::Acquire) || live.cancel.load(Ordering::Acquire) {
                    return Err("ACP API client disconnected or request cancelled".to_owned().into());
                }
                match turn.events.recv_timeout(if calls.is_empty() { POLL } else { Duration::from_millis(100) }) {
                    Ok(Event::Text(part)) => { text.push_str(&part); chunk(&part); }
                    Ok(Event::Tool { call, result }) => {
                        let id = call["id"].as_str().ok_or_else(|| "Missing generated tool id".to_owned())?.to_string();
                        arg_bytes = arg_bytes.saturating_add(call["function"]["arguments"].as_str().unwrap_or_default().len());
                        if arg_bytes > bridge::MAX_BODY {
                            return Err("ACP tool arguments exceed 1 MiB per response".to_owned().into());
                        }
                        turn.pending.insert(id, result);
                        calls.push(call);
                    }
                    Ok(Event::Done(res)) => {
                        res?;
                        if !calls.is_empty() {
                            return Err("ACP ended with unanswered tool calls".to_owned().into());
                        }
                        break;
                    }
                    Err(mpsc::RecvTimeoutError::Timeout) if !calls.is_empty() => break,
                    Err(mpsc::RecvTimeoutError::Timeout) => {}
                    Err(_) => return Err("ACP agent execution channel closed".to_owned().into()),
                }
                if Instant::now() >= deadline {
                    return Err(response_timeout(!text.is_empty(), !turn.identity.system.is_empty()).to_owned().into());
                }
            }
            if disconnected.load(Ordering::Acquire) || live.cancel.load(Ordering::Acquire) {
                return Err("ACP API client disconnected or request cancelled".to_owned().into());
            }
            if turn.identity.protocol == Protocol::Responses {
                bridge::responses::label_calls(&mut calls, &turn.identity.tools);
            }
            let output = bridge::Output { text, calls };
            if output.calls.is_empty() && output.text.trim().is_empty() {
                return Err("ACP session/prompt returned end_turn without assistant text or a client tool call".to_owned().into());
            }
            turn.transcript = (preserve_transcript && turn.identity.caller.is_some()).then(|| {
                let mut history = responses_history(&request.messages);
                history.push(canonicalize_message(&output.message(), true));
                let mut counter = CountingWriter { len: 0, limit: bridge::MAX_BODY };
                serde_json::to_writer(&mut counter, &history).is_ok().then_some(history)
            }).flatten();
            turn.expected.clear();
            if !output.calls.is_empty() {
                if turn.identity.protocol != Protocol::Responses { turn.expected = request.messages.clone(); }
                turn.expected.push(output.message());
            }
            Ok(output)
        })();
        if result.is_err() { live.cancel_and_wake(); }
        result
    }

    pub fn publish(&self, live: &Live, id: Option<&str>, output: &bridge::Output, request_cancel: &AtomicBool) -> Result<(), String> {
        let mut sessions = self.0.lock().map_err(|_| "Agent sessions unavailable")?;
        if request_cancel.load(Ordering::Acquire) || live.cancel.load(Ordering::Acquire) {
            return Err("ACP API client disconnected or request cancelled".into());
        }
        let now = Instant::now();
        sessions.retain(|_, r| r.turn.try_lock().map(|t| !r.cancel.load(Ordering::Acquire) && now < t.expires).unwrap_or(true));
        if let Some(id) = id {
            sessions.insert(id.to_owned(), live.clone());
        } else {
            for id in output.calls.iter().filter_map(|c| c["id"].as_str()) {
                sessions.insert(id.to_owned(), live.clone());
            }
        }
        if id.is_none() && output.calls.is_empty() { return Ok(()); }
        live.turn.lock().map_err(|_| "Agent session unavailable")?.expires = now + if output.calls.is_empty() { IDLE } else { TOOL_WAIT };
        Ok(())
    }

    pub fn abandon(&self, id: &str) {
        if let Ok(mut reg) = self.0.lock() {
            if let Some(live) = reg.remove(id) {
                live.cancel_and_wake();
                reg.retain(|_, other| !Arc::ptr_eq(&other.turn, &live.turn));
            }
        }
    }
}

fn response_timeout(started_text: bool, has_instructions: bool) -> &'static str {
    match (started_text, has_instructions) {
        (false, true) => "ACP agent response timed out before any assistant text or client tool call. The bridge did not remove or shorten the submitted instructions.",
        (false, false) => "ACP agent response timed out before any assistant text or client tool call.",
        (true, _) => "ACP agent response timed out after receiving assistant text.",
    }
}

fn is_placeholder_thought_signature(extra: &Value) -> bool {
    let Some(obj) = extra.as_object().filter(|o| o.len() == 1) else { return false };
    let Some(google) = obj.get("google").and_then(Value::as_object).filter(|o| o.len() == 1) else { return false };
    matches!(
        google.get("thought_signature").and_then(Value::as_str),
        Some("c2tpcF90aG91Z2h0X3NpZ25hdHVyZV92YWxpZGF0b3I=" | "skip_thought_signature_validator")
    )
}

fn canonicalize_message(message: &Value, collapse_text_parts: bool) -> Value {
    let mut item = message.clone();
    if let Some(object) = item.as_object_mut() {
        object.remove("reasoning_content");
        if collapse_text_parts {
            if let Some(parts) = object.get("content").and_then(Value::as_array) {
                if parts.iter().all(|p| p["type"] == "text" && p["text"].is_string()) {
                    let combined: String = parts.iter().filter_map(|p| p["text"].as_str()).collect();
                    object.insert("content".into(), Value::String(combined));
                }
            }
        }
        if object.get("role").is_some_and(|r| r == "assistant") && object.get("content").is_none_or(Value::is_null) {
            object.insert("content".into(), Value::String(String::new()));
        }
        if let Some(calls) = object.get_mut("tool_calls").and_then(Value::as_array_mut) {
            for call in calls {
                if let Some(args) = call["function"]["arguments"].as_str().and_then(|s| serde_json::from_str::<Value>(s).ok()) {
                    call["function"]["arguments"] = args;
                }
                if let Some(obj) = call.as_object_mut() {
                    obj.remove("index");
                    if obj.get("extra_content").is_some_and(is_placeholder_thought_signature) {
                        obj.remove("extra_content");
                    }
                }
            }
        }
    }
    item
}

fn canonical_history(messages: &[Value]) -> Vec<Value> {
    messages.iter().map(|m| canonicalize_message(m, false)).collect()
}

fn responses_history(messages: &[Value]) -> Vec<Value> {
    messages.iter().filter(|m| m["role"] != "system" && m["role"] != "developer").map(|m| canonicalize_message(m, true)).collect()
}

#[cfg(test)]
mod tests;
