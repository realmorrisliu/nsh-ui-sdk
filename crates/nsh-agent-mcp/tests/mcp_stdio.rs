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
fn cli_arg_parsing_and_generic_socket_discovery() {
    use nsh_agent_mcp::list_live_sockets_in;

    let dir = PathBuf::from(format!(
        "/tmp/nshd-{}-{}",
        std::process::id(),
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.subsec_nanos())
            .unwrap_or(0)
    ));
    std::fs::create_dir_all(&dir).unwrap();

    // Explicit --socket and --list parsing
    match parse_cli_args(["--socket=/tmp/custom.sock", "--timeout-ms", "2500"]).unwrap() {
        CliAction::Run {
            socket_path,
            timeout,
            app_selector,
            discovery_dir,
        } => {
            assert_eq!(socket_path, PathBuf::from("/tmp/custom.sock"));
            assert_eq!(timeout.as_millis(), 2500);
            assert!(app_selector.is_none());
            assert!(discovery_dir.is_none());
        }
        other => panic!("unexpected action: {other:?}"),
    }
    match parse_cli_args(["--list", "--socket-dir", dir.to_str().unwrap()]).unwrap() {
        CliAction::List { discovery_dir } => assert_eq!(discovery_dir, dir),
        other => panic!("unexpected action: {other:?}"),
    }
    assert!(parse_cli_args(["--timeout-ms", "0"]).is_err());

    // Bind two live apps in `dir` + one stale non-socket file.
    let reg_a = AgentRegistry::new();
    reg_a.set_app_name("slowpage");
    reg_a.set_windows(vec!["Library".to_string(), "Reader".to_string()]);
    let sock_a = dir.join("nsh-agent-slowpage-1001.sock");
    let srv_a = IpcServer::bind(&sock_a, reg_a).unwrap();

    let reg_b = AgentRegistry::new();
    reg_b.set_app_name("m3");
    reg_b.set_windows(vec!["Workspace".to_string()]);
    let sock_b = dir.join("nsh-agent-m3-1002.sock");
    let srv_b = IpcServer::bind(&sock_b, reg_b).unwrap();

    // Stale regular file with .sock extension must be ignored.
    std::fs::write(dir.join("nsh-agent-stale-9999.sock"), b"not a socket").unwrap();

    // Incompatible protocol server must be skipped by discovery.
    let bad_proto_sock = dir.join("nsh-agent-m3-9998.sock");
    let bad_proto_srv = IpcServer::bind_with(
        &bad_proto_sock,
        nsh_ui_agent::ipc::IpcServerOptions::dispatched(|req| {
            nsh_ui_agent::ipc::IpcResponse::ok(
                req.id.clone(),
                json!({
                    "protocol": "nsh-agent/9.9",
                    "runtime": "rust",
                    "pid": 9998,
                    "app": "m3",
                    "capabilities": []
                }),
            )
        }),
    )
    .unwrap();

    let discovered = list_live_sockets_in(&dir);
    assert_eq!(discovered.len(), 2);
    assert_eq!(discovered[0].app.as_deref(), Some("m3"));
    assert_eq!(discovered[0].windows, vec!["Workspace"]);
    assert_eq!(discovered[1].app.as_deref(), Some("slowpage"));
    assert_eq!(discovered[1].windows, vec!["Library", "Reader"]);

    bad_proto_srv.shutdown();

    // --app discovers any live app generically (no hardcoded preset!)
    match parse_cli_args(["--app", "slowpage", "--socket-dir", dir.to_str().unwrap()]).unwrap() {
        CliAction::Run { socket_path, .. } => assert_eq!(socket_path, sock_a),
        other => panic!("unexpected action: {other:?}"),
    }

    // Unknown app error lists discovered apps
    let err =
        parse_cli_args(["--app", "missing", "--socket-dir", dir.to_str().unwrap()]).unwrap_err();
    assert!(err.contains("slowpage") && err.contains("m3"), "err={err}");

    // Ambiguous app (two live instances of same app) returns clear disambiguation error
    let reg_a2 = AgentRegistry::new();
    reg_a2.set_app_name("slowpage");
    let sock_a2 = dir.join("nsh-agent-slowpage-1003.sock");
    let srv_a2 = IpcServer::bind(&sock_a2, reg_a2).unwrap();
    let amb =
        parse_cli_args(["--app", "slowpage", "--socket-dir", dir.to_str().unwrap()]).unwrap_err();
    assert!(amb.contains("multiple live sockets"), "amb={amb}");

    srv_a2.shutdown();
    srv_b.shutdown();
    srv_a.shutdown();
    let _ = std::fs::remove_dir_all(&dir);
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
    let server1 = IpcServer::bind_with(
        &sock_path,
        nsh_ui_agent::ipc::IpcServerOptions::direct(registry.clone()).with_allow(allow_policy),
    )
    .unwrap();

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
    assert_eq!(tools.len(), 5);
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

