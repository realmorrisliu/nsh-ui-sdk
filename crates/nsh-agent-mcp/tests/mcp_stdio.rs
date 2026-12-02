use std::collections::BTreeMap;
use std::io::Cursor;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};

use nsh_agent_mcp::{BridgeConfig, CliAction, McpBridge, parse_cli_args};
use nsh_ui_agent::ipc::IpcServer;
use nsh_ui_agent::{ActionOutcome, AgentRegistry, AllowDecision, ComponentDescriptor};
use serde_json::{Value, json};

fn temp_socket_path(tag: &str) -> PathBuf {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    std::env::temp_dir().join(format!(
        "nsh-agent-mcp-{tag}-{}-{nanos}.sock",
        std::process::id()
    ))
}

#[test]
fn cli_arg_parsing_handles_socket_preset_and_timeout() {
    match parse_cli_args(["--app", "m3", "--timeout-ms", "2500"]).unwrap() {
        CliAction::Run {
            socket_path,
            timeout,
        } => {
            assert!(socket_path.ends_with("m3/control.sock"));
            assert_eq!(timeout.as_millis(), 2500);
        }
        other => panic!("unexpected action: {other:?}"),
    }

    match parse_cli_args(["--socket=/tmp/custom.sock"]).unwrap() {
        CliAction::Run { socket_path, .. } => {
            assert_eq!(socket_path, PathBuf::from("/tmp/custom.sock"));
        }
        other => panic!("unexpected action: {other:?}"),
    }

    assert!(parse_cli_args(["--timeout-ms", "0"]).is_err());
    assert!(parse_cli_args(["--app", "unknown"]).is_err());
}

