//! Universal Model Context Protocol (MCP) JSON-RPC 2.0 over stdio bridge
//! forwarding tool calls (`nsh_ping`, `nsh_snapshot`, `nsh_query`, `nsh_act`, `nsh_wait`)
//! onto any live `nsh-agent/0.3` `0o600` Unix domain socket.

use std::io::{self, BufRead, Write};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use nsh_ui_agent::ipc::{
    DiscoveredSocket, IpcClient, default_socket_dir, default_socket_path, discover_sockets_in,
};
use nsh_ui_agent::{IpcId, IpcRequest, mcp_tool_definitions};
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

/// Discovers live `nsh-agent/0.3` sockets in `dir` by sending a short-timeout `ping` probe.
pub fn list_live_sockets_in(dir: &Path) -> Vec<DiscoveredSocket> {
    discover_sockets_in(dir, DISCOVERY_PROBE_TIMEOUT)
}

/// Resolves the target Unix domain socket path using `--socket`, `--app` (generic live
/// socket discovery in `discovery_dir`), `NSH_AGENT_SOCKET`, auto-selecting a lone live
/// socket in `discovery_dir`, or falling back to [`default_socket_path()`].
pub fn resolve_socket_path_in(
    explicit_socket: Option<&str>,
    app_name: Option<&str>,
    discovery_dir: &Path,
) -> Result<PathBuf, String> {
    if let Some(sock) = explicit_socket.map(str::trim).filter(|s| !s.is_empty()) {
        return Ok(PathBuf::from(sock));
    }
    if let Some(app) = app_name {
        let trimmed = app.trim();
        if trimmed.is_empty() {
            return Err("application name for `--app` cannot be empty".to_string());
        }
        let discovered = list_live_sockets_in(discovery_dir);
        let matches: Vec<&DiscoveredSocket> = discovered
            .iter()
            .filter(|s| {
                s.app
                    .as_deref()
                    .is_some_and(|a| a.eq_ignore_ascii_case(trimmed))
            })
            .collect();
        return match matches.as_slice() {
            [only] => Ok(only.path.clone()),
            [] => {
                if discovered.is_empty() {
                    Err(format!(
                        "no live nsh-agent socket found for app `{trimmed}` in `{}` (pass `--socket <path>` or set `{ENV_SOCKET_PATH}`)",
                        discovery_dir.display()
                    ))
                } else {
                    let available: Vec<String> = discovered
                        .iter()
                        .map(|s| {
                            format!(
                                "{} ({})",
                                s.app.as_deref().unwrap_or("unknown"),
                                s.path.display()
                            )
                        })
                        .collect();
                    Err(format!(
                        "no live nsh-agent socket found for app `{trimmed}` (discovered: {})",
                        available.join(", ")
                    ))
                }
            }
            many => {
                let candidates: Vec<String> = many
                    .iter()
                    .map(|s| format!("pid={:?} ({})", s.pid, s.path.display()))
                    .collect();
                Err(format!(
                    "multiple live sockets matched app `{trimmed}`: {}; pass `--socket <path>` to disambiguate",
                    candidates.join(", ")
                ))
            }
        };
    }
    if let Ok(env_sock) = std::env::var(ENV_SOCKET_PATH) {
        let trimmed = env_sock.trim();
        if !trimmed.is_empty() {
            return Ok(PathBuf::from(trimmed));
        }
    }
    let discovered = list_live_sockets_in(discovery_dir);
    if discovered.len() == 1 {
        return Ok(discovered[0].path.clone());
    }
    Ok(default_socket_path())
}

/// Resolves the target Unix domain socket path using [`default_socket_dir()`] for discovery.
pub fn resolve_socket_path(
    explicit_socket: Option<&str>,
    app_name: Option<&str>,
) -> Result<PathBuf, String> {
    resolve_socket_path_in(explicit_socket, app_name, &default_socket_dir())
}