#[test]
fn mcp_wait_matches_async_change_handles_already_satisfied_and_cleans_up_on_timeout() {
    use nsh_ui_agent::ChangeSource;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::time::{Duration, Instant};

    let sock_path = temp_socket_path("wait");
    let registry = AgentRegistry::new();
    let pending = Arc::new(Mutex::new(true));
    let pending_reads = Arc::new(AtomicUsize::new(0));
    let pending_r = Arc::clone(&pending);
    let reads_r = Arc::clone(&pending_reads);
    let _g = registry.register(
        ComponentDescriptor::new("status")
            .id("build.status")
            .label("Build Status")
            .pending_fn(move || {
                reads_r.fetch_add(1, Ordering::SeqCst);
                *pending_r.lock().unwrap()
            })
            .state_fn(|| BTreeMap::from([("value".to_string(), json!("running"))])),
    );

    let server = IpcServer::bind(&sock_path, registry.clone()).unwrap();
    let mut bridge = McpBridge::new(BridgeConfig::new(&sock_path));

    // 1. Timeout case: pending remains true -> returns timedOut=true and cleans up subscription.
    let timeout_req = json!({
        "jsonrpc": "2.0",
        "id": 1,
        "method": "tools/call",
        "params": {
            "name": "nsh_wait",
            "arguments": {
                "ref": "Build Status",
                "expect": { "pending": false },
                "timeoutMs": 120
            }
        }
    })
    .to_string()
        + "\n";
    let mut out1 = Vec::new();
    bridge
        .run_stdio(&mut Cursor::new(timeout_req.as_bytes()), &mut out1)
        .unwrap();
    let resp1: Value = serde_json::from_str(String::from_utf8(out1).unwrap().trim()).unwrap();
    assert_eq!(resp1["result"]["isError"], false);
    let body1: Value =
        serde_json::from_str(resp1["result"]["content"][0]["text"].as_str().unwrap()).unwrap();
    assert_eq!(body1["matched"], false);
    assert_eq!(body1["timedOut"], true);

    // 2. Async match case: wait until `nsh_wait` has subscribed and entered its event loop
    // (detected deterministically via the first post-init idle predicate poll) before flipping
    // pending=false and emitting the change event.
    let reg_bg = registry.clone();
    let pending_bg = Arc::clone(&pending);
    let reads_bg = Arc::clone(&pending_reads);
    let reads_before_wait = pending_reads.load(Ordering::SeqCst);
    let bg = std::thread::spawn(move || {
        let wait_limit = Instant::now() + Duration::from_secs(2);
        // Wait for `nsh_wait` to reach the server (initial resolve + subscribe + check).
        while reads_bg.load(Ordering::SeqCst) == reads_before_wait && Instant::now() < wait_limit {
            std::thread::sleep(Duration::from_millis(2));
        }
        // Let initial subscribe + initial predicate check finish, then wait for the first
        // idle-slice poll inside the event loop so the producer never races initial setup.
        std::thread::sleep(Duration::from_millis(25));
        let after_init = reads_bg.load(Ordering::SeqCst);
        while reads_bg.load(Ordering::SeqCst) == after_init && Instant::now() < wait_limit {
            std::thread::sleep(Duration::from_millis(2));
        }
        *pending_bg.lock().unwrap() = false;
        reg_bg.emit_change(
            "build.status",
            "pending",
            json!(false),
            json!(true),
            "build-finished",
            ChangeSource::Programmatic,
        );
    });

    let wait_req = json!({
        "jsonrpc": "2.0",
        "id": 2,
        "method": "tools/call",
        "params": {
            "name": "nsh_wait",
            "arguments": {
                "ref": "Build Status",
                "expect": { "pending": false },
                "timeoutMs": 2000
            }
        }
    })
    .to_string()
        + "\n";
    let mut out2 = Vec::new();
    bridge
        .run_stdio(&mut Cursor::new(wait_req.as_bytes()), &mut out2)
        .unwrap();
    bg.join().unwrap();
    let resp2: Value = serde_json::from_str(String::from_utf8(out2).unwrap().trim()).unwrap();
    assert_eq!(resp2["result"]["isError"], false);
    let body2: Value =
        serde_json::from_str(resp2["result"]["content"][0]["text"].as_str().unwrap()).unwrap();
    assert_eq!(body2["matched"], true);
    assert_eq!(body2["change"]["key"], "pending");

    // 3. Already-satisfied case returns immediately with alreadySatisfied=true.
    let already_req = json!({
        "jsonrpc": "2.0",
        "id": 3,
        "method": "tools/call",
        "params": {
            "name": "nsh_wait",
            "arguments": {
                "ref": "Build Status",
                "expect": { "pending": false },
                "timeoutMs": 500
            }
        }
    })
    .to_string()
        + "\n";
    let mut out3 = Vec::new();
    bridge
        .run_stdio(&mut Cursor::new(already_req.as_bytes()), &mut out3)
        .unwrap();
    let resp3: Value = serde_json::from_str(String::from_utf8(out3).unwrap().trim()).unwrap();
    let body3: Value =
        serde_json::from_str(resp3["result"]["content"][0]["text"].as_str().unwrap()).unwrap();
    assert_eq!(body3["matched"], true);
    assert_eq!(body3["alreadySatisfied"], true);

    // 4. Event-only wait with "Section > Label" disambiguates identical labels across sections.
    let _g_sec_a = registry.register(
        ComponentDescriptor::new("status")
            .id("sec-a.state")
            .label("State")
            .scope(nsh_ui_agent::AgentScopeMeta {
                section: Some("Billing".to_string()),
                ..Default::default()
            }),
    );
    let _g_sec_b = registry.register(
        ComponentDescriptor::new("status")
            .id("sec-b.state")
            .label("State")
            .scope(nsh_ui_agent::AgentScopeMeta {
                section: Some("Security".to_string()),
                ..Default::default()
            }),
    );
    let reg_sec = registry.clone();
    let bg_sec = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(30));
        reg_sec.emit_change(
            "sec-a.state",
            "value",
            json!("paid"),
            json!("due"),
            "update",
            ChangeSource::Programmatic,
        );
        std::thread::sleep(Duration::from_millis(20));
        reg_sec.emit_change(
            "sec-b.state",
            "value",
            json!("verified"),
            json!("pending"),
            "update",
            ChangeSource::Programmatic,
        );
    });
    let sec_wait_req = json!({
        "jsonrpc": "2.0",
        "id": 4,
        "method": "tools/call",
        "params": {
            "name": "nsh_wait",
            "arguments": {
                "ref": "Security > State",
                "timeoutMs": 2000
            }
        }
    })
    .to_string()
        + "\n";
    let mut out4 = Vec::new();
    bridge
        .run_stdio(&mut Cursor::new(sec_wait_req.as_bytes()), &mut out4)
        .unwrap();
    bg_sec.join().unwrap();
    let resp4: Value = serde_json::from_str(String::from_utf8(out4).unwrap().trim()).unwrap();
    assert_eq!(resp4["result"]["isError"], false);
    let body4: Value =
        serde_json::from_str(resp4["result"]["content"][0]["text"].as_str().unwrap()).unwrap();
    assert_eq!(body4["matched"], true);
    assert_eq!(body4["change"]["id"], "sec-b.state");

    // 5. Predicate wait wakes on short budget (90ms) when `pending_fn` flips silently at 40ms.
    *pending.lock().unwrap() = true;
    let pending_silent = Arc::clone(&pending);
    let bg_silent = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(40));
        *pending_silent.lock().unwrap() = false;
    });
    let silent_req = json!({
        "jsonrpc": "2.0",
        "id": 5,
        "method": "tools/call",
        "params": {
            "name": "nsh_wait",
            "arguments": {
                "ref": "Build Status",
                "expect": { "pending": false },
                "timeoutMs": 250
            }
        }
    })
    .to_string()
        + "\n";
    let mut out5 = Vec::new();
    bridge
        .run_stdio(&mut Cursor::new(silent_req.as_bytes()), &mut out5)
        .unwrap();
    bg_silent.join().unwrap();
    let resp5: Value = serde_json::from_str(String::from_utf8(out5).unwrap().trim()).unwrap();
    assert_eq!(resp5["result"]["isError"], false);
    let body5: Value =
        serde_json::from_str(resp5["result"]["content"][0]["text"].as_str().unwrap()).unwrap();
    assert_eq!(body5["matched"], true);

    // 6. Event-only wait resolves ref-shaped instance ID ("c42") via canonical lookup.
    let _g_c42 = registry.register(
        ComponentDescriptor::new("status")
            .id("c42")
            .label("Ref Shaped Id"),
    );
    let reg_c42 = registry.clone();
    let bg_c42 = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(30));
        reg_c42.emit_change(
            "c42",
            "value",
            json!("ok"),
            json!("init"),
            "update",
            ChangeSource::Programmatic,
        );
    });
    let c42_req = json!({
        "jsonrpc": "2.0",
        "id": 6,
        "method": "tools/call",
        "params": {
            "name": "nsh_wait",
            "arguments": {
                "ref": "c42",
                "timeoutMs": 1500
            }
        }
    })
    .to_string()
        + "\n";
    let mut out6 = Vec::new();
    bridge
        .run_stdio(&mut Cursor::new(c42_req.as_bytes()), &mut out6)
        .unwrap();
    bg_c42.join().unwrap();
    let resp6: Value = serde_json::from_str(String::from_utf8(out6).unwrap().trim()).unwrap();
    assert_eq!(resp6["result"]["isError"], false);
    let body6: Value =
        serde_json::from_str(resp6["result"]["content"][0]["text"].as_str().unwrap()).unwrap();
    assert_eq!(body6["matched"], true);
    assert_eq!(body6["change"]["id"], "c42");

    server.shutdown();
}

