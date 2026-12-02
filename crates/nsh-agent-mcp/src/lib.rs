//! Universal Model Context Protocol (MCP) JSON-RPC 2.0 over stdio bridge
//! forwarding tool calls (`nsh_ping`, `nsh_snapshot`, `nsh_query`, `nsh_act`)
//! onto any live `nsh-agent/0.3` `0o600` Unix domain socket.

use std::io::{self, BufRead, Write};
use std::path::PathBuf;
use std::time::Duration;

use nsh_ui_agent::ipc::{IpcClient, default_socket_path};
use nsh_ui_agent::{IpcId, IpcRequest, mcp_tool_definitions};
use serde_json::{Value, json};

/// Environment variable specifying the default Unix domain socket path when `--socket` is omitted.
pub const ENV_SOCKET_PATH: &str = "NSH_AGENT_SOCKET";

/// Default MCP <-> IPC call timeout (10 seconds).
pub const DEFAULT_TIMEOUT: Duration = Duration::from_secs(10);

const SUPPORTED_MCP_PROTOCOL: &str = "2025-03-26";

/// Configuration for [`McpBridge`].
#[derive(Debug, Clone)]
pub struct BridgeConfig {
    pub socket_path: PathBuf,
    pub timeout: Duration,
}

impl BridgeConfig {
    pub fn new(socket_path: impl Into<PathBuf>) -> Self {
        Self {
            socket_path: socket_path.into(),
            timeout: DEFAULT_TIMEOUT,
        }
    }

    pub fn with_timeout(mut self, timeout: Duration) -> Self {
        self.timeout = timeout;
        self
    }
}

/// Resolves a socket path for a known application preset (`--app <name>`).
pub fn preset_socket_path(app: &str) -> Result<PathBuf, String> {
    let trimmed = app.trim();
    if trimmed.is_empty() {
        return Err("application preset name cannot be empty".to_string());
    }
    if trimmed.eq_ignore_ascii_case("m3") {
        let home = std::env::var_os("HOME")
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
            .ok_or_else(|| "cannot resolve m3 socket: HOME is not set".to_string())?;
        #[cfg(target_os = "macos")]
        {
            return Ok(home
                .join("Library")
                .join("Application Support")
                .join("m3")
                .join("control.sock"));
        }
        #[cfg(not(target_os = "macos"))]
        {
            let state_base = std::env::var_os("XDG_STATE_HOME")
                .filter(|v| !v.is_empty())
                .map(PathBuf::from)
                .unwrap_or_else(|| home.join(".local").join("state"));
            return Ok(state_base.join("m3").join("control.sock"));
        }
    }
    Err(format!(
        "unknown app preset `{trimmed}` (supported: `m3`; otherwise pass `--socket <path>` or set `{ENV_SOCKET_PATH}`)"
    ))
}

/// Resolves the target Unix domain socket path using `--socket`, `--app`,
/// `NSH_AGENT_SOCKET`, or [`nsh_ui_agent::ipc::default_socket_path()`].
pub fn resolve_socket_path(
    explicit_socket: Option<&str>,
    app_preset: Option<&str>,
) -> Result<PathBuf, String> {
    if let Some(sock) = explicit_socket.map(str::trim).filter(|s| !s.is_empty()) {
        return Ok(PathBuf::from(sock));
    }
    if let Some(app) = app_preset {
        return preset_socket_path(app);
    }
    if let Ok(env_sock) = std::env::var(ENV_SOCKET_PATH) {
        let trimmed = env_sock.trim();
        if !trimmed.is_empty() {
            return Ok(PathBuf::from(trimmed));
        }
    }
    Ok(default_socket_path())
}

/// Parsed CLI action for `nsh-agent-mcp`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CliAction {
    Run {
        socket_path: PathBuf,
        timeout: Duration,
    },
    Help,
    Version,
}

