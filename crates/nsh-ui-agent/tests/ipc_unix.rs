#![cfg(all(feature = "ipc-unix", unix))]
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::collections::BTreeMap;
use std::fs;
use std::io::{BufRead, BufReader, Write};
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::UnixStream;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::thread;
use std::time::Duration;

use nsh_ui_agent::ipc::{
    DispatchOptions, IpcClient, IpcRequest, IpcResponse, IpcServer, IpcServerOptions, IpcSession,
    MAX_LINE_BYTES, dispatch_request, dispatch_request_with, send_request,
};
use nsh_ui_agent::{
    ActionOutcome, AgentItem, AgentRegistry, AgentScopeMeta, ChangeSource, ComponentDescriptor,
    PROTOCOL_VERSION,
};
use serde_json::{Value, json};

static SOCK_COUNTER: AtomicU64 = AtomicU64::new(1);

fn temp_socket_path(tag: &str) -> PathBuf {
    let n = SOCK_COUNTER.fetch_add(1, Ordering::SeqCst);
    std::env::temp_dir().join(format!(
        "nsh-agent-test-{}-{tag}-{n}.sock",
        std::process::id()
    ))
}

struct DemoEnv {
    registry: AgentRegistry,
    _guards: Vec<nsh_ui_agent::RegistrationGuard>,
    active_tab: Arc<Mutex<String>>,
    auto_renew: Arc<Mutex<bool>>,
}

fn build_demo_registry() -> DemoEnv {
    let registry = AgentRegistry::new();
    let active_tab = Arc::new(Mutex::new("general".to_string()));
    let auto_renew = Arc::new(Mutex::new(false));

    let tab_r = Arc::clone(&active_tab);
    let tab_w = Arc::clone(&active_tab);
    let reg_for_tab = registry.clone();
    let g1 = registry.register(
        ComponentDescriptor::new("tabs")
            .id("tabs-1")
            .label("Main Tabs")
            .reveals(true)
            .scope(AgentScopeMeta {
                section: Some("Workspace".to_string()),
                ..Default::default()
            })
            .state_fn(move || {
                let mut m = BTreeMap::new();
                m.insert("value".to_string(), json!(tab_r.lock().unwrap().clone()));
                m
            })
            .items(vec![
                AgentItem::new("general", "General"),
                AgentItem::new("security", "Security"),
            ])
            .action("setValue", move |args| {
                let next = args
                    .first()
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string();
                let mut guard = tab_w.lock().unwrap();
                let prev = guard.clone();
                *guard = next.clone();
                drop(guard);
                reg_for_tab.emit_change(
                    "tabs-1",
                    "value",
                    json!(next),
                    json!(prev),
                    "imperative",
                    ChangeSource::Agent,
                );
                ActionOutcome::Ok
            }),
    );

    let renew_r = Arc::clone(&auto_renew);
    let renew_w = Arc::clone(&auto_renew);
    let g2 = registry.register(
        ComponentDescriptor::new("switch")
            .id("switch-confirm")
            .label("Auto Renew")
            .scope(AgentScopeMeta {
                section: Some("Billing".to_string()),
                confirm: Some("Approve billing change".to_string()),
                ..Default::default()
            })
            .state_fn(move || {
                let mut m = BTreeMap::new();
                m.insert("checked".to_string(), json!(*renew_r.lock().unwrap()));
                m
            })
            .action("setChecked", move |args| {
                if let Some(b) = args.first().and_then(Value::as_bool) {
                    *renew_w.lock().unwrap() = b;
                }
                ActionOutcome::Ok
            }),
    );

    DemoEnv {
        registry,
        _guards: vec![g1, g2],
        active_tab,
        auto_renew,
    }
}

