//! Reusable test harness and assertion helpers for NSH apps using `nsh-ui-sdk`.
//!
//! Eliminates per-app boilerplate around `Runtime::default().enter()`,
//! `create_root`, cold-start `offPage` auto-reveal verification, two-phase
//! `confirmToken` guardrail checks, and Unix-socket IPC round-trip contracts.

// This module is a public test-harness and assertion library whose helpers intentionally
// panic with diagnostic messages when test contracts fail.
#![allow(clippy::expect_used, clippy::unwrap_used)]

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::{Arc, Mutex};

use nsh_core::element::{AnyElement, IntoElement, Root, Runtime, create_root};
use nsh_core::geometry::{px, size};
use nsh_core::{ApproxTextEngine, Core};
use nsh_ui_agent::{
    ActOptions, AgentComponent, AgentRegistry, AgentSnapshotOptions, AgentStep, AgentStepResult,
    AllowDecision, ChangeSource, ObserveOptions, ObservedChange,
};
use serde_json::Value;

use crate::{provide_agent_registry, provide_layer_stack};

#[cfg(all(feature = "ipc-unix", unix))]
static TEST_SOCK_COUNTER: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);

type CoreMountBuilder = Box<dyn FnOnce() -> AnyElement>;
type CoreDispatchFn = Box<dyn FnMut(&AgentRegistry)>;

struct PendingCoreMount {
    registry: AgentRegistry,
    build: CoreMountBuilder,
}

thread_local! {
    static PENDING_CORE_MOUNT: RefCell<Option<PendingCoreMount>> = const { RefCell::new(None) };
    static CORE_EVENT_DISPATCH: RefCell<Option<CoreDispatchFn>> = const { RefCell::new(None) };
}

mod core_harness {
    use nsh_core::prelude::*;

    use super::{CORE_EVENT_DISPATCH, PENDING_CORE_MOUNT};
    use crate::{provide_agent_registry, provide_layer_stack};

    #[component]
    pub fn CoreHarnessRoot() -> impl IntoElement {
        let pending = PENDING_CORE_MOUNT
            .with(|slot| slot.borrow_mut().take())
            .expect("AgentCoreHarness pending mount missing");
        let reg = pending.registry.clone();
        provide_agent_registry(pending.registry);
        let _ = provide_layer_stack();
        on_host_event("__nsh_agent_core_exec", move |_| {
            if let Some(mut cb) = CORE_EVENT_DISPATCH.with(|slot| slot.borrow_mut().take()) {
                cb(&reg);
            }
        });
        (pending.build)()
    }
}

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

    /// Two-phase reactive harness: runs `setup(registry)` inside `create_root`
    /// (establishing signals, `effect`s, and component registrations), then runs
    /// `check(registry, state)` *after* `create_root` returns so reactive
    /// `effect`s flush synchronously on `signal.set(...)`.
    pub fn with_setup<T, S, C>(setup: S, check: C)
    where
        S: FnOnce(AgentRegistry) -> T,
        C: FnOnce(AgentRegistry, T),
    {
        let runtime = Runtime::default();
        let _entered = runtime.enter();
        let registry = AgentRegistry::new();
        let setup_registry = registry.clone();
        let (owner, state) = create_root(move || {
            provide_agent_registry(setup_registry.clone());
            let _ = provide_layer_stack();
            setup(setup_registry)
        });
        check(registry, state);
        owner.dispose();
    }
}

/// Real `nsh_core::Core` view-mounting harness (`ApproxTextEngine`, `800x600`)
/// providing ambient [`AgentRegistry`] and [`crate::AgentLayerStack`] across
/// real element mounting, layout commits, focus scopes, and `watch_order`.
pub struct AgentCoreHarness {
    core: Core<ApproxTextEngine>,
    registry: AgentRegistry,
}

impl AgentCoreHarness {
    /// Mounts a component builder returning `(element, state)` inside a real
    /// `Core<ApproxTextEngine>` instance and commits the initial view tree.
    pub fn mount_with<T: 'static, F, E>(build: F) -> (Self, T)
    where
        F: FnOnce() -> (E, T) + 'static,
        E: IntoElement + 'static,
    {
        Self::mount_with_tokens(None, build)
    }

