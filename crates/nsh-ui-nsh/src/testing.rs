//! Reusable test harness and assertion helpers for NSH apps using `nsh-ui-sdk`.
//!
//! Eliminates per-app boilerplate around `Runtime::default().enter()`,
//! `create_root`, cold-start `offPage` auto-reveal verification, two-phase
//! `confirmToken` guardrail checks, and Unix-socket IPC round-trip contracts.

use nsh_core::element::{Runtime, create_root};
use nsh_ui_agent::{
    ActOptions, AgentRegistry, AgentSnapshotOptions, AgentStep, AgentStepResult, AllowDecision,
};
use serde_json::Value;

use crate::{provide_agent_registry, provide_layer_stack};

#[cfg(all(feature = "ipc-unix", unix))]
static TEST_SOCK_COUNTER: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);

/// Headless NSH runtime harness for fast unit and integration tests.
pub struct AgentTestHarness;

impl AgentTestHarness {
    /// Enters an isolated `nsh_core::Runtime`, provides a fresh [`AgentRegistry`]
    /// and [`crate::AgentLayerStack`] in ambient context inside a root `Owner`,
    /// invokes `f(registry)`, and disposes the `Owner` on exit.
    pub fn run<F>(f: F)
    where
        F: FnOnce(AgentRegistry),
    {
        let runtime = Runtime::default();
        let _entered = runtime.enter();
        let registry = AgentRegistry::new();
        let setup_registry = registry.clone();
        let (owner, ()) = create_root(move || {
            provide_agent_registry(setup_registry);
            let _ = provide_layer_stack();
            f(registry);
        });
        owner.dispose();
    }
}

fn build_step(target: &str, action: &str, args: &[Value]) -> AgentStep {
    let mut step = AgentStep::new(target, action);
    for arg in args {
        step = step.with_arg(arg.clone());
    }
    step
}

