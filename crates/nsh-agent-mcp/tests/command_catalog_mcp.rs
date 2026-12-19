#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::collections::BTreeMap;
use std::io::Cursor;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};

use nsh_agent_mcp::{
    BridgeConfig, CatalogMcpServer, CatalogServerConfig, CatalogToolMode, CustomToolDefinition,
    CustomToolHandler, McpBridge, McpContentBlock, McpToolResult, encode_base64,
};
use nsh_ui_agent::catalog::{
    CommandCatalog, CommandDescriptor, CommandExecutor, ExecRefusal, ExecRequest, ExecResponse,
    ExecStepOutcome, ObserveMode,
};
use nsh_ui_agent::ipc::IpcServer;
use nsh_ui_agent::{AgentRegistry, ComponentDescriptor};
use serde_json::{Value, json};

#[derive(Debug, Clone)]
struct SyntheticState {
    revision: u64,
    values: BTreeMap<String, i64>,
    executed_steps: Vec<String>,
}

impl Default for SyntheticState {
    fn default() -> Self {
        Self {
            revision: 1,
            values: BTreeMap::new(),
            executed_steps: Vec::new(),
        }
    }
}

struct SyntheticRegistry {
    descriptors: Vec<CommandDescriptor>,
    state: Mutex<SyntheticState>,
}

impl SyntheticRegistry {
    fn with_command_count(count: usize) -> Arc<Self> {
        let domains = [
            "sketch",
            "body",
            "assembly",
            "cam",
            "view",
            "document",
            "export",
            "measure",
            "material",
            "constraint",
        ];
        let mut descriptors = Vec::with_capacity(count);
        for i in 0..count {
            let domain = domains[i % domains.len()];
            let id = format!("{domain}.op_{i:03}");
            descriptors.push(CommandDescriptor {
                id: id.clone(),
                domain: domain.to_string(),
                label: format!("{domain} Op {i:03}"),
                summary: format!("Deterministic synthetic command {i:03} in domain {domain}"),
                params_schema: json!({
                    "type": "object",
                    "properties": {
                        "key": { "type": "string" },
                        "delta": { "type": "integer" }
                    },
                    "required": ["key", "delta"],
                    "additionalProperties": false
                }),
                result_schema: json!({
                    "type": "object",
                    "properties": {
                        "value": { "type": "integer" }
                    },
                    "additionalProperties": false
                }),
                mutating: true,
                path_scoped: false,
            });
        }
        Arc::new(Self {
            descriptors,
            state: Mutex::new(SyntheticState::default()),
        })
    }

    fn snapshot_state(&self) -> SyntheticState {
        self.state.lock().unwrap().clone()
    }
}

impl CommandCatalog for SyntheticRegistry {
    fn descriptors(&self) -> Vec<CommandDescriptor> {
        self.descriptors.clone()
    }
}

