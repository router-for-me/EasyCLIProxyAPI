//! Private stdio MCP adapter used only by the owned ACP process. Tool execution
//! is suspended here until a later API request supplies the client's result.
use super::*;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::mpsc;
use std::time::{Duration, Instant};

const LIMIT: u64 = 1024 * 1024;
const MAX_HANDLERS: usize = 32;
pub(super) const TOOL_WAIT: Duration = Duration::from_secs(600);

pub(super) enum Event {
    Text(String),
    Tool {
        call: Value,
        result: mpsc::SyncSender<Value>,
    },
    Done(Result<(), bridge::RunError>),
}

pub(super) struct Transport {
    pub config: Value,
    stop: Arc<AtomicBool>,
    worker: Option<std::thread::JoinHandle<()>>,
}

pub(super) fn secret() -> Result<String, String> {
    let mut bytes = [0_u8; 24];
    getrandom::fill(&mut bytes).map_err(|e| e.to_string())?;
    Ok(bytes.iter().map(|b| format!("{b:02x}")).collect())
}

struct ClientTool {
    declaration: Value,
    summary_alias: Option<String>,
}

fn client_tool_declaration(tool: &Value) -> ClientTool {
    let function = &tool["function"];
    let mut schema = function
        .get("parameters")
        .cloned()
        .unwrap_or_else(|| json!({"type":"object","properties":{}}));
    // Antigravity adds its own required toolSummary and consumes it before
    // invoking MCP. Give the client's argument a separate name on this wire.
    let summary_alias = schema
        .get_mut("properties")
        .and_then(Value::as_object_mut)
        .and_then(|properties| {
            let summary = properties.remove("toolSummary")?;
            let mut alias = "ecpaClientToolSummary".to_owned();
            while properties.contains_key(&alias) {
                alias.push('_');
            }
            properties.insert(alias.clone(), summary);
            Some(alias)
        });
    if let Some(required) = schema.get_mut("required").and_then(Value::as_array_mut) {
        if let Some(alias) = &summary_alias {
            for field in required.iter_mut().filter(|field| **field == "toolSummary") {
                *field = json!(alias);
            }
        } else {
            required.retain(|field| field != "toolSummary");
        }
    }
    ClientTool {
        summary_alias,
        declaration: json!({
            "name": function["name"],
            "description": function["description"].as_str().unwrap_or(""),
            "inputSchema": schema
        }),
    }
}