    /// Mounts a component builder inside `Core<ApproxTextEngine>` with optional
    /// initial [`nsh_core::element::Tokens`] applied to the root before the
    /// first layout/render pass.
    pub fn mount_with_tokens<T: 'static, F, E>(
        tokens: Option<nsh_core::element::Tokens>,
        build: F,
    ) -> (Self, T)
    where
        F: FnOnce() -> (E, T) + 'static,
        E: IntoElement + 'static,
    {
        let registry = AgentRegistry::new();
        let state_slot: Rc<RefCell<Option<T>>> = Rc::new(RefCell::new(None));
        let state_capture = Rc::clone(&state_slot);
        let builder: CoreMountBuilder = Box::new(move || {
            let (el, state) = build();
            *state_capture.borrow_mut() = Some(state);
            el.into_element()
        });

        PENDING_CORE_MOUNT.with(|slot| {
            *slot.borrow_mut() = Some(PendingCoreMount {
                registry: registry.clone(),
                build: builder,
            });
        });

        let mut core = Core::new(ApproxTextEngine, size(px(800.0), px(600.0)));
        let mut root = Root::new::<core_harness::CoreHarnessRoot>(|| ());
        if let Some(tokens) = tokens {
            core.set_tokens(tokens.clone());
            root = root.tokens(tokens);
        }
        core.mount_root(&root);
        core.commit();

        let state = state_slot
            .borrow_mut()
            .take()
            .expect("AgentCoreHarness builder must populate state during mount_root");
        (Self { core, registry }, state)
    }

    /// Mounts a component builder inside `Core<ApproxTextEngine>` and commits
    /// the initial view tree.
    pub fn mount<F, E>(build: F) -> Self
    where
        F: FnOnce() -> E + 'static,
        E: IntoElement + 'static,
    {
        let (harness, ()) = Self::mount_with(move || (build(), ()));
        harness
    }

    /// Returns a reference to the ambient [`AgentRegistry`].
    pub fn registry(&self) -> &AgentRegistry {
        &self.registry
    }

    /// Commits pending reactive changes and returns whether a mount batch was emitted.
    pub fn commit(&mut self) -> bool {
        self.core.commit().is_some()
    }

    /// Runs pending component async tasks (such as `ElementRef::measure()` resolutions)
    /// and commits resulting layout/reactive updates.
    pub fn flush_tasks(&mut self) {
        self.core.run_component_tasks();
        self.core.commit();
        self.core.run_component_tasks();
        self.core.commit();
    }

    /// Returns a reference to the underlying `Core<ApproxTextEngine>`.
    pub fn core(&self) -> &Core<ApproxTextEngine> {
        &self.core
    }

    /// Returns a mutable reference to the underlying `Core<ApproxTextEngine>`,
    /// allowing tests to dispatch native layout, touch/responder, and keyboard events.
    pub fn core_mut(&mut self) -> &mut Core<ApproxTextEngine> {
        &mut self.core
    }

    /// Executes `f(&registry)` inside `Core`'s reactive owner via host event
    /// and flushes `commit()`.
    pub fn with_agent<R: 'static>(&mut self, f: impl FnOnce(&AgentRegistry) -> R + 'static) -> R {
        let out: Rc<RefCell<Option<R>>> = Rc::new(RefCell::new(None));
        let out_capture = Rc::clone(&out);
        let mut opt_f = Some(f);
        CORE_EVENT_DISPATCH.with(|slot| {
            *slot.borrow_mut() = Some(Box::new(move |reg| {
                if let Some(cb) = opt_f.take() {
                    *out_capture.borrow_mut() = Some(cb(reg));
                }
            }));
        });
        self.core.host_event("__nsh_agent_core_exec", &Value::Null);
        self.core.commit();
        out.borrow_mut()
            .take()
            .expect("AgentCoreHarness dispatch did not execute")
    }

    /// Takes a snapshot inside `Core`'s reactive context.
    pub fn snapshot(&mut self, opts: AgentSnapshotOptions) -> Vec<AgentComponent> {
        self.with_agent(move |reg| reg.snapshot(&opts))
    }

    /// Executes agent steps inside `Core`'s reactive context (allow-all policy)
    /// and commits any resulting view updates.
    pub fn act(&mut self, steps: &[AgentStep]) -> Vec<AgentStepResult> {
        let steps_owned = steps.to_vec();
        self.with_agent(move |reg| reg.act(&steps_owned, Some(&|_| true)))
    }
}