#[test]
fn ipc_unix_round_trip_permissions_and_confirm_guardrails() {
    let DemoEnv {
        registry,
        _guards,
        active_tab,
        auto_renew,
    } = build_demo_registry();
    let sock_path = temp_socket_path("direct");
    let server = IpcServer::bind(&sock_path, registry.clone()).expect("bind ipc server");
    let timeout = Duration::from_secs(2);

    // Verify socket permissions are strictly 0o600.
    let mode = fs::metadata(&sock_path).unwrap().permissions().mode() & 0o777;
    assert_eq!(
        mode, 0o600,
        "socket permissions must be 0o600, got {mode:o}"
    );

    // 1. ping
    let ping_resp = send_request(
        &sock_path,
        &IpcRequest::new("req-1", "ping", json!({})),
        timeout,
    )
    .unwrap();
    assert!(ping_resp.ok);
    let ping_result = ping_resp.result.unwrap();
    assert_eq!(ping_result["protocol"], json!(PROTOCOL_VERSION));
    assert_eq!(ping_result["runtime"], json!("rust"));
    assert_eq!(ping_result["pid"], json!(std::process::id()));

    // 2. snapshot
    let snap_resp = send_request(
        &sock_path,
        &IpcRequest::new(
            "req-2",
            "snapshot",
            json!({ "section": "Workspace", "includeOffPage": true }),
        ),
        timeout,
    )
    .unwrap();
    assert!(snap_resp.ok);
    let comps = snap_resp.result.unwrap()["components"]
        .as_array()
        .unwrap()
        .clone();
    assert_eq!(comps.len(), 1);
    assert_eq!(comps[0]["ref"], json!("c1"));
    assert_eq!(comps[0]["reveals"], json!(true));

    // 3. query (within)
    let query_resp = send_request(
        &sock_path,
        &IpcRequest::new("req-3", "query", json!({ "within": "c1", "text": "sec" })),
        timeout,
    )
    .unwrap();
    assert!(query_resp.ok);
    let q_res = query_resp.result.unwrap();
    assert_eq!(q_res["items"].as_array().unwrap().len(), 1);
    assert_eq!(q_res["items"][0]["value"], json!("security"));

    // 4. observe + act + streaming event + unobserve on a persistent connection
    let mut client = IpcClient::connect(&sock_path, timeout).unwrap();
    let obs_resp = client
        .send(&IpcRequest::new(
            "req-5",
            "observe",
            json!({ "section": "Workspace" }),
        ))
        .unwrap();
    assert!(obs_resp.ok);
    let sub_id = obs_resp.result.unwrap()["subscriptionId"]
        .as_str()
        .unwrap()
        .to_string();
    assert_eq!(sub_id, "sub-1");

    let act_resp = client
        .send(&IpcRequest::new(
            "req-4",
            "act",
            json!({
                "steps": [{ "ref": "c1", "action": "select", "args": ["security"] }]
            }),
        ))
        .unwrap();
    assert!(act_resp.ok);
    assert_eq!(
        act_resp.result.unwrap()["results"][0],
        json!({
            "ok": true,
            "ref": "c1",
            "action": "select",
            "state": { "value": "security" }
        })
    );
    assert_eq!(*active_tab.lock().unwrap(), "security");

    let event = client.read_event().unwrap();
    assert_eq!(event.event, "change");
    assert_eq!(event.subscription_id, "sub-1");
    assert_eq!(event.data.r#ref, "c1");
    assert_eq!(event.data.value, json!("security"));
    assert_eq!(event.data.previous, json!("general"));
    assert_eq!(event.data.source, ChangeSource::Agent);

    let unobs_resp = client
        .send(&IpcRequest::new(
            "req-6",
            "unobserve",
            json!({ "subscriptionId": "sub-1" }),
        ))
        .unwrap();
    assert!(unobs_resp.ok);
    assert_eq!(unobs_resp.result.unwrap()["unsubscribed"], json!(true));

    // Unknown subscription error
    let unobs_missing = client
        .send(&IpcRequest::new(
            "req-6b",
            "unobserve",
            json!({ "subscriptionId": "sub-999" }),
        ))
        .unwrap();
    assert!(!unobs_missing.ok);
    assert_eq!(unobs_missing.error.unwrap().code, "unknown-subscription");

    // 5. Unknown method error
    let bogus = client
        .send(&IpcRequest::new("req-7", "bogus", json!({})))
        .unwrap();
    assert!(!bogus.ok);
    let bogus_err = bogus.error.unwrap();
    assert_eq!(bogus_err.code, "unknown-method");
    assert_eq!(bogus_err.message, "Unknown method: bogus");

    // 6. Confirm guardrail MUST be fail-closed over IPC when no host allow policy is set.
    let denied_confirm = client
        .send(&IpcRequest::new(
            "req-8",
            "act",
            json!({
                "steps": [{ "ref": "c2", "action": "setChecked", "args": [true] }]
            }),
        ))
        .unwrap();
    assert!(denied_confirm.ok);
    assert_eq!(
        denied_confirm.result.unwrap()["results"][0],
        json!({
            "ok": false,
            "ref": "c2",
            "action": "setChecked",
            "error": "confirmation-denied"
        })
    );
    assert!(!*auto_renew.lock().unwrap());

    drop(client);
    server.shutdown();
    assert!(
        !sock_path.exists(),
        "socket file should be removed after shutdown"
    );

    // 7. With host-configured allow policy, confirm-gated action succeeds when approved.
    let sock_path_allow = temp_socket_path("allow");
    let server_allow = IpcServer::bind_with(
        &sock_path_allow,
        IpcServerOptions::direct(registry.clone()).with_allow(Arc::new(|req| {
            req.confirm.as_deref() == Some("Approve billing change")
        })),
    )
    .unwrap();

    let approved = send_request(
        &sock_path_allow,
        &IpcRequest::new(
            "req-9",
            "act",
            json!({
                "steps": [{ "ref": "c2", "action": "setChecked", "args": [true] }]
            }),
        ),
        timeout,
    )
    .unwrap();
    assert!(approved.ok);
    assert_eq!(
        approved.result.unwrap()["results"][0],
        json!({
            "ok": true,
            "ref": "c2",
            "action": "setChecked",
            "state": { "checked": true }
        })
    );
    assert!(*auto_renew.lock().unwrap());
    server_allow.shutdown();
}

#[test]
fn ipc_unix_engine_thread_dispatcher() {
    let DemoEnv {
        registry, _guards, ..
    } = build_demo_registry();
    let sock_path = temp_socket_path("dispatched");

    // Simulate a dedicated NSH engine thread that owns request execution.
    let (tx, rx) = mpsc::channel::<(IpcRequest, mpsc::Sender<IpcResponse>)>();
    let reg_engine = registry.clone();
    let engine_thread = thread::spawn(move || {
        let engine_tid = thread::current().id();
        while let Ok((req, reply_tx)) = rx.recv() {
            let mut resp = dispatch_request(&reg_engine, &req, None);
            if req.method == "ping"
                && let Some(obj) = resp.result.as_mut().and_then(Value::as_object_mut)
            {
                obj.insert("engineThread".to_string(), json!(format!("{engine_tid:?}")));
            }
            let _ = reply_tx.send(resp);
        }
    });

    let tx_dispatcher = Mutex::new(tx);
    let server = IpcServer::bind_with(
        &sock_path,
        IpcServerOptions::dispatched(move |req| {
            let (reply_tx, reply_rx) = mpsc::channel();
            tx_dispatcher
                .lock()
                .unwrap()
                .send((req, reply_tx))
                .expect("send to engine thread");
            reply_rx.recv().expect("recv from engine thread")
        }),
    )
    .unwrap();

    let resp = send_request(
        &sock_path,
        &IpcRequest::new("disp-1", "ping", json!({})),
        Duration::from_secs(2),
    )
    .unwrap();
    assert!(resp.ok);
    assert!(resp.result.unwrap().get("engineThread").is_some());

    server.shutdown();
    engine_thread.join().unwrap();
}

#[test]
fn ipc_unix_rejects_oversized_line_and_malformed_json() {
    let registry = AgentRegistry::new();
    let sock_path = temp_socket_path("limits");
    let server = IpcServer::bind(&sock_path, registry).unwrap();

    // Malformed JSON gets `invalid-json` error.
    {
        let mut stream = UnixStream::connect(&sock_path).unwrap();
        stream
            .set_read_timeout(Some(Duration::from_secs(2)))
            .unwrap();
        stream.write_all(b"{not-valid-json\n").unwrap();
        stream.flush().unwrap();
        let mut reader = BufReader::new(stream);
        let mut line = String::new();
        reader.read_line(&mut line).unwrap();
        let resp: IpcResponse = serde_json::from_str(&line).unwrap();
        assert!(!resp.ok);
        assert_eq!(resp.error.unwrap().code, "invalid-json");
    }

    // Oversized line (> 1 MiB) gets `invalid-request` error.
    {
        let mut stream = UnixStream::connect(&sock_path).unwrap();
        stream
            .set_read_timeout(Some(Duration::from_secs(2)))
            .unwrap();
        let huge = "a".repeat(MAX_LINE_BYTES + 64);
        let _ = stream.write_all(huge.as_bytes());
        let _ = stream.write_all(b"\n");
        let _ = stream.flush();
        let mut reader = BufReader::new(stream);
        let mut line = String::new();
        reader.read_line(&mut line).unwrap();
        let resp: IpcResponse = serde_json::from_str(&line).unwrap();
        assert!(!resp.ok);
        assert_eq!(resp.error.unwrap().code, "invalid-request");
    }

    server.shutdown();
}

#[test]
fn ipc_session_survives_read_timeout_while_observing_and_supports_multiplexing() {
    let DemoEnv {
        registry,
        _guards,
        active_tab,
        ..
    } = build_demo_registry();

    // 1. Test `IpcSession::run_connection` over a real UnixStream::pair with a short read timeout.
    let (server_stream, client_stream) = UnixStream::pair().expect("unix stream pair");
    server_stream
        .set_read_timeout(Some(Duration::from_millis(60)))
        .unwrap();
    server_stream
        .set_write_timeout(Some(Duration::from_secs(2)))
        .unwrap();

    let server_reg = registry.clone();
    let server_thread = thread::spawn(move || {
        let writer_stream = server_stream.try_clone().unwrap();
        let writer = Arc::new(Mutex::new(writer_stream));
        let mut reader = BufReader::new(server_stream);
        let mut session = IpcSession::new(writer, server_reg);
        session.run_connection(&mut reader).unwrap();
        session.has_subscriptions()
    });

    client_stream
        .set_read_timeout(Some(Duration::from_secs(2)))
        .unwrap();
    client_stream
        .set_write_timeout(Some(Duration::from_secs(2)))
        .unwrap();
    let mut client_writer = client_stream.try_clone().unwrap();
    let mut client_reader = BufReader::new(client_stream);

    // Subscribe to Workspace changes.
    writeln!(
        client_writer,
        "{}",
        json!({ "id": "obs-1", "method": "observe", "params": { "section": "Workspace" } })
    )
    .unwrap();
    client_writer.flush().unwrap();

    let mut line = String::new();
    client_reader.read_line(&mut line).unwrap();
    let obs_resp: IpcResponse = serde_json::from_str(&line).unwrap();
    assert!(obs_resp.ok);
    let sub_id = obs_resp.result.unwrap()["subscriptionId"]
        .as_str()
        .unwrap()
        .to_string();

    // Sleep longer than 3x the server read timeout (60ms -> 220ms).
    // Session MUST survive timeouts while subscription is active!
    thread::sleep(Duration::from_millis(220));

    // Trigger a state change directly on the registry and verify the event streams through.
    let act_res = registry.act(
        &[nsh_ui_agent::AgentStep::new("c1", "select").with_arg("security")],
        None,
    );
    assert!(act_res[0].ok);
    assert_eq!(*active_tab.lock().unwrap(), "security");

    line.clear();
    client_reader.read_line(&mut line).unwrap();
    let event: nsh_ui_agent::IpcEvent = serde_json::from_str(&line).unwrap();
    assert_eq!(event.event, "change");
    assert_eq!(event.subscription_id, sub_id);
    assert_eq!(event.data.value, json!("security"));

    // Unobserve; next idle read timeout should exit `run_connection` cleanly.
    writeln!(
        client_writer,
        "{}",
        json!({ "id": "unobs-1", "method": "unobserve", "params": { "subscriptionId": sub_id } })
    )
    .unwrap();
    client_writer.flush().unwrap();

    line.clear();
    client_reader.read_line(&mut line).unwrap();
    let unobs_resp: IpcResponse = serde_json::from_str(&line).unwrap();
    assert!(unobs_resp.ok);
    assert_eq!(unobs_resp.result.unwrap()["unsubscribed"], json!(true));

    // Server exits on idle timeout without needing client EOF.
    let still_subscribed = server_thread.join().unwrap();
    assert!(!still_subscribed);

    // 2. Test `IpcSession::handle_line` / `handle_value` with an in-memory multiplexed buffer.
    let out_buf: Arc<Mutex<Vec<u8>>> = Arc::new(Mutex::new(Vec::new()));
    let mut mux_session = IpcSession::new(Arc::clone(&out_buf), registry.clone());
    assert!(!mux_session.has_subscriptions());

    assert!(mux_session.handle_line("   ").unwrap().is_none());

    let ping = mux_session
        .handle_line(r#"{"id":"m1","method":"ping","params":{}}"#)
        .unwrap()
        .unwrap();
    assert!(ping.ok);

    let obs = mux_session
        .handle_value(json!({ "id": "m2", "method": "observe", "params": {} }))
        .unwrap();
    assert!(obs.ok);
    assert!(mux_session.has_subscriptions());
    assert_eq!(mux_session.subscription_count(), 1);
    assert!(
        mux_session.should_continue_on_read_error(&std::io::Error::new(
            std::io::ErrorKind::WouldBlock,
            "timeout"
        ))
    );

    let sub_id = obs.result.unwrap()["subscriptionId"]
        .as_str()
        .unwrap()
        .to_string();
    let unobs = mux_session
        .handle_line(
            &json!({ "id": "m3", "method": "unobserve", "params": { "subscriptionId": sub_id } })
                .to_string(),
        )
        .unwrap()
        .unwrap();
    assert!(unobs.ok);
    assert!(!mux_session.has_subscriptions());
    assert!(
        !mux_session.should_continue_on_read_error(&std::io::Error::new(
            std::io::ErrorKind::TimedOut,
            "idle"
        ))
    );
    assert!(
        mux_session.should_continue_on_read_error(&std::io::Error::new(
            std::io::ErrorKind::Interrupted,
            "eintr"
        ))
    );

    let written = String::from_utf8(out_buf.lock().unwrap().clone()).unwrap();
    assert_eq!(written.lines().count(), 3);
}

#[test]
fn ipc_unix_slow_observer_never_blocks_emit_change_and_prunes_dead_sub() {
    let DemoEnv {
        registry, _guards, ..
    } = build_demo_registry();
    let sock_path = temp_socket_path("slow-obs");
    let server = IpcServer::bind(&sock_path, registry.clone()).expect("bind slow-obs server");

    // Connect and subscribe to `observe`, then NEVER read from `stream` so kernel send/recv
    // buffers fill up once `OBSERVE_CHANNEL_CAPACITY` + socket buffer saturate.
    let mut stalled_stream = UnixStream::connect(&sock_path).unwrap();
    stalled_stream
        .set_read_timeout(Some(Duration::from_secs(2)))
        .unwrap();
    stalled_stream
        .set_write_timeout(Some(Duration::from_secs(2)))
        .unwrap();
    writeln!(
        stalled_stream,
        "{}",
        json!({ "id": "obs-slow", "method": "observe", "params": { "section": "Workspace" } })
    )
    .unwrap();
    stalled_stream.flush().unwrap();

    // Read only the observe ack so we know the subscription is live, then stop draining.
    let mut ack_reader = BufReader::new(stalled_stream.try_clone().unwrap());
    let mut ack_line = String::new();
    ack_reader.read_line(&mut ack_line).unwrap();
    let ack: IpcResponse = serde_json::from_str(&ack_line).unwrap();
    assert!(ack.ok);

    // Emit 250 changes rapidly (exceeding OBSERVE_CHANNEL_CAPACITY = 64).
    // `emit_change` must NEVER block on the stalled observer.
    let start = std::time::Instant::now();
    for i in 0..250 {
        registry.emit_change(
            "tabs-1",
            "value",
            json!(format!("v-{i}")),
            json!("general"),
            "stress",
            ChangeSource::Pointer,
        );
    }
    let elapsed = start.elapsed();
    assert!(
        elapsed < Duration::from_millis(250),
        "emit_change blocked on slow observer: {elapsed:?}"
    );

    // A healthy second client can still talk to the server cleanly.
    let ping = send_request(
        &sock_path,
        &IpcRequest::new("healthy-ping", "ping", json!({})),
        Duration::from_secs(1),
    )
    .unwrap();
    assert!(ping.ok);

    drop(ack_reader);
    drop(stalled_stream);
    server.shutdown();
}

#[test]
fn ipc_unix_bind_refuses_active_socket_and_shutdown_closes_open_clients() {
    let DemoEnv {
        registry, _guards, ..
    } = build_demo_registry();
    let sock_path = temp_socket_path("liveness");
    let server = IpcServer::bind(&sock_path, registry.clone()).expect("bind primary server");

    // Second bind on the same live socket must fail with AddrInUse without clobbering `server`.
    let err = match IpcServer::bind(&sock_path, registry.clone()) {
        Ok(_) => panic!("second bind on active socket must fail"),
        Err(e) => e,
    };
    assert_eq!(err.kind(), std::io::ErrorKind::AddrInUse);

    // Keep an idle client open and verify `server.shutdown()` still completes promptly.
    let open_client = IpcClient::connect(&sock_path, Duration::from_secs(2)).unwrap();
    let ping = send_request(
        &sock_path,
        &IpcRequest::new("p1", "ping", json!({})),
        Duration::from_secs(1),
    )
    .unwrap();
    assert!(ping.ok);

    let shut_start = std::time::Instant::now();
    server.shutdown();
    assert!(
        shut_start.elapsed() < Duration::from_secs(2),
        "shutdown hung with open client"
    );
    assert!(!sock_path.exists());
    drop(open_client);
}

#[test]
fn ipc_unix_rejects_null_id_invalid_utf8_and_snapshot_limit() {
    let registry = AgentRegistry::new();
    let mut guards = Vec::new();
    for i in 0..105 {
        guards.push(
            registry.register(
                ComponentDescriptor::new("button")
                    .id(format!("btn-{i}"))
                    .label(format!("Button {i}")),
            ),
        );
    }

    let sock_path = temp_socket_path("v03-wire");
    let server = IpcServer::bind(&sock_path, registry.clone()).expect("bind v03 server");

    // 1. Null request id is rejected with `invalid-request`.
    let mut raw = UnixStream::connect(&sock_path).unwrap();
    raw.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
    raw.write_all(br#"{"id":null,"method":"ping","params":{}}"#)
        .unwrap();
    raw.write_all(b"\n").unwrap();
    raw.flush().unwrap();

    let mut reader = BufReader::new(raw.try_clone().unwrap());
    let mut line = String::new();
    reader.read_line(&mut line).unwrap();
    let null_resp: IpcResponse = serde_json::from_str(&line).unwrap();
    assert!(!null_resp.ok);
    assert_eq!(null_resp.error.unwrap().code, "invalid-request");

    // 2. Invalid UTF-8 line returns `invalid-json` error response instead of silently dropping.
    raw.write_all(&[0xff, 0xfe, b'\n']).unwrap();
    raw.flush().unwrap();
    line.clear();
    reader.read_line(&mut line).unwrap();
    let utf8_resp: IpcResponse = serde_json::from_str(&line).unwrap();
    assert!(!utf8_resp.ok);
    assert_eq!(utf8_resp.error.unwrap().code, "invalid-json");

    drop(reader);
    drop(raw);

    // 3. Default snapshot caps at 100 and reports `more: 5`; limit=0 returns all 105.
    let snap_capped = send_request(
        &sock_path,
        &IpcRequest::new("s-cap", "snapshot", json!({})),
        Duration::from_secs(1),
    )
    .unwrap();
    let res_cap = snap_capped.result.unwrap();
    assert_eq!(res_cap["components"].as_array().unwrap().len(), 100);
    assert_eq!(res_cap["more"], json!(5));

    let snap_all = send_request(
        &sock_path,
        &IpcRequest::new("s-all", "snapshot", json!({ "limit": 0 })),
        Duration::from_secs(1),
    )
    .unwrap();
    let res_all = snap_all.result.unwrap();
    assert_eq!(res_all["components"].as_array().unwrap().len(), 105);
    assert!(res_all.get("more").is_none());

    server.shutdown();
    drop(guards);
}

#[test]
fn ipc_unix_socket_cleanup_guard_respects_inode_and_never_deletes_replacement() {
    use nsh_ui_agent::ipc::register_socket_cleanup;
    use std::os::unix::net::UnixListener;

    let sock_path = temp_socket_path("inode-guard");
    let listener_a = UnixListener::bind(&sock_path).unwrap();
    let guard_a = register_socket_cleanup(&sock_path).unwrap();

    // Simulate a newer process replacing an inactive socket at the same path (new inode).
    // Keep `listener_a` alive until after `listener_b` binds so Linux ext4/tmpfs cannot
    // immediately recycle the freed inode number for the replacement socket.
    let _ = std::fs::remove_file(&sock_path);
    let _listener_b = UnixListener::bind(&sock_path).unwrap();
    drop(listener_a);

    // Dropping `guard_a` must NOT delete `listener_b`'s socket because the inode changed.
    drop(guard_a);
    assert!(sock_path.exists());
    assert!(UnixStream::connect(&sock_path).is_ok());

    let _ = std::fs::remove_file(&sock_path);
}

#[test]
fn ipc_unix_atexit_unlinks_forgotten_server_socket_child() {
    let Ok(sock_path) = std::env::var("NSH_AGENT_ATEXIT_CHILD_SOCK") else {
        return;
    };
    let registry = AgentRegistry::new();
    let server = IpcServer::bind(&sock_path, registry).unwrap();
    assert!(std::path::Path::new(&sock_path).exists());
    // Intentionally leak `IpcServer` and exit(0), matching AppKit `applicationWillTerminate:` / `exit(0)`.
    std::mem::forget(server);
    std::process::exit(0);
}

#[test]
fn ipc_unix_atexit_unlinks_forgotten_server_socket() {
    let sock_path = temp_socket_path("atexit-child");
    let exe = std::env::current_exe().unwrap();
    let status = std::process::Command::new(exe)
        .args([
            "--exact",
            "ipc_unix_atexit_unlinks_forgotten_server_socket_child",
            "--nocapture",
        ])
        .env("NSH_AGENT_ATEXIT_CHILD_SOCK", &sock_path)
        .status()
        .unwrap();
    assert!(status.success());
    assert!(
        !sock_path.exists(),
        "atexit must unlink leaked IpcServer socket `{}`",
        sock_path.display()
    );
}

#[test]
fn ipc_unix_channel_policy_supports_dual_tier_allowlist_and_custom_predicates() {
    use nsh_ui_agent::ipc::ChannelPolicy;
    use nsh_ui_agent::{AgentItem, ChangeSource};
    use std::sync::atomic::AtomicUsize;

    let state_of = |k: &str, v: Value| {
        let mut m = BTreeMap::new();
        m.insert(k.to_string(), v);
        m
    };

    let registry = AgentRegistry::new();
    let stage_tab = Arc::new(Mutex::new("diff".to_string()));
    let stage_tab_r = Arc::clone(&stage_tab);
    let stage_tab_w = Arc::clone(&stage_tab);
    let submit_clicks = Arc::new(AtomicUsize::new(0));
    let submit_clicks_w = Arc::clone(&submit_clicks);

    let g_focus = registry.register(
        ComponentDescriptor::new("status")
            .id("alan.session.focus")
            .label("Session Focus")
            .state(state_of("value", json!("workspace-1")))
            .action("setValue", |_| ActionOutcome::Ok),
    );
    let g_tab = registry.register(
        ComponentDescriptor::new("tabs")
            .id("alan.viewport.stage_tab")
            .label("Stage Tab")
            .items(vec![
                AgentItem::new("diff", "Diff"),
                AgentItem::new("tape", "Tape"),
            ])
            .state_fn(move || state_of("value", json!(stage_tab_r.lock().unwrap().clone())))
            .action("setValue", move |args| {
                if let Some(v) = args.first().and_then(Value::as_str) {
                    *stage_tab_w.lock().unwrap() = v.to_string();
                }
                ActionOutcome::Ok
            })
            .action("clear", |_| ActionOutcome::Ok),
    );
    let g_submit = registry.register(
        ComponentDescriptor::new("button")
            .id("alan.composer.submit")
            .label("Submit")
            .items(vec![AgentItem::new("secret-item", "Secret Item")])
            .state(state_of("value", json!("ready")))
            .action("click", move |_| {
                submit_clicks_w.fetch_add(1, Ordering::SeqCst);
                ActionOutcome::Ok
            }),
    );

    let viewport_policy =
        ChannelPolicy::allow_list_split(["alan.session.focus"], ["alan.viewport.stage_tab"])
            .with_channel_name("viewport");

    let control_sock = temp_socket_path("dual-control");
    let viewport_sock = temp_socket_path("dual-viewport");

    let control_server =
        IpcServer::bind(&control_sock, registry.clone()).expect("bind control.sock");
    let viewport_server = IpcServer::bind_with(
        &viewport_sock,
        IpcServerOptions::direct(registry.clone()).with_policy(viewport_policy.clone()),
    )
    .expect("bind viewport.sock");

    // 1. `ping` on viewport.sock carries `"channel": "viewport"`, control.sock omits it.
    let ctrl_ping = send_request(
        &control_sock,
        &IpcRequest::new("p-ctrl", "ping", json!({})),
        Duration::from_secs(2),
    )
    .unwrap();
    assert!(ctrl_ping.ok);
    assert!(ctrl_ping.result.unwrap().get("channel").is_none());

    let vp_ping = send_request(
        &viewport_sock,
        &IpcRequest::new("p-vp", "ping", json!({})),
        Duration::from_secs(2),
    )
    .unwrap();
    assert!(vp_ping.ok);
    assert_eq!(vp_ping.result.unwrap()["channel"], json!("viewport"));

    // 2. `snapshot` on viewport.sock exposes only allowlisted controls and applies `limit` post-filter.
    let vp_snap = send_request(
        &viewport_sock,
        &IpcRequest::new("s-vp", "snapshot", json!({ "limit": 1 })),
        Duration::from_secs(2),
    )
    .unwrap();
    let vp_snap_res = vp_snap.result.unwrap();
    assert_eq!(vp_snap_res["components"].as_array().unwrap().len(), 1);
    assert_eq!(vp_snap_res["more"], json!(1));

    let vp_snap_all = send_request(
        &viewport_sock,
        &IpcRequest::new("s-vp-all", "snapshot", json!({ "limit": 0 })),
        Duration::from_secs(2),
    )
    .unwrap();
    let vp_refs: Vec<String> = vp_snap_all.result.unwrap()["components"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c["ref"].as_str().unwrap().to_string())
        .collect();
    assert_eq!(vp_refs.len(), 2);
    assert!(vp_refs.contains(&g_focus.ref_id().to_string()));
    assert!(vp_refs.contains(&g_tab.ref_id().to_string()));
    assert!(!vp_refs.contains(&g_submit.ref_id().to_string()));

    // 3. `query` filters components and clears `items` when `within` targets a non-allowlisted control.
    let q_denied = send_request(
        &viewport_sock,
        &IpcRequest::new(
            "q-denied",
            "query",
            json!({ "within": "alan.composer.submit" }),
        ),
        Duration::from_secs(2),
    )
    .unwrap();
    let q_denied_res = q_denied.result.unwrap();
    assert!(q_denied_res["components"].as_array().unwrap().is_empty());
    assert!(q_denied_res["items"].as_array().unwrap().is_empty());

    let q_allowed = send_request(
        &viewport_sock,
        &IpcRequest::new(
            "q-ok",
            "query",
            json!({ "within": "alan.viewport.stage_tab" }),
        ),
        Duration::from_secs(2),
    )
    .unwrap();
    let q_allowed_res = q_allowed.result.unwrap();
    assert_eq!(q_allowed_res["components"].as_array().unwrap().len(), 1);
    assert_eq!(q_allowed_res["items"].as_array().unwrap().len(), 2);

    // 4. `act`: mutable viewport control succeeds; read-only control & hidden control are denied;
    //    `expect` succeeds on read-only control but is denied on hidden control.
    let act_ok = send_request(
        &viewport_sock,
        &IpcRequest::new(
            "a-ok",
            "act",
            json!({
                "steps": [
                    { "ref": "alan.session.focus", "action": "expect", "args": [{ "value": "workspace-1" }] },
                    { "ref": "alan.viewport.stage_tab", "action": "setValue", "args": ["tape"] }
                ]
            }),
        ),
        Duration::from_secs(2),
    )
    .unwrap();
    assert!(act_ok.ok);
    assert_eq!(act_ok.result.unwrap()["ok"], json!(true));
    assert_eq!(*stage_tab.lock().unwrap(), "tape");

    let act_denied = send_request(
        &viewport_sock,
        &IpcRequest::new(
            "a-deny",
            "act",
            json!({
                "continueOnError": true,
                "steps": [
                    { "ref": "alan.session.focus", "action": "setValue", "args": ["hijack"] },
                    { "ref": "alan.composer.submit", "action": "click" },
                    { "ref": "alan.composer.submit", "action": "expect", "args": [{ "value": "ready" }] }
                ]
            }),
        ),
        Duration::from_secs(2),
    )
    .unwrap();
    assert!(act_denied.ok);
    let act_denied_res = act_denied.result.unwrap();
    assert_eq!(act_denied_res["ok"], json!(false));
    let step_results = act_denied_res["results"].as_array().unwrap();
    assert_eq!(step_results.len(), 3);
    for sr in step_results {
        assert_eq!(sr["ok"], json!(false));
        assert_eq!(sr["error"], json!("denied"));
    }
    assert_eq!(submit_clicks.load(Ordering::SeqCst), 0);

    // 5. `observe` on viewport.sock receives changes ONLY for allowlisted controls.
    let mut vp_client = IpcClient::connect(&viewport_sock, Duration::from_secs(2)).unwrap();
    let sub_resp = vp_client
        .send(&IpcRequest::new("obs-1", "observe", json!({})))
        .unwrap();
    assert!(sub_resp.ok);
    let sub_id = sub_resp.result.unwrap()["subscriptionId"]
        .as_str()
        .unwrap()
        .to_string();

    g_submit.emit_change(
        "value",
        json!("secret-change"),
        json!("ready"),
        "click",
        ChangeSource::Pointer,
    );
    g_focus.emit_change(
        "value",
        json!("workspace-2"),
        json!("workspace-1"),
        "focus",
        ChangeSource::Pointer,
    );

    let ev = vp_client.read_event().expect("expected focus event");
    assert_eq!(ev.subscription_id, sub_id);
    assert_eq!(ev.data.id, "alan.session.focus");
    assert_eq!(ev.data.value, json!("workspace-2"));

    let unsub = vp_client
        .send(&IpcRequest::new(
            "unobs-1",
            "unobserve",
            json!({ "subscriptionId": sub_id }),
        ))
        .unwrap();
    assert!(unsub.ok);
    drop(vp_client);

    // 6. Custom policy can inspect both `control_id` and `req.action`.
    let custom_policy = ChannelPolicy::custom(
        |id| id.starts_with("alan.viewport."),
        |id, req| id.starts_with("alan.viewport.") && req.action == "setValue",
    );
    let custom_clear = dispatch_request_with(
        &registry,
        &IpcRequest::new(
            "c-clear",
            "act",
            json!({ "steps": [{ "ref": "alan.viewport.stage_tab", "action": "clear" }] }),
        ),
        DispatchOptions::new().with_policy(&custom_policy),
    );
    assert_eq!(
        custom_clear.result.unwrap()["results"][0]["error"],
        json!("denied")
    );

    let custom_set = dispatch_request_with(
        &registry,
        &IpcRequest::new(
            "c-set",
            "act",
            json!({ "steps": [{ "ref": "alan.viewport.stage_tab", "action": "setValue", "args": ["diff"] }] }),
        ),
        DispatchOptions::new().with_policy(&custom_policy),
    );
    assert_eq!(custom_set.result.unwrap()["ok"], json!(true));
    assert_eq!(*stage_tab.lock().unwrap(), "diff");

    control_server.shutdown();
    viewport_server.shutdown();
    drop((g_focus, g_tab, g_submit));
}

#[test]
fn channel_policy_strips_unreadable_step_state_and_preserves_absent_expect_on_named_allow_all() {
    use nsh_ui_agent::ipc::{ChannelPolicy, IpcRequest};

    let reg = AgentRegistry::new();
    let val = Arc::new(Mutex::new("secret".to_string()));
    let val_r = Arc::clone(&val);
    let val_w = Arc::clone(&val);
    let _guard = reg.register(
        ComponentDescriptor::new("input")
            .id("write.only")
            .label("Write Only")
            .state_fn(move || {
                BTreeMap::from([(
                    "value".to_string(),
                    Value::String(val_r.lock().unwrap().clone()),
                )])
            })
            .action("setValue", move |args| {
                if let Some(s) = args.first().and_then(Value::as_str) {
                    *val_w.lock().unwrap() = s.to_string();
                }
                ActionOutcome::Ok
            }),
    );

    // 1. Write-only policy (can_read = false, can_act = true) must strip `results[0].state`.
    let write_only = ChannelPolicy::custom(|_| false, |id, _| id == "write.only");
    let act_req = IpcRequest {
        id: 1.into(),
        method: "act".to_string(),
        params: json!({
            "steps": [{ "ref": "write.only", "action": "setValue", "args": ["updated"] }]
        }),
    };
    let resp = dispatch_request_with(
        &reg,
        &act_req,
        DispatchOptions::new().with_policy(&write_only),
    );
    assert!(resp.error.is_none());
    let result = resp.result.expect("act result");
    assert_eq!(result["ok"], json!(true));
    assert!(
        result["results"][0].get("state").is_none() || result["results"][0]["state"].is_null(),
        "unreadable control state must not leak in step result: {result}"
    );
    assert_eq!(val.lock().unwrap().as_str(), "updated");

    // 2. Named AllowAll channel must preserve `expect {"visible": false}` on absent controls.
    let named_all = ChannelPolicy::AllowAll.with_channel_name("control");
    let expect_req = IpcRequest {
        id: 2.into(),
        method: "act".to_string(),
        params: json!({
            "steps": [{ "ref": "unmounted.dialog", "action": "expect", "args": [{ "visible": false }] }]
        }),
    };
    let expect_resp = dispatch_request_with(
        &reg,
        &expect_req,
        DispatchOptions::new().with_policy(&named_all),
    );
    assert!(expect_resp.error.is_none());
    let expect_res = expect_resp.result.expect("expect result");
    assert_eq!(
        expect_res["ok"],
        json!(true),
        "named AllowAll should preserve absent-target visible=false expect: {expect_res}"
    );
}

#[test]
fn ipc_unix_observe_enforces_per_session_subscription_cap() {
    use nsh_ui_agent::ipc::MAX_SUBSCRIPTIONS_PER_SESSION;

    let registry = AgentRegistry::new();
    let sock = temp_socket_path("sub-cap");
    let server = IpcServer::bind(&sock, registry).expect("bind sub-cap server");
    let mut client = IpcClient::connect(&sock, Duration::from_secs(2)).expect("connect");

    let mut first_sub = String::new();
    for i in 0..MAX_SUBSCRIPTIONS_PER_SESSION {
        let resp = client
            .send(&IpcRequest::new(format!("obs-{i}"), "observe", json!({})))
            .expect("observe request");
        assert!(resp.ok, "subscription {i} should succeed: {resp:?}");
        if i == 0 {
            first_sub = resp.result.unwrap()["subscriptionId"]
                .as_str()
                .unwrap()
                .to_string();
        }
    }

    let over = client
        .send(&IpcRequest::new("obs-over", "observe", json!({})))
        .expect("over-cap observe");
    assert!(!over.ok);
    assert_eq!(
        over.error.as_ref().map(|e| e.code.as_str()),
        Some("invalid-request")
    );

    let unsub = client
        .send(&IpcRequest::new(
            "unobs-0",
            "unobserve",
            json!({ "subscriptionId": first_sub }),
        ))
        .expect("unobserve");
    assert!(unsub.ok);

    let recovered = client
        .send(&IpcRequest::new("obs-recovered", "observe", json!({})))
        .expect("recovered observe");
    assert!(recovered.ok);
    server.shutdown();
}
