use std::cell::RefCell;
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;
use std::time::{Duration, Instant};

use nsh_core::element::{ParentElement, Root, input};
use nsh_core::geometry::{px, size};
use nsh_core::prelude::*;
use nsh_core::{ApproxTextEngine, Core};
use nsh_ui_sdk::nsh_ui_agent::ipc::IpcRequest;
use nsh_ui_sdk::*;
use serde_json::{Value, json};

static STOP: AtomicBool = AtomicBool::new(false);
thread_local! {
    static DEMO_REG: RefCell<Option<AgentRegistry>> = const { RefCell::new(None) };
    static DEMO_RX: RefCell<Option<AgentIpcReceiver>> = const { RefCell::new(None) };
}

extern "C" fn on_sigint(_: std::ffi::c_int) {
    STOP.store(true, Ordering::Relaxed);
}

#[cfg(unix)]
fn install_sigint() {
    unsafe extern "C" {
        fn signal(sig: std::ffi::c_int, handler: extern "C" fn(std::ffi::c_int)) -> usize;
    }
    unsafe { signal(2, on_sigint) };
}

#[component]
fn DemoRoot() -> impl IntoElement {
    DEMO_REG.with(|slot| *slot.borrow_mut() = Some(use_agent_root()));
    on_host_event("pump", |_| {
        DEMO_RX.with(|s| {
            if let Some(rx) = s.borrow().as_ref() {
                let _ = rx.pump_one(Duration::from_millis(20));
            }
        });
    });

    let tab = signal("inbox".to_string());
    let query = signal(String::new());
    let modal_open = signal(false);
    let compact = signal(false);
    let api_key = signal("sk-demo-secret".to_string());

    let tabs = use_tabs_parts(
        TabsPartsConfig::new(
            "demo.tabs",
            "Workspace Tabs",
            vec![
                AgentItem::new("inbox", "Inbox"),
                AgentItem::new("settings", "Settings"),
            ],
            move || tab.get_untracked(),
            move |next| {
                tab.set(next.to_string());
                Ok(())
            },
        )
        .section("Workspace"),
    );
    let search = use_input_parts(
        InputPartsConfig::from_signal("demo.search", "Search", query)
            .component("search-field")
            .state_key("query")
            .section("Workspace"),
    );
    let dialog = use_dialog_parts(
        DialogPartsConfig::from_signal("demo.settings", "Settings Modal", modal_open)
            .section("Settings")
            .off_page(vec![
                OffPageDescriptor::new("input")
                    .id("demo.settings.api_key")
                    .label("API Key")
                    .secret(true),
                OffPageDescriptor::new("switch")
                    .id("demo.settings.compact")
                    .label("Compact Mode")
                    .closed(false),
            ]),
    );
    let _revealed = use_revealed_scope_unit(
        move || modal_open.get(),
        move || {
            with_agent_scope(
                AgentScope::section("Settings").reveal_by("demo.settings", true),
                move || {
                    let _ = use_input_parts(
                        InputPartsConfig::from_signal("demo.settings.api_key", "API Key", api_key)
                            .secret(true),
                    );
                    let _ = use_switch_parts(SwitchPartsConfig::from_signal(
                        "demo.settings.compact",
                        "Compact Mode",
                        compact,
                    ));
                },
            );
        },
    );
    let summary = use_status_parts(
        StatusPartsConfig::new("demo.summary", "Summary", move || {
            BTreeMap::from([
                ("tab".into(), json!(tab.get_untracked())),
                ("query".into(), json!(query.get_untracked())),
                (
                    "compactCount".into(),
                    json!(usize::from(compact.get_untracked())),
                ),
            ])
        })
        .section("Workspace"),
    );
    let reset = use_button_parts(
        ButtonPartsConfig::new("demo.reset", "Reset Workspace", move || {
            tab.set("inbox".to_string());
            query.set(String::new());
            compact.set(false);
            modal_open.set(false);
            Ok(())
        })
        .section("Workspace")
        .confirm("Reset workspace filters and settings?"),
    );

    view()
        .child(
            tabs.bind_list_with_test_id(view())
                .child(tabs.bind_trigger_with_test_id(view(), "inbox", "Inbox"))
                .child(tabs.bind_trigger_with_test_id(view(), "settings", "Settings")),
        )
        .child(search.bind_text_input_with_test_id(input().value(move || query.get())))
        .child(dialog.bind_trigger_with_test_id(view(), "Open Settings"))
        .child(summary.bind_status_with_test_id(view()))
        .child(reset.bind_trigger_with_test_id(view()))
}

