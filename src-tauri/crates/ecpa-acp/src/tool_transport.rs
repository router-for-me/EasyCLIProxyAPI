//! Private stdio MCP adapter used only by the owned ACP process. Tool execution
//! is suspended here until a later API request supplies the client's result.
use super::*;
use std::collections::VecDeque;
use std::io::{BufReader, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::{mpsc, Condvar};
use std::time::{Duration, Instant};

const LIMIT: usize = 1024 * 1024;
const MAX_HANDLERS: usize = 32;
pub(super) const TOOL_WAIT: Duration = Duration::from_secs(600);

pub(super) enum Event {
    Text(String),
    Tool { call: Value, result: mpsc::SyncSender<Value> },
    Done(Result<(), bridge::RunError>),
}

/// Event-driven bounded queue with instant wakeups on push, pop, close, and cancellation.
pub(super) struct EventQueue {
    inner: Mutex<(VecDeque<Event>, bool)>,
    not_empty: Condvar,
    not_full: Condvar,
    capacity: usize,
}

impl EventQueue {
    pub fn new(capacity: usize) -> Arc<Self> {
        Arc::new(Self {
            inner: Mutex::new((VecDeque::with_capacity(capacity.min(64)), false)),
            not_empty: Condvar::new(),
            not_full: Condvar::new(),
            capacity,
        })
    }

    pub fn try_send(&self, event: Event) -> Result<(), ()> {
        let mut g = self.inner.lock().map_err(|_| ())?;
        if g.1 || g.0.len() >= self.capacity {
            return Err(());
        }
        g.0.push_back(event);
        self.not_empty.notify_one();
        Ok(())
    }

    pub fn send_blocking(&self, event: Event, cancel: &AtomicBool) -> Result<(), String> {
        let mut g = self.inner.lock().map_err(|_| "ACP response receiver closed".to_string())?;
        loop {
            if cancel.load(Ordering::Acquire) {
                return Err("ACP API client disconnected or request cancelled".into());
            }
            if g.1 {
                return Err("ACP response receiver closed".into());
            }
            if g.0.len() < self.capacity {
                g.0.push_back(event);
                self.not_empty.notify_one();
                return Ok(());
            }
            g = self.not_full.wait_timeout(g, Duration::from_millis(50))
                .map_err(|_| "ACP response receiver closed".to_string())?.0;
        }
    }

    pub fn recv_timeout(&self, timeout: Duration) -> Result<Event, mpsc::RecvTimeoutError> {
        let mut g = self.inner.lock().map_err(|_| mpsc::RecvTimeoutError::Disconnected)?;
        let deadline = Instant::now() + timeout;
        loop {
            if let Some(event) = g.0.pop_front() {
                self.not_full.notify_one();
                return Ok(event);
            }
            if g.1 {
                return Err(mpsc::RecvTimeoutError::Disconnected);
            }
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                return Err(mpsc::RecvTimeoutError::Timeout);
            }
            let (next, wait) = self.not_empty.wait_timeout(g, remaining)
                .map_err(|_| mpsc::RecvTimeoutError::Disconnected)?;
            g = next;
            if wait.timed_out() && g.0.is_empty() && !g.1 {
                return Err(mpsc::RecvTimeoutError::Timeout);
            }
        }
    }

    pub fn close(&self) {
        if let Ok(mut g) = self.inner.lock() { g.1 = true; }
        self.wake_all();
    }

    pub fn wake_all(&self) {
        self.not_empty.notify_all();
        self.not_full.notify_all();
    }
}

pub(super) struct Transport {
    pub config: Value,
    port: u16,
    stop: Arc<AtomicBool>,
    worker: Option<std::thread::JoinHandle<()>>,
}

pub(super) fn secret() -> Result<String, String> { super::random_hex::<24>() }

struct ClientTool {
    declaration: Value,
    summary_alias: Option<String>,
}

