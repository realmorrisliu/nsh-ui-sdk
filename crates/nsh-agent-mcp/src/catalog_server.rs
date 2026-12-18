//! Reusable stdio JSON-RPC 2.0 MCP server for any [`CommandCatalog`] + [`CommandExecutor`].
//!
//! Exposes a constant-size O(1) progressive-disclosure facade (`cmd_catalog`, `cmd_exec`)
//! by default (`<= 6,000` serialized JSON bytes for the core facade regardless of registry
//! size), supports explicit `--raw-tools` 1:1 enumeration, and accepts host-registered
//! [`CustomToolHandler`] extensions with multimodal (`text` + base64 `image/png`) content blocks.

use std::io::{self, BufRead, Write};
use std::sync::Arc;

use nsh_ui_agent::catalog::{CatalogQuery, CommandCatalog, CommandExecutor, ExecRequest};
use nsh_ui_agent::command_catalog_mcp_tools;
use serde::Serialize;
use serde_json::{Value, json};

const SUPPORTED_MCP_PROTOCOL: &str = "2025-03-26";

/// Controls how [`CatalogMcpServer`] exposes registered commands in `tools/list`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum CatalogToolMode {
    /// Default O(1) progressive-disclosure facade (`cmd_catalog`, `cmd_exec`).
    #[default]
    Compact,
    /// Explicit 1:1 enumeration of every [`nsh_ui_agent::CommandDescriptor`] as an MCP tool.
    RawTools,
}

/// Configuration for [`CatalogMcpServer`].
#[derive(Debug, Clone)]
pub struct CatalogServerConfig {
    pub server_name: String,
    pub server_version: String,
    pub mode: CatalogToolMode,
}

impl Default for CatalogServerConfig {
    fn default() -> Self {
        Self {
            server_name: "nsh-agent-mcp".to_string(),
            server_version: env!("CARGO_PKG_VERSION").to_string(),
            mode: CatalogToolMode::Compact,
        }
    }
}

impl CatalogServerConfig {
    pub fn with_server_info(mut self, name: impl Into<String>, version: impl Into<String>) -> Self {
        self.server_name = name.into();
        self.server_version = version.into();
        self
    }

    pub fn with_mode(mut self, mode: CatalogToolMode) -> Self {
        self.mode = mode;
        self
    }

    /// Convenience toggle corresponding to CLI `--raw-tools`.
    pub fn with_raw_tools(mut self, raw_tools: bool) -> Self {
        self.mode = if raw_tools {
            CatalogToolMode::RawTools
        } else {
            CatalogToolMode::Compact
        };
        self
    }
}

/// Single MCP content block returned by a [`CustomToolHandler`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum McpContentBlock {
    Text(String),
    Image {
        mime_type: String,
        /// Raw image bytes; base64-encoded automatically when serialized onto MCP wire.
        data: Vec<u8>,
    },
}

impl McpContentBlock {
    pub fn text(text: impl Into<String>) -> Self {
        Self::Text(text.into())
    }

    pub fn png(data: Vec<u8>) -> Self {
        Self::Image {
            mime_type: "image/png".to_string(),
            data,
        }
    }

    fn to_wire_value(&self) -> Value {
        match self {
            Self::Text(text) => json!({
                "type": "text",
                "text": text,
            }),
            Self::Image { mime_type, data } => json!({
                "type": "image",
                "data": encode_base64(data),
                "mimeType": mime_type,
            }),
        }
    }
}

/// Structured tool call result supporting text and multimodal image content blocks.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct McpToolResult {
    pub content: Vec<McpContentBlock>,
    pub is_error: bool,
}

impl McpToolResult {
    pub fn text(text: impl Into<String>) -> Self {
        Self {
            content: vec![McpContentBlock::text(text)],
            is_error: false,
        }
    }

    pub fn json(value: &impl Serialize) -> Self {
        let text = serde_json::to_string_pretty(value)
            .unwrap_or_else(|err| format!("{{\"error\":\"serialization failed: {err}\"}}"));
        Self::text(text)
    }