/// Parsed CLI action for `nsh-agent-mcp`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CliAction {
    Run {
        socket_path: PathBuf,
        timeout: Duration,
    },
    List {
        discovery_dir: PathBuf,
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
    let mut socket_dir: Option<PathBuf> = None;
    let mut list_only = false;
    let mut timeout_ms: u64 = DEFAULT_TIMEOUT.as_millis() as u64;

    let mut iter = args.into_iter().map(|s| s.as_ref().to_string());
    while let Some(arg) = iter.next() {
        match arg.as_str() {
            "-h" | "--help" => return Ok(CliAction::Help),
            "-V" | "--version" => return Ok(CliAction::Version),
            "--list" => {
                list_only = true;
            }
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
            "--socket-dir" => {
                let val = iter
                    .next()
                    .ok_or_else(|| "missing value for `--socket-dir`".to_string())?;
                socket_dir = Some(PathBuf::from(val));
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
            other if other.starts_with("--socket-dir=") => {
                socket_dir = Some(PathBuf::from(&other["--socket-dir=".len()..]));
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

    let discovery_dir = socket_dir.unwrap_or_else(default_socket_dir);
    if list_only {
        return Ok(CliAction::List { discovery_dir });
    }

    let socket_path = resolve_socket_path_in(socket.as_deref(), app.as_deref(), &discovery_dir)?;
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

    fn handle_wait(&mut self, arguments: Value) -> Result<Value, String> {
        let target_ref = arguments
            .get("ref")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string);
        let component = arguments
            .get("component")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string);
        let section = arguments
            .get("section")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string);
        let expected = arguments.get("expect").cloned().filter(|v| !v.is_null());

        if let Some(ref exp) = expected {
            if !exp.is_object() {
                return Err(
                    "`expect` must be a JSON object of expected state key/value pairs".to_string(),
                );
            }
            if target_ref.is_none() {
                return Err("`ref` is required when `expect` is provided to `nsh_wait`".to_string());
            }
        }

        let timeout_ms = arguments
            .get("timeoutMs")
            .and_then(Value::as_u64)
            .unwrap_or(DEFAULT_WAIT_TIMEOUT_MS)
            .clamp(1, MAX_WAIT_TIMEOUT_MS);
        let deadline = Instant::now() + Duration::from_millis(timeout_ms);

        // Use a dedicated IPC connection for `observe`/`unobserve` so streaming frames
        // never interfere with the main request/response socket.
        let mut wait_client = IpcClient::connect(&self.config.socket_path, self.config.timeout)
            .map_err(|err| {
                format!(
                    "Failed to connect to NSH agent socket `{}`: {err}",
                    self.config.socket_path.display()
                )
            })?;

        let mut next_id = 1i64;
        let mut next_req_id = || {
            let id = IpcId::Number(next_id);
            next_id += 1;
            id
        };

        let mut obs_params = serde_json::Map::new();
        if let Some(ref r) = target_ref
            && is_runtime_ref(r)
        {
            obs_params.insert("ref".to_string(), Value::String(r.clone()));
        }
        if let Some(ref c) = component {
            obs_params.insert("component".to_string(), Value::String(c.clone()));
        }
        if let Some(ref s) = section {
            obs_params.insert("section".to_string(), Value::String(s.clone()));
        }

        let sub_resp = wait_client
            .send(&IpcRequest::new(
                next_req_id(),
                "observe",
                Value::Object(obs_params),
            ))
            .map_err(|err| format!("IPC `observe` failed: {err}"))?;
        if !sub_resp.ok {
            return Err(format!("IPC `observe` rejected: {:?}", sub_resp.error));
        }
        let sub_id = sub_resp
            .result
            .as_ref()
            .and_then(|r| r.get("subscriptionId"))
            .and_then(Value::as_str)
            .ok_or_else(|| "IPC `observe` response missing `subscriptionId`".to_string())?
            .to_string();

        let check_expect =
            |client: &mut IpcClient, req_id: IpcId, r: &str, exp: &Value| -> Result<bool, String> {
                let resp = client
                    .send(&IpcRequest::new(
                        req_id,
                        "act",
                        json!({
                            "steps": [{
                                "ref": r,
                                "action": "expect",
                                "args": [exp]
                            }]
                        }),
                    ))
                    .map_err(|err| format!("IPC `act` expect check failed: {err}"))?;
                Ok(resp.ok
                    && resp
                        .result
                        .as_ref()
                        .and_then(|v| v.get("ok"))
                        .and_then(Value::as_bool)
                        .unwrap_or(false))
            };

        let unobserve = |client: &mut IpcClient, req_id: IpcId| {
            let _ = client.set_read_timeout(Some(Duration::from_millis(500)));
            let _ = client.send(&IpcRequest::new(
                req_id,
                "unobserve",
                json!({ "subscriptionId": sub_id }),
            ));
        };

        // Check immediately after subscribing to close subscribe-before-event races.
        if let (Some(r), Some(exp)) = (target_ref.as_deref(), expected.as_ref()) {
            let id = next_req_id();
            match check_expect(&mut wait_client, id, r, exp) {
                Ok(true) => {
                    let unsub_id = next_req_id();
                    unobserve(&mut wait_client, unsub_id);
                    return Ok(json!({
                        "matched": true,
                        "alreadySatisfied": true,
                        "changes": []
                    }));
                }
                Ok(false) => {}
                Err(err) => {
                    let unsub_id = next_req_id();
                    unobserve(&mut wait_client, unsub_id);
                    return Err(err);
                }
            }
        }

        let mut changes = Vec::new();
        loop {
            let now = Instant::now();
            if now >= deadline {
                let unsub_id = next_req_id();
                unobserve(&mut wait_client, unsub_id);
                return Ok(json!({
                    "matched": false,
                    "timedOut": true,
                    "changes": changes
                }));
            }
            let remaining = (deadline - now).min(Duration::from_millis(250));
            let _ = wait_client.set_read_timeout(Some(remaining));
            match wait_client.read_event() {
                Ok(ev) => {
                    if ev.subscription_id != sub_id {
                        continue;
                    }
                    let change_data = ev.data;
                    let matches_target = match target_ref.as_deref() {
                        None => true,
                        Some(r) => {
                            change_data.r#ref == r
                                || change_data.id == r
                                || change_data
                                    .label
                                    .as_deref()
                                    .is_some_and(|l| l.eq_ignore_ascii_case(r))
                        }
                    };
                    changes.push(change_data.clone());
                    if let (Some(r), Some(exp)) = (target_ref.as_deref(), expected.as_ref()) {
                        let _ = wait_client.set_read_timeout(Some(self.config.timeout));
                        let id = next_req_id();
                        match check_expect(&mut wait_client, id, r, exp) {
                            Ok(true) => {
                                let unsub_id = next_req_id();
                                unobserve(&mut wait_client, unsub_id);
                                return Ok(json!({
                                    "matched": true,
                                    "change": change_data,
                                    "changes": changes
                                }));
                            }
                            Ok(false) => {}
                            Err(err) => {
                                let unsub_id = next_req_id();
                                unobserve(&mut wait_client, unsub_id);
                                return Err(err);
                            }
                        }
                    } else if matches_target {
                        let unsub_id = next_req_id();
                        unobserve(&mut wait_client, unsub_id);
                        return Ok(json!({
                            "matched": true,
                            "change": change_data,
                            "changes": changes
                        }));
                    }
                }
                Err(err)
                    if matches!(
                        err.kind(),
                        io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut
                    ) =>
                {
                    continue;
                }
                Err(err) => {
                    let unsub_id = next_req_id();
                    unobserve(&mut wait_client, unsub_id);
                    return Err(format!("IPC `observe` stream failed while waiting: {err}"));
                }
            }
        }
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
                unknown => {
                    return jsonrpc_error(req_id, -32602, &format!("Unknown MCP tool `{unknown}`"));
                }
            };
            self.call_ipc(ipc_method, arguments)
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

fn is_runtime_ref(s: &str) -> bool {
    let Some(rest) = s.strip_prefix('c') else {
        return false;
    };
    !rest.is_empty() && rest.bytes().all(|b| b.is_ascii_digit())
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