/// Parses CLI arguments for `nsh-agent-mcp`.
pub fn parse_cli_args<I, S>(args: I) -> Result<CliAction, String>
where
    I: IntoIterator<Item = S>,
    S: AsRef<str>,
{
    let mut socket: Option<String> = None;
    let mut app: Option<String> = None;
    let mut timeout_ms: u64 = DEFAULT_TIMEOUT.as_millis() as u64;

    let mut iter = args.into_iter().map(|s| s.as_ref().to_string());
    while let Some(arg) = iter.next() {
        match arg.as_str() {
            "-h" | "--help" => return Ok(CliAction::Help),
            "-V" | "--version" => return Ok(CliAction::Version),
            "--socket" => {
                let val = iter
                    .next()
                    .ok_or_else(|| "missing value for `--socket`".to_string())?;
                socket = Some(val);
            }
            "--app" => {
                let val = iter
                    .next()
                    .ok_or_else(|| "missing value for `--app`".to_string())?;
                app = Some(val);
            }
            "--timeout-ms" => {
                let val = iter
                    .next()
                    .ok_or_else(|| "missing value for `--timeout-ms`".to_string())?;
                timeout_ms = val
                    .parse::<u64>()
                    .map_err(|err| format!("invalid `--timeout-ms` `{val}`: {err}"))?;
                if timeout_ms == 0 {
                    return Err("`--timeout-ms` must be greater than zero".to_string());
                }
            }
            other if other.starts_with("--socket=") => {
                socket = Some(other["--socket=".len()..].to_string());
            }
            other if other.starts_with("--app=") => {
                app = Some(other["--app=".len()..].to_string());
            }
            other if other.starts_with("--timeout-ms=") => {
                let raw = &other["--timeout-ms=".len()..];
                timeout_ms = raw
                    .parse::<u64>()
                    .map_err(|err| format!("invalid `--timeout-ms` `{raw}`: {err}"))?;
                if timeout_ms == 0 {
                    return Err("`--timeout-ms` must be greater than zero".to_string());
                }
            }
            unknown => return Err(format!("unknown argument `{unknown}` (try `--help`)")),
        }
    }

    let socket_path = resolve_socket_path(socket.as_deref(), app.as_deref())?;
    Ok(CliAction::Run {
        socket_path,
        timeout: Duration::from_millis(timeout_ms),
    })
}

/// Stateful MCP-to-IPC bridge managing lazy connect and transparent auto-reconnect.
pub struct McpBridge {
    config: BridgeConfig,
    client: Option<IpcClient>,
    next_ipc_id: i64,
}

impl McpBridge {
    pub fn new(config: BridgeConfig) -> Self {
        Self {
            config,
            client: None,
            next_ipc_id: 1,
        }
    }

    /// Sends one `nsh-agent/0.3` request to the Unix domain socket, transparently
    /// reconnecting once if an existing connection was closed by an app restart.
    fn call_ipc(&mut self, method: &str, params: Value) -> Result<Value, String> {
        let req_id = IpcId::Number(self.next_ipc_id);
        self.next_ipc_id = self.next_ipc_id.saturating_add(1);
        let req = IpcRequest::new(req_id, method, params);

        let had_existing = self.client.is_some();
        if self.client.is_none() {
            let client = IpcClient::connect(&self.config.socket_path, self.config.timeout)
                .map_err(|err| {
                    format!(
                        "Failed to connect to NSH agent socket `{}`: {err}",
                        self.config.socket_path.display()
                    )
                })?;
            self.client = Some(client);
        }

        let first_attempt = match self.client.as_mut() {
            Some(client) => client.send(&req),
            None => unreachable!(),
        };

        let resp = match first_attempt {
            Ok(r) => r,
            Err(first_err) if had_existing => {
                // Target app likely restarted; drop stale socket handle and reconnect once.
                self.client = None;
                let mut fresh = IpcClient::connect(&self.config.socket_path, self.config.timeout)
                    .map_err(|conn_err| {
                    format!(
                        "Lost IPC connection ({first_err}) and failed to reconnect to `{}`: {conn_err}",
                        self.config.socket_path.display()
                    )
                })?;
                let retry = fresh.send(&req).map_err(|retry_err| {
                    format!("IPC `{method}` failed after reconnect: {retry_err}")
                })?;
                self.client = Some(fresh);
                retry
            }
            Err(err) => {
                self.client = None;
                return Err(format!("IPC `{method}` failed: {err}"));
            }
        };

        if resp.ok {
            Ok(resp.result.unwrap_or(Value::Null))
        } else {
            let err_payload = resp
                .error
                .map(|e| {
                    json!({
                        "code": e.code,
                        "message": e.message,
                    })
                })
                .unwrap_or_else(|| json!({ "code": "unknown", "message": "IPC request failed" }));
            Err(serde_json::to_string_pretty(&err_payload)
                .unwrap_or_else(|_| err_payload.to_string()))
        }
    }