fn client_tool_declaration(tool: &Value) -> ClientTool {
    let function = &tool["function"];
    let mut schema = function.get("parameters").cloned().unwrap_or_else(|| json!({"type":"object","properties":{}}));
    let summary_alias = schema.get_mut("properties").and_then(Value::as_object_mut).and_then(|props| {
        let summary = props.remove("toolSummary")?;
        let mut alias = "ecpaClientToolSummary".to_owned();
        while props.contains_key(&alias) { alias.push('_'); }
        props.insert(alias.clone(), summary);
        Some(alias)
    });
    if let Some(required) = schema.get_mut("required").and_then(Value::as_array_mut) {
        if let Some(alias) = &summary_alias {
            for f in required.iter_mut().filter(|f| **f == "toolSummary") { *f = json!(alias); }
        } else {
            required.retain(|f| f != "toolSummary");
        }
    }
    ClientTool {
        summary_alias,
        declaration: json!({"name": function["name"], "description": function["description"].as_str().unwrap_or(""), "inputSchema": schema}),
    }
}

impl Transport {
    pub fn start(tools: &[Value], events: Arc<EventQueue>, cancel: Arc<AtomicBool>) -> Result<Self, String> {
        let listener = TcpListener::bind("127.0.0.1:0").map_err(|e| e.to_string())?;
        let port = listener.local_addr().map_err(|e| e.to_string())?.port();
        let key = secret()?;
        let helper = cfg!(test).then(|| std::env::var_os("ECPA_ACP_TEST_HELPER_EXE")).flatten();
        let executable = helper.as_ref().map(PathBuf::from).unwrap_or(std::env::current_exe().map_err(|e| e.to_string())?);
        let args = if cfg!(test) && helper.is_none() {
            vec!["--exact", "tool_transport::tests::helper", "--nocapture"]
        } else {
            vec!["--cpa-acp-tools"]
        };
        let config = json!({"name":"api_client","command":executable,"args":args,"env":[
            {"name":"ECPA_ACP_TOOL_PORT","value":port.to_string()},
            {"name":"ECPA_ACP_TOOL_KEY","value":key}
        ]});
        let declarations: Arc<Vec<_>> = Arc::new(tools.iter().map(client_tool_declaration).collect());
        let stop = Arc::new(AtomicBool::new(false));
        let shutdown = stop.clone();
        let worker = std::thread::spawn(move || {
            let mut handlers: Vec<std::thread::JoinHandle<()>> = Vec::new();
            while !shutdown.load(Ordering::Acquire) && !cancel.load(Ordering::Acquire) {
                let Ok((socket, _)) = listener.accept() else { break };
                if shutdown.load(Ordering::Acquire) || cancel.load(Ordering::Acquire) { break; }
                let mut i = 0;
                while i < handlers.len() {
                    if handlers[i].is_finished() { let _ = handlers.swap_remove(i).join(); } else { i += 1; }
                }
                if handlers.len() >= MAX_HANDLERS { continue; }
                let (key, tools, events, cancel, shutdown) = (key.clone(), declarations.clone(), events.clone(), cancel.clone(), shutdown.clone());
                handlers.push(std::thread::spawn(move || {
                    if socket.set_read_timeout(Some(Duration::from_secs(2))).is_err()
                        || socket.set_write_timeout(Some(Duration::from_secs(2))).is_err()
                    {
                        return;
                    }
                    let frame = read_frame(&socket);
                    let req_id = frame.as_ref().ok().and_then(|f| f["request"].get("id")).cloned().unwrap_or(Value::Null);
                    let reply = frame
                        .and_then(|f| {
                            if f["key"].as_str() != Some(key.as_str()) { return Err("Invalid internal tool key".into()); }
                            handle_with_shutdown(&f["request"], &tools, &events, &cancel, &shutdown)
                        })
                        .unwrap_or_else(|e| json!({"jsonrpc":"2.0","id":req_id,"error":{"code":-32602,"message":e}}));
                    let _ = writeln!(&socket, "{reply}");
                }));
            }
            for h in handlers { let _ = h.join(); }
        });
        Ok(Self { config, port, stop, worker: Some(worker) })
    }
}

impl Drop for Transport {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        let _ = TcpStream::connect_timeout(&(std::net::Ipv4Addr::LOCALHOST, self.port).into(), Duration::from_millis(50));
        if let Some(worker) = self.worker.take() { let _ = worker.join(); }
    }
}