    pub fn error(text: impl Into<String>) -> Self {
        Self {
            content: vec![McpContentBlock::text(text)],
            is_error: true,
        }
    }

    pub fn blocks(content: Vec<McpContentBlock>) -> Self {
        Self {
            content,
            is_error: false,
        }
    }

    pub fn with_png(mut self, data: Vec<u8>) -> Self {
        self.content.push(McpContentBlock::png(data));
        self
    }

    fn to_wire_value(&self) -> Value {
        let blocks: Vec<Value> = self
            .content
            .iter()
            .map(McpContentBlock::to_wire_value)
            .collect();
        json!({
            "content": blocks,
            "isError": self.is_error,
        })
    }
}

/// MCP tool schema metadata for a host-registered extension tool.
#[derive(Debug, Clone, PartialEq)]
pub struct CustomToolDefinition {
    pub name: String,
    pub description: String,
    pub input_schema: Value,
    pub annotations: Option<Value>,
}

impl CustomToolDefinition {
    pub fn new(
        name: impl Into<String>,
        description: impl Into<String>,
        input_schema: Value,
    ) -> Self {
        Self {
            name: name.into(),
            description: description.into(),
            input_schema,
            annotations: None,
        }
    }

    pub fn with_annotations(mut self, annotations: Value) -> Self {
        self.annotations = Some(annotations);
        self
    }

    fn to_wire_value(&self) -> Value {
        let mut obj = serde_json::Map::new();
        obj.insert("name".to_string(), json!(self.name));
        obj.insert("description".to_string(), json!(self.description));
        if let Some(ref annotations) = self.annotations {
            obj.insert("annotations".to_string(), annotations.clone());
        }
        obj.insert("inputSchema".to_string(), self.input_schema.clone());
        Value::Object(obj)
    }
}

/// Host extension hook allowing applications to register domain-specific fused tools
/// (for example, a single-turn evaluator returning a text summary and inline PNG).
pub trait CustomToolHandler: Send + Sync {
    fn definition(&self) -> CustomToolDefinition;
    fn call(&self, arguments: Value) -> Result<McpToolResult, String>;
}

/// Re-exported from [`nsh_ui_agent::UiBridgeExecutor`] so `LiveAgentBridge::mcp_executor()`
/// attaches directly to [`CatalogMcpServer::with_ui_bridge`] without extra glue.
pub use nsh_ui_agent::UiBridgeExecutor;

fn ui_bridge_tool_definitions() -> [Value; 2] {
    [
        json!({
            "name": "ui_snapshot",
            "description": "Inspect live nsh-ui-sdk semantic controls in the running window without touching mouse or focus. Optionally filter by AgentScope `section` prefix.",
            "annotations": {
                "readOnlyHint": true,
                "destructiveHint": false,
                "idempotentHint": true,
                "openWorldHint": false
            },
            "inputSchema": {
                "type": "object",
                "additionalProperties": false,
                "properties": {
                    "section": {
                        "type": "string",
                        "description": "Optional AgentScope section prefix filter (e.g. \"Patch Review\" or \"Inspector\")."
                    },
                    "includeOffPage": {
                        "type": "boolean",
                        "description": "Include unmounted off-page controls declared via reveal_by."
                    },
                    "limit": {
                        "type": "integer",
                        "minimum": 1,
                        "description": "Optional maximum number of controls to return."
                    }
                }
            }
        }),
        json!({
            "name": "ui_act",
            "description": "Execute semantic actions (press, setValue, setChecked, select, selectTab, etc.) on live nsh-ui-sdk controls without moving the OS cursor or stealing focus.",
            "annotations": {
                "readOnlyHint": false,
                "destructiveHint": true,
                "idempotentHint": false,
                "openWorldHint": false
            },
            "inputSchema": {
                "type": "object",
                "additionalProperties": false,
                "required": ["steps"],
                "properties": {
                    "continueOnError": {
                        "type": "boolean",
                        "description": "When true, continues executing remaining steps after a failure."
                    },
                    "steps": {
                        "type": "array",
                        "description": "Ordered semantic steps (`{ref|id, action, args?|value?, row?, confirmToken?, approvalId?}`).",
                        "items": {
                            "type": "object",
                            "required": ["action"],
                            "properties": {
                                "ref": { "type": "string" },
                                "id": { "type": "string" },
                                "row": { "type": "string" },
                                "action": { "type": "string" },
                                "args": { "type": "array" },
                                "value": {},
                                "confirmToken": { "type": "string" },
                                "approvalId": { "type": "string" }
                            }
                        }
                    }
                }
            }
        }),
    ]
}