impl Transport {
    pub fn start(
        tools: &[Value],
        events: mpsc::SyncSender<Event>,
        cancel: Arc<AtomicBool>,
    ) -> Result<Self, String> {
        let listener = TcpListener::bind("127.0.0.1:0").map_err(|e| e.to_string())?;
        listener.set_nonblocking(true).map_err(|e| e.to_string())?;
        let port = listener.local_addr().map_err(|e| e.to_string())?.port();
        let key = secret()?;
        let helper = if cfg!(test) {
            std::env::var_os("ECPA_ACP_TEST_HELPER_EXE")
        } else {
            None
        };
        let executable = helper
            .clone()
            .map(PathBuf::from)
            .unwrap_or(std::env::current_exe().map_err(|e| e.to_string())?);
        let args = if cfg!(test) && helper.is_none() {
            vec![
                "--exact",
                "tool_transport::tests::helper",
                "--nocapture",
            ]
        } else {
            vec!["--cpa-acp-tools"]
        };
        let config = json!({"name":"api_client","command":executable,"args":args,"env":[
            {"name":"ECPA_ACP_TOOL_PORT","value":port.to_string()},
            {"name":"ECPA_ACP_TOOL_KEY","value":key}
        ]});
        let declarations: Vec<_> = tools.iter().map(client_tool_declaration).collect();
        let declarations = Arc::new(declarations);
        let stop = Arc::new(AtomicBool::new(false));
        let shutdown = stop.clone();
        let worker = std::thread::spawn(move || {
            let mut handlers = Vec::new();
            while !shutdown.load(Ordering::Acquire) && !cancel.load(Ordering::Acquire) {
                match listener.accept() {
                    Ok((socket, _)) if handlers.len() < MAX_HANDLERS => {
                        let key = key.clone();
                        let tools = declarations.clone();
                        let events = events.clone();
                        let cancel = cancel.clone();
                        let shutdown = shutdown.clone();
                        handlers.push(std::thread::spawn(move || {
                            // On macOS an accepted socket inherits the listener's
                            // nonblocking mode. Each worker owns its connection
                            // and needs a blocking read with a bounded timeout.
                            if socket.set_nonblocking(false).is_err()
                                || socket.set_read_timeout(Some(Duration::from_secs(2))).is_err()
                                || socket.set_write_timeout(Some(Duration::from_secs(2))).is_err()
                            {
                                return;
                            }
                            let frame = read_frame(&socket);
                            let request_id = frame.as_ref().ok().and_then(|frame|frame["request"].get("id")).cloned().unwrap_or(Value::Null);
                            let reply = frame.and_then(|frame| {
                                if frame["key"].as_str() != Some(key.as_str()) { return Err("Invalid internal tool key".into()); }
                                handle_with_shutdown(&frame["request"], &tools, &events, &cancel, &shutdown)
                            }).unwrap_or_else(|error| json!({"jsonrpc":"2.0","id":request_id,"error":{"code":-32602,"message":error}}));
                            let _ = writeln!(&socket, "{reply}");
                        }));
                    }
                    Ok(_) => {}
                    Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                        std::thread::sleep(Duration::from_millis(10))
                    }
                    Err(_) => break,
                }
                let mut index = 0;
                while index < handlers.len() {
                    if handlers[index].is_finished() {
                        let _ = handlers.swap_remove(index).join();
                    } else {
                        index += 1;
                    }
                }
            }
            for handler in handlers {
                let _ = handler.join();
            }
        });
        Ok(Self {
            config,
            stop,
            worker: Some(worker),
        })
    }
}