fn ipc(c: &mut IpcClient, id: &str, method: &str, params: Value) -> Result<Value, String> {
    let resp = c
        .send(&IpcRequest::new(id, method, params))
        .map_err(|e| e.to_string())?;
    resp.result
        .ok_or_else(|| format!("ipc `{method}` failed: {:?}", resp.error))
}

fn snap_comp(c: &mut IpcClient, id: &str, label: &str) -> Result<Value, String> {
    let snap = ipc(c, id, "snapshot", json!({ "includeOffPage": true }))?;
    let comps = snap["components"].as_array().ok_or("missing components")?;
    comps
        .iter()
        .find(|v| v["label"].as_str() == Some(label))
        .cloned()
        .ok_or_else(|| format!("missing `{label}`"))
}

fn run_smoke_client(sock: &std::path::Path) -> Result<(), String> {
    let mut c = IpcClient::connect(sock, Duration::from_secs(2)).map_err(|e| e.to_string())?;
    assert_eq!(snap_comp(&mut c, "1", "API Key")?["value"], REDACTED);
    assert_eq!(snap_comp(&mut c, "2", "Compact Mode")?["offPage"], true);

    let rev = ipc(
        &mut c,
        "3",
        "act",
        json!({ "steps": [{ "ref": "Compact Mode", "action": "toggle" }] }),
    )?;
    assert_eq!(rev["results"][0]["ok"], true);
    let compact = snap_comp(&mut c, "4", "Compact Mode")?;
    assert!(compact["offPage"].is_null() && compact["checked"] == true);
    assert_eq!(snap_comp(&mut c, "5", "API Key")?["value"], REDACTED);
    assert_eq!(snap_comp(&mut c, "6", "Summary")?["compactCount"], 1);

    let r1 = &ipc(
        &mut c,
        "7",
        "act",
        json!({ "steps": [{ "ref": "Reset Workspace", "action": "press" }] }),
    )?["results"][0];
    assert_eq!(r1["ok"], false);
    assert_eq!(r1["error"], "confirmation-required");
    let token = r1["confirmToken"].as_str().ok_or("missing confirmToken")?;
    let r2 = ipc(
        &mut c,
        "8",
        "act",
        json!({ "steps": [{ "ref": "Reset Workspace", "action": "press", "confirmToken": token }] }),
    )?;
    assert_eq!(r2["results"][0]["ok"], true);
    assert_eq!(snap_comp(&mut c, "9", "Summary")?["compactCount"], 0);
    Ok(())
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let smoke = std::env::args().any(|a| a == "--smoke");
    let sock_path = if smoke {
        std::env::temp_dir().join(format!("nsh-ui-sdk-demo-smoke-{}.sock", std::process::id()))
    } else {
        PathBuf::from(
            std::env::var("NSH_DEMO_SOCKET").unwrap_or_else(|_| "/tmp/nsh-ui-sdk-demo.sock".into()),
        )
    };
    if smoke {
        let _ = std::fs::remove_file(&sock_path);
    }

    let mut core = Core::new(ApproxTextEngine, size(px(800.0), px(600.0)));
    core.mount_root(&Root::new::<DemoRoot>(|| ()));
    core.commit();
    let registry = DEMO_REG
        .with(|s| s.borrow_mut().take())
        .ok_or("registry not initialized by DemoRoot")?;

    let (server, receiver) = start_agent_ipc(
        registry,
        AgentIpcOptions {
            socket_path: Some(sock_path.clone()),
            two_phase_confirm: true,
            allow_decision: Some(fail_closed_confirm_policy()),
            ..Default::default()
        },
    )?;
    DEMO_RX.with(|s| *s.borrow_mut() = Some(receiver));

    if smoke {
        let done = Arc::new(AtomicBool::new(false));
        let (done_c, client_sock) = (Arc::clone(&done), sock_path.clone());
        let handle = thread::spawn(move || {
            let r = run_smoke_client(&client_sock);
            done_c.store(true, Ordering::Release);
            r
        });
        let deadline = Instant::now() + Duration::from_secs(5);
        while !done.load(Ordering::Acquire) && Instant::now() < deadline {
            core.host_event("pump", &Value::Null);
            let _ = core.commit();
        }
        handle.join().map_err(|_| "smoke client panicked")??;
    } else {
        #[cfg(unix)]
        install_sigint();
        println!("nsh-agent-mcp --socket {}", sock_path.display());
        while !STOP.load(Ordering::Relaxed) {
            core.host_event("pump", &Value::Null);
            let _ = core.commit();
        }
    }

    if let Some(rx) = DEMO_RX.with(|s| s.borrow_mut().take()) {
        rx.close();
    }
    server.shutdown();
    let _ = std::fs::remove_file(&sock_path);
    if smoke {
        assert!(!sock_path.exists());
        println!("smoke passed");
    }
    Ok(())
}
