//! Universal Model Context Protocol (MCP) JSON-RPC 2.0 over stdio bridge
//! forwarding tool calls (`nsh_ping`, `nsh_snapshot`, `nsh_query`, `nsh_act`, `nsh_wait`)
//! onto any live `nsh-agent/0.3` `0o600` Unix domain socket.

#![forbid(unsafe_code)]

pub mod catalog_server;
mod cli;
mod discovery;
mod transport;
mod wait;

pub use catalog_server::{
    CatalogMcpServer, CatalogServerConfig, CatalogToolMode, CustomToolDefinition,
    CustomToolHandler, McpContentBlock, McpToolResult, UiBridgeExecutor, encode_base64,
};
pub use cli::{CliAction, parse_cli_args};
pub use discovery::{list_live_sockets_in, resolve_socket_path, resolve_socket_path_in};

use std::io::{self, BufRead, Write};
use std::path::PathBuf;
use std::time::Duration;

use nsh_ui_agent::ipc::{IpcClient, PingResult};
use nsh_ui_agent::{command_catalog_mcp_tools, mcp_tool_definitions};
use serde_json::{Value, json};

/// Environment variable specifying the default Unix domain socket path when `--socket` is omitted.
pub const ENV_SOCKET_PATH: &str = "NSH_AGENT_SOCKET";

/// Default timeout used when probing sockets during directory discovery (300ms).
pub const DISCOVERY_PROBE_TIMEOUT: Duration = Duration::from_millis(300);

/// Default MCP <-> IPC call timeout (10 seconds).
pub const DEFAULT_TIMEOUT: Duration = Duration::from_secs(10);

/// Default `nsh_wait` timeout (5 seconds).
pub const DEFAULT_WAIT_TIMEOUT_MS: u64 = 5_000;

/// Hard upper bound for `nsh_wait` timeout (30 seconds) so tools cannot hang indefinitely.
pub const MAX_WAIT_TIMEOUT_MS: u64 = 30_000;

const SUPPORTED_MCP_PROTOCOL: &str = "2025-03-26";

/// Configuration for [`McpBridge`].
#[derive(Debug, Clone)]
pub struct BridgeConfig {
    pub socket_path: PathBuf,
    pub timeout: Duration,
    /// Optional `(app_name, discovery_dir)` retained when `--app` was used (without
    /// explicit `--socket`) so reconnects can rediscover a restarted app's new PID socket.
    pub app_selector: Option<(String, PathBuf)>,
    /// Optional discovery directory retained when the bridge auto-discovered a lone live
    /// socket (without `--socket`, `--app`, or `NSH_AGENT_SOCKET`) so reconnects can
    /// rediscover a restarted app on a new PID socket while leaving explicit paths pinned.
    pub discovery_dir: Option<PathBuf>,
}

impl BridgeConfig {
    pub fn new(socket_path: impl Into<PathBuf>) -> Self {
        Self {
            socket_path: socket_path.into(),
            timeout: DEFAULT_TIMEOUT,
            app_selector: None,
            discovery_dir: None,
        }
    }

    pub fn with_timeout(mut self, timeout: Duration) -> Self {
        self.timeout = timeout;
        self
    }

    pub fn with_app_selector(
        mut self,
        app: impl Into<String>,
        discovery_dir: impl Into<PathBuf>,
    ) -> Self {
        self.app_selector = Some((app.into(), discovery_dir.into()));
        self.discovery_dir = None;
        self
    }

    pub fn with_discovery_dir(mut self, discovery_dir: impl Into<PathBuf>) -> Self {
        self.discovery_dir = Some(discovery_dir.into());
        self
    }
}

/// Stateful MCP-to-IPC bridge managing lazy connect and transparent auto-reconnect.
pub struct McpBridge {
    pub(crate) config: BridgeConfig,
    pub(crate) client: Option<IpcClient>,
    /// `(pid, instance_id)` read directly over the connected IPC stream via `ping` so
    /// zero-byte `act` reconnects ONLY retry against the exact same live `AgentRegistry`
    /// instance (eliminating pathname/symlink/inode TOCTOU races).
    pub(crate) connected_instance: Option<(u32, String)>,
    /// Cached `commandCatalog` capability advertised by the connected server's `ping`.
    pub(crate) command_catalog_supported: Option<bool>,
    pub(crate) next_ipc_id: i64,
}

impl McpBridge {
    pub fn new(config: BridgeConfig) -> Self {
        Self {
            config,
            client: None,
            connected_instance: None,
            command_catalog_supported: None,
            next_ipc_id: 1,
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
            "tools/list" => {
                let mut tools = mcp_tool_definitions()
                    .as_array()
                    .cloned()
                    .unwrap_or_default();
                if self.probe_command_catalog_capability()
                    && let Some(cat_tools) = command_catalog_mcp_tools().as_array()
                {
                    tools.extend(cat_tools.iter().cloned());
                }
                jsonrpc_ok(req_id, json!({ "tools": tools }))
            }
            "tools/call" => self.handle_tool_call(req_id, &params),
            other => jsonrpc_error(req_id, -32601, &format!("Method not found: {other}")),
        };
        Some(resp)
    }

    fn handle_tool_call(&mut self, req_id: Value, params: &Value) -> Value {
        let Some(tool_name) = params.get("name").and_then(Value::as_str) else {
            return jsonrpc_error(req_id, -32602, "Missing `params.name`");
        };
        let arguments = params
            .get("arguments")
            .cloned()
            .filter(|v| !v.is_null())
            .unwrap_or_else(|| json!({}));

        let outcome = if tool_name == "nsh_wait" {
            self.handle_wait(arguments)
        } else {
            let ipc_method = match tool_name {
                "nsh_ping" => "ping",
                "nsh_snapshot" => "snapshot",
                "nsh_query" => "query",
                "nsh_act" => "act",
                "cmd_catalog" => "command.catalog",
                "cmd_exec" => "command.exec",
                unknown => {
                    return jsonrpc_error(req_id, -32602, &format!("Unknown MCP tool `{unknown}`"));
                }
            };
            let res = self.call_ipc(ipc_method, arguments);
            if ipc_method == "ping"
                && let Ok(ref val) = res
                && let Ok(ping) = serde_json::from_value::<PingResult>(val.clone())
            {
                self.command_catalog_supported = Some(ping.has_command_catalog());
            }
            res
        };

        match outcome {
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