fn handle_with_shutdown(
    request: &Value, tools: &[ClientTool], events: &EventQueue, cancel: &Arc<AtomicBool>, shutdown: &AtomicBool,
) -> Result<Value, String> {
    let result = match request["method"].as_str().unwrap_or("") {
        "initialize" => json!({"protocolVersion":"2024-11-05","capabilities":{"tools":{}},"serverInfo":{"name":"ecpa-client-tools","version":"1"}}),
        "tools/list" => json!({"tools":tools.iter().map(|t| &t.declaration).collect::<Vec<_>>()}),
        "tools/call" => {
            let name = request["params"]["name"].as_str().ok_or("Missing tool name")?;
            let tool = tools.iter().find(|t| t.declaration["name"] == name).ok_or("Unknown client tool")?;
            let mut arguments = request["params"].get("arguments").cloned().unwrap_or_else(|| json!({}));
            let fields = arguments.as_object_mut().ok_or("Tool arguments must be an object")?;
            fields.remove("toolSummary");
            if let Some(summary) = tool.summary_alias.as_ref().and_then(|a| fields.remove(a)) {
                fields.insert("toolSummary".into(), summary);
            }
            let (sender, receiver) = mpsc::sync_channel(1);
            let call = json!({"id":format!("call_acp_{}",secret()?),"type":"function","function":{"name":name,"arguments":arguments.to_string()}});
            events.try_send(Event::Tool { call, result: sender }).map_err(|_| "Tool event queue unavailable")?;
            let deadline = Instant::now() + TOOL_WAIT;
            loop {
                if Instant::now() >= deadline { cancel.store(true, Ordering::Release); }
                if cancel.load(Ordering::Acquire) || shutdown.load(Ordering::Acquire) {
                    return Err("Client tool call cancelled or expired".into());
                }
                match receiver.recv_timeout(Duration::from_millis(50)) {
                    Ok(output) => break output,
                    Err(mpsc::RecvTimeoutError::Timeout) => {}
                    Err(_) => return Err("Client tool result channel closed".into()),
                }
            }
        }
        "ping" => json!({}),
        _ => return Ok(json!({"jsonrpc":"2.0","id":request["id"],"error":{"code":-32601,"message":"Method not found"}})),
    };
    Ok(json!({"jsonrpc":"2.0","id":request["id"],"result":result}))
}

fn read_frame(socket: &TcpStream) -> Result<Value, String> {
    let (mut reader, mut buf) = (BufReader::new(socket), Vec::with_capacity(512));
    match read_bounded_line(&mut reader, &mut buf, LIMIT).map_err(|e| e.to_string())? {
        LineRead::Line => serde_json::from_slice(&buf).map_err(|e| e.to_string()),
        _ => Err("Invalid internal tool frame".into()),
    }
}

fn forward(port: u16, key: &str, request: &Value) -> Result<Value, String> {
    let mut socket = TcpStream::connect_timeout(&(std::net::Ipv4Addr::LOCALHOST, port).into(), Duration::from_secs(2))
        .map_err(|e| e.to_string())?;
    socket.set_read_timeout(Some(TOOL_WAIT + Duration::from_secs(5))).map_err(|e| e.to_string())?;
    socket.set_write_timeout(Some(Duration::from_secs(2))).map_err(|e| e.to_string())?;
    writeln!(socket, "{}", json!({"key":key,"request":request})).map_err(|e| e.to_string())?;
    read_frame(&socket)
}

fn write_helper_reply(response: &Value) -> Result<(), String> {
    let mut out = std::io::stdout().lock();
    writeln!(out, "{response}").map_err(|e| e.to_string())?;
    out.flush().map_err(|e| e.to_string())
}