impl CommandExecutor for SyntheticRegistry {
    fn execute(&self, request: &ExecRequest) -> ExecResponse {
        let mut guard = self.state.lock().unwrap();
        let initial_state = guard.clone();

        if let Some(expected_rev) = request.if_revision
            && expected_rev != guard.revision
        {
            return ExecResponse::refused(
                guard.revision,
                Some(0),
                ExecRefusal::new(
                    "stale_revision",
                    format!(
                        "Expected revision {expected_rev}, current revision is {}",
                        guard.revision
                    ),
                )
                .with_suggestion(format!("Retry with if_revision: {}", guard.revision)),
            );
        }

        let steps = match request.normalized_steps() {
            Ok(s) => s,
            Err(refusal) => return ExecResponse::refused(guard.revision, None, refusal),
        };

        let mut results = Vec::with_capacity(steps.len());
        let mut changed_keys = Vec::new();

        for (idx, step) in steps.iter().enumerate() {
            let known = self.descriptors.iter().any(|d| d.id == step.id);
            if !known {
                let refusal = ExecRefusal::new(
                    "unknown_command",
                    format!("Command `{}` is not registered", step.id),
                )
                .with_suggestion("Query `cmd_catalog` to discover valid command IDs");
                if request.strict {
                    *guard = initial_state;
                    return ExecResponse::refused(guard.revision, Some(idx), refusal);
                }
                results.push(ExecStepOutcome {
                    step: idx,
                    id: step.id.clone(),
                    ok: false,
                    result: None,
                    refusal: Some(refusal),
                });
                continue;
            }

            let Some(obj) = step.params.as_object() else {
                let refusal = ExecRefusal::new("invalid_params", "Params must be a JSON object");
                if request.strict {
                    *guard = initial_state;
                    return ExecResponse::refused(guard.revision, Some(idx), refusal);
                }
                results.push(ExecStepOutcome {
                    step: idx,
                    id: step.id.clone(),
                    ok: false,
                    result: None,
                    refusal: Some(refusal),
                });
                continue;
            };

            // Reject unknown keys in strict mode (closed-object schema).
            if let Some(unknown_key) = obj.keys().find(|k| !matches!(k.as_str(), "key" | "delta")) {
                let refusal = ExecRefusal::new(
                    "invalid_params",
                    format!("Unknown parameter `{unknown_key}` for `{}`", step.id),
                );
                if request.strict {
                    *guard = initial_state;
                    return ExecResponse::refused(guard.revision, Some(idx), refusal);
                }
                results.push(ExecStepOutcome {
                    step: idx,
                    id: step.id.clone(),
                    ok: false,
                    result: None,
                    refusal: Some(refusal),
                });
                continue;
            }

            let Some(key) = obj.get("key").and_then(Value::as_str) else {
                let refusal = ExecRefusal::new("invalid_params", "Missing string `key`");
                if request.strict {
                    *guard = initial_state;
                    return ExecResponse::refused(guard.revision, Some(idx), refusal);
                }
                results.push(ExecStepOutcome {
                    step: idx,
                    id: step.id.clone(),
                    ok: false,
                    result: None,
                    refusal: Some(refusal),
                });
                continue;
            };
            let Some(delta) = obj.get("delta").and_then(Value::as_i64) else {
                let refusal = ExecRefusal::new("invalid_params", "Missing integer `delta`");
                if request.strict {
                    *guard = initial_state;
                    return ExecResponse::refused(guard.revision, Some(idx), refusal);
                }
                results.push(ExecStepOutcome {
                    step: idx,
                    id: step.id.clone(),
                    ok: false,
                    result: None,
                    refusal: Some(refusal),
                });
                continue;
            };

            let entry = guard.values.entry(key.to_string()).or_insert(0);
            *entry += delta;
            let new_val = *entry;
            guard.revision += 1;
            guard.executed_steps.push(step.id.clone());
            changed_keys.push(key.to_string());
            results.push(ExecStepOutcome {
                step: idx,
                id: step.id.clone(),
                ok: true,
                result: Some(json!({ "value": new_val })),
                refusal: None,
            });
        }

        let observation = match request.observe_mode {
            ObserveMode::Delta => {
                let mut delta_map = serde_json::Map::new();
                for k in changed_keys {
                    if let Some(v) = guard.values.get(&k) {
                        delta_map.insert(k, json!(v));
                    }
                }
                Some(Value::Object(delta_map))
            }
            ObserveMode::Full => Some(json!(guard.values)),
            ObserveMode::None => None,
        };

        ExecResponse::ok(guard.revision, results).with_observation(observation)
    }
}

struct PngEvalExtension {
    png_bytes: Vec<u8>,
}

impl CustomToolHandler for PngEvalExtension {
    fn definition(&self) -> CustomToolDefinition {
        CustomToolDefinition::new(
            "cadio_eval",
            "Evaluate a domain script in one turn and return a text summary plus PNG preview.",
            json!({
                "type": "object",
                "properties": { "source": { "type": "string" } },
                "required": ["source"],
                "additionalProperties": false
            }),
        )
        .with_annotations(json!({
            "readOnlyHint": false,
            "destructiveHint": false,
            "openWorldHint": false
        }))
    }

    fn call(&self, arguments: Value) -> Result<McpToolResult, String> {
        let source = arguments
            .get("source")
            .and_then(Value::as_str)
            .ok_or_else(|| "Missing `source`".to_string())?;
        Ok(McpToolResult::blocks(vec![
            McpContentBlock::text(format!("evaluated: {source}")),
            McpContentBlock::png(self.png_bytes.clone()),
        ]))
    }
}