/// Reusable MCP JSON-RPC 2.0 server backed by a [`CommandCatalog`] and [`CommandExecutor`].
pub struct CatalogMcpServer {
    catalog: Arc<dyn CommandCatalog>,
    executor: Arc<dyn CommandExecutor>,
    config: CatalogServerConfig,
    extensions: Vec<Arc<dyn CustomToolHandler>>,
    ui_bridge: Option<Arc<dyn UiBridgeExecutor>>,
}

impl CatalogMcpServer {
    /// Creates a server in default [`CatalogToolMode::Compact`] mode.
    pub fn new(catalog: Arc<dyn CommandCatalog>, executor: Arc<dyn CommandExecutor>) -> Self {
        Self::with_config(catalog, executor, CatalogServerConfig::default())
    }

    /// Creates a server with explicit [`CatalogServerConfig`].
    pub fn with_config(
        catalog: Arc<dyn CommandCatalog>,
        executor: Arc<dyn CommandExecutor>,
        config: CatalogServerConfig,
    ) -> Self {
        Self {
            catalog,
            executor,
            config,
            extensions: Vec::new(),
            ui_bridge: None,
        }
    }

    fn validate_ui_bridge_names(&self) -> Result<(), String> {
        if self.config.mode == CatalogToolMode::RawTools {
            for reserved in ["ui_snapshot", "ui_act"] {
                if self.catalog.descriptors().iter().any(|d| d.id == reserved) {
                    return Err(format!(
                        "UI bridge tool `{reserved}` collides with registered command ID in raw-tools mode"
                    ));
                }
            }
        }
        Ok(())
    }

    /// Attaches an optional [`UiBridgeExecutor`] to expose `ui_snapshot` and `ui_act`
    /// alongside the command catalog in a single unified MCP server.
    ///
    /// Returns an error if [`CatalogToolMode::RawTools`] already exposes a catalog
    /// command named `ui_snapshot` or `ui_act`.
    pub fn with_ui_bridge(mut self, bridge: Arc<dyn UiBridgeExecutor>) -> Result<Self, String> {
        self.set_ui_bridge(Some(bridge))?;
        Ok(self)
    }

    /// Attaches or replaces the optional [`UiBridgeExecutor`] in place.
    ///
    /// Returns an error if attaching in [`CatalogToolMode::RawTools`] would collide
    /// with an existing `ui_snapshot` or `ui_act` catalog command ID.
    pub fn set_ui_bridge(
        &mut self,
        bridge: Option<Arc<dyn UiBridgeExecutor>>,
    ) -> Result<(), String> {
        if bridge.is_some() {
            self.validate_ui_bridge_names()?;
        }
        self.ui_bridge = bridge;
        Ok(())
    }

    /// Registers a host extension tool, rejecting collisions with reserved `cmd_*` / `nsh_*`
    /// namespaces and duplicate extension names.
    pub fn register_extension(
        &mut self,
        handler: Arc<dyn CustomToolHandler>,
    ) -> Result<(), String> {
        let def = handler.definition();
        let name = def.name.trim();
        if name.is_empty() {
            return Err("Extension tool name cannot be empty".to_string());
        }
        if name.starts_with("cmd_")
            || name.starts_with("nsh_")
            || matches!(name, "ui_snapshot" | "ui_act")
        {
            return Err(format!(
                "Extension tool `{name}` collides with reserved `cmd_*` / `nsh_*` / `ui_snapshot` / `ui_act` namespace"
            ));
        }
        if self.extensions.iter().any(|h| h.definition().name == name) {
            return Err(format!("Duplicate extension tool `{name}`"));
        }
        if self.config.mode == CatalogToolMode::RawTools
            && self.catalog.descriptors().iter().any(|d| d.id == name)
        {
            return Err(format!(
                "Extension tool `{name}` collides with registered command ID in raw-tools mode"
            ));
        }
        self.extensions.push(handler);
        Ok(())
    }