pub fn run_helper() -> Result<(), String> {
    let port: u16 = std::env::var("ECPA_ACP_TOOL_PORT").map_err(|_| "Missing tool port")?.parse().map_err(|_| "Invalid tool port")?;
    let key = Arc::new(std::env::var("ECPA_ACP_TOOL_KEY").map_err(|_| "Missing tool key")?);
    let (mut input, mut buf, mut in_flight) = (BufReader::new(std::io::stdin()), Vec::with_capacity(1024), BTreeMap::<String, std::thread::JoinHandle<()>>::new());
    loop {
        match read_bounded_line(&mut input, &mut buf, LIMIT).map_err(|e| e.to_string())? {
            LineRead::Eof => return Ok(()),
            LineRead::Oversized | LineRead::PartialEof => return Err("Invalid or oversized MCP request frame".into()),
            LineRead::Line => {}
        }
        let request: Value = serde_json::from_slice(&buf).map_err(|e| e.to_string())?;
        let Some(id) = request.get("id").filter(|id| id.is_string() || id.is_number()) else { continue };
        in_flight.retain(|_, task| !task.is_finished());
        let rpc_id = id.to_string();
        if in_flight.contains_key(&rpc_id) { continue; }
        if in_flight.len() >= MAX_HANDLERS {
            write_helper_reply(&json!({"jsonrpc":"2.0","id":id,"error":{"code":-32000,"message":"Too many concurrent MCP requests"}}))?;
            continue;
        }
        let key = key.clone();
        in_flight.insert(rpc_id, std::thread::spawn(move || {
            let reply = forward(port, &key, &request).unwrap_or_else(|_| {
                json!({"jsonrpc":"2.0","id":request["id"],"error":{"code":-32000,"message":"ACP tool transport closed"}})
            });
            let _ = write_helper_reply(&reply);
        }));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tool_transport_waits_for_a_request_on_an_accepted_socket() {
        let transport = Transport::start(&[], EventQueue::new(1), Arc::new(AtomicBool::new(false))).unwrap();
        let env = transport.config["env"].as_array().unwrap();
        let get = |name: &str| env.iter().find(|e| e["name"] == name).unwrap()["value"].as_str().unwrap();
        let mut conn = TcpStream::connect((std::net::Ipv4Addr::LOCALHOST, get("ECPA_ACP_TOOL_PORT").parse::<u16>().unwrap())).unwrap();
        conn.set_read_timeout(Some(Duration::from_secs(3))).unwrap();
        std::thread::sleep(Duration::from_millis(100));
        writeln!(conn, "{}", json!({"key":get("ECPA_ACP_TOOL_KEY"),"request":{"id":1,"method":"ping"}})).unwrap();
        assert_eq!(read_frame(&conn).unwrap()["result"], json!({}));
    }

    #[test]
    fn antigravity_injected_summary_is_not_advertised_twice() {
        let function = json!({"function":{"name":"run_command","parameters":{"type":"object","properties":{"CommandLine":{"type":"string"},"toolSummary":{"type":"string"},"Nested":{"type":"object","required":["toolSummary"]}},"required":["CommandLine","toolSummary"],"additionalProperties":false}}});
        let schema = &client_tool_declaration(&function).declaration["inputSchema"];
        assert_eq!(schema["required"], json!(["CommandLine", "ecpaClientToolSummary"]));
        assert_eq!(schema["properties"]["ecpaClientToolSummary"], json!({"type":"string"}));
        assert!(schema["properties"].get("toolSummary").is_none());
        assert_eq!(schema["properties"]["Nested"]["required"], json!(["toolSummary"]));
        assert_eq!(schema["additionalProperties"], false);
        assert_eq!(function["function"]["parameters"]["required"], json!(["CommandLine", "toolSummary"]));
    }

    #[test]
    fn tool_result_waits_for_client_and_cancellation_releases_it() {
        let tools = [json!({"function":{"name":"lookup","parameters":{"type":"object","properties":{"key":{"type":"string"}}}}})];
        for cancelled in [false, true] {
            let (events, cancel) = (EventQueue::new(2), Arc::new(AtomicBool::new(false)));
            let (flag, queue, decls) = (cancel.clone(), events.clone(), tools.iter().map(client_tool_declaration).collect::<Vec<_>>());
            let worker = std::thread::spawn(move || handle_with_shutdown(&json!({"id":9,"method":"tools/call","params":{"name":"lookup","arguments":{"key":"alpha","toolSummary":"presentation"}}}), &decls, &queue, &flag, &AtomicBool::new(false)));
            let Event::Tool { call, result } = events.recv_timeout(Duration::from_secs(2)).unwrap() else { panic!("missing tool event") };
            assert_eq!(call["function"]["arguments"], "{\"key\":\"alpha\"}");
            assert!(!worker.is_finished(), "MCP call must wait for the client result");
            if cancelled {
                cancel.store(true, Ordering::Release);
                assert!(worker.join().unwrap().is_err());
            } else {
                result.send(json!({"content":[{"type":"text","text":"RESULT"}]})).unwrap();
                let res = worker.join().unwrap().unwrap();
                assert_eq!(res["id"], 9);
                assert_eq!(res["result"]["content"][0]["text"], "RESULT");
            }
        }
    }

    #[test]
    fn helper() {
        if std::env::var_os("ECPA_ACP_TOOL_PORT").is_some() { super::run_helper().unwrap(); }
    }
}