    /// Processes a single incoming MCP JSON-RPC 2.0 request or notification.
    ///
    /// Returns `None` for notifications (no `"id"`), or `Some(response)` for requests.
    pub fn handle_message(&mut self, msg: Value) -> Option<Value> {
        let Some(obj) = msg.as_object() else {
            return Some(jsonrpc_error(Value::Null, -32600, "Invalid Request"));
        };

        let id = obj.get("id").cloned();
        let Some(method) = obj.get("method").and_then(Value::as_str) else {
            let reply_id = id.unwrap_or(Value::Null);
            return Some(jsonrpc_error(reply_id, -32600, "Missing JSON-RPC `method`"));
        };
        let params = obj.get("params").cloned().unwrap_or_else(|| json!({}));

        // JSON-RPC notifications omit `id` and expect no reply.
        let req_id = id?;

        let resp = match method {
            "initialize" => {
                let requested = params
                    .get("protocolVersion")
                    .and_then(Value::as_str)
                    .filter(|s| !s.is_empty())
                    .unwrap_or(SUPPORTED_MCP_PROTOCOL);
                jsonrpc_ok(
                    req_id,
                    json!({
                        "protocolVersion": requested,
                        "capabilities": {
                            "tools": {
                                "listChanged": false
                            }
                        },
                        "serverInfo": {
                            "name": "nsh-agent-mcp",
                            "version": env!("CARGO_PKG_VERSION")
                        }
                    }),
                )
            }
            "ping" => jsonrpc_ok(req_id, json!({})),
            "tools/list" => jsonrpc_ok(req_id, json!({ "tools": mcp_tool_definitions() })),
            "tools/call" => self.handle_tool_call(req_id, &params),
            other => jsonrpc_error(req_id, -32601, &format!("Method not found: {other}")),
        };
        Some(resp)
    }

    fn handle_tool_call(&mut self, req_id: Value, params: &Value) -> Value {
        let Some(tool_name) = params.get("name").and_then(Value::as_str) else {
            return jsonrpc_error(req_id, -32602, "Missing `params.name`");
        };
        let ipc_method = match tool_name {
            "nsh_ping" => "ping",
            "nsh_snapshot" => "snapshot",
            "nsh_query" => "query",
            "nsh_act" => "act",
            unknown => {
                return jsonrpc_error(req_id, -32602, &format!("Unknown MCP tool `{unknown}`"));
            }
        };
        let arguments = params
            .get("arguments")
            .cloned()
            .filter(|v| !v.is_null())
            .unwrap_or_else(|| json!({}));

        match self.call_ipc(ipc_method, arguments) {
            Ok(result) => {
                let text =
                    serde_json::to_string_pretty(&result).unwrap_or_else(|_| result.to_string());
                jsonrpc_ok(
                    req_id,
                    json!({
                        "content": [{ "type": "text", "text": text }],
                        "isError": false
                    }),
                )
            }
            Err(err_text) => jsonrpc_ok(
                req_id,
                json!({
                    "content": [{ "type": "text", "text": err_text }],
                    "isError": true
                }),
            ),
        }
    }

    /// Runs the blocking newline-delimited MCP JSON-RPC 2.0 loop until EOF.
    pub fn run_stdio<R: BufRead, W: Write>(
        &mut self,
        reader: &mut R,
        writer: &mut W,
    ) -> io::Result<()> {
        let mut line = String::new();
        loop {
            line.clear();
            let n = reader.read_line(&mut line)?;
            if n == 0 {
                break;
            }
            let trimmed = line.trim();
            if trimmed.is_empty() {
                continue;
            }
            let reply = match serde_json::from_str::<Value>(trimmed) {
                Ok(val) => self.handle_message(val),
                Err(err) => Some(jsonrpc_error(
                    Value::Null,
                    -32700,
                    &format!("Parse error: {err}"),
                )),
            };
            if let Some(resp) = reply {
                let encoded = serde_json::to_string(&resp)
                    .map_err(|err| io::Error::new(io::ErrorKind::InvalidData, err))?;
                writer.write_all(encoded.as_bytes())?;
                writer.write_all(b"\n")?;
                writer.flush()?;
            }
        }
        Ok(())
    }
}

fn jsonrpc_ok(id: Value, result: Value) -> Value {
    json!({
        "jsonrpc": "2.0",
        "id": id,
        "result": result
    })
}

fn jsonrpc_error(id: Value, code: i64, message: &str) -> Value {
    json!({
        "jsonrpc": "2.0",
        "id": id,
        "error": {
            "code": code,
            "message": message
        }
    })
}