struct CollidingExtension(&'static str);

impl CustomToolHandler for CollidingExtension {
    fn definition(&self) -> CustomToolDefinition {
        CustomToolDefinition::new(self.0, "Should be rejected", json!({ "type": "object" }))
    }

    fn call(&self, _arguments: Value) -> Result<McpToolResult, String> {
        Ok(McpToolResult::text("never"))
    }
}

fn run_stdio_exchange(server: &mut CatalogMcpServer, requests: &[Value]) -> Vec<Value> {
    let mut input = String::new();
    for req in requests {
        input.push_str(&serde_json::to_string(req).unwrap());
        input.push('\n');
    }
    let mut reader = Cursor::new(input.into_bytes());
    let mut output = Vec::new();
    server.run_stdio(&mut reader, &mut output).unwrap();
    String::from_utf8(output)
        .unwrap()
        .lines()
        .filter(|l| !l.trim().is_empty())
        .map(|l| serde_json::from_str::<Value>(l).unwrap())
        .collect()
}

fn temp_socket_path(tag: &str) -> PathBuf {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.subsec_nanos())
        .unwrap_or(0);
    PathBuf::from(format!(
        "/tmp/nsh-cat-{tag}-{}-{nanos}.sock",
        std::process::id()
    ))
}

#[test]
fn synthetic_300_command_registry_obeys_o1_compact_budget_and_raw_1to1_parity() {
    let registry = SyntheticRegistry::with_command_count(300);

    // 1. Default compact mode: O(1) <= 6,000 bytes for core tools/list.
    let mut compact_server = CatalogMcpServer::new(registry.clone(), registry.clone());
    let responses = run_stdio_exchange(
        &mut compact_server,
        &[
            json!({ "jsonrpc": "2.0", "id": 1, "method": "initialize", "params": { "protocolVersion": "2025-03-26" } }),
            json!({ "jsonrpc": "2.0", "id": 2, "method": "tools/list", "params": {} }),
            json!({ "jsonrpc": "2.0", "id": 3, "method": "tools/call", "params": { "name": "cmd_catalog", "arguments": {} } }),
            json!({ "jsonrpc": "2.0", "id": 4, "method": "tools/call", "params": { "name": "cmd_catalog", "arguments": { "query": "op_042" } } }),
            json!({ "jsonrpc": "2.0", "id": 5, "method": "tools/call", "params": { "name": "cmd_catalog", "arguments": { "ids": ["assembly.op_042", "sketch.op_000"] } } }),
        ],
    );

    assert_eq!(responses.len(), 5);
    let tools_list_result = &responses[1]["result"];
    let serialized_bytes = serde_json::to_string(tools_list_result).unwrap().len();
    assert!(
        serialized_bytes <= 6_000,
        "compact mode tools/list must stay <= 6,000 bytes for 300 commands, got {serialized_bytes}"
    );
    let compact_tools = tools_list_result["tools"].as_array().unwrap();
    let names: Vec<&str> = compact_tools
        .iter()
        .map(|t| t["name"].as_str().unwrap())
        .collect();
    assert_eq!(names, vec!["cmd_catalog", "cmd_exec"]);

    // Progressive disclosure: overview -> search -> exact ids[] schemas.
    let overview: Value = serde_json::from_str(
        responses[2]["result"]["content"][0]["text"]
            .as_str()
            .unwrap(),
    )
    .unwrap();
    assert_eq!(overview["total"], 300);
    assert_eq!(overview["domains"].as_array().unwrap().len(), 10);

    let search: Value = serde_json::from_str(
        responses[3]["result"]["content"][0]["text"]
            .as_str()
            .unwrap(),
    )
    .unwrap();
    let matches = search["commands"].as_array().unwrap();
    assert_eq!(matches.len(), 1);
    assert_eq!(matches[0]["id"], "assembly.op_042");

    let lookup: Value = serde_json::from_str(
        responses[4]["result"]["content"][0]["text"]
            .as_str()
            .unwrap(),
    )
    .unwrap();
    let descriptors = lookup["descriptors"].as_array().unwrap();
    assert_eq!(descriptors.len(), 2);
    assert_eq!(descriptors[0]["id"], "assembly.op_042");
    assert_eq!(descriptors[1]["id"], "sketch.op_000");
    assert_eq!(
        descriptors[0]["params_schema"],
        registry.descriptors()[42].params_schema
    );

    // 2. Raw-tools mode: enumerates all 300 commands 1:1 matching name and inputSchema.
    let mut raw_server = CatalogMcpServer::with_config(
        registry.clone(),
        registry.clone(),
        CatalogServerConfig::default().with_raw_tools(true),
    );
    assert_eq!(raw_server.mode(), CatalogToolMode::RawTools);
    let raw_resp = raw_server
        .handle_message(json!({ "jsonrpc": "2.0", "id": 10, "method": "tools/list", "params": {} }))
        .unwrap();
    let raw_tools = raw_resp["result"]["tools"].as_array().unwrap();
    assert_eq!(raw_tools.len(), 300);
    for (tool, desc) in raw_tools.iter().zip(registry.descriptors().iter()) {
        assert_eq!(tool["name"], desc.id);
        assert_eq!(tool["inputSchema"], desc.params_schema);
    }
}