/// Asserts that `target` begins `offPage: true`, auto-reveals cleanly on
/// `action(args)` when executed through `registry.act`, and becomes live
/// (`offPage != Some(true)`) afterward.
pub fn assert_off_page_auto_reveal(
    registry: &AgentRegistry,
    target: &str,
    action: &str,
    args: &[Value],
) -> AgentStepResult {
    let snap_before = registry.snapshot(&AgentSnapshotOptions {
        include_off_page: Some(true),
        ..Default::default()
    });

    let step = build_step(target, action, args);
    let results = registry.act(&[step], Some(&|_| true));
    let result = results
        .into_iter()
        .next()
        .expect("act must return one result for one step");
    assert!(
        result.ok,
        "expected offPage auto-reveal for target `{target}` action `{action}` to succeed, got: {result:?}"
    );

    let resolved_ref = result.r#ref.clone();
    assert!(
        snap_before.iter().any(
            |c| (c.r#ref == resolved_ref || c.label.as_deref() == Some(target))
                && c.off_page == Some(true)
        ),
        "expected target `{target}` (ref `{resolved_ref}`) to start offPage: true before act; snapshot was: {snap_before:?}"
    );

    let snap_after = registry.snapshot(&AgentSnapshotOptions {
        include_off_page: Some(true),
        ..Default::default()
    });
    assert!(
        snap_after
            .iter()
            .any(|c| c.r#ref == resolved_ref && c.off_page != Some(true)),
        "expected target `{target}` (ref `{resolved_ref}`) to become live after auto-reveal"
    );

    result
}

/// Asserts that invoking `action(args)` on confirmation-guarded `target` first
/// stops with a non-empty `confirmToken`, and succeeds when replayed with that
/// `confirmToken`.
pub fn assert_confirm_token_guardrail(
    registry: &AgentRegistry,
    target: &str,
    action: &str,
    args: &[Value],
) -> AgentStepResult {
    let base_step = build_step(target, action, args);

    let challenge = registry.act_with_options(
        std::slice::from_ref(&base_step),
        ActOptions {
            allow_decision: Some(&|_| AllowDecision::RequireConfirmation),
            ..Default::default()
        },
    );
    let challenge_res = challenge
        .into_iter()
        .next()
        .expect("challenge act must return one result");
    assert!(
        !challenge_res.ok,
        "expected confirmation-guarded action `{action}` on `{target}` to stop on challenge"
    );
    let token = challenge_res
        .confirm_token
        .clone()
        .expect("expected confirmToken on challenge result");

    let confirmed = registry.act_with_options(
        &[base_step.with_confirm_token(token)],
        ActOptions {
            allow_decision: Some(&|_| AllowDecision::RequireConfirmation),
            ..Default::default()
        },
    );
    let confirmed_res = confirmed
        .into_iter()
        .next()
        .expect("confirmed act must return one result");
    assert!(
        confirmed_res.ok,
        "expected confirmed action `{action}` on `{target}` to succeed, got: {confirmed_res:?}"
    );

    confirmed_res
}

/// Binds a real `0o600` Unix domain socket IPC server for `registry` under
/// `/tmp`, connects with [`nsh_ui_agent::ipc::IpcClient`], verifies `snapshot`
/// returns at least `expect_min_controls` entries, and asserts dropping the
/// server unlinks the socket cleanly.
#[cfg(all(feature = "ipc-unix", unix))]
pub fn assert_ipc_socket_contract(
    registry: &AgentRegistry,
    app_name: &str,
    expect_min_controls: usize,
) {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::thread;
    use std::time::{Duration, Instant};

    use nsh_ui_agent::ipc::{IpcClient, IpcRequest};
    use serde_json::json;

    use crate::{AgentIpcOptions, start_agent_ipc};

    let sanitized: String = app_name
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                c
            } else {
                '-'
            }
        })
        .take(20)
        .collect();
    let seq = TEST_SOCK_COUNTER.fetch_add(1, Ordering::SeqCst);
    let sock_path = std::path::PathBuf::from(format!(
        "/tmp/nsh-sdk-test-{}-{sanitized}-{seq}.sock",
        std::process::id()
    ));
    let _ = std::fs::remove_file(&sock_path);

    let (server, receiver) = start_agent_ipc(
        registry.clone(),
        AgentIpcOptions {
            socket_path: Some(sock_path.clone()),
            two_phase_confirm: true,
            allow_decision: Some(Arc::new(|req| {
                if req.confirm.is_some() {
                    AllowDecision::RequireConfirmation
                } else {
                    AllowDecision::Allow
                }
            })),
            ..Default::default()
        },
    )
    .expect("start_agent_ipc must bind temporary test socket");

    assert!(sock_path.exists(), "expected bound socket at {sock_path:?}");

    let done = Arc::new(AtomicBool::new(false));
    let done_client = Arc::clone(&done);
    let client_path = sock_path.clone();

    let handle = thread::spawn(move || {
        let res = (|| -> Result<usize, String> {
            let mut client = IpcClient::connect(&client_path, Duration::from_secs(2))
                .map_err(|e| format!("IpcClient::connect failed: {e}"))?;
            let resp = client
                .send(&IpcRequest::new(
                    "harness-snapshot",
                    "snapshot",
                    json!({ "includeOffPage": true }),
                ))
                .map_err(|e| format!("snapshot send failed: {e}"))?;
            if !resp.ok {
                return Err(format!("snapshot response not ok: {:?}", resp.error));
            }
            let result = resp
                .result
                .ok_or_else(|| "snapshot response missing result".to_string())?;
            let components = result["components"]
                .as_array()
                .ok_or_else(|| format!("snapshot missing components array: {result}"))?;
            Ok(components.len())
        })();
        done_client.store(true, Ordering::Release);
        res
    });

    let deadline = Instant::now() + Duration::from_secs(3);
    while !done.load(Ordering::Acquire) {
        if Instant::now() > deadline {
            break;
        }
        let _ = receiver.pump_one(Duration::from_millis(15));
    }

    let count = handle
        .join()
        .expect("IPC test client thread panicked")
        .expect("IPC snapshot contract failed");
    assert!(
        count >= expect_min_controls,
        "expected at least {expect_min_controls} controls in IPC snapshot, got {count}"
    );

    receiver.close();
    drop(receiver);
    drop(server);
    assert!(
        !sock_path.exists(),
        "expected IPC server drop to unlink socket {sock_path:?}"
    );
}