#[test]
fn experiment_mcp_wait_beats_snapshot_polling_in_calls_and_bytes() {
    use nsh_ui_agent::ChangeSource;
    use std::time::{Duration, Instant};

    let sock_path = temp_socket_path("exp5");
    let registry = AgentRegistry::new();
    let pending = Arc::new(Mutex::new(true));
    let pending_r = Arc::clone(&pending);

    // Mount 25 realistic controls so snapshot polling reflects real desktop tree payload size.
    let mut _guards = Vec::new();
    for i in 0..25 {
        _guards.push(
            registry.register(
                ComponentDescriptor::new("status")
                    .id(format!("svc.{i}"))
                    .label(format!("Background Worker {i}"))
                    .state_fn(move || {
                        BTreeMap::from([
                            ("value".to_string(), json!("idle")),
                            ("slot".to_string(), json!(i)),
                        ])
                    }),
            ),
        );
    }
    _guards.push(
        registry.register(
            ComponentDescriptor::new("status")
                .id("deploy.job")
                .label("Deploy Job")
                .pending_fn(move || *pending_r.lock().unwrap())
                .state_fn(|| BTreeMap::from([("value".to_string(), json!("deploying"))])),
        ),
    );

    let server = IpcServer::bind(&sock_path, registry.clone()).unwrap();
    let mut bridge = McpBridge::new(BridgeConfig::new(&sock_path));

    // --- Baseline: polling `nsh_snapshot` until Deploy Job has pending != true ---
    // Trigger completion deterministically after two pending polls so slow CI runners
    // cannot flake the baseline poll count via wall-clock jitter.
    let (unlock_tx, unlock_rx) = std::sync::mpsc::channel::<()>();
    let reg_poll = registry.clone();
    let pend_poll = Arc::clone(&pending);
    let bg_poll = std::thread::spawn(move || {
        let _ = unlock_rx.recv();
        *pend_poll.lock().unwrap() = false;
        reg_poll.emit_change(
            "deploy.job",
            "pending",
            json!(false),
            json!(true),
            "deploy-complete",
            ChangeSource::Programmatic,
        );
    });

    let poll_start = Instant::now();
    let mut poll_calls = 0usize;
    let mut poll_bytes = 0usize;
    let mut unlocked = false;
    loop {
        poll_calls += 1;
        let req = json!({
            "jsonrpc": "2.0",
            "id": poll_calls,
            "method": "tools/call",
            "params": { "name": "nsh_snapshot", "arguments": {} }
        })
        .to_string()
            + "\n";
        let mut out = Vec::new();
        bridge
            .run_stdio(&mut Cursor::new(req.as_bytes()), &mut out)
            .unwrap();
        poll_bytes += out.len();
        let resp: Value = serde_json::from_str(String::from_utf8(out).unwrap().trim()).unwrap();
        let snap: Value =
            serde_json::from_str(resp["result"]["content"][0]["text"].as_str().unwrap()).unwrap();
        let job = snap["components"]
            .as_array()
            .unwrap()
            .iter()
            .find(|c| c["label"] == "Deploy Job")
            .unwrap();
        if job.get("pending") != Some(&json!(true)) {
            break;
        }
        if !unlocked && poll_calls >= 2 {
            unlocked = true;
            let _ = unlock_tx.send(());
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    let poll_elapsed_ms = poll_start.elapsed().as_millis();
    bg_poll.join().unwrap();

    // --- New: single `nsh_wait` call over `observe`/`unobserve` ---
    *pending.lock().unwrap() = true;
    let reg_wait = registry.clone();
    let pend_wait = Arc::clone(&pending);
    let bg_wait = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(120));
        *pend_wait.lock().unwrap() = false;
        reg_wait.emit_change(
            "deploy.job",
            "pending",
            json!(false),
            json!(true),
            "deploy-complete",
            ChangeSource::Programmatic,
        );
    });

    let wait_start = Instant::now();
    let wait_req = json!({
        "jsonrpc": "2.0",
        "id": 999,
        "method": "tools/call",
        "params": {
            "name": "nsh_wait",
            "arguments": {
                "ref": "Deploy Job",
                "expect": { "pending": false },
                "timeoutMs": 2000
            }
        }
    })
    .to_string()
        + "\n";
    let mut wait_out = Vec::new();
    bridge
        .run_stdio(&mut Cursor::new(wait_req.as_bytes()), &mut wait_out)
        .unwrap();
    let wait_elapsed_ms = wait_start.elapsed().as_millis();
    let wait_bytes = wait_out.len();
    bg_wait.join().unwrap();

    let wait_resp: Value =
        serde_json::from_str(String::from_utf8(wait_out).unwrap().trim()).unwrap();
    let wait_body: Value =
        serde_json::from_str(wait_resp["result"]["content"][0]["text"].as_str().unwrap()).unwrap();
    assert_eq!(wait_body["matched"], true);

    assert!(
        poll_calls >= 3,
        "expected polling to take multiple calls, got {poll_calls}"
    );
    assert!(
        wait_bytes < poll_bytes,
        "expected nsh_wait ({wait_bytes}B) < polling ({poll_bytes}B)"
    );
    eprintln!(
        "[Exp5] MCP calls: {poll_calls} -> 1 | responseBytes: {poll_bytes}B -> {wait_bytes}B (-{:.1}%) | elapsedMs: {poll_elapsed_ms}ms vs {wait_elapsed_ms}ms",
        (1.0 - (wait_bytes as f64 / poll_bytes as f64)) * 100.0
    );

    server.shutdown();
}