#[test]
fn cmd_exec_rolls_back_mid_batch_refusal_and_enforces_stale_revision() {
    let registry = SyntheticRegistry::with_command_count(10);
    let mut server = CatalogMcpServer::new(registry.clone(), registry.clone());

    // 3-step strict batch where step index 1 refuses with `invalid_params` (unknown parameter).
    let resp = server
        .handle_message(json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "tools/call",
            "params": {
                "name": "cmd_exec",
                "arguments": {
                    "if_revision": 1,
                    "strict": true,
                    "steps": [
                        { "id": "sketch.op_000", "params": { "key": "width", "delta": 10 } },
                        { "id": "body.op_001", "params": { "key": "width", "delta": 5, "bogus": true } },
                        { "id": "assembly.op_002", "params": { "key": "width", "delta": 100 } }
                    ]
                }
            }
        }))
        .unwrap();

    // Domain refusal is NOT a JSON-RPC protocol error and keeps isError: false.
    assert!(resp.get("error").is_none());
    assert_eq!(resp["result"]["isError"], false);
    let payload: Value =
        serde_json::from_str(resp["result"]["content"][0]["text"].as_str().unwrap()).unwrap();
    assert_eq!(payload["ok"], false);
    assert_eq!(payload["failed_step"], 1);
    assert_eq!(payload["revision"], 1);
    assert_eq!(payload["refusal"]["kind"], "invalid_params");

    // Step 0 mutation was rolled back and step 2 never ran.
    let state_after = registry.snapshot_state();
    assert_eq!(state_after.revision, 1);
    assert!(state_after.values.is_empty());
    assert!(state_after.executed_steps.is_empty());

    // Now execute a valid 2-step batch so revision advances from 1 -> 3.
    let ok_resp = server
        .handle_message(json!({
            "jsonrpc": "2.0",
            "id": 2,
            "method": "tools/call",
            "params": {
                "name": "cmd_exec",
                "arguments": {
                    "if_revision": 1,
                    "steps": [
                        { "id": "sketch.op_000", "params": { "key": "width", "delta": 10 } },
                        { "id": "body.op_001", "params": { "key": "height", "delta": 20 } }
                    ]
                }
            }
        }))
        .unwrap();
    let ok_payload: Value =
        serde_json::from_str(ok_resp["result"]["content"][0]["text"].as_str().unwrap()).unwrap();
    assert_eq!(ok_payload["ok"], true);
    assert_eq!(ok_payload["revision"], 3);
    assert_eq!(ok_payload["observation"]["width"], 10);
    assert_eq!(ok_payload["observation"]["height"], 20);

    // Stale `if_revision: 1` must refuse with `stale_revision` and leave state untouched.
    let stale_resp = server
        .handle_message(json!({
            "jsonrpc": "2.0",
            "id": 3,
            "method": "tools/call",
            "params": {
                "name": "cmd_exec",
                "arguments": {
                    "if_revision": 1,
                    "id": "sketch.op_000",
                    "params": { "key": "width", "delta": 999 }
                }
            }
        }))
        .unwrap();
    assert_eq!(stale_resp["result"]["isError"], false);
    let stale_payload: Value =
        serde_json::from_str(stale_resp["result"]["content"][0]["text"].as_str().unwrap()).unwrap();
    assert_eq!(stale_payload["ok"], false);
    assert_eq!(stale_payload["revision"], 3);
    assert_eq!(stale_payload["refusal"]["kind"], "stale_revision");
    assert_eq!(registry.snapshot_state().values.get("width"), Some(&10));
}