#[test]
fn mcp_stdio_bridge_round_trip_confirm_and_auto_reconnect() {
    let sock_path = temp_socket_path("roundtrip");

    let registry = AgentRegistry::new();
    registry.set_two_phase_confirm(true, std::time::Duration::from_secs(30));

    let mode = Arc::new(Mutex::new("light".to_string()));
    let mode_read = Arc::clone(&mode);
    let mode_write = Arc::clone(&mode);
    let _g_mode = registry.register(
        ComponentDescriptor::new("select")
            .id("theme-mode")
            .label("Theme Mode")
            .state_fn(move || {
                BTreeMap::from([("value".to_string(), json!(*mode_read.lock().unwrap()))])
            })
            .action("setValue", move |args| {
                let next = args[0].as_str().unwrap_or("light").to_string();
                *mode_write.lock().unwrap() = next;
                ActionOutcome::Ok
            }),
    );

    let wipes = Arc::new(Mutex::new(0u32));
    let wipes_write = Arc::clone(&wipes);
    let _g_btn = registry.register(
        ComponentDescriptor::new("button")
            .id("wipe-btn")
            .label("Wipe Cache")
            .confirm("Clear cache?")
            .action("press", move |_| {
                *wipes_write.lock().unwrap() += 1;
                ActionOutcome::Ok
            }),
    );

    let allow_policy: nsh_ui_agent::ipc::AllowPolicy = Arc::new(|_| true);
    let server1 = IpcServer::bind_with_allow(&sock_path, registry.clone(), allow_policy).unwrap();

    let mut bridge = McpBridge::new(BridgeConfig::new(&sock_path));

    let input_lines = [
        json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-03-26"}}).to_string(),
        json!({"jsonrpc":"2.0","method":"notifications/initialized"}).to_string(),
        json!({"jsonrpc":"2.0","id":2,"method":"tools/list"}).to_string(),
        json!({"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"nsh_ping","arguments":{}}}).to_string(),
        json!({"jsonrpc":"2.0","id":4,"method":"tools/call","params":{"name":"nsh_snapshot","arguments":{}}}).to_string(),
        json!({"jsonrpc":"2.0","id":5,"method":"tools/call","params":{"name":"nsh_query","arguments":{"text":"Theme"}}}).to_string(),
        json!({"jsonrpc":"2.0","id":6,"method":"tools/call","params":{"name":"nsh_act","arguments":{"steps":[{"ref":"Theme Mode","action":"select","args":["dark"]}]}}}).to_string(),
    ]
    .join("\n")
        + "\n";

    let mut out = Vec::new();
    bridge
        .run_stdio(&mut Cursor::new(input_lines.as_bytes()), &mut out)
        .unwrap();

    let responses: Vec<Value> = String::from_utf8(out)
        .unwrap()
        .lines()
        .map(|l| serde_json::from_str::<Value>(l).unwrap())
        .collect();
    // Notification produced no reply -> 6 responses for ids 1..=6.
    assert_eq!(responses.len(), 6);
    assert_eq!(responses[0]["id"], 1);
    assert_eq!(
        responses[0]["result"]["serverInfo"]["name"],
        "nsh-agent-mcp"
    );
    let tools = responses[1]["result"]["tools"].as_array().unwrap();
    assert_eq!(tools.len(), 4);
    assert_eq!(responses[2]["result"]["isError"], false);
    assert!(
        responses[3]["result"]["content"][0]["text"]
            .as_str()
            .unwrap()
            .contains("Theme Mode")
    );
    assert!(
        responses[4]["result"]["content"][0]["text"]
            .as_str()
            .unwrap()
            .contains("Theme Mode")
    );
    assert_eq!(responses[5]["result"]["isError"], false);
    assert_eq!(*mode.lock().unwrap(), "dark");

    // Verify transparent auto-reconnect when the target app restarts at the same socket path.
    server1.shutdown();
    let registry2 = AgentRegistry::new();
    registry2.set_two_phase_confirm(true, std::time::Duration::from_secs(30));
    let _g2 = registry2.register(
        ComponentDescriptor::new("switch")
            .id("reconnected-sw")
            .label("After Restart"),
    );
    let _g2_confirm = registry2.register(
        ComponentDescriptor::new("button")
            .id("danger-btn")
            .label("Delete Item")
            .confirm("Confirm deletion?")
            .action("press", |_| ActionOutcome::Ok),
    );
    let server2 = IpcServer::bind(&sock_path, registry2).unwrap();

    let reconnect_input = [
        json!({"jsonrpc":"2.0","id":7,"method":"tools/call","params":{"name":"nsh_snapshot","arguments":{}}}).to_string(),
        json!({"jsonrpc":"2.0","id":8,"method":"tools/call","params":{"name":"nsh_act","arguments":{"steps":[{"ref":"Delete Item","action":"press"}]}}}).to_string(),
    ]
    .join("\n")
        + "\n";
    let mut out2 = Vec::new();
    bridge
        .run_stdio(&mut Cursor::new(reconnect_input.as_bytes()), &mut out2)
        .unwrap();
    let resps2: Vec<Value> = String::from_utf8(out2)
        .unwrap()
        .lines()
        .map(|l| serde_json::from_str::<Value>(l).unwrap())
        .collect();
    assert_eq!(resps2.len(), 2);
    assert_eq!(resps2[0]["result"]["isError"], false);
    assert!(
        resps2[0]["result"]["content"][0]["text"]
            .as_str()
            .unwrap()
            .contains("After Restart")
    );
    let phase1_text = resps2[1]["result"]["content"][0]["text"].as_str().unwrap();
    let phase1_json: Value = serde_json::from_str(phase1_text).unwrap();
    assert_eq!(phase1_json["results"][0]["error"], "confirmation-required");
    let token = phase1_json["results"][0]["confirmToken"]
        .as_str()
        .expect("MCP nsh_act preserves minted confirmToken")
        .to_string();

    let phase2_input = json!({"jsonrpc":"2.0","id":9,"method":"tools/call","params":{"name":"nsh_act","arguments":{"steps":[{"ref":"Delete Item","action":"press","confirmToken":token}]}}}).to_string() + "\n";
    let mut out3 = Vec::new();
    bridge
        .run_stdio(&mut Cursor::new(phase2_input.as_bytes()), &mut out3)
        .unwrap();
    let resp3: Value = serde_json::from_str(String::from_utf8(out3).unwrap().trim()).unwrap();
    let phase2_json: Value =
        serde_json::from_str(resp3["result"]["content"][0]["text"].as_str().unwrap()).unwrap();
    assert_eq!(phase2_json["results"][0]["ok"], true);

    let _ = AllowDecision::RequireConfirmation;
    server2.shutdown();
}