/// Asserts that mutating a headless parts control via a simulated UI action
/// (`ChangeSource::Pointer`) and via an Agent `act` step (`ChangeSource::Agent`)
/// produce matching `state_key` snapshot values and emit attributed [`ObservedChange`]
/// events on `target_id`.
pub fn assert_parts_parity(
    registry: &AgentRegistry,
    target_id: &str,
    state_key: &str,
    ui_action: impl FnOnce(),
    expected_after_ui: Value,
    agent_step: AgentStep,
    expected_after_agent: Value,
) {
    let events: Arc<Mutex<Vec<ObservedChange>>> = Arc::new(Mutex::new(Vec::new()));
    let events_sink = Arc::clone(&events);
    let _guard = registry.observe(
        move |change| {
            events_sink
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .push(change.clone());
        },
        ObserveOptions::default(),
    );

    let matches_target = |comp: &AgentComponent| -> bool {
        comp.r#ref == target_id
            || comp.label.as_deref() == Some(target_id)
            || comp.state.get("id").and_then(Value::as_str) == Some(target_id)
    };
    let change_matches = |ev: &ObservedChange| -> bool {
        ev.id == target_id || ev.r#ref == target_id || ev.label.as_deref() == Some(target_id)
    };

    ui_action();

    let resolved_ui_ref = {
        let recorded = events.lock().unwrap_or_else(|e| e.into_inner());
        let ev = recorded
            .iter()
            .find(|ev| {
                change_matches(ev)
                    && ev.source == ChangeSource::Pointer
                    && ev.value == expected_after_ui
            })
            .unwrap_or_else(|| {
                panic!(
                    "expected ObservedChange from ChangeSource::Pointer with value {expected_after_ui} for `{target_id}`, got: {recorded:?}"
                )
            });
        ev.r#ref.clone()
    };

    let snap_ui = registry.snapshot(&AgentSnapshotOptions {
        include_off_page: Some(true),
        ..Default::default()
    });
    let comp_ui = snap_ui
        .iter()
        .find(|c| c.r#ref == resolved_ui_ref || matches_target(c))
        .unwrap_or_else(|| {
            panic!("assert_parts_parity: control `{target_id}` ({resolved_ui_ref}) missing after UI action")
        });
    assert_eq!(
        comp_ui.state.get(state_key),
        Some(&expected_after_ui),
        "assert_parts_parity: `{target_id}` state[{state_key}] mismatch after UI action"
    );

    events.lock().unwrap_or_else(|e| e.into_inner()).clear();
    let results = registry.act(&[agent_step], Some(&|_| true));
    let res = results
        .into_iter()
        .next()
        .expect("act must return one result");
    assert!(
        res.ok,
        "assert_parts_parity: agent step on `{target_id}` failed: {res:?}"
    );
    let resolved_agent_ref = res.r#ref.clone();

    let snap_agent = registry.snapshot(&AgentSnapshotOptions {
        include_off_page: Some(true),
        ..Default::default()
    });
    let comp_agent = snap_agent
        .iter()
        .find(|c| c.r#ref == resolved_agent_ref || matches_target(c))
        .unwrap_or_else(|| {
            panic!("assert_parts_parity: control `{target_id}` ({resolved_agent_ref}) missing after Agent act")
        });
    assert_eq!(
        comp_agent.state.get(state_key),
        Some(&expected_after_agent),
        "assert_parts_parity: `{target_id}` state[{state_key}] mismatch after Agent act"
    );
    {
        let recorded = events.lock().unwrap_or_else(|e| e.into_inner());
        assert!(
            recorded
                .iter()
                .any(|ev| (change_matches(ev) || ev.r#ref == resolved_agent_ref)
                    && ev.source == ChangeSource::Agent
                    && ev.value == expected_after_agent),
            "expected ObservedChange from ChangeSource::Agent with value {expected_after_agent} for `{target_id}`, got: {recorded:?}"
        );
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

    let policy = |req: &nsh_ui_agent::AgentActionRequest| {
        if req.confirm.is_some() {
            AllowDecision::RequireConfirmation
        } else {
            AllowDecision::Allow
        }
    };

    let challenge = registry.act_with_options(
        std::slice::from_ref(&base_step),
        ActOptions {
            allow_decision: Some(&policy),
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
            allow_decision: Some(&policy),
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
            exposure: crate::ipc::IpcExposurePolicy::Always,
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