#[test]
fn unknown_command_id_refuses_while_unknown_mcp_tool_is_protocol_error() {
    let registry = SyntheticRegistry::with_command_count(5);
    let mut server = CatalogMcpServer::new(registry.clone(), registry);

    // Unknown domain command inside `cmd_exec` -> structured refusal (`isError: false`).
    let refusal_resp = server
        .handle_message(json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "tools/call",
            "params": {
                "name": "cmd_exec",
                "arguments": { "id": "nonexistent.command", "params": {} }
            }
        }))
        .unwrap();
    assert!(refusal_resp.get("error").is_none());
    assert_eq!(refusal_resp["result"]["isError"], false);
    let body: Value = serde_json::from_str(
        refusal_resp["result"]["content"][0]["text"]
            .as_str()
            .unwrap(),
    )
    .unwrap();
    assert_eq!(body["ok"], false);
    assert_eq!(body["refusal"]["kind"], "unknown_command");

    // Unknown MCP tool name -> JSON-RPC protocol error (-32602).
    let proto_err = server
        .handle_message(json!({
            "jsonrpc": "2.0",
            "id": 2,
            "method": "tools/call",
            "params": {
                "name": "totally_unknown_tool",
                "arguments": {}
            }
        }))
        .unwrap();
    assert_eq!(proto_err["error"]["code"], -32602);
}