impl Drop for Transport {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

fn handle_with_shutdown(
    request: &Value,
    tools: &[ClientTool],
    events: &mpsc::SyncSender<Event>,
    cancel: &Arc<AtomicBool>,
    shutdown: &AtomicBool,
) -> Result<Value, String> {
    let result = match request["method"].as_str().unwrap_or("") {
        "initialize" => {
            json!({"protocolVersion":"2024-11-05","capabilities":{"tools":{}},"serverInfo":{"name":"ecpa-client-tools","version":"1"}})
        }
        "tools/list" => json!({"tools":tools.iter().map(|tool| &tool.declaration).collect::<Vec<_>>()}),
        "tools/call" => {
            let name = request["params"]["name"]
                .as_str()
                .ok_or("Missing tool name")?;
            let tool = tools.iter().find(|tool| tool.declaration["name"] == name)
                .ok_or("Unknown client tool")?;
            let mut arguments = request["params"]
                .get("arguments")
                .cloned()
                .unwrap_or_else(|| json!({}));
            let fields = arguments.as_object_mut().ok_or("Tool arguments must be an object")?;
            fields.remove("toolSummary");
            if let Some(summary) = tool.summary_alias.as_ref().and_then(|alias| fields.remove(alias)) {
                fields.insert("toolSummary".into(), summary);
            }
            let (sender, receiver) = mpsc::sync_channel(1);
            let call = json!({"id":format!("call_acp_{}",secret()?),"type":"function","function":{"name":name,"arguments":arguments.to_string()}});
            events
                .try_send(Event::Tool {
                    call,
                    result: sender,
                })
                .map_err(|_| "Tool event queue unavailable")?;
            let deadline = Instant::now() + TOOL_WAIT;
            loop {
                if Instant::now() >= deadline {
                    cancel.store(true, Ordering::Release);
                }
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
        _ => {
            return Ok(
                json!({"jsonrpc":"2.0","id":request["id"],"error":{"code":-32601,"message":"Method not found"}}),
            )
        }
    };
    Ok(json!({"jsonrpc":"2.0","id":request["id"],"result":result}))
}

fn read_frame(socket: &TcpStream) -> Result<Value, String> {
    let mut line = String::new();
    BufReader::new(socket)
        .take(LIMIT + 1)
        .read_line(&mut line)
        .map_err(|e| e.to_string())?;
    if line.len() as u64 > LIMIT || !line.ends_with('\n') {
        return Err("Invalid internal tool frame".into());
    }
    serde_json::from_str(&line).map_err(|e| e.to_string())
}

fn forward(port: u16, key: &str, request: &Value) -> Result<Value, String> {
    let address = (std::net::Ipv4Addr::LOCALHOST, port).into();
    let mut socket =
        TcpStream::connect_timeout(&address, Duration::from_secs(2)).map_err(|e| e.to_string())?;
    socket
        .set_read_timeout(Some(TOOL_WAIT + Duration::from_secs(5)))
        .map_err(|e| e.to_string())?;
    socket
        .set_write_timeout(Some(Duration::from_secs(2)))
        .map_err(|e| e.to_string())?;
    writeln!(socket, "{}", json!({"key":key,"request":request})).map_err(|e| e.to_string())?;
    read_frame(&socket)
}

fn write_helper_reply(response: &Value) -> Result<(), String> {
    let mut output = std::io::stdout().lock();
    writeln!(output, "{response}").map_err(|e| e.to_string())?;
    output.flush().map_err(|e| e.to_string())
}

pub fn run_helper() -> Result<(), String> {
    let port: u16 = std::env::var("ECPA_ACP_TOOL_PORT")
        .map_err(|_| "Missing tool port")?
        .parse()
        .map_err(|_| "Invalid tool port")?;
    let key = Arc::new(std::env::var("ECPA_ACP_TOOL_KEY").map_err(|_| "Missing tool key")?);
    let mut input = BufReader::new(std::io::stdin());
    let mut in_flight = BTreeMap::<String, std::thread::JoinHandle<()>>::new();
    loop {
        let mut line = String::new();
        let length = input
            .by_ref()
            .take(LIMIT + 1)
            .read_line(&mut line)
            .map_err(|e| e.to_string())?;
        if length == 0 {
            return Ok(());
        }
        if length as u64 > LIMIT || !line.ends_with('\n') {
            return Err("Invalid or oversized MCP request frame".into());
        }
        let request: Value = serde_json::from_str(&line).map_err(|e| e.to_string())?;
        let Some(id) = request
            .get("id")
            .filter(|id| id.is_string() || id.is_number())
        else {
            continue;
        };
        in_flight.retain(|_, task| !task.is_finished());
        let rpc_id = id.to_string();
        if in_flight.contains_key(&rpc_id) {
            continue;
        }
        if in_flight.len() >= MAX_HANDLERS {
            write_helper_reply(
                &json!({"jsonrpc":"2.0","id":id,"error":{"code":-32000,"message":"Too many concurrent MCP requests"}}),
            )?;
            continue;
        }
        // A pending tools/call must not block further MCP frames on stdin.
        // JSON-RPC associates potentially out-of-order replies by request ID.
        let key = key.clone();
        in_flight.insert(rpc_id, std::thread::spawn(move || {
            let response = forward(port, &key, &request).unwrap_or_else(|_| {
                json!({"jsonrpc":"2.0","id":request["id"],"error":{"code":-32000,"message":"ACP tool transport closed"}})
            });
            let _ = write_helper_reply(&response);
        }));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tool_transport_waits_for_a_request_on_an_accepted_socket() {
        let (events, _receiver) = mpsc::sync_channel(1);
        let transport = Transport::start(&[], events, Arc::new(AtomicBool::new(false))).unwrap();
        let env = transport.config["env"].as_array().unwrap();
        let setting = |name: &str| {
            env.iter().find(|entry| entry["name"] == name).unwrap()["value"]
                .as_str()
                .unwrap()
        };
        let port: u16 = setting("ECPA_ACP_TOOL_PORT").parse().unwrap();
        let key = setting("ECPA_ACP_TOOL_KEY");
        let mut connection = TcpStream::connect((std::net::Ipv4Addr::LOCALHOST, port)).unwrap();
        connection.set_read_timeout(Some(Duration::from_secs(3))).unwrap();
        // Let the worker accept the connection before sending the MCP frame.
        std::thread::sleep(Duration::from_millis(100));
        writeln!(connection, "{}", json!({"key":key,"request":{"id":1,"method":"ping"}})).unwrap();
        assert_eq!(read_frame(&connection).unwrap()["result"], json!({}));
    }

    #[test]
    fn antigravity_injected_summary_is_not_advertised_twice() {
        let function = json!({"function":{
            "name":"run_command",
            "parameters":{
                "type":"object",
                "properties":{
                    "CommandLine":{"type":"string"},
                    "toolSummary":{"type":"string"},
                    "Nested":{"type":"object","required":["toolSummary"]}
                },
                "required":["CommandLine","toolSummary"],
                "additionalProperties":false
            }
        }});
        let declaration = client_tool_declaration(&function);
        let schema = &declaration.declaration["inputSchema"];
        assert_eq!(schema["required"], json!(["CommandLine","ecpaClientToolSummary"]));
        assert_eq!(schema["properties"]["ecpaClientToolSummary"], json!({"type":"string"}));
        assert!(schema["properties"].get("toolSummary").is_none());
        assert_eq!(schema["properties"]["Nested"]["required"], json!(["toolSummary"]));
        assert_eq!(schema["additionalProperties"], false);
        assert_eq!(function["function"]["parameters"]["required"], json!(["CommandLine","toolSummary"]));
    }

    #[test]
    fn tool_result_waits_for_client_and_cancellation_releases_it() {
        let tools = [json!({"function":{"name":"lookup","parameters":{"type":"object","properties":{"key":{"type":"string"}}}}})];
        for cancelled in [false, true] {
            let (sender, receiver) = mpsc::sync_channel(2);
            let cancel = Arc::new(AtomicBool::new(false));
            let flag = cancel.clone();
            let declarations = tools.iter().map(client_tool_declaration).collect::<Vec<_>>();
            let worker = std::thread::spawn(move || {
                handle_with_shutdown(
                    &json!({"id":9,"method":"tools/call","params":{"name":"lookup","arguments":{"key":"alpha","toolSummary":"presentation"}}}),
                    &declarations,
                    &sender,
                    &flag,
                    &AtomicBool::new(false),
                )
            });
            let Event::Tool { call, result } =
                receiver.recv_timeout(Duration::from_secs(2)).unwrap()
            else {
                panic!("missing tool event")
            };
            assert_eq!(call["function"]["arguments"], "{\"key\":\"alpha\"}");
            assert!(
                !worker.is_finished(),
                "MCP call must wait for the client result"
            );
            if cancelled {
                cancel.store(true, Ordering::Release);
                assert!(worker.join().unwrap().is_err());
            } else {
                result
                    .send(json!({"content":[{"type":"text","text":"RESULT"}]}))
                    .unwrap();
                let response = worker.join().unwrap().unwrap();
                assert_eq!(response["id"], 9);
                assert_eq!(response["result"]["content"][0]["text"], "RESULT");
            }
        }
    }

    #[test]
    fn helper() {
        if std::env::var_os("ECPA_ACP_TOOL_PORT").is_some() {
            super::run_helper().unwrap();
        }
    }
}