    /// Returns the active [`CatalogToolMode`].
    pub fn mode(&self) -> CatalogToolMode {
        self.config.mode
    }

    /// Builds the `tools` array returned by `tools/list`.
    pub fn tool_definitions(&self) -> Value {
        let mut tools: Vec<Value> = match self.config.mode {
            CatalogToolMode::Compact => command_catalog_mcp_tools()
                .as_array()
                .cloned()
                .unwrap_or_default(),
            CatalogToolMode::RawTools => self
                .catalog
                .descriptors()
                .into_iter()
                .map(|desc| {
                    json!({
                        "name": desc.id,
                        "description": desc.summary,
                        "annotations": {
                            "readOnlyHint": !desc.mutating,
                            "destructiveHint": desc.mutating,
                            "idempotentHint": !desc.mutating,
                            "openWorldHint": false,
                        },
                        "inputSchema": desc.params_schema,
                    })
                })
                .collect(),
        };

        if self.ui_bridge.is_some() {
            tools.extend(ui_bridge_tool_definitions());
        }

        for ext in &self.extensions {
            tools.push(ext.definition().to_wire_value());
        }
        Value::Array(tools)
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
                            "name": self.config.server_name,
                            "version": self.config.server_version,
                        }
                    }),
                )
            }
            "ping" => jsonrpc_ok(req_id, json!({})),
            "tools/list" => jsonrpc_ok(req_id, json!({ "tools": self.tool_definitions() })),
            "tools/call" => self.handle_tool_call(req_id, &params),
            other => jsonrpc_error(req_id, -32601, &format!("Method not found: {other}")),
        };
        Some(resp)
    }

    fn handle_tool_call(&self, req_id: Value, params: &Value) -> Value {
        let Some(tool_name) = params.get("name").and_then(Value::as_str) else {
            return jsonrpc_error(req_id, -32602, "Missing `params.name`");
        };
        let arguments = params
            .get("arguments")
            .cloned()
            .filter(|v| !v.is_null())
            .unwrap_or_else(|| json!({}));

        // 1. Optional unified UI bridge tools (`ui_snapshot`, `ui_act`).
        if let Some(ref bridge) = self.ui_bridge {
            match tool_name {
                "ui_snapshot" => {
                    if !arguments.is_object() {
                        return jsonrpc_error(
                            req_id,
                            -32602,
                            "`ui_snapshot` arguments must be a JSON object",
                        );
                    }
                    return match bridge.ui_snapshot(arguments) {
                        Ok(value) => {
                            jsonrpc_ok(req_id, McpToolResult::json(&value).to_wire_value())
                        }
                        Err(err_text) => {
                            jsonrpc_ok(req_id, McpToolResult::error(err_text).to_wire_value())
                        }
                    };
                }
                "ui_act" => {
                    let valid_steps = arguments.get("steps").and_then(Value::as_array).is_some();
                    if !valid_steps {
                        return jsonrpc_error(
                            req_id,
                            -32602,
                            "`ui_act` requires a `steps` JSON array",
                        );
                    }
                    return match bridge.ui_act(arguments) {
                        Ok(value) => {
                            jsonrpc_ok(req_id, McpToolResult::json(&value).to_wire_value())
                        }
                        Err(err_text) => {
                            jsonrpc_ok(req_id, McpToolResult::error(err_text).to_wire_value())
                        }
                    };
                }
                _ => {}
            }
        }

        // 2. Host-registered extension tools.
        if let Some(ext) = self
            .extensions
            .iter()
            .find(|h| h.definition().name == tool_name)
        {
            return match ext.call(arguments) {
                Ok(result) => jsonrpc_ok(req_id, result.to_wire_value()),
                Err(err_text) => jsonrpc_ok(req_id, McpToolResult::error(err_text).to_wire_value()),
            };
        }

        // 2. Core catalog tools (Compact mode) or 1:1 command dispatch (RawTools mode).
        match self.config.mode {
            CatalogToolMode::Compact => match tool_name {
                "cmd_catalog" => {
                    let query: CatalogQuery = match serde_json::from_value(arguments) {
                        Ok(q) => q,
                        Err(err) => {
                            return jsonrpc_error(
                                req_id,
                                -32602,
                                &format!("Invalid `cmd_catalog` arguments: {err}"),
                            );
                        }
                    };
                    let resp = self.catalog.query_catalog(&query);
                    jsonrpc_ok(req_id, McpToolResult::json(&resp).to_wire_value())
                }
                "cmd_exec" => {
                    let exec_req: ExecRequest = match serde_json::from_value(arguments) {
                        Ok(r) => r,
                        Err(err) => {
                            return jsonrpc_error(
                                req_id,
                                -32602,
                                &format!("Invalid `cmd_exec` arguments: {err}"),
                            );
                        }
                    };
                    let resp = self.executor.execute(&exec_req);
                    // Domain refusals are structured JSON tool results (`isError: false`),
                    // never JSON-RPC protocol errors.
                    jsonrpc_ok(req_id, McpToolResult::json(&resp).to_wire_value())
                }
                unknown => jsonrpc_error(req_id, -32602, &format!("Unknown MCP tool `{unknown}`")),
            },
            CatalogToolMode::RawTools => {
                let exists = self.catalog.descriptors().iter().any(|d| d.id == tool_name);
                if !exists {
                    return jsonrpc_error(
                        req_id,
                        -32602,
                        &format!("Unknown MCP tool `{tool_name}`"),
                    );
                }
                let exec_req = ExecRequest::single(tool_name, arguments);
                let resp = self.executor.execute(&exec_req);
                jsonrpc_ok(req_id, McpToolResult::json(&resp).to_wire_value())
            }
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

/// RFC 4648 standard base64 encoder (zero external crate dependencies).
pub fn encode_base64(input: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(input.len().div_ceil(3) * 4);
    for chunk in input.chunks(3) {
        let b0 = chunk[0];
        let b1 = if chunk.len() > 1 { chunk[1] } else { 0 };
        let b2 = if chunk.len() > 2 { chunk[2] } else { 0 };
        let n = (u32::from(b0) << 16) | (u32::from(b1) << 8) | u32::from(b2);

        out.push(TABLE[((n >> 18) & 0x3f) as usize] as char);
        out.push(TABLE[((n >> 12) & 0x3f) as usize] as char);
        if chunk.len() > 1 {
            out.push(TABLE[((n >> 6) & 0x3f) as usize] as char);
        } else {
            out.push('=');
        }
        if chunk.len() > 2 {
            out.push(TABLE[(n & 0x3f) as usize] as char);
        } else {
            out.push('=');
        }
    }
    out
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn base64_matches_rfc4648_vectors() {
        assert_eq!(encode_base64(b""), "");
        assert_eq!(encode_base64(b"f"), "Zg==");
        assert_eq!(encode_base64(b"fo"), "Zm8=");
        assert_eq!(encode_base64(b"foo"), "Zm9v");
        assert_eq!(encode_base64(b"foobar"), "Zm9vYmFy");
        assert_eq!(
            encode_base64(&[0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a]),
            "iVBORw0KGgo="
        );
    }

    struct DummyCatalog;
    impl CommandCatalog for DummyCatalog {
        fn descriptors(&self) -> Vec<nsh_ui_agent::catalog::CommandDescriptor> {
            Vec::new()
        }
    }

    struct DummyExec;
    impl CommandExecutor for DummyExec {
        fn execute(&self, _req: &ExecRequest) -> nsh_ui_agent::catalog::ExecResponse {
            nsh_ui_agent::catalog::ExecResponse::ok(1, Vec::new())
        }
    }

    struct DummyUiBridge;
    impl UiBridgeExecutor for DummyUiBridge {
        fn ui_snapshot(&self, arguments: Value) -> Result<Value, String> {
            Ok(json!({
                "section": arguments.get("section").cloned().unwrap_or(Value::Null),
                "components": [{ "id": "patch:accept", "role": "button" }]
            }))
        }

        fn ui_act(&self, arguments: Value) -> Result<Value, String> {
            let count = arguments["steps"].as_array().map_or(0, Vec::len);
            Ok(json!({ "ok": true, "executed": count }))
        }
    }

    #[test]
    fn catalog_server_exposes_and_dispatches_ui_bridge_tools() {
        let mut server = CatalogMcpServer::new(Arc::new(DummyCatalog), Arc::new(DummyExec))
            .with_ui_bridge(Arc::new(DummyUiBridge))
            .expect("attach ui bridge in compact mode");
        let names: Vec<String> = server
            .tool_definitions()
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|t| t["name"].as_str().map(str::to_owned))
            .collect();
        assert!(names.contains(&"cmd_catalog".to_string()));
        assert!(names.contains(&"cmd_exec".to_string()));
        assert!(names.contains(&"ui_snapshot".to_string()));
        assert!(names.contains(&"ui_act".to_string()));

        let snap = server
            .handle_message(json!({
                "jsonrpc": "2.0",
                "id": 1,
                "method": "tools/call",
                "params": { "name": "ui_snapshot", "arguments": { "section": "Patch Review" } }
            }))
            .expect("snapshot response");
        assert_eq!(snap["result"]["isError"], false);
        assert!(
            snap["result"]["content"][0]["text"]
                .as_str()
                .unwrap()
                .contains("Patch Review")
        );

        let act = server
            .handle_message(json!({
                "jsonrpc": "2.0",
                "id": 2,
                "method": "tools/call",
                "params": {
                    "name": "ui_act",
                    "arguments": { "steps": [{ "id": "patch:accept", "action": "press" }] }
                }
            }))
            .expect("act response");
        assert_eq!(act["result"]["isError"], false);
        assert!(
            act["result"]["content"][0]["text"]
                .as_str()
                .unwrap()
                .contains("\"executed\": 1")
        );

        let bad_act = server
            .handle_message(json!({
                "jsonrpc": "2.0",
                "id": 3,
                "method": "tools/call",
                "params": { "name": "ui_act", "arguments": {} }
            }))
            .expect("bad act error");
        assert_eq!(bad_act["error"]["code"], -32602);
    }

    #[test]
    fn catalog_server_rejects_ui_bridge_collision_in_raw_tools_mode() {
        struct CollidingCatalog;
        impl CommandCatalog for CollidingCatalog {
            fn descriptors(&self) -> Vec<nsh_ui_agent::catalog::CommandDescriptor> {
                vec![nsh_ui_agent::catalog::CommandDescriptor {
                    id: "ui_snapshot".to_string(),
                    domain: "ui".to_string(),
                    label: "Custom Snapshot".to_string(),
                    summary: "Collides with UI bridge tool name".to_string(),
                    params_schema: json!({ "type": "object" }),
                    result_schema: json!({ "type": "object" }),
                    mutating: false,
                    path_scoped: false,
                }]
            }
        }

        let mut server = CatalogMcpServer::with_config(
            Arc::new(CollidingCatalog),
            Arc::new(DummyExec),
            CatalogServerConfig {
                mode: CatalogToolMode::RawTools,
                ..CatalogServerConfig::default()
            },
        );
        let err = server
            .set_ui_bridge(Some(Arc::new(DummyUiBridge)))
            .expect_err("raw-tools collision must be rejected");
        assert!(err.contains("ui_snapshot"), "unexpected error: {err}");
        // Removing a bridge remains allowed.
        assert!(server.set_ui_bridge(None).is_ok());

        let builder_err = CatalogMcpServer::with_config(
            Arc::new(CollidingCatalog),
            Arc::new(DummyExec),
            CatalogServerConfig {
                mode: CatalogToolMode::RawTools,
                ..CatalogServerConfig::default()
            },
        )
        .with_ui_bridge(Arc::new(DummyUiBridge))
        .err()
        .expect("builder must also reject raw-tools collision");
        assert!(builder_err.contains("ui_snapshot"));
    }
}