#[test]
fn host_extension_rejects_reserved_collisions_and_returns_inline_png() {
    let registry = SyntheticRegistry::with_command_count(5);
    let mut server = CatalogMcpServer::new(registry.clone(), registry);

    assert!(
        server
            .register_extension(Arc::new(CollidingExtension("cmd_custom")))
            .is_err()
    );
    assert!(
        server
            .register_extension(Arc::new(CollidingExtension("nsh_custom")))
            .is_err()
    );

    let png_header = vec![0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a, 0x00, 0x01];
    server
        .register_extension(Arc::new(PngEvalExtension {
            png_bytes: png_header.clone(),
        }))
        .unwrap();
    // Duplicate registration must fail.
    assert!(
        server
            .register_extension(Arc::new(PngEvalExtension {
                png_bytes: png_header.clone(),
            }))
            .is_err()
    );

    // In RawTools mode, registering an extension whose name collides with a command ID must fail.
    let raw_registry = SyntheticRegistry::with_command_count(5);
    let mut raw_server = CatalogMcpServer::with_config(
        raw_registry.clone(),
        raw_registry,
        CatalogServerConfig::default().with_raw_tools(true),
    );
    assert!(
        raw_server
            .register_extension(Arc::new(CollidingExtension("sketch.op_000")))
            .is_err()
    );

    let replies = run_stdio_exchange(
        &mut server,
        &[
            json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/list", "params": {} }),
            json!({
                "jsonrpc": "2.0",
                "id": 2,
                "method": "tools/call",
                "params": {
                    "name": "cadio_eval",
                    "arguments": { "source": "box(10, 20, 30)" }
                }
            }),
        ],
    );

    let tool_names: Vec<&str> = replies[0]["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| t["name"].as_str().unwrap())
        .collect();
    assert_eq!(tool_names, vec!["cmd_catalog", "cmd_exec", "cadio_eval"]);

    let blocks = replies[1]["result"]["content"].as_array().unwrap();
    assert_eq!(replies[1]["result"]["isError"], false);
    assert_eq!(blocks.len(), 2);
    assert_eq!(blocks[0]["type"], "text");
    assert_eq!(blocks[0]["text"], "evaluated: box(10, 20, 30)");
    assert_eq!(blocks[1]["type"], "image");
    assert_eq!(blocks[1]["mimeType"], "image/png");
    assert_eq!(blocks[1]["data"], encode_base64(&png_header));
}

#[test]
fn ipc_unix_bridge_advertises_command_catalog_and_forwards_ui_and_domain_tools() {
    let ui_registry = AgentRegistry::new();
    ui_registry.set_app_name("cadio");
    let _guard = ui_registry.register(
        ComponentDescriptor::new("tabs")
            .id("viewport-mode")
            .label("Viewport Mode"),
    );

    let cmd_registry = SyntheticRegistry::with_command_count(12);
    let sock_path = temp_socket_path("combined");
    let server = IpcServer::bind_with(
        &sock_path,
        nsh_ui_agent::ipc::IpcServerOptions::direct(ui_registry)
            .with_command_catalog(cmd_registry.clone(), cmd_registry.clone()),
    )
    .unwrap();

    let mut bridge = McpBridge::new(BridgeConfig::new(&sock_path));

    // 1. `nsh_ping` advertises `"commandCatalog": true` and `"commandCatalog"` in capabilities.
    let ping_resp = bridge
        .handle_message(json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "tools/call",
            "params": { "name": "nsh_ping", "arguments": {} }
        }))
        .unwrap();
    let ping_json: Value =
        serde_json::from_str(ping_resp["result"]["content"][0]["text"].as_str().unwrap()).unwrap();
    assert_eq!(ping_json["commandCatalog"], true);
    assert!(
        ping_json["capabilities"]
            .as_array()
            .unwrap()
            .iter()
            .any(|c| c == "commandCatalog")
    );

    // 2. `tools/list` exposes both the 5 `nsh_*` UI tools and `cmd_catalog` + `cmd_exec`.
    let list_resp = bridge
        .handle_message(json!({ "jsonrpc": "2.0", "id": 2, "method": "tools/list", "params": {} }))
        .unwrap();
    let listed: Vec<&str> = list_resp["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| t["name"].as_str().unwrap())
        .collect();
    assert!(listed.contains(&"nsh_snapshot"));
    assert!(listed.contains(&"cmd_catalog"));
    assert!(listed.contains(&"cmd_exec"));

    // 3. `nsh_snapshot`, `cmd_catalog`, and `cmd_exec` all work over the same Unix socket.
    let snap_resp = bridge
        .handle_message(json!({
            "jsonrpc": "2.0",
            "id": 3,
            "method": "tools/call",
            "params": { "name": "nsh_snapshot", "arguments": {} }
        }))
        .unwrap();
    let snap_json: Value =
        serde_json::from_str(snap_resp["result"]["content"][0]["text"].as_str().unwrap()).unwrap();
    assert_eq!(snap_json["components"][0]["label"], "Viewport Mode");

    let cat_resp = bridge
        .handle_message(json!({
            "jsonrpc": "2.0",
            "id": 4,
            "method": "tools/call",
            "params": { "name": "cmd_catalog", "arguments": {} }
        }))
        .unwrap();
    let cat_json: Value =
        serde_json::from_str(cat_resp["result"]["content"][0]["text"].as_str().unwrap()).unwrap();
    assert_eq!(cat_json["total"], 12);

    let exec_resp = bridge
        .handle_message(json!({
            "jsonrpc": "2.0",
            "id": 5,
            "method": "tools/call",
            "params": {
                "name": "cmd_exec",
                "arguments": {
                    "if_revision": 1,
                    "id": "sketch.op_000",
                    "params": { "key": "radius", "delta": 7 }
                }
            }
        }))
        .unwrap();
    let exec_json: Value =
        serde_json::from_str(exec_resp["result"]["content"][0]["text"].as_str().unwrap()).unwrap();
    assert_eq!(exec_json["ok"], true);
    assert_eq!(exec_json["revision"], 2);
    assert_eq!(exec_json["observation"]["radius"], 7);

    server.shutdown();

    // Restart on the same socket path WITHOUT command catalog -> bridge must invalidate its
    // capability cache on reconnect so `cmd_catalog`/`cmd_exec` are no longer advertised.
    let ui_only = AgentRegistry::new();
    ui_only.set_app_name("cadio");
    let server2 = IpcServer::bind(&sock_path, ui_only).unwrap();

    // Trigger reconnect via a read-only UI call (`nsh_snapshot`).
    let snap2 = bridge
        .handle_message(json!({
            "jsonrpc": "2.0",
            "id": 6,
            "method": "tools/call",
            "params": { "name": "nsh_snapshot", "arguments": {} }
        }))
        .unwrap();
    assert_eq!(snap2["result"]["isError"], false);

    let list2 = bridge
        .handle_message(json!({ "jsonrpc": "2.0", "id": 7, "method": "tools/list", "params": {} }))
        .unwrap();
    let listed2: Vec<&str> = list2["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| t["name"].as_str().unwrap())
        .collect();
    assert!(listed2.contains(&"nsh_snapshot"));
    assert!(!listed2.contains(&"cmd_catalog"));
    assert!(!listed2.contains(&"cmd_exec"));

    server2.shutdown();
}
