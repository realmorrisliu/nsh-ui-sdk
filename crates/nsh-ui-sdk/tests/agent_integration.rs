use std::cell::RefCell;
use std::collections::BTreeMap;
use std::rc::Rc;
use std::sync::{Arc, Mutex};

use nsh_core::element::{Runtime, create_root};
use nsh_core::prelude::signal;
use nsh_ui_sdk::{
    ActOptions, ActionOutcome, AgentChangeSource, AgentErrorCode, AgentItem, AgentRegistry,
    AgentScope, AgentSnapshotOptions, AgentStep, ComponentDescriptor, MappedSignalControl,
    ObserveOptions, ObservedChange, REDACTED, SignalControl, current_agent_scope,
    provide_agent_registry, provide_agent_scope, register_control, register_mapped_signal_control,
    register_signal_control, use_agent_registry, with_agent_scope,
};
use serde_json::{Value, json};

fn with_runtime<R>(f: impl FnOnce() -> R) -> R {
    let runtime = Runtime::default();
    let _entered = runtime.enter();
    let (owner, out) = create_root(f);
    owner.dispose();
    out
}

#[test]
fn ambient_registry_and_nested_agent_scope_inheritance() {
    with_runtime(|| {
        let registry = AgentRegistry::new();
        provide_agent_registry(registry.clone());
        assert!(use_agent_registry().is_some());

        provide_agent_scope(AgentScope::section("Workspace").confirm("Confirm workspace write"));

        // Sibling scope A: joins section, inherits confirm, adds secret.
        let (handle_a, scope_a) =
            with_agent_scope(AgentScope::section("Settings").secret(true), || {
                with_agent_scope(AgentScope::section("API Keys"), || {
                    let s = current_agent_scope();
                    let secret_val = signal("sk-live-123".to_string());
                    let handle = register_signal_control(
                        SignalControl::new("input", "value", secret_val).label("API Key"),
                    )
                    .expect("registry is provided");
                    (handle, s)
                })
            });

        assert_eq!(
            scope_a.section.as_deref(),
            Some("Workspace > Settings > API Keys")
        );
        assert_eq!(scope_a.secret, Some(true));
        assert_eq!(scope_a.confirm.as_deref(), Some("Confirm workspace write"));

        // Sibling scope B must NOT see Settings / API Keys / secret from sibling A.
        let (handle_b, scope_b) = with_agent_scope(AgentScope::section("Billing"), || {
            let s = current_agent_scope();
            let auto_pay = signal(true);
            let handle = register_signal_control(
                SignalControl::new("switch", "checked", auto_pay).label("Auto Pay"),
            )
            .expect("registry is provided");
            (handle, s)
        });

        assert_eq!(scope_b.section.as_deref(), Some("Workspace > Billing"));
        assert_eq!(scope_b.secret, None);
        assert_eq!(scope_b.confirm.as_deref(), Some("Confirm workspace write"));

        // Hidden scope hides descendants from snapshot and act.
        with_agent_scope(AgentScope::section("Internal").hidden(true), || {
            let debug_flag = signal(false);
            register_signal_control(
                SignalControl::new("switch", "checked", debug_flag).label("Debug Flag"),
            );
        });

        let snap = registry.snapshot(&AgentSnapshotOptions::default());
        assert_eq!(snap.len(), 2, "hidden control must be omitted");

        let api_key = snap.iter().find(|c| c.r#ref == handle_a.ref_id()).unwrap();
        assert_eq!(
            api_key.section.as_deref(),
            Some("Workspace > Settings > API Keys")
        );
        assert_eq!(api_key.confirm.as_deref(), Some("Confirm workspace write"));
        assert_eq!(api_key.state.get("value"), Some(&json!(REDACTED)));

        let billing = snap.iter().find(|c| c.r#ref == handle_b.ref_id()).unwrap();
        assert_eq!(billing.section.as_deref(), Some("Workspace > Billing"));
        assert_eq!(billing.state.get("checked"), Some(&json!(true)));
    });
}

#[test]
fn owner_cleanup_unregisters_control_automatically() {
    let runtime = Runtime::default();
    let _entered = runtime.enter();

    let registry = AgentRegistry::new();
    let (root_owner, child_owner) = create_root(|| {
        provide_agent_registry(registry.clone());
        let (child_owner, handle) = create_root(|| {
            with_agent_scope(AgentScope::section("Modal"), || {
                let mut state = BTreeMap::new();
                state.insert("open".to_string(), json!(true));
                register_control(
                    ComponentDescriptor::new("dialog")
                        .label("Confirm Delete")
                        .state(state)
                        .action("close", |_| ()),
                )
                .expect("ambient registry present")
            })
        });

        let snap = registry.snapshot(&AgentSnapshotOptions::default());
        assert_eq!(snap.len(), 1);
        assert_eq!(snap[0].r#ref, handle.ref_id());
        assert_eq!(snap[0].section.as_deref(), Some("Modal"));

        child_owner
    });

    // Disposing the child owner cascades into `with_agent_scope`'s child owner
    // and drops the RegistrationGuard automatically.
    child_owner.dispose();
    assert!(
        registry
            .snapshot(&AgentSnapshotOptions::default())
            .is_empty(),
        "control must unregister automatically on Owner::dispose()"
    );

    root_owner.dispose();
}

#[test]
fn owner_cleanup_offpage_retention_and_auto_reveal_expansion() {
    let runtime = Runtime::default();
    let _entered = runtime.enter();

    let registry = AgentRegistry::new();

    // Shared test harness state representing a conditionally mounted tab panel.
    let active_tab_cell: Rc<RefCell<Option<nsh_core::prelude::Signal<String>>>> =
        Rc::new(RefCell::new(None));
    let mfa_enabled = Arc::new(Mutex::new(false));
    let panel_owner: Rc<RefCell<Option<nsh_core::prelude::Owner>>> = Rc::new(RefCell::new(None));

    let mount_security_panel = {
        let mfa_enabled = Arc::clone(&mfa_enabled);
        let registry = registry.clone();
        move || {
            let mfa_read = Arc::clone(&mfa_enabled);
            let mfa_write = Arc::clone(&mfa_enabled);
            let reg = registry.clone();
            let (owner, handle) = create_root(move || {
                provide_agent_registry(reg);
                with_agent_scope(
                    AgentScope::section("Security").reveal_by("Main Tabs", "security"),
                    move || {
                        register_control(
                            ComponentDescriptor::new("switch")
                                .label("Two-Factor Auth")
                                .state_fn(move || {
                                    let mut map = BTreeMap::new();
                                    map.insert(
                                        "checked".to_string(),
                                        json!(*mfa_read.lock().unwrap()),
                                    );
                                    map
                                })
                                .action("setChecked", move |args| {
                                    if let Some(Value::Bool(v)) = args.first() {
                                        *mfa_write.lock().unwrap() = *v;
                                        true
                                    } else {
                                        false
                                    }
                                }),
                        )
                        .expect("ambient registry present")
                    },
                )
            });
            (owner, handle)
        }
    };

    let (tabs_owner, original_mfa_ref) = create_root(|| {
        provide_agent_registry(registry.clone());
        let active_tab = signal("security".to_string());
        *active_tab_cell.borrow_mut() = Some(active_tab);

        register_signal_control(
            SignalControl::new("tabs", "value", active_tab)
                .label("Main Tabs")
                .reveals(true)
                .closed(true)
                .items(vec![
                    AgentItem::new("general", "General"),
                    AgentItem::new("security", "Security"),
                ]),
        )
        .expect("ambient registry present");

        let (owner, handle) = mount_security_panel();
        *panel_owner.borrow_mut() = Some(owner);
        handle.ref_id().to_string()
    });

    // Switch tab away to "general" and dispose the Security panel's Owner.
    active_tab_cell.borrow().unwrap().set("general".to_string());
    if let Some(owner) = panel_owner.borrow_mut().take() {
        owner.dispose();
    }

    // Because "Main Tabs" revealer is still live, the unmounted control transitions to `offPage: true`.
    let snap = registry.snapshot(&AgentSnapshotOptions::default());
    let off_page_mfa = snap
        .iter()
        .find(|c| c.r#ref == original_mfa_ref)
        .expect("offPage control should be retained");
    assert_eq!(off_page_mfa.off_page, Some(true));
    assert_eq!(off_page_mfa.section.as_deref(), Some("Security"));
    assert_eq!(off_page_mfa.state.get("checked"), Some(&json!(false)));

    // Act on the offPage control using the "toggle" synonym.
    // The settle hook simulates the reactive UI remounting the Security panel when `active_tab == "security"`.
    let settle = || {
        let current_tab = active_tab_cell.borrow().unwrap().get_untracked();
        if current_tab == "security" && panel_owner.borrow().is_none() {
            let (owner, _handle) = mount_security_panel();
            *panel_owner.borrow_mut() = Some(owner);
        }
    };

    let results = registry.act_with_options(
        &[AgentStep::new(original_mfa_ref.clone(), "toggle")],
        ActOptions {
            allow: None,
            settle: Some(&settle),
            ..Default::default()
        },
    );

    assert_eq!(results.len(), 1);
    assert!(
        results[0].ok,
        "expected auto-reveal act to succeed: {:?}",
        results[0]
    );
    assert_eq!(results[0].r#ref, original_mfa_ref);
    assert_eq!(
        active_tab_cell.borrow().unwrap().get_untracked(),
        "security"
    );
    assert!(*mfa_enabled.lock().unwrap());

    // Verify reclaimed ref is now live (`off_page: None`) with updated state.
    let after = registry.snapshot(&AgentSnapshotOptions::default());
    let live_mfa = after
        .iter()
        .find(|c| c.r#ref == original_mfa_ref)
        .expect("reclaimed control should be live");
    assert_eq!(live_mfa.off_page, None);
    assert_eq!(live_mfa.state.get("checked"), Some(&json!(true)));

    // Switch away again to make it offPage, then dispose the tabs revealer itself -> cascade purge!
    if let Some(owner) = panel_owner.borrow_mut().take() {
        owner.dispose();
    }
    assert!(
        registry
            .snapshot(&AgentSnapshotOptions::default())
            .iter()
            .any(|c| c.r#ref == original_mfa_ref && c.off_page == Some(true))
    );

    tabs_owner.dispose();
    assert!(
        registry
            .snapshot(&AgentSnapshotOptions::default())
            .is_empty(),
        "disposing the revealer must cascade-purge dependent offPage entries"
    );
}

fn with_runtime_setup<T>(setup: impl FnOnce() -> T, check: impl FnOnce(T)) {
    let runtime = Runtime::default();
    let _entered = runtime.enter();
    let (owner, made) = create_root(setup);
    check(made);
    owner.dispose();
}

#[test]
fn register_signal_control_snapshot_act_synonyms_guardrails_and_observe() {
    let events: Arc<Mutex<Vec<ObservedChange>>> = Arc::new(Mutex::new(Vec::new()));
    let events_sink = Arc::clone(&events);

    with_runtime_setup(
        move || {
            let registry = AgentRegistry::new();
            provide_agent_registry(registry.clone());

            let observe_guard = registry.observe(
                move |change| {
                    events_sink.lock().unwrap().push(change.clone());
                },
                ObserveOptions::default(),
            );

            let dark_mode = signal(false);
            let switch_handle = register_signal_control(
                SignalControl::new("switch", "checked", dark_mode).label("Dark Mode"),
            )
            .unwrap();

            let query = signal(String::new());
            let query_clear = query;
            let search_handle = register_signal_control(
                SignalControl::new("search-field", "query", query)
                    .label("Search")
                    .action("clear", move |_| {
                        query_clear.try_set(String::new());
                    }),
            )
            .unwrap();

            let tab = signal("overview".to_string());
            let tab_handle = register_signal_control(
                SignalControl::new("tabs", "value", tab)
                    .label("Page Tabs")
                    .closed(true)
                    .items(vec![
                        AgentItem::new("overview", "Overview"),
                        AgentItem::new("members", "Members"),
                        AgentItem::with_disabled("locked", "Locked", true),
                    ])
                    .on_before_set(|next| next != "members"),
            )
            .unwrap();

            // Confirm-gated secret control.
            let token = signal("initial".to_string());
            let token_handle = with_agent_scope(
                AgentScope::section("Secrets")
                    .secret(true)
                    .confirm("Rotate API token?"),
                || {
                    register_signal_control(
                        SignalControl::new("input", "value", token).label("API Token"),
                    )
                    .unwrap()
                },
            );

            (
                registry,
                observe_guard,
                dark_mode,
                switch_handle,
                query,
                search_handle,
                tab,
                tab_handle,
                token,
                token_handle,
            )
        },
        |(
            registry,
            _observe_guard,
            dark_mode,
            switch_handle,
            query,
            search_handle,
            tab,
            tab_handle,
            token,
            token_handle,
        )| {
            // 1. Toggle switch via synonym -> sets signal + emits Agent ObservedChange.
            let res = registry.act(&[AgentStep::new("Dark Mode", "toggle")], None);
            assert!(res[0].ok);
            assert!(dark_mode.get_untracked());

            // 2. Programmatic UI signal mutation emits Programmatic ObservedChange.
            query.set("rust".to_string());
            assert_eq!(
                registry
                    .snapshot(&AgentSnapshotOptions::default())
                    .iter()
                    .find(|c| c.r#ref == search_handle.ref_id())
                    .unwrap()
                    .state
                    .get("query"),
                Some(&json!("rust"))
            );

            // 3. Clear search via custom action.
            let res = registry.act(&[AgentStep::new(search_handle.ref_id(), "clear")], None);
            assert!(res[0].ok);
            assert_eq!(query.get_untracked(), "");

            // 4. Fail-fast default stops on step 0 (`InvalidOption`), while `continue_on_error: true` runs step 1 (`Canceled`).
            let fail_fast = registry.act_batch(
                &[
                    AgentStep::new(tab_handle.ref_id(), "select").with_arg("locked"),
                    AgentStep::new(tab_handle.ref_id(), "select").with_arg("members"),
                ],
                nsh_ui_sdk::ActOptions::default(),
            );
            assert!(!fail_fast.ok);
            assert_eq!(fail_fast.stopped_at, Some(0));
            assert_eq!(fail_fast.results.len(), 1);
            assert_eq!(
                fail_fast.results[0].error,
                Some(AgentErrorCode::InvalidOption("locked".to_string()))
            );

            let res = registry
                .act_batch(
                    &[
                        AgentStep::new(tab_handle.ref_id(), "select").with_arg("locked"),
                        AgentStep::new(tab_handle.ref_id(), "select").with_arg("members"),
                    ],
                    nsh_ui_sdk::ActOptions {
                        continue_on_error: true,
                        ..Default::default()
                    },
                )
                .results;
            assert!(!res[0].ok);
            assert_eq!(
                res[0].error,
                Some(AgentErrorCode::InvalidOption("locked".to_string()))
            );
            assert!(!res[1].ok);
            assert_eq!(res[1].error, Some(AgentErrorCode::Canceled));
            assert_eq!(tab.get_untracked(), "overview");

            // 5. Fail-closed confirm without allow, then approved with allow + redacted observe.
            let denied = registry.act(
                &[AgentStep::new(token_handle.ref_id(), "setValue").with_arg("rotated-secret")],
                None,
            );
            assert!(!denied[0].ok);
            assert_eq!(denied[0].error, Some(AgentErrorCode::ConfirmationDenied));
            assert_eq!(token.get_untracked(), "initial");

            let approved = registry.act(
                &[AgentStep::new(token_handle.ref_id(), "setValue").with_arg("rotated-secret")],
                Some(&|req| req.confirm.as_deref() == Some("Rotate API token?")),
            );
            assert!(approved[0].ok);
            assert_eq!(token.get_untracked(), "rotated-secret");

            // Inspect observed events.
            let recorded = events.lock().unwrap();
            assert_eq!(recorded.len(), 4);

            assert_eq!(recorded[0].r#ref, switch_handle.ref_id());
            assert_eq!(recorded[0].key, "checked");
            assert_eq!(recorded[0].previous, json!(false));
            assert_eq!(recorded[0].value, json!(true));
            assert_eq!(recorded[0].source, AgentChangeSource::Agent);

            assert_eq!(recorded[1].r#ref, search_handle.ref_id());
            assert_eq!(recorded[1].key, "query");
            assert_eq!(recorded[1].value, json!("rust"));
            assert_eq!(recorded[1].source, AgentChangeSource::Programmatic);

            assert_eq!(recorded[2].r#ref, search_handle.ref_id());
            assert_eq!(recorded[2].key, "query");
            assert_eq!(recorded[2].value, json!(""));
            assert_eq!(recorded[2].source, AgentChangeSource::Agent);

            assert_eq!(recorded[3].r#ref, token_handle.ref_id());
            assert_eq!(recorded[3].previous, json!(REDACTED));
            assert_eq!(recorded[3].value, json!(REDACTED));
            assert_eq!(recorded[3].source, AgentChangeSource::Agent);
        },
    );
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum DemoWorkspaceTab {
    Inbox,
    Universe,
    Settings,
}

impl DemoWorkspaceTab {
    fn as_str(self) -> &'static str {
        match self {
            Self::Inbox => "inbox",
            Self::Universe => "universe",
            Self::Settings => "settings",
        }
    }

    fn parse(raw: &str) -> Result<Self, String> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "inbox" => Ok(Self::Inbox),
            "universe" => Ok(Self::Universe),
            "settings" => Ok(Self::Settings),
            other => Err(format!("unknown tab: {other}")),
        }
    }
}

#[test]
fn mapped_signal_control_wraps_non_serde_enum_with_custom_on_set_and_observe() {
    use std::sync::atomic::{AtomicUsize, Ordering};

    let events: Arc<Mutex<Vec<ObservedChange>>> = Arc::new(Mutex::new(Vec::new()));
    let events_sink = Arc::clone(&events);
    let side_effects = Arc::new(AtomicUsize::new(0));
    let side_effects_inc = Arc::clone(&side_effects);

    with_runtime_setup(
        move || {
            let registry = AgentRegistry::new();
            provide_agent_registry(registry.clone());

            let observe_guard = registry.observe(
                move |change| {
                    events_sink.lock().unwrap().push(change.clone());
                },
                ObserveOptions::default(),
            );

            // 1. Non-serde domain enum with custom `on_set` side effects.
            let active_tab = signal(DemoWorkspaceTab::Inbox);
            let tab_for_set = active_tab;
            let tab_handle = with_agent_scope(AgentScope::section("Workspace"), move || {
                register_mapped_signal_control(
                    MappedSignalControl::new(
                        "tabs",
                        "value",
                        active_tab,
                        |tab| Value::String(tab.as_str().to_string()),
                        |val| {
                            let s = val.as_str().ok_or_else(|| "expected string".to_string())?;
                            DemoWorkspaceTab::parse(s)
                        },
                    )
                    .id("demo.workspace.tabs")
                    .label("Workspace Tabs")
                    .closed(true)
                    .reveals(true)
                    .items(vec![
                        AgentItem::new("inbox", "Inbox"),
                        AgentItem::new("universe", "Universe"),
                        AgentItem::new("settings", "Settings"),
                    ])
                    .on_set(move |next| {
                        side_effects_inc.fetch_add(1, Ordering::SeqCst);
                        tab_for_set.set(next);
                        ActionOutcome::Ok
                    }),
                )
                .expect("ambient registry present")
            });

            // 2. Non-serde domain enum WITHOUT `on_set` (writes signal directly).
            let secondary_tab = signal(DemoWorkspaceTab::Inbox);
            let direct_handle = register_mapped_signal_control(
                MappedSignalControl::new(
                    "tabs",
                    "value",
                    secondary_tab,
                    |tab| Value::String(tab.as_str().to_string()),
                    |val| {
                        let s = val.as_str().ok_or_else(|| "expected string".to_string())?;
                        DemoWorkspaceTab::parse(s)
                    },
                )
                .label("Secondary Tabs")
                .on_before_set(|next| *next != DemoWorkspaceTab::Settings),
            )
            .expect("ambient registry present");

            // 3. Inverted `Signal<bool>` (collapsed -> exposed as `open`) with custom `on_set` returning Canceled.
            let collapsed = signal(false);
            let collapsed_for_set = collapsed;
            let sidebar_handle = register_mapped_signal_control(
                MappedSignalControl::new(
                    "disclosure",
                    "open",
                    collapsed,
                    |is_collapsed| Value::Bool(!is_collapsed),
                    |val| {
                        val.as_bool()
                            .map(|open| !open)
                            .ok_or_else(|| "expected boolean".to_string())
                    },
                )
                .label("Sidebar")
                .on_set(move |next_collapsed| {
                    collapsed_for_set.set(next_collapsed);
                    ActionOutcome::Ok
                }),
            )
            .expect("ambient registry present");

            // 4. Existing `SignalControl<T>` with additive `.on_set(...)`.
            let counter = signal(0i64);
            let counter_for_set = counter;
            let counter_handle = register_signal_control(
                SignalControl::new("number-input", "value", counter)
                    .label("Counter")
                    .on_set(move |next| {
                        if next < 0 {
                            return ActionOutcome::Canceled;
                        }
                        counter_for_set.set(next * 10);
                        ActionOutcome::Ok
                    }),
            )
            .expect("ambient registry present");

            (
                registry,
                observe_guard,
                active_tab,
                tab_handle,
                secondary_tab,
                direct_handle,
                collapsed,
                sidebar_handle,
                counter,
                counter_handle,
            )
        },
        |(
            registry,
            _observe_guard,
            active_tab,
            tab_handle,
            secondary_tab,
            direct_handle,
            collapsed,
            sidebar_handle,
            counter,
            counter_handle,
        )| {
            // Snapshot reflects mapped JSON values.
            let snap = registry.snapshot(&AgentSnapshotOptions::default());
            let tabs_snap = snap
                .iter()
                .find(|c| c.r#ref == tab_handle.ref_id())
                .unwrap();
            assert_eq!(tabs_snap.state.get("value"), Some(&json!("inbox")));
            assert_eq!(tabs_snap.reveals, Some(true));

            // Act via `id` fallback + `select` synonym -> triggers `on_set` side effect & Agent observe.
            let res = registry.act(
                &[AgentStep::new("demo.workspace.tabs", "select").with_arg("universe")],
                None,
            );
            assert!(res[0].ok);
            assert_eq!(active_tab.get_untracked(), DemoWorkspaceTab::Universe);
            assert_eq!(side_effects.load(Ordering::SeqCst), 1);

            // Programmatic signal update emits Programmatic observe.
            active_tab.set(DemoWorkspaceTab::Settings);

            // Direct mapped control without `on_set`: valid succeeds, `on_before_set` cancels Settings.
            let direct_res = registry.act(
                &[
                    AgentStep::new(direct_handle.ref_id(), "setValue").with_arg("universe"),
                    AgentStep::new(direct_handle.ref_id(), "setValue").with_arg("settings"),
                ],
                None,
            );
            assert!(direct_res[0].ok);
            assert_eq!(secondary_tab.get_untracked(), DemoWorkspaceTab::Universe);
            assert!(!direct_res[1].ok);
            assert_eq!(direct_res[1].error, Some(AgentErrorCode::Canceled));

            // Inverted bool disclosure using `close` synonym (`open: true -> false`, `collapsed: false -> true`).
            let close_res = registry.act(&[AgentStep::new(sidebar_handle.ref_id(), "close")], None);
            assert!(close_res[0].ok);
            assert!(collapsed.get_untracked());

            // SignalControl with `.on_set`: negative cancels without event (fail-fast stops batch), continue_on_error runs positive transform (5 -> 50).
            let cnt_ff = registry.act_batch(
                &[
                    AgentStep::new(counter_handle.ref_id(), "setValue").with_arg(-1),
                    AgentStep::new(counter_handle.ref_id(), "setValue").with_arg(5),
                ],
                nsh_ui_sdk::ActOptions::default(),
            );
            assert_eq!(cnt_ff.stopped_at, Some(0));
            assert_eq!(cnt_ff.results.len(), 1);
            assert_eq!(cnt_ff.results[0].error, Some(AgentErrorCode::Canceled));

            let cnt_res = registry
                .act_batch(
                    &[
                        AgentStep::new(counter_handle.ref_id(), "setValue").with_arg(-1),
                        AgentStep::new(counter_handle.ref_id(), "setValue").with_arg(5),
                    ],
                    nsh_ui_sdk::ActOptions {
                        continue_on_error: true,
                        ..Default::default()
                    },
                )
                .results;
            assert!(!cnt_res[0].ok);
            assert_eq!(cnt_res[0].error, Some(AgentErrorCode::Canceled));
            assert!(cnt_res[1].ok);
            assert_eq!(counter.get_untracked(), 50);

            // Verify exact deduplicated observe stream (5 real transitions, zero duplicates, zero canceled).
            let recorded = events.lock().unwrap();
            assert_eq!(recorded.len(), 5, "observed events: {recorded:?}");

            assert_eq!(recorded[0].r#ref, tab_handle.ref_id());
            assert_eq!(recorded[0].previous, json!("inbox"));
            assert_eq!(recorded[0].value, json!("universe"));
            assert_eq!(recorded[0].source, AgentChangeSource::Agent);

            assert_eq!(recorded[1].r#ref, tab_handle.ref_id());
            assert_eq!(recorded[1].previous, json!("universe"));
            assert_eq!(recorded[1].value, json!("settings"));
            assert_eq!(recorded[1].source, AgentChangeSource::Programmatic);

            assert_eq!(recorded[2].r#ref, direct_handle.ref_id());
            assert_eq!(recorded[2].value, json!("universe"));
            assert_eq!(recorded[2].source, AgentChangeSource::Agent);

            assert_eq!(recorded[3].r#ref, sidebar_handle.ref_id());
            assert_eq!(recorded[3].key, "open");
            assert_eq!(recorded[3].previous, json!(true));
            assert_eq!(recorded[3].value, json!(false));
            assert_eq!(recorded[3].source, AgentChangeSource::Agent);

            assert_eq!(recorded[4].r#ref, counter_handle.ref_id());
            assert_eq!(recorded[4].previous, json!(0));
            assert_eq!(recorded[4].value, json!(50));
            assert_eq!(recorded[4].source, AgentChangeSource::Agent);
        },
    );
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ViewDensity {
    Compact,
    Comfortable,
}

nsh_ui_sdk::agent_choice! {
    ViewDensity {
        Compact => ("compact", "Compact"),
        Comfortable => ("comfortable", "Comfortable"),
    }
}

#[test]
fn view_local_hooks_agent_choice_and_observe_dedupe() {
    with_runtime(|| {
        let registry = AgentRegistry::new();
        let recorded = Arc::new(Mutex::new(Vec::<nsh_ui_sdk::ObservedChange>::new()));
        let rec = Arc::clone(&recorded);
        let _obs = registry.observe(
            move |ev| rec.lock().unwrap().push(ev.clone()),
            ObserveOptions::default(),
        );

        provide_agent_registry(registry.clone());
        let density = signal(ViewDensity::Compact);
        let enabled = signal(false);
        let text = signal("hello".to_string());
        let clicks = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let clicks_cb = Arc::clone(&clicks);

        let _h_choice = nsh_ui_sdk::use_agent_choice("tabs", "Density", density).unwrap();
        let _h_sw = nsh_ui_sdk::use_agent_switch("Auto Save", enabled).unwrap();
        let _h_in = nsh_ui_sdk::use_agent_input("Workspace Name", text).unwrap();
        let _h_btn = nsh_ui_sdk::use_agent_action("Apply Now", move || {
            clicks_cb.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            ActionOutcome::Ok
        })
        .unwrap();

        // Custom action on a signal-backed control that both mutates signal AND calls ctx.emit_change:
        // reactive effect must deduplicate instead of emitting a second event.
        let note = signal("draft".to_string());
        let _h_note = register_signal_control(
            SignalControl::new("input", "value", note)
                .label("Notes")
                .action_with_context("clear", move |ctx, _| {
                    let prev = note.get_untracked();
                    note.set(String::new());
                    ctx.emit_change("value", json!(""), json!(prev), "clear-action");
                    ActionOutcome::Ok
                }),
        )
        .unwrap();

        // Act through all four hooks + custom action clear.
        let batch = registry.act_batch(
            &[
                AgentStep::new("Density", "select").with_arg("Comfortable"),
                AgentStep::new("Auto Save", "toggle"),
                AgentStep::new("Workspace Name", "setValue").with_arg("Core"),
                AgentStep::new("Apply Now", "press"),
                AgentStep::new("Notes", "clear"),
            ],
            nsh_ui_sdk::ActOptions::default(),
        );
        assert!(batch.ok, "batch failed: {batch:?}");
        assert_eq!(density.get_untracked(), ViewDensity::Comfortable);
        assert!(enabled.get_untracked());
        assert_eq!(text.get_untracked(), "Core");
        assert_eq!(clicks.load(std::sync::atomic::Ordering::SeqCst), 1);

        // Ensure Notes emitted exactly ONE ObservedChange (zero duplicate from reactive effect).
        let note_events: Vec<_> = recorded
            .lock()
            .unwrap()
            .iter()
            .filter(|e| e.label.as_deref() == Some("Notes"))
            .cloned()
            .collect();
        assert_eq!(
            note_events.len(),
            1,
            "expected 1 deduped note event, got {note_events:?}"
        );
        assert_eq!(note_events[0].reason, "clear-action");
    });
}

#[cfg(all(feature = "ipc-unix", unix))]
#[test]
fn agent_ipc_queue_skips_timed_out_requests_before_mutating() {
    let registry = AgentRegistry::new();
    let count = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let count_w = Arc::clone(&count);
    let _g = registry.register(
        ComponentDescriptor::new("button")
            .id("ipc-btn")
            .label("Trigger")
            .action("press", move |_| {
                count_w.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                ActionOutcome::Ok
            }),
    );

    let sock =
        std::env::temp_dir().join(format!("nsh-ui-nsh-ipc-cancel-{}.sock", std::process::id()));
    let (server, receiver) = nsh_ui_sdk::start_agent_ipc(
        registry,
        nsh_ui_sdk::AgentIpcOptions {
            socket_path: Some(sock.clone()),
            exposure: nsh_ui_sdk::IpcExposurePolicy::Always,
            timeout: Some(std::time::Duration::from_millis(40)),
            ..Default::default()
        },
    )
    .unwrap();

    // Send IPC request while nobody is pumping `receiver` yet -> dispatcher hits 40ms timeout.
    let err_resp = nsh_ui_sdk::nsh_ui_agent::ipc::send_request(
        &sock,
        &nsh_ui_sdk::nsh_ui_agent::ipc::IpcRequest::new(
            "t1",
            "act",
            json!({ "steps": [{ "ref": "Trigger", "action": "press" }] }),
        ),
        std::time::Duration::from_secs(1),
    )
    .unwrap();
    assert!(!err_resp.ok);
    assert_eq!(err_resp.error.unwrap().code, "timeout");

    // Now pump receiver on engine thread: cancelled item MUST be skipped without running `press`!
    assert!(!receiver.pump_one(std::time::Duration::from_millis(10)));
    assert_eq!(count.load(std::sync::atomic::Ordering::SeqCst), 0);

    receiver.close();
    server.shutdown();
}

#[test]
fn v04_cold_start_offpage_and_reactive_behaviors_work_end_to_end() {
    use nsh_core::element::reactive::{create_root, signal};
    use nsh_ui_sdk::{
        AgentScope, AgentSnapshotOptions, AgentStep, OffPageDescriptor, agent_choice,
        declare_agent_choice_off_page, declare_agent_off_page,
        nsh_ui_behaviors::{ExtendOptions, LayerDismissReason, SelectionMode, TypeaheadItem},
        provide_agent_registry, provide_layer_stack, use_agent_input_secret, use_selection,
        use_typeahead, with_agent_scope,
    };

    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    enum ModalTab {
        General,
        Ai,
    }

    agent_choice! {
        ModalTab {
            General => ("general", "General"),
            Ai => ("ai", "AI"),
        }
    }

    let child_owner: std::sync::Arc<std::sync::Mutex<Option<nsh_core::element::Owner>>> =
        std::sync::Arc::new(std::sync::Mutex::new(None));
    let co_setup = std::sync::Arc::clone(&child_owner);
    let co_cleanup = std::sync::Arc::clone(&child_owner);

    with_runtime_setup(
        move || {
            let registry = AgentRegistry::new();
            provide_agent_registry(registry.clone());
            let layers = provide_layer_stack();

            let modal_a = signal(false);
            let modal_b = signal(false);
            layers.register_layer("a", modal_a, move |_| modal_a.set(false));
            layers.register_layer("b", modal_b, move |_| modal_b.set(false));

            let sel = use_selection::<String>(SelectionMode::Multiple);
            let ta = use_typeahead(std::time::Duration::from_secs(1));

            let dialog_open = signal(false);
            let tab = signal(ModalTab::General);
            let secret_key = signal("sk-live-secret".to_string());

            let reg_eff = registry.clone();
            nsh_core::prelude::effect(move || {
                let is_open = dialog_open.get();
                *co_setup.lock().unwrap() = None;
                if is_open {
                    let (o, ()) = create_root(|| {
                        provide_agent_registry(reg_eff.clone());
                        with_agent_scope(
                            AgentScope::section("Prefs").reveal_by("dialog.prefs", true),
                            || {
                                nsh_ui_sdk::register_mapped_signal_control(
                                    nsh_ui_sdk::MappedSignalControl::from_choice(
                                        "tabs", "value", tab,
                                    )
                                    .id("dialog.prefs.tab")
                                    .label("Prefs Tab"),
                                );
                                use_agent_input_secret("API Secret", secret_key);
                            },
                        );
                    });
                    *co_setup.lock().unwrap() = Some(o);
                }
            });

            with_agent_scope(AgentScope::section("Prefs"), || {
                nsh_ui_sdk::register_signal_control(
                    SignalControl::new("disclosure", "open", dialog_open)
                        .id("dialog.prefs")
                        .label("Prefs Dialog")
                        .reveals(true),
                );
                with_agent_scope(AgentScope::new().reveal_by("dialog.prefs", true), || {
                    let h = declare_agent_choice_off_page::<ModalTab>(
                        "tabs",
                        "dialog.prefs.tab",
                        "Prefs Tab",
                    )
                    .unwrap();
                    assert!(!h.ref_id().is_empty());
                    declare_agent_off_page(
                        OffPageDescriptor::new("input")
                            .label("API Secret")
                            .secret(true),
                    );
                });
            });

            (
                registry,
                layers,
                modal_a,
                modal_b,
                sel,
                ta,
                dialog_open,
                tab,
                secret_key,
            )
        },
        move |(registry, layers, modal_a, modal_b, sel, ta, dialog_open, tab, _secret_key)| {
            // 1. Reactive LayerStack: LIFO Escape dismissal ordering
            modal_a.set(true);
            modal_b.set(true);
            assert!(layers.is_top("b"));
            assert_eq!(layers.depth(), 2);
            let first = layers.dismiss_top(LayerDismissReason::EscapeKey).unwrap();
            assert_eq!(first.id, "b");
            assert!(!modal_b.get_untracked());
            assert!(modal_a.get_untracked());
            let second = layers.dismiss_top(LayerDismissReason::EscapeKey).unwrap();
            assert_eq!(second.id, "a");
            assert!(!modal_a.get_untracked());

            // 2. Reactive SelectionHandle (Multiple + Shift-extend + clear)
            let keys = vec!["k1".to_string(), "k2".to_string(), "k3".to_string()];
            assert!(sel.select("k1".to_string()));
            assert!(sel.extend(&keys, "k3".to_string(), ExtendOptions::default()));
            assert_eq!(sel.selected(), vec!["k1", "k2", "k3"]);
            assert!(sel.toggle("k2".to_string()));
            assert_eq!(sel.selected(), vec!["k1", "k3"]);
            assert!(sel.clear());
            assert!(sel.selected().is_empty());

            // 3. Reactive TypeaheadHandle
            let items = vec![
                TypeaheadItem::new("alpha", "Alpha"),
                TypeaheadItem::new("beta", "Beta"),
            ];
            assert_eq!(ta.push_char('b', &items, None), Some(&"beta"));
            assert_eq!(ta.query(), "b");
            ta.clear();
            assert!(ta.query().is_empty());

            // 4. Cold-start declare_agent_off_page + auto-reveal on never-opened child subtree
            let snap = registry.snapshot(&AgentSnapshotOptions::default());
            let off_secret = snap
                .iter()
                .find(|c| c.label.as_deref() == Some("API Secret"))
                .expect("cold-start secret input stub visible");
            assert_eq!(off_secret.off_page, Some(true));
            assert_eq!(
                off_secret.state.get("value"),
                Some(&serde_json::Value::String("[redacted]".to_string()))
            );

            let res = registry.act(
                &[AgentStep::new("Prefs Tab", "select").with_arg("ai")],
                None,
            );
            assert!(res[0].ok, "cold-start auto-reveal failed: {res:?}");
            assert!(dialog_open.get_untracked());
            assert_eq!(tab.get_untracked(), ModalTab::Ai);
            *co_cleanup.lock().unwrap() = None;
        },
    );
}

#[cfg(feature = "base")]
#[test]
fn v04_base_zero_bridge_primitives_register_and_drive_signals() {
    use nsh_core::element::reactive::{create_root, signal};
    use nsh_ui_sdk::{
        AgentItem, AgentSnapshotOptions, AgentStep, OffPageDescriptor, agent_button, agent_choice,
        agent_combobox, agent_dialog, agent_input, agent_secret_input, agent_select, agent_switch,
        provide_agent_registry, provide_layer_stack,
    };

    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    enum ThemeChoice {
        Light,
        Dark,
    }

    agent_choice! {
        ThemeChoice {
            Light => ("light", "Light"),
            Dark => ("dark", "Dark"),
        }
    }

    let rt = nsh_core::element::Runtime::default();
    let _entered = rt.enter();
    let registry = AgentRegistry::new();
    let clicked = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let clicked_cb = std::sync::Arc::clone(&clicked);

    let (owner, _) = create_root(|| {
        provide_agent_registry(registry.clone());
        let layers = provide_layer_stack();

        let sw = signal(false);
        let sel = signal(ThemeChoice::Light);
        let txt = signal(String::new());
        let sec = signal("top-secret".to_string());
        let combo_sel = signal(Vec::<String>::new());
        let combo_q = signal(String::new());
        let dlg_open = signal(false);

        let _ = agent_switch("Enable Sync", sw);
        let _ = agent_button("Run Task", move || {
            clicked_cb.store(true, std::sync::atomic::Ordering::SeqCst);
        });
        let _ = agent_select("Color Theme", sel);
        let _ = agent_input("Display Name", txt);
        let _ = agent_secret_input("Token Key", sec);
        let _ = agent_combobox(
            "Tags",
            vec![AgentItem::new("rust", "Rust"), AgentItem::new("ai", "AI")],
            combo_sel,
            combo_q,
        );
        let _ = agent_dialog(
            "base.sheet",
            "Quick Sheet",
            dlg_open,
            vec![OffPageDescriptor::new("button").label("Inner Save")],
            nsh_core::element::view,
        );

        let snap = registry.snapshot(&AgentSnapshotOptions::default());
        let token_comp = snap
            .iter()
            .find(|c| c.label.as_deref() == Some("Token Key"))
            .unwrap();
        assert_eq!(
            token_comp.state.get("value"),
            Some(&serde_json::Value::String("[redacted]".to_string()))
        );
        assert!(
            snap.iter()
                .any(|c| c.label.as_deref() == Some("Inner Save") && c.off_page == Some(true))
        );

        let res = registry.act(
            &[
                AgentStep::new("Enable Sync", "toggle"),
                AgentStep::new("Color Theme", "select").with_arg("dark"),
                AgentStep::new("Display Name", "setValue").with_arg("Morris"),
                AgentStep::new("Tags", "setQuery").with_arg("ru"),
                AgentStep::new("Tags", "select").with_arg("rust"),
                AgentStep::new("Quick Sheet", "open"),
                AgentStep::new("Run Task", "click"),
            ],
            None,
        );
        assert!(res.iter().all(|r| r.ok), "base act failed: {res:?}");
        assert!(sw.get_untracked());
        assert_eq!(sel.get_untracked(), ThemeChoice::Dark);
        assert_eq!(txt.get_untracked(), "Morris");
        assert_eq!(combo_q.get_untracked(), "ru");
        assert_eq!(combo_sel.get_untracked(), vec!["rust"]);
        assert!(dlg_open.get_untracked());
        assert!(clicked.load(std::sync::atomic::Ordering::SeqCst));
        assert!(layers.is_top("base.sheet"));
    });
    owner.dispose();
}

#[test]
fn dialog_parts_disclosure_layer_handles_off_page_reveal_and_layer_dismiss() {
    use nsh_core::prelude::*;
    use nsh_ui_sdk::{
        DialogPartsConfig, LayerDismissReason, OffPageDescriptor, provide_layer_stack,
        use_dialog_parts,
    };

    let child_holder: Arc<Mutex<Option<nsh_core::element::Owner>>> = Arc::new(Mutex::new(None));
    let ch_setup = Arc::clone(&child_holder);
    let ch_cleanup = Arc::clone(&child_holder);

    with_runtime_setup(
        move || {
            let registry = AgentRegistry::new();
            provide_agent_registry(registry.clone());
            let layers = provide_layer_stack();

            let open = signal(false);
            let endpoint = signal("https://initial".to_string());
            let callback_count = Arc::new(std::sync::atomic::AtomicUsize::new(0));
            let callback_count_setter = Arc::clone(&callback_count);

            let _dialog = use_dialog_parts(
                DialogPartsConfig::new("inline.prefs", "Preferences Modal", open, move |next| {
                    callback_count_setter.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                    open.set(next);
                })
                .section("Preferences")
                .off_page(vec![
                    OffPageDescriptor::new("input")
                        .id("inline.prefs.endpoint")
                        .label("API Endpoint"),
                ]),
            );

            let reg_eff = registry.clone();
            effect(move || {
                let is_open = open.get();
                *ch_setup.lock().unwrap() = None;
                if is_open {
                    let (o, ()) = create_root(|| {
                        provide_agent_registry(reg_eff.clone());
                        with_agent_scope(
                            AgentScope::new()
                                .with_section("Preferences")
                                .reveal_by("inline.prefs", true),
                            || {
                                register_control(
                                    ComponentDescriptor::new("input")
                                        .id("inline.prefs.endpoint")
                                        .label("API Endpoint")
                                        .controlled_keys(["value"])
                                        .state_fn(move || {
                                            let mut m = BTreeMap::new();
                                            if let Some(v) = untracked(|| endpoint.try_get()) {
                                                m.insert("value".to_string(), json!(v));
                                            }
                                            m
                                        })
                                        .action("setValue", move |args| {
                                            let Some(next) = args.first().and_then(|v| v.as_str())
                                            else {
                                                return ActionOutcome::Error(
                                                    "expected string".to_string(),
                                                );
                                            };
                                            endpoint.set(next.to_string());
                                            ActionOutcome::Ok
                                        }),
                                );
                            },
                        );
                    });
                    *ch_setup.lock().unwrap() = Some(o);
                }
            });

            (registry, layers, open, endpoint, callback_count)
        },
        move |(registry, layers, open, endpoint, callback_count)| {
            let snap_cold = registry.snapshot(&AgentSnapshotOptions::default());
            let stub = snap_cold
                .iter()
                .find(|c| c.label.as_deref() == Some("API Endpoint"))
                .expect("cold-start offPage stub missing");
            assert_eq!(stub.off_page, Some(true));
            assert_eq!(stub.section.as_deref(), Some("Preferences"));

            let res = registry.act(
                &[AgentStep::new("inline.prefs.endpoint", "setValue")
                    .with_arg("https://api.m3.dev")],
                None,
            );
            assert!(res[0].ok, "cold-start offPage act failed: {res:?}");
            assert!(open.get_untracked());
            assert_eq!(endpoint.get_untracked(), "https://api.m3.dev");
            assert!(layers.is_top("inline.prefs"));

            assert_eq!(
                layers
                    .dismiss_top(LayerDismissReason::EscapeKey)
                    .map(|d| d.id),
                Some("inline.prefs".to_string())
            );
            assert!(!open.get_untracked());
            assert!(callback_count.load(std::sync::atomic::Ordering::SeqCst) >= 2);
            *ch_cleanup.lock().unwrap() = None;
        },
    );
}

#[cfg(feature = "base")]
#[test]
fn base_extended_primitives_cover_form_and_disclosure_controls() {
    use nsh_core::element::Root;
    use nsh_core::prelude::*;
    use nsh_core::{ApproxTextEngine, Core};
    use nsh_ui_sdk::{
        AgentMenuItem, AllowDecision, OffPageDescriptor, agent_accordion, agent_checkbox,
        agent_menu, agent_number_input, agent_popover, agent_radio_group, agent_slider,
        provide_layer_stack,
    };

    // Part A: Checkbox, RadioGroup, Slider, NumberInput, Accordion
    with_runtime(|| {
        let registry = AgentRegistry::new();
        provide_agent_registry(registry.clone());

        let cb = signal(false);
        let plan = signal("free".to_string());
        let vol = signal(50.0_f64);
        let limit = signal(Some(10.0_f64));
        let acc = signal(Vec::<String>::new());

        let mut legacy = AgentItem::new("legacy", "Legacy");
        legacy.disabled = Some(true);

        let _ = agent_checkbox("Enable Alerts", cb);
        let _ = agent_radio_group(
            "Billing Plan",
            vec![
                AgentItem::new("free", "Free"),
                AgentItem::new("pro", "Pro"),
                legacy,
            ],
            plan,
        );
        let _ = agent_slider("Alert Volume", vol, 0.0, 100.0, 5.0);
        let _ = agent_number_input("Max Items", limit, Some(1.0), Some(50.0), 5.0);
        let _ = agent_accordion(
            "faq.acc",
            "FAQ Accordion",
            acc,
            false,
            vec![
                AgentItem::new("billing", "Billing"),
                AgentItem::new("security", "Security"),
            ],
            vec![(
                "security".to_string(),
                OffPageDescriptor::new("button")
                    .id("faq.acc.rotate")
                    .label("Rotate Keys"),
            )],
            nsh_core::element::view,
        );

        let res = registry.act(
            &[
                AgentStep::new("Enable Alerts", "toggle"),
                AgentStep::new("Billing Plan", "setValue").with_arg("pro"),
                AgentStep::new("Alert Volume", "setValue").with_arg(97.0),
                AgentStep::new("Alert Volume", "increment"),
                AgentStep::new("Max Items", "increment"),
                AgentStep::new("Max Items", "setValue").with_arg(Value::Null),
                AgentStep::new("FAQ Accordion", "expand").with_arg("security"),
            ],
            None,
        );
        assert!(res.iter().all(|r| r.ok), "form act failed: {res:?}");
        assert!(cb.get_untracked());
        assert_eq!(plan.get_untracked(), "pro");
        assert_eq!(vol.get_untracked(), 100.0);
        assert_eq!(limit.get_untracked(), None);
        assert_eq!(acc.get_untracked(), vec!["security"]);

        let denied_radio = registry.act(
            &[AgentStep::new("Billing Plan", "setValue").with_arg("legacy")],
            None,
        );
        assert!(!denied_radio[0].ok);
    });

    // Part B: Core-backed Popover & Menu (element_ref + confirmToken guardrail)
    let passed = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let passed_clone = Arc::clone(&passed);

    thread_local! {
        static PASS_FLAG: RefCell<Option<Arc<std::sync::atomic::AtomicBool>>> =
            const { RefCell::new(None) };
    }
    PASS_FLAG.with(|slot| *slot.borrow_mut() = Some(passed_clone));

    #[component]
    #[allow(non_snake_case)]
    fn BaseOverlayDemo() -> impl IntoElement {
        let registry = AgentRegistry::new();
        provide_agent_registry(registry.clone());
        let _layers = provide_layer_stack();
        let pop_open = signal(false);
        let menu_open = signal(false);
        let deleted = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let copied = Arc::new(std::sync::atomic::AtomicBool::new(false));

        let del_flag = Arc::clone(&deleted);
        let copy_flag = Arc::clone(&copied);

        let pop_el = agent_popover(
            "test.popover",
            "Info Popover",
            pop_open,
            view().child(text("Info")),
            vec![
                OffPageDescriptor::new("button")
                    .id("test.popover.ok")
                    .label("Got It"),
            ],
            view,
        );
        let menu_el = agent_menu(
            "test.menu",
            "Row Actions",
            menu_open,
            view().child(text("Actions")),
            vec![
                AgentMenuItem::new("copy", "Copy Link", move || {
                    copy_flag.store(true, std::sync::atomic::Ordering::SeqCst);
                }),
                AgentMenuItem::new("delete", "Delete Forever", move || {
                    del_flag.store(true, std::sync::atomic::Ordering::SeqCst);
                })
                .confirm("Permanently delete this item?"),
            ],
        );

        let reg_phase1 = registry.clone();
        let copy_cmd = Arc::clone(&copied);
        on_host_event("run_phase1", move |_| {
            let snap = reg_phase1.snapshot(&AgentSnapshotOptions::default());
            assert!(
                snap.iter()
                    .any(|c| c.label.as_deref() == Some("Got It") && c.off_page == Some(true))
            );
            let del_stub = snap
                .iter()
                .find(|c| c.label.as_deref() == Some("Delete Forever"))
                .expect("cold-start menu item stub missing");
            assert_eq!(del_stub.off_page, Some(true));
            assert_eq!(
                del_stub.confirm.as_deref(),
                Some("Permanently delete this item?")
            );

            assert!(reg_phase1.act(&[AgentStep::new("test.popover", "open")], None)[0].ok);
            assert!(pop_open.get_untracked());

            let safe = reg_phase1.act(
                &[AgentStep::new("test.menu", "select").with_arg("copy")],
                None,
            );
            assert!(safe[0].ok);
            assert!(copy_cmd.load(std::sync::atomic::Ordering::SeqCst));

            // Open menu so `Menu`'s reactive child subtree mounts on next commit().
            assert!(reg_phase1.act(&[AgentStep::new("test.menu", "open")], None)[0].ok);
            assert!(menu_open.get_untracked());
        });

        let reg_phase2 = registry;
        let del_cmd = Arc::clone(&deleted);
        on_host_event("run_phase2", move |_| {
            let challenge = reg_phase2.act_batch(
                &[AgentStep::new("test.menu.item.delete", "click")],
                ActOptions {
                    allow_decision: Some(&|req| {
                        if req.confirm.is_some() {
                            AllowDecision::RequireConfirmation
                        } else {
                            AllowDecision::Allow
                        }
                    }),
                    ..Default::default()
                },
            );
            assert!(!challenge.ok);
            let token = challenge.results[0]
                .confirm_token
                .clone()
                .expect("expected confirmToken for destructive menu item");
            assert!(!del_cmd.load(std::sync::atomic::Ordering::SeqCst));

            let confirmed = reg_phase2.act_batch(
                &[AgentStep::new("test.menu.item.delete", "click").with_confirm_token(token)],
                ActOptions {
                    allow_decision: Some(&|req| {
                        if req.confirm.is_some() {
                            AllowDecision::RequireConfirmation
                        } else {
                            AllowDecision::Allow
                        }
                    }),
                    ..Default::default()
                },
            );
            assert!(confirmed.ok, "confirmed menu click failed: {confirmed:?}");
            assert!(del_cmd.load(std::sync::atomic::Ordering::SeqCst));
            assert!(!menu_open.get_untracked());

            PASS_FLAG.with(|slot| {
                if let Some(flag) = slot.borrow().as_ref() {
                    flag.store(true, std::sync::atomic::Ordering::SeqCst);
                }
            });
        });

        view().child(pop_el).child(menu_el)
    }

    let mut core = Core::new(ApproxTextEngine, size(px(800.0), px(600.0)));
    core.mount_root(&Root::new::<BaseOverlayDemo>(|| ()));
    core.commit().expect("initial overlay commit");
    core.host_event("run_phase1", &json!(true));
    core.commit().expect("commit after opening menu");
    core.host_event("run_phase2", &json!(true));
    let _ = core.commit();

    assert!(passed.load(std::sync::atomic::Ordering::SeqCst));
}

#[test]
fn view_ext_binds_agent_controls_focus_and_roving_items_on_core_view() {
    use std::cell::RefCell;

    use nsh_core::element::Root;
    use nsh_core::prelude::*;
    use nsh_core::{ApproxTextEngine, Core};
    use nsh_ui_sdk::{
        AgentViewExt, DialogPartsConfig, FocusScopeOptions, InputPartsConfig, ListPartsConfig,
        OffPageDescriptor, TabsPartsConfig, provide_layer_stack, use_dialog_parts, use_focus_scope,
        use_input_parts, use_list_parts, use_revealed_scope_unit, use_tabs_parts,
    };

    #[derive(Clone)]
    struct Harness {
        registry: AgentRegistry,
        press_count: Arc<Mutex<usize>>,
        deleted_count: Arc<Mutex<usize>>,
        selected_item: Arc<Mutex<Option<String>>>,
    }

    thread_local! {
        static HARNESS: RefCell<Option<Harness>> = const { RefCell::new(None) };
    }

    #[component]
    fn ViewExtDemo() -> impl IntoElement {
        let h = HARNESS.with(|cell| cell.borrow().clone().expect("harness set"));
        nsh_ui_sdk::provide_agent_registry(h.registry.clone());
        let _ = provide_layer_stack();

        let checked = signal(false);
        let palette_open = signal(false);
        let palette_query = signal(String::new());
        let tab = signal("overview".to_string());

        let modal_box = element_ref();
        let modal_open = signal(true);
        let scope = use_focus_scope(modal_open, modal_box, None, FocusScopeOptions::new());

        let _palette = use_dialog_parts(
            DialogPartsConfig::new(
                "cmd.palette",
                "Command Palette",
                palette_open,
                move |next| {
                    palette_open.set(next);
                },
            )
            .off_page(vec![
                OffPageDescriptor::new("search-field")
                    .id("cmd.palette.query")
                    .label("Search"),
                OffPageDescriptor::new("list")
                    .id("cmd.palette.results")
                    .label("Results"),
            ]),
        );

        let sel_cb = Arc::clone(&h.selected_item);
        let _palette_children = use_revealed_scope_unit(
            move || palette_open.get(),
            move || {
                let sel = Arc::clone(&sel_cb);
                with_agent_scope(
                    AgentScope::new().reveal_by("cmd.palette", true),
                    move || {
                        let _ = use_input_parts(InputPartsConfig::search(
                            "cmd.palette.query",
                            "Search",
                            move || untracked(|| palette_query.try_get()).unwrap_or_default(),
                            move |q| {
                                palette_query.set(q.to_string());
                                Ok(())
                            },
                        ));
                        let _ = use_list_parts(ListPartsConfig::new(
                            "cmd.palette.results",
                            "Results",
                            move || {
                                vec![
                                    AgentItem::new("AAPL", "Apple"),
                                    AgentItem::new("MSFT", "Microsoft"),
                                ]
                            },
                            move |id| {
                                *sel.lock().unwrap() = Some(id.to_string());
                                Ok(())
                            },
                        ));
                    },
                );
            },
        );

        let tabs = use_tabs_parts(TabsPartsConfig::new(
            "nav.tabs",
            "Sections",
            vec![
                AgentItem::new("overview", "Overview"),
                AgentItem::new("settings", "Settings"),
            ],
            move || tab.get(),
            move |next| {
                tab.set(next.to_string());
                Ok(())
            },
        ));
        let roving = tabs.roving().clone();

        on_host_event("agent_cmd", {
            let reg = h.registry.clone();
            let pc = Arc::clone(&h.press_count);
            let dc = Arc::clone(&h.deleted_count);
            let sel = Arc::clone(&h.selected_item);
            move |data| match data.as_str() {
                Some("verify_basic") => {
                    let snap = reg.snapshot(&AgentSnapshotOptions {
                        include_off_page: Some(true),
                        ..Default::default()
                    });
                    assert!(snap.iter().any(|c| c.label.as_deref() == Some("Save")));
                    assert!(snap.iter().any(|c| {
                        c.label.as_deref() == Some("Delete")
                            && c.confirm.as_deref() == Some("Delete this item?")
                    }));
                    assert!(
                        snap.iter()
                            .any(|c| c.label.as_deref() == Some("Search")
                                && c.off_page == Some(true))
                    );
                    assert!(
                        snap.iter()
                            .any(|c| c.label.as_deref() == Some("Results")
                                && c.off_page == Some(true))
                    );

                    let allow_with_confirm = |req: &nsh_ui_sdk::AgentActionRequest| {
                        if req.confirm.is_some() {
                            nsh_ui_sdk::AllowDecision::RequireConfirmation
                        } else {
                            nsh_ui_sdk::AllowDecision::Allow
                        }
                    };
                    let opts = || nsh_ui_sdk::ActOptions {
                        allow_decision: Some(&allow_with_confirm),
                        ..Default::default()
                    };

                    let res = reg.act_with_options(
                        &[
                            AgentStep::new("btn.save", "press"),
                            AgentStep::new("sw.live", "toggle"),
                            AgentStep::new("btn.delete", "press"),
                        ],
                        opts(),
                    );
                    assert!(res[0].ok);
                    assert!(res[1].ok);
                    assert!(!res[2].ok);
                    assert!(res[2].confirm_token.is_some());
                    assert_eq!(*pc.lock().unwrap(), 1);
                    assert_eq!(*dc.lock().unwrap(), 0);

                    let token = res[2].confirm_token.clone().unwrap();
                    let confirm_res = reg.act_with_options(
                        &[AgentStep::new("btn.delete", "press").with_confirm_token(token)],
                        opts(),
                    );
                    assert!(confirm_res[0].ok);
                    assert_eq!(*dc.lock().unwrap(), 1);

                    let reveal_res = reg.act_with_options(
                        &[AgentStep::new("cmd.palette.query", "setValue").with_arg("aapl")],
                        opts(),
                    );
                    assert!(
                        reveal_res[0].ok,
                        "palette auto-reveal failed: {reveal_res:?}"
                    );
                }
                Some("select_palette") => {
                    let select_res = reg.act_with_options(
                        &[AgentStep::new("cmd.palette.results", "select").with_arg("AAPL")],
                        nsh_ui_sdk::ActOptions {
                            allow_decision: Some(&|_| nsh_ui_sdk::AllowDecision::Allow),
                            ..Default::default()
                        },
                    );
                    assert!(select_res[0].ok, "palette select failed: {select_res:?}");
                    assert_eq!(sel.lock().unwrap().as_deref(), Some("AAPL"));
                }
                _ => {}
            }
        });

        let pc = Arc::clone(&h.press_count);
        let dc = Arc::clone(&h.deleted_count);

        view()
            .child(
                view()
                    .agent_press("btn.save", "Save", move || {
                        *pc.lock().unwrap() += 1;
                    })
                    .agent_focus_in(&scope, "save-key", false),
            )
            .child(view().agent_guarded_press(
                "btn.delete",
                "Delete",
                "Delete this item?",
                move || {
                    *dc.lock().unwrap() += 1;
                },
            ))
            .child(
                view().agent_toggle("sw.live", "Live Mode", checked, move |next| {
                    checked.set(next);
                }),
            )
            .child(view().agent_roving_item(&roving, "overview", false))
            .child(view().agent_roving_item(&roving, "settings", false))
    }

    let registry = AgentRegistry::new();
    let press_count = Arc::new(Mutex::new(0usize));
    let deleted_count = Arc::new(Mutex::new(0usize));
    let selected_item = Arc::new(Mutex::new(None::<String>));

    HARNESS.with(|cell| {
        *cell.borrow_mut() = Some(Harness {
            registry: registry.clone(),
            press_count: Arc::clone(&press_count),
            deleted_count: Arc::clone(&deleted_count),
            selected_item: Arc::clone(&selected_item),
        });
    });

    let mut core = Core::new(ApproxTextEngine, size(px(800.0), px(600.0)));
    core.mount_root(&Root::new::<ViewExtDemo>(|| ()));
    core.commit().expect("initial commit");

    core.host_event("agent_cmd", &serde_json::json!("verify_basic"));
    core.commit().expect("commit after verify_basic");

    core.host_event("agent_cmd", &serde_json::json!("select_palette"));
    core.commit();
    assert_eq!(selected_item.lock().unwrap().as_deref(), Some("AAPL"));
}

#[test]
fn testing_harness_covers_off_page_confirm_and_ipc_contract() {
    use nsh_core::prelude::*;
    use nsh_ui_sdk::testing::{
        AgentTestHarness, assert_confirm_token_guardrail, assert_off_page_auto_reveal,
    };
    use nsh_ui_sdk::{
        ButtonPartsConfig, DialogPartsConfig, InputPartsConfig, OffPageDescriptor,
        use_button_parts, use_dialog_parts, use_input_parts,
    };
    use serde_json::json;

    AgentTestHarness::run(|registry| {
        let open = signal(false);
        let endpoint = signal("https://initial.local".to_string());
        let reset_count = Arc::new(Mutex::new(0usize));

        let reg_eff = registry.clone();
        let child_owner: Arc<Mutex<Option<nsh_core::element::Owner>>> = Arc::new(Mutex::new(None));
        let sync_mount = {
            let child_owner = Arc::clone(&child_owner);
            Arc::new(move |is_open: bool| {
                if is_open {
                    if child_owner.lock().unwrap().is_some() {
                        return;
                    }
                    let reg = reg_eff.clone();
                    let (o, ()) = nsh_core::element::create_root(move || {
                        nsh_ui_sdk::provide_agent_registry(reg);
                        nsh_ui_sdk::with_agent_scope(
                            AgentScope::new().reveal_by("test.settings", true),
                            || {
                                let _ = use_input_parts(InputPartsConfig::new(
                                    "test.settings.endpoint",
                                    "Endpoint URL",
                                    move || {
                                        nsh_core::prelude::untracked(|| endpoint.try_get())
                                            .unwrap_or_default()
                                    },
                                    move |next| {
                                        endpoint.set(next.to_string());
                                        Ok(())
                                    },
                                ));
                            },
                        );
                    });
                    if let Some(prev) = child_owner.lock().unwrap().replace(o) {
                        prev.dispose();
                    }
                } else if let Some(prev) = child_owner.lock().unwrap().take() {
                    prev.dispose();
                }
            })
        };

        let sync_setter = Arc::clone(&sync_mount);
        let _layer = use_dialog_parts(
            DialogPartsConfig::new("test.settings", "Settings", open, move |next| {
                open.set(next);
                sync_setter(next);
            })
            .off_page(vec![
                OffPageDescriptor::new("input")
                    .id("test.settings.endpoint")
                    .label("Endpoint URL"),
            ]),
        );

        let _reset = use_button_parts(
            ButtonPartsConfig::new("test.reset", "Reset Store", {
                let rc = Arc::clone(&reset_count);
                move || {
                    *rc.lock().unwrap() += 1;
                    Ok(())
                }
            })
            .confirm("Reset local store?"),
        );

        assert_off_page_auto_reveal(
            &registry,
            "test.settings.endpoint",
            "setValue",
            &[json!("https://prod.example")],
        );
        assert_eq!(endpoint.get_untracked(), "https://prod.example");

        assert_confirm_token_guardrail(&registry, "test.reset", "press", &[]);
        assert_eq!(*reset_count.lock().unwrap(), 1);

        #[cfg(all(feature = "ipc-unix", unix))]
        nsh_ui_sdk::testing::assert_ipc_socket_contract(&registry, "harness-demo", 2);

        if let Some(prev) = child_owner.lock().unwrap().take() {
            prev.dispose();
        }
    });
}

#[test]
fn parts_core_harness_covers_all_five_parts_with_ui_and_agent_parity() {
    use nsh_core::prelude::{ParentElement, view};
    use nsh_ui_sdk::{
        AgentCoreHarness, DialogParts, DialogPartsConfig, ListParts, ListPartsConfig,
        OffPageDescriptor, SelectParts, SelectPartsConfig, SwitchParts, SwitchPartsConfig,
        TabsParts, TabsPartsConfig, assert_parts_parity, use_dialog_parts, use_list_parts,
        use_select_parts, use_switch_parts, use_tabs_parts,
    };

    #[derive(Clone)]
    struct PartsState {
        tabs: TabsParts,
        tabs_sig: nsh_core::prelude::Signal<String>,
        select: SelectParts,
        select_sig: nsh_core::prelude::Signal<String>,
        switch: SwitchParts,
        switch_sig: nsh_core::prelude::Signal<bool>,
        dialog: DialogParts,
        dialog_sig: nsh_core::prelude::Signal<bool>,
        list: ListParts,
        list_sig: nsh_core::prelude::Signal<Option<String>>,
    }

    let (mut harness, parts) = AgentCoreHarness::mount_with(|| {
        let tabs_sig = signal("a".to_string());
        let select_sig = signal("fast".to_string());
        let switch_sig = signal(false);
        let dialog_sig = signal(false);
        let list_sig = signal(Some("item-1".to_string()));

        let tabs = use_tabs_parts(TabsPartsConfig::new(
            "demo.tabs",
            "Demo Tabs",
            vec![
                AgentItem::new("a", "Alpha"),
                AgentItem::new("b", "Beta"),
                AgentItem::new("c", "Gamma"),
            ],
            move || tabs_sig.get(),
            move |next| {
                tabs_sig.set(next.to_string());
                Ok(())
            },
        ));

        let select = use_select_parts(SelectPartsConfig::new(
            "demo.select",
            "Quality Mode",
            vec![
                AgentItem::new("fast", "Fast"),
                AgentItem::new("balanced", "Balanced"),
                AgentItem::new("accurate", "Accurate"),
            ],
            move || Some(select_sig.get()),
            move |next| {
                select_sig.set(next.to_string());
                Ok(())
            },
        ));

        let switch = use_switch_parts(SwitchPartsConfig::new(
            "demo.switch",
            "Auto Refresh",
            move || switch_sig.get(),
            move |next| {
                switch_sig.set(next);
                Ok(())
            },
        ));

        let dialog = use_dialog_parts(
            DialogPartsConfig::new("demo.dialog", "Inspector Drawer", dialog_sig, move |next| {
                dialog_sig.set(next)
            })
            .off_page(vec![
                OffPageDescriptor::new("button")
                    .id("demo.dialog.inside")
                    .label("Inside Action"),
            ]),
        );

        let list = use_list_parts(
            ListPartsConfig::new(
                "demo.list",
                "Queue Items",
                move || {
                    vec![
                        AgentItem::new("item-1", "Item One"),
                        AgentItem::new("item-2", "Item Two"),
                        AgentItem::new("item-3", "Item Three"),
                    ]
                },
                move |key| {
                    list_sig.set(Some(key.to_string()));
                    Ok(())
                },
            )
            .selected_fn(move || list_sig.get()),
        );

        let (dialog_surface, _scope) =
            dialog.bind_content(view().child(dialog.bind_close(view(), "Close Drawer")));

        let root = view()
            .child(
                tabs.bind_list(view())
                    .child(tabs.bind_trigger(view(), "a", "Alpha"))
                    .child(tabs.bind_trigger(view(), "b", "Beta"))
                    .child(tabs.bind_trigger(view(), "c", "Gamma")),
            )
            .child(
                select
                    .bind_group(view())
                    .child(select.bind_option(view(), "fast", "Fast"))
                    .child(select.bind_option(view(), "balanced", "Balanced"))
                    .child(select.bind_option(view(), "accurate", "Accurate")),
            )
            .child(switch.bind(view()))
            .child(dialog.bind_trigger(view(), "Toggle Drawer"))
            .child(dialog.bind_backdrop(view()))
            .child(dialog_surface)
            .child(
                list.bind_list(view())
                    .child(list.bind_item(view(), "item-1", "Item One"))
                    .child(list.bind_item(view(), "item-2", "Item Two"))
                    .child(list.bind_item(view(), "item-3", "Item Three")),
            );

        (
            root,
            PartsState {
                tabs,
                tabs_sig,
                select,
                select_sig,
                switch,
                switch_sig,
                dialog,
                dialog_sig,
                list,
                list_sig,
            },
        )
    });

    harness.with_agent(move |registry| {
        assert_parts_parity(
            registry,
            "demo.tabs",
            "value",
            || {
                parts.tabs.select("b").expect("tabs select");
            },
            json!("b"),
            AgentStep::new("demo.tabs", "select").with_arg(json!("c")),
            json!("c"),
        );
        assert_eq!(parts.tabs_sig.get_untracked(), "c");

        assert_parts_parity(
            registry,
            "demo.select",
            "value",
            || {
                parts.select.select("balanced").expect("select option");
            },
            json!("balanced"),
            AgentStep::new("demo.select", "select").with_arg(json!("accurate")),
            json!("accurate"),
        );
        assert_eq!(parts.select_sig.get_untracked(), "accurate");

        assert_parts_parity(
            registry,
            "demo.switch",
            "checked",
            || {
                parts.switch.toggle().expect("switch toggle");
            },
            json!(true),
            AgentStep::new("demo.switch", "setChecked").with_arg(json!(false)),
            json!(false),
        );
        assert!(!parts.switch_sig.get_untracked());

        assert_parts_parity(
            registry,
            "demo.dialog",
            "open",
            || {
                parts.dialog.open();
            },
            json!(true),
            AgentStep::new("demo.dialog", "setOpen").with_arg(json!(false)),
            json!(false),
        );
        assert!(!parts.dialog_sig.get_untracked());

        assert_parts_parity(
            registry,
            "demo.list",
            "value",
            || {
                parts.list.select("item-2").expect("list select");
            },
            json!("item-2"),
            AgentStep::new("demo.list", "select").with_arg(json!("item-3")),
            json!("item-3"),
        );
        assert_eq!(parts.list_sig.get_untracked().as_deref(), Some("item-3"));
    });

    let _dirty_after_mutations = harness.commit();
}

#[test]
fn testing_harness_with_setup_flushes_effects_synchronously_for_parts_reveal() {
    use nsh_core::prelude::{Owner, effect};
    use nsh_ui_sdk::{
        AgentScope, AgentTestHarness, DialogPartsConfig, OffPageDescriptor, SwitchPartsConfig,
        assert_off_page_auto_reveal, use_dialog_parts, use_switch_parts, with_agent_scope,
    };

    AgentTestHarness::with_setup(
        |_registry| {
            let open = signal(false);
            let flag = signal(false);
            let child_owner: Arc<Mutex<Option<Owner>>> = Arc::new(Mutex::new(None));
            let child_owner_eff = Arc::clone(&child_owner);

            effect(move || {
                if open.get() {
                    if child_owner_eff.lock().unwrap().is_some() {
                        return;
                    }
                    let (o, ()) = create_root(move || {
                        with_agent_scope(
                            AgentScope::new().reveal_by("demo.modal", true),
                            move || {
                                let _ = use_switch_parts(SwitchPartsConfig::new(
                                    "demo.modal.flag",
                                    "Verbose Mode",
                                    move || flag.get(),
                                    move |next| {
                                        flag.set(next);
                                        Ok(())
                                    },
                                ));
                            },
                        );
                    });
                    *child_owner_eff.lock().unwrap() = Some(o);
                } else if let Some(prev) = child_owner_eff.lock().unwrap().take() {
                    prev.dispose();
                }
            });

            let _dialog = use_dialog_parts(
                DialogPartsConfig::new("demo.modal", "Modal Settings", open, move |next| {
                    open.set(next)
                })
                .off_page(vec![
                    OffPageDescriptor::new("switch")
                        .id("demo.modal.flag")
                        .label("Verbose Mode"),
                ]),
            );

            (flag, child_owner)
        },
        |registry, (flag, child_owner)| {
            assert_off_page_auto_reveal(&registry, "demo.modal.flag", "setChecked", &[json!(true)]);
            assert!(flag.get_untracked());
            if let Some(prev) = child_owner.lock().unwrap().take() {
                prev.dispose();
            }
        },
    );
}

#[test]
fn v08_new_parts_core_harness_covers_input_button_disclosure_combobox_with_parity() {
    use nsh_core::prelude::{Interactive, ParentElement, untracked, view};
    use nsh_ui_sdk::{
        AgentCoreHarness, AgentItem, AgentStep, ButtonParts, ButtonPartsConfig, ComboboxParts,
        ComboboxPartsConfig, DisclosureParts, DisclosurePartsConfig, InputParts, InputPartsConfig,
        assert_confirm_token_guardrail, assert_parts_parity, use_button_parts, use_combobox_parts,
        use_disclosure_parts, use_input_parts, use_part, use_part_in,
    };

    struct V08PartsState {
        input: InputParts,
        query_sig: nsh_core::prelude::Signal<String>,
        button: ButtonParts,
        presses: Arc<std::sync::atomic::AtomicUsize>,
        disclosure: DisclosureParts,
        disclosure_sig: nsh_core::prelude::Signal<bool>,
        combobox: ComboboxParts,
        combo_sig: nsh_core::prelude::Signal<String>,
    }

    let (mut harness, state) = AgentCoreHarness::mount_with(|| {
        let query_sig = signal(String::new());
        let input = use_input_parts(
            InputPartsConfig::search(
                "v08.search",
                "Universe Search",
                move || untracked(|| query_sig.try_get()).unwrap_or_default(),
                move |next| {
                    query_sig.set(next.to_string());
                    Ok(())
                },
            )
            .section("Workspace"),
        );

        let presses = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let presses_w = Arc::clone(&presses);
        let button = use_button_parts(
            ButtonPartsConfig::new("v08.action", "Apply Reset", move || {
                presses_w.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                Ok(())
            })
            .confirm("Confirm reset?")
            .section("Settings"),
        );

        let disclosure_sig = signal(false);
        let disclosure = use_disclosure_parts(
            DisclosurePartsConfig::from_signal("v08.sidebar", "Sidebar", disclosure_sig)
                .section("Workspace"),
        );

        let combo_sig = signal("portfolio".to_string());
        let combo_open = signal(false);
        let combobox = use_combobox_parts(
            ComboboxPartsConfig::new(
                "v08.scope",
                "Context Scope",
                vec![
                    AgentItem::new("portfolio", "Portfolio"),
                    AgentItem::new("briefing", "Briefing"),
                ],
                move || Some(untracked(|| combo_sig.try_get()).unwrap_or_default()),
                move |next| {
                    combo_sig.set(next.to_string());
                    Ok(())
                },
            )
            .open_fn(move || untracked(|| combo_open.try_get()).unwrap_or(false))
            .on_open_change(move |next| {
                combo_open.set(next);
                Ok(())
            })
            .section("Alan"),
        );

        // Ambient `use_part` lookup resolves the live Parts controllers without a custom context.
        assert!(use_part::<InputParts>("v08.search").is_some());
        assert!(use_part::<ButtonParts>("v08.action").is_some());
        assert!(use_part::<DisclosureParts>("v08.sidebar").is_some());
        assert!(use_part::<ComboboxParts>("v08.scope").is_some());

        let root = view()
            .child(input.bind_input(view()))
            .child(input.bind_clear_button(view(), "Clear"))
            .child(button.bind_trigger(view().on_press(|| {})))
            .child(disclosure.bind_trigger(view(), "Toggle Sidebar"))
            .child(disclosure.bind_content(view()))
            .child(combobox.bind_trigger(view()))
            .child(
                combobox
                    .bind_list(view())
                    .child(combobox.bind_option(view(), "portfolio", "Portfolio"))
                    .child(combobox.bind_option(view(), "briefing", "Briefing")),
            );

        (
            root,
            V08PartsState {
                input,
                query_sig,
                button,
                presses,
                disclosure,
                disclosure_sig,
                combobox,
                combo_sig,
            },
        )
    });

    assert!(use_part_in::<InputParts>(harness.registry(), "v08.search").is_some());
    assert!(use_part_in::<ComboboxParts>(harness.registry(), "v08.scope").is_some());

    harness.with_agent(move |registry| {
        assert_parts_parity(
            registry,
            "v08.search",
            "query",
            || {
                state.input.set_value("berkshire").expect("ui set_value");
            },
            json!("berkshire"),
            AgentStep::new("v08.search", "setQuery").with_arg(json!("costco")),
            json!("costco"),
        );
        assert_eq!(state.query_sig.get_untracked(), "costco");

        state.input.clear().expect("ui clear");
        assert_eq!(state.query_sig.get_untracked(), "");

        assert_parts_parity(
            registry,
            "v08.sidebar",
            "open",
            || {
                state.disclosure.toggle().expect("ui disclosure toggle");
            },
            json!(true),
            AgentStep::new("v08.sidebar", "close"),
            json!(false),
        );
        assert!(!state.disclosure_sig.get_untracked());

        assert_parts_parity(
            registry,
            "v08.scope",
            "value",
            || {
                state
                    .combobox
                    .select("briefing")
                    .expect("ui combobox select");
            },
            json!("briefing"),
            AgentStep::new("v08.scope", "setValue").with_arg(json!("company:AAPL")),
            json!("company:AAPL"),
        );
        assert_eq!(state.combo_sig.get_untracked(), "company:AAPL");

        state.button.press().expect("ui press");
        assert_eq!(state.presses.load(std::sync::atomic::Ordering::SeqCst), 1);

        assert_confirm_token_guardrail(registry, "v08.action", "press", &[]);
        assert_eq!(state.presses.load(std::sync::atomic::Ordering::SeqCst), 2);
    });
}

#[test]
fn v08_revealed_scope_auto_syncs_off_page_on_agent_act_without_manual_sync_fn() {
    use nsh_core::prelude::view;
    use nsh_ui_sdk::{
        AgentCoreHarness, AgentScope, AgentSnapshotOptions, AgentStep, DialogPartsConfig,
        OffPageDescriptor, SwitchParts, SwitchPartsConfig, assert_off_page_auto_reveal,
        use_dialog_parts, use_part_in, use_revealed_scope_unit, use_switch_parts, with_agent_scope,
    };

    let (mut harness, (open_sig, flag_sig)) = AgentCoreHarness::mount_with(|| {
        let open_sig = signal(false);
        let flag_sig = signal(false);

        with_agent_scope(AgentScope::section("Preferences"), move || {
            let _dialog = use_dialog_parts(
                DialogPartsConfig::new("v08.modal", "Settings Modal", open_sig, move |next| {
                    open_sig.set(next)
                })
                .off_page(vec![
                    OffPageDescriptor::new("switch")
                        .id("v08.modal.flag")
                        .label("Bold Word Starts")
                        .closed(false),
                ]),
            );

            // ZERO manual SyncFn in `on_set_open`! `use_revealed_scope_unit` auto-mounts on act settle.
            let _revealed = use_revealed_scope_unit(
                move || open_sig.get(),
                move || {
                    with_agent_scope(AgentScope::new().reveal_by("v08.modal", true), move || {
                        let _ = use_switch_parts(SwitchPartsConfig::new(
                            "v08.modal.flag",
                            "Bold Word Starts",
                            move || {
                                nsh_core::prelude::untracked(|| flag_sig.try_get()).unwrap_or(false)
                            },
                            move |next| {
                                flag_sig.set(next);
                                Ok(())
                            },
                        ));
                    });
                },
            );
        });

        (view(), (open_sig, flag_sig))
    });

    harness.with_agent(move |registry| {
        assert!(use_part_in::<SwitchParts>(registry, "v08.modal.flag").is_none());

        assert_off_page_auto_reveal(registry, "v08.modal.flag", "toggle", &[]);
        assert!(open_sig.get_untracked());
        assert!(flag_sig.get_untracked());
        assert!(use_part_in::<SwitchParts>(registry, "v08.modal.flag").is_some());

        // Closing the dialog unmounts the revealed scope on settle and returns switch to offPage: true.
        let close_res = registry.act(&[AgentStep::new("v08.modal", "close")], None);
        assert!(close_res[0].ok, "close failed: {close_res:?}");
        assert!(use_part_in::<SwitchParts>(registry, "v08.modal.flag").is_none());

        let snap = registry.snapshot(&AgentSnapshotOptions {
            include_off_page: Some(true),
            ..Default::default()
        });
        let flag_entry = snap
            .iter()
            .find(|c| c.label.as_deref() == Some("Bold Word Starts"))
            .expect("retained offPage entry after close");
        assert_eq!(flag_entry.off_page, Some(true));
    });
}

#[test]
fn v09_use_part_lazy_flushes_revealed_scope_without_explicit_sync_call() {
    use nsh_core::prelude::view;
    use nsh_ui_sdk::{
        AgentCoreHarness, AgentItem, AgentScope, TabsParts, TabsPartsConfig, use_part_in,
        use_revealed_scope_unit, use_tabs_parts, with_agent_scope,
    };

    let (mut harness, open_sig) = AgentCoreHarness::mount_with(|| {
        let open_sig = signal(false);
        let tab_sig = signal("general".to_string());

        with_agent_scope(AgentScope::section("Preferences"), move || {
            let _revealed = use_revealed_scope_unit(
                move || open_sig.get(),
                move || {
                    let _ = use_tabs_parts(TabsPartsConfig::new(
                        "v09.lazy.tabs",
                        "Lazy Modal Tabs",
                        vec![
                            AgentItem::new("general", "General"),
                            AgentItem::new("ai", "AI"),
                        ],
                        move || {
                            nsh_core::prelude::untracked(|| tab_sig.try_get()).unwrap_or_default()
                        },
                        move |raw| {
                            tab_sig.set(raw.to_string());
                            Ok(())
                        },
                    ));
                },
            );
        });

        (view(), open_sig)
    });

    harness.with_agent(move |registry| {
        // Still closed -> use_part_in flushes, confirms inactive, returns None without mounting.
        assert!(use_part_in::<TabsParts>(registry, "v09.lazy.tabs").is_none());

        // Flip signal directly on UI thread BEFORE Core::commit() and WITHOUT calling revealed.sync().
        open_sig.set(true);
        let found = use_part_in::<TabsParts>(registry, "v09.lazy.tabs")
            .expect("use_part_in should lazily flush active revealed scope");
        assert_eq!(found.value(), "general");

        // Flip closed directly without Core::commit(); snapshot/next settle cleans up cleanly.
        open_sig.set(false);
        assert!(found.select("ai").is_ok());
        assert_eq!(found.value(), "ai");
    });
}

#[test]
fn v09_status_parts_and_bind_text_input_integrate_with_parts_store() {
    use std::collections::BTreeMap;

    use nsh_core::element::{ParentElement, input};
    use nsh_core::prelude::view;
    use nsh_ui_sdk::{
        AgentCoreHarness, AgentQueryOptions, InputParts, InputPartsConfig, StatusParts,
        StatusPartsConfig, use_input_parts, use_part_in, use_status_parts,
    };
    use serde_json::json;

    let (mut harness, (count_sig, query_sig)) = AgentCoreHarness::mount_with(|| {
        let count_sig = signal(3usize);
        let query_sig = signal("initial".to_string());

        let status = use_status_parts(
            StatusPartsConfig::new("v09.status", "Library Summary", move || {
                let count = nsh_core::prelude::untracked(|| count_sig.try_get()).unwrap_or(0);
                BTreeMap::from([("count".to_string(), json!(count))])
            })
            .text_fn(move || vec!["summary-line".to_string()])
            .action("bump", move |_| {
                count_sig.update(|c| *c += 1);
                nsh_ui_sdk::ActionOutcome::Ok
            }),
        );

        let search_input = use_input_parts(InputPartsConfig::search(
            "v09.search",
            "Search Books",
            move || nsh_core::prelude::untracked(|| query_sig.try_get()).unwrap_or_default(),
            move |next| {
                query_sig.set(next.to_string());
                Ok(())
            },
        ));

        let summary_view = status.bind_status(view());
        let bound_input = search_input.bind_text_input(input().value(move || query_sig.get()));
        let root = summary_view.child(bound_input);
        (root, (count_sig, query_sig))
    });

    harness.with_agent(move |registry| {
        let status =
            use_part_in::<StatusParts>(registry, "v09.status").expect("status in parts store");
        assert_eq!(status.id(), "v09.status");
        assert!(status.handle().is_some());

        let q = registry.query(&AgentQueryOptions {
            component: Some("status".to_string()),
            ..Default::default()
        });
        let matched = q
            .components
            .iter()
            .find(|c| c.label.as_deref() == Some("Library Summary"))
            .expect("status component present");
        assert_eq!(matched.state.get("count"), Some(&json!(3)));
        assert_eq!(
            matched.text.as_deref(),
            Some(&["summary-line".to_string()][..])
        );

        let res = registry.act(&[nsh_ui_sdk::AgentStep::new("v09.status", "bump")], None);
        assert!(res[0].ok);
        assert_eq!(count_sig.get_untracked(), 4);

        let ip = use_part_in::<InputParts>(registry, "v09.search").expect("input in parts store");
        ip.set_value("updated").expect("set_value via InputParts");
        assert_eq!(query_sig.get_untracked(), "updated");
    });
}

#[cfg(all(feature = "ipc-unix", unix))]
#[test]
fn ipc_host_approval_policy_blocks_remote_self_approval_until_host_approves() {
    use nsh_ui_agent::ipc::{IpcClient, IpcId, IpcRequest};
    use nsh_ui_sdk::{
        AgentIpcOptions, AgentScope, ButtonPartsConfig, host_approval_confirm_policy,
        start_agent_ipc, use_agent_root, use_button_parts, with_agent_scope,
    };
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::time::Duration;

    let presses = Arc::new(AtomicUsize::new(0));
    let pw = Arc::clone(&presses);
    let harness = nsh_ui_sdk::AgentCoreHarness::mount(move || {
        let _root = use_agent_root();
        with_agent_scope(AgentScope::section("Governance"), move || {
            let btn = use_button_parts(
                ButtonPartsConfig::new("gov.purge", "Purge Cluster", move || {
                    pw.fetch_add(1, Ordering::SeqCst);
                    Ok(())
                })
                .confirm("Purge production cluster?"),
            );
            btn.bind_trigger(nsh_core::prelude::view())
        })
    });

    let sock = std::env::temp_dir().join(format!(
        "nsh-oob-approval-{}-{}.sock",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos()
    ));
    let _ = std::fs::remove_file(&sock);

    let registry = harness.registry().clone();
    let (server, receiver) = start_agent_ipc(
        registry.clone(),
        AgentIpcOptions {
            socket_path: Some(sock.clone()),
            exposure: nsh_ui_sdk::IpcExposurePolicy::Always,
            allow_decision: Some(host_approval_confirm_policy()),
            ..Default::default()
        },
    )
    .expect("start_agent_ipc");

    let client_sock = sock.clone();
    let reg_for_host = registry.clone();
    let client_handle = std::thread::spawn(move || {
        let mut client = IpcClient::connect(&client_sock, Duration::from_secs(3)).unwrap();
        // 1. Remote agent tries to trigger confirm-gated action -> pending-approval, no confirmToken.
        let r1 = client
            .send(&IpcRequest::new(
                IpcId::Number(1),
                "act",
                json!({ "steps": [{ "ref": "gov.purge", "action": "press" }] }),
            ))
            .unwrap();
        assert!(r1.ok);
        let step1 = &r1.result.as_ref().unwrap()["results"][0];
        assert_eq!(step1["error"], "pending-approval");
        assert!(step1.get("confirmToken").is_none());
        let approval_id = step1["approvalId"].as_str().unwrap().to_string();

        // 2. Remote agent tries to self-approve by echoing approvalId -> still pending-approval!
        let r2 = client
            .send(&IpcRequest::new(
                IpcId::Number(2),
                "act",
                json!({ "steps": [{ "ref": "gov.purge", "action": "press", "approvalId": approval_id }] }),
            ))
            .unwrap();
        let step2 = &r2.result.as_ref().unwrap()["results"][0];
        assert_eq!(step2["error"], "pending-approval");

        // 3. Host explicitly approves out-of-band.
        assert!(reg_for_host.approve_request(&approval_id));

        // 4. Remote agent retries once -> succeeds.
        let r3 = client
            .send(&IpcRequest::new(
                IpcId::Number(3),
                "act",
                json!({ "steps": [{ "ref": "gov.purge", "action": "press", "approvalId": approval_id }] }),
            ))
            .unwrap();
        let step3 = &r3.result.as_ref().unwrap()["results"][0];
        assert_eq!(step3["ok"], true);

        // 5. Replaying same approvalId -> confirmation-denied.
        let r4 = client
            .send(&IpcRequest::new(
                IpcId::Number(4),
                "act",
                json!({ "steps": [{ "ref": "gov.purge", "action": "press", "approvalId": approval_id }] }),
            ))
            .unwrap();
        let step4 = &r4.result.as_ref().unwrap()["results"][0];
        assert_eq!(step4["error"], "confirmation-denied");
    });

    // Pump 4 IPC requests on the engine thread.
    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    let mut handled = 0usize;
    while handled < 4 && std::time::Instant::now() < deadline {
        if receiver.pump_one(Duration::from_millis(50)) {
            handled += 1;
        }
    }
    client_handle.join().expect("client thread");
    assert_eq!(presses.load(Ordering::SeqCst), 1);

    server.shutdown();
    let _ = std::fs::remove_file(&sock);
    drop(harness);
}

#[test]
fn parts_expose_pending_and_error_state_keys_for_snapshot_and_expect() {
    use nsh_core::element::ParentElement;
    use nsh_ui_sdk::{
        AgentCoreHarness, AgentScope, AgentSnapshotOptions, AgentStep, ButtonPartsConfig,
        InputPartsConfig, SelectPartsConfig, use_button_parts, use_input_parts, use_select_parts,
        with_agent_scope,
    };

    let (mut harness, (pending_sig, err_sig)) = AgentCoreHarness::mount_with(|| {
        let email = signal("bad".to_string());
        let pending = signal(true);
        let error = signal(Some("Invalid email".to_string()));
        let tier = signal("pro".to_string());

        let root = with_agent_scope(AgentScope::section("Profile"), move || {
            let input = use_input_parts(
                InputPartsConfig::new(
                    "profile.email",
                    "Email",
                    move || email.get(),
                    move |v| {
                        email.set(v.to_string());
                        if v.contains('@') {
                            error.set(None);
                        }
                        Ok(())
                    },
                )
                .pending_fn(move || pending.get())
                .error_fn(move || error.get()),
            );
            let btn = use_button_parts(
                ButtonPartsConfig::new("profile.save", "Save", move || {
                    pending.set(false);
                    Ok(())
                })
                .pending_fn(move || pending.get()),
            );
            let sel = use_select_parts(
                SelectPartsConfig::new(
                    "profile.tier",
                    "Tier",
                    vec![
                        nsh_ui_agent::AgentItem::new("free", "Free"),
                        nsh_ui_agent::AgentItem::new("pro", "Pro"),
                    ],
                    move || Some(tier.get()),
                    move |v| {
                        tier.set(v.to_string());
                        Ok(())
                    },
                )
                .error_fn(move || error.get()),
            );
            nsh_core::prelude::view()
                .child(input.bind_input_with_test_id(nsh_core::prelude::view()))
                .child(btn.bind_trigger_with_test_id(nsh_core::prelude::view()))
                .child(sel.bind_group_with_test_id(nsh_core::prelude::view()))
        });
        (root, (pending, error))
    });

    harness.with_agent(move |registry| {
        let snap = registry.snapshot(&AgentSnapshotOptions::default());
        let email_comp = snap
            .iter()
            .find(|c| c.label.as_deref() == Some("Email"))
            .unwrap();
        assert_eq!(email_comp.test_id.as_deref(), Some("profile.email"));
        assert_eq!(email_comp.state.get("pending"), Some(&json!(true)));
        assert_eq!(email_comp.state.get("error"), Some(&json!("Invalid email")));
        let save_comp = snap
            .iter()
            .find(|c| c.label.as_deref() == Some("Save"))
            .unwrap();
        assert_eq!(save_comp.test_id.as_deref(), Some("profile.save"));
        let tier_comp = snap
            .iter()
            .find(|c| c.label.as_deref() == Some("Tier"))
            .unwrap();
        assert_eq!(tier_comp.test_id.as_deref(), Some("profile.tier"));

        // `expect` asserts pending=true and error="Invalid email"
        let r1 = registry.act(
            &[AgentStep::new("profile.email", "expect")
                .with_arg(json!({ "pending": true, "error": "Invalid email" }))],
            None,
        );
        assert!(r1[0].ok, "expected initial pending/error match: {r1:?}");

        // Clear error via setValue and clear pending via Save press
        let r2 = registry.act(
            &[
                AgentStep::new("profile.email", "setValue").with_arg(json!("a@b.com")),
                AgentStep::new("profile.save", "press"),
                AgentStep::new("profile.email", "expect")
                    .with_arg(json!({ "pending": false, "error": null })),
                AgentStep::new("profile.tier", "expect").with_arg(json!({ "error": null })),
            ],
            None,
        );
        assert!(r2.iter().all(|r| r.ok), "expected cleared states: {r2:?}");

        // Omitted from snapshot when pending=false / error=None
        let snap2 = registry.snapshot(&AgentSnapshotOptions::default());
        let email_after = snap2
            .iter()
            .find(|c| c.label.as_deref() == Some("Email"))
            .unwrap();
        assert!(!email_after.state.contains_key("pending"));
        assert!(!email_after.state.contains_key("error"));
        assert!(!pending_sig.get_untracked());
        assert_eq!(err_sig.get_untracked(), None);
    });
}

#[test]
fn select_parts_on_clear_clears_selection_and_shares_test_id_with_use_part() {
    use nsh_core::element::ParentElement;
    use nsh_ui_sdk::{
        ActOptions, AgentCoreHarness, AgentStep, SelectParts, SelectPartsConfig, use_part,
        use_select_parts,
    };

    let selected_out = Arc::new(Mutex::new(None::<String>));
    let selected_w = Arc::clone(&selected_out);

    let mut harness = AgentCoreHarness::mount(move || {
        let selected = signal(None::<String>);
        let sw1 = Arc::clone(&selected_w);
        let sw2 = Arc::clone(&selected_w);
        let sel = use_select_parts(
            SelectPartsConfig::new(
                "filter.region",
                "Region",
                vec![
                    nsh_ui_agent::AgentItem::new("us", "US"),
                    nsh_ui_agent::AgentItem::new("eu", "EU"),
                ],
                move || selected.get(),
                move |v| {
                    selected.set(Some(v.to_string()));
                    *sw1.lock().unwrap() = Some(v.to_string());
                    Ok(())
                },
            )
            .on_clear(move || {
                selected.set(None);
                *sw2.lock().unwrap() = None;
                Ok(())
            }),
        )
        .with_test_id("region.picker");
        let ambient = use_part::<SelectParts>("filter.region").expect("ambient select part");
        sel.bind_group_with_test_id(nsh_core::element::view())
            .child(ambient.bind_option_with_test_id(nsh_core::element::view(), "eu", "EU"))
    });

    harness.with_agent(move |registry| {
        let snap = registry.snapshot(&nsh_ui_agent::AgentSnapshotOptions::default());
        let comp = snap
            .iter()
            .find(|c| c.label.as_deref() == Some("Region"))
            .expect("Region mounted");
        assert_eq!(comp.test_id.as_deref(), Some("region.picker"));

        let res = registry.act_batch(
            &[
                AgentStep::new("filter.region", "setValue").with_arg(json!("eu")),
                AgentStep::new("filter.region", "clearSelection"),
            ],
            ActOptions::default(),
        );
        assert!(res.ok, "select + clearSelection failed: {res:?}");
        assert_eq!(*selected_out.lock().unwrap(), None);
    });
}

#[test]
fn desktop_parts_slider_number_field_accordion_tree_and_command_palette_parity() {
    use nsh_core::prelude::{ParentElement, signal, view};
    use nsh_ui_behaviors::ListboxItem;
    use nsh_ui_sdk::{
        AccordionPartsConfig, AgentCoreHarness, CommandPaletteParts, CommandPalettePartsConfig,
        RangePartsConfig, TreeNode, TreeParts, TreePartsConfig, use_accordion_parts,
        use_command_palette_parts, use_number_field_parts, use_slider_parts, use_tree_parts,
    };

    let invoked = Arc::new(Mutex::new(Vec::<String>::new()));
    let invoked_cb = Arc::clone(&invoked);
    let tree_slot: Arc<Mutex<Option<TreeParts>>> = Arc::new(Mutex::new(None));
    let pal_slot: Arc<Mutex<Option<CommandPaletteParts>>> = Arc::new(Mutex::new(None));
    let tree_slot_w = Arc::clone(&tree_slot);
    let pal_slot_w = Arc::clone(&pal_slot);

    let mut harness = AgentCoreHarness::mount(move || {
        let vol = signal(95.0_f64);
        let qty = signal(2.0_f64);
        let acc = signal(Vec::<String>::new());
        let tree_exp = signal(Vec::<String>::new());
        let tree_sel = signal(None::<String>);
        let pal_open = signal(false);

        let slider = use_slider_parts(
            RangePartsConfig::from_signal("vol", "Volume", vol).bounds(0.0, 100.0, 10.0),
        );
        let num = use_number_field_parts(
            RangePartsConfig::from_signal("qty", "Quantity", qty).bounds(1.0, 10.0, 1.0),
        );
        let acc_parts = use_accordion_parts(
            AccordionPartsConfig::from_signal("faq", "FAQ", acc).multiple(true),
        );
        let tree = use_tree_parts(TreePartsConfig::from_signals(
            "files",
            "Files",
            vec![
                TreeNode::new("src", "src").has_children(true),
                TreeNode::new("main", "main.rs").parent("src"),
            ],
            tree_exp,
            tree_sel,
        ));
        let palette = use_command_palette_parts(CommandPalettePartsConfig::from_signal(
            "cmd",
            "Command Palette",
            pal_open,
            vec![
                ListboxItem::new("open-settings".to_string(), "Open Settings"),
                ListboxItem::new("git-push".to_string(), "Git Push"),
            ],
            move |cmd| invoked_cb.lock().unwrap().push(cmd.to_string()),
        ));
        let root = view()
            .child(slider.bind_thumb(view()))
            .child(num.bind_input(view()))
            .child(acc_parts.bind_root(
                view().child(acc_parts.bind_panel(view(), "FAQ Panel")),
                "FAQ",
            ))
            .child(tree.bind_root(view().child(tree.bind_item(view(), "src", "src")), "Files"));
        *tree_slot_w.lock().unwrap() = Some(tree);
        *pal_slot_w.lock().unwrap() = Some(palette);

        root
    });

    let tree_parts = tree_slot.lock().unwrap().clone().expect("tree mounted");
    let palette_parts = pal_slot.lock().unwrap().clone().expect("palette mounted");

    harness.with_agent(move |registry| {
        // 1. Slider increment clamps 95 + 10 -> 100; NumberField decrements 2 - 1 -> 1.
        let r1 = registry.act_batch(
            &[
                AgentStep::new("vol", "increment"),
                AgentStep::new("qty", "decrement"),
                AgentStep::new("faq", "expand").with_arg(json!("billing")),
                AgentStep::new("faq", "expand").with_arg(json!("security")),
                AgentStep::new("files", "expand").with_arg(json!("src")),
                AgentStep::new("files", "select").with_arg(json!("main")),
                AgentStep::new("cmd", "open"),
                AgentStep::new("cmd", "setQuery").with_arg(json!("gp")),
                AgentStep::new("cmd", "select").with_arg(json!("git-push")),
            ],
            ActOptions::default(),
        );
        assert!(r1.ok, "desktop parts act_batch failed: {r1:?}");

        let snap = registry.snapshot(&nsh_ui_agent::AgentSnapshotOptions::default());
        let vol = snap
            .iter()
            .find(|c| c.label.as_deref() == Some("Volume"))
            .unwrap();
        assert_eq!(vol.state.get("value"), Some(&json!(100.0)));
        assert_eq!(vol.state.get("min"), Some(&json!(0.0)));
        assert_eq!(vol.state.get("max"), Some(&json!(100.0)));
        assert_eq!(vol.state.get("step"), Some(&json!(10.0)));

        let qty = snap
            .iter()
            .find(|c| c.label.as_deref() == Some("Quantity"))
            .unwrap();
        assert_eq!(qty.state.get("value"), Some(&json!(1.0)));

        let faq = snap
            .iter()
            .find(|c| c.label.as_deref() == Some("FAQ"))
            .unwrap();
        assert_eq!(
            faq.state.get("expanded"),
            Some(&json!(["billing", "security"]))
        );

        let files = snap
            .iter()
            .find(|c| c.label.as_deref() == Some("Files"))
            .unwrap();
        assert_eq!(files.state.get("selected"), Some(&json!("main")));

        // Tree keyboard semantics: ArrowLeft on leaf jumps focus to parent.
        assert_eq!(tree_parts.handle_arrow_left("main").as_deref(), Some("src"));
        assert_eq!(tree_parts.handle_arrow_left("src").as_deref(), Some("src"));
        assert!(!tree_parts.is_node_visible("main"));
        assert_eq!(tree_parts.handle_arrow_right("src").as_deref(), Some("src"));
        assert!(tree_parts.is_node_visible("main"));

        // CommandPalette invoked "git-push" and closed cleanly.
        assert_eq!(*invoked.lock().unwrap(), vec!["git-push".to_string()]);
        assert!(!palette_parts.is_open());
    });
}

#[test]
fn popover_tooltip_and_table_parts_support_sorting_selection_and_agent_bridge() {
    use nsh_core::prelude::{ParentElement, signal, view};
    use nsh_ui_behaviors::SelectionMode;
    use nsh_ui_sdk::{
        AgentCoreHarness, PopoverPartsConfig, SortDirection, TableParts, TablePartsConfig,
        TableRowMeta, TooltipPartsConfig, use_popover_parts, use_table_parts, use_tooltip_parts,
    };

    let table_slot: Arc<Mutex<Option<TableParts>>> = Arc::new(Mutex::new(None));
    let table_slot_w = Arc::clone(&table_slot);

    let mut harness = AgentCoreHarness::mount(move || {
        let pop_open = signal(false);
        let tip_open = signal(false);
        let pop = use_popover_parts(PopoverPartsConfig::from_signal(
            "pop.info",
            "Build Info",
            pop_open,
        ));
        let tip = use_tooltip_parts(TooltipPartsConfig::from_signal(
            "tip.help",
            "Help Hint",
            "Press Cmd+K to search",
            tip_open,
        ));
        let tbl = use_table_parts(
            TablePartsConfig::new(
                "jobs.table",
                "Jobs Table",
                vec![
                    TableRowMeta::new("r1", "Build macOS"),
                    TableRowMeta::new("r2", "Sign Binary").disabled(true),
                    TableRowMeta::new("r3", "Publish"),
                ],
            )
            .interactive_grid(true)
            .selection_mode(SelectionMode::Multiple),
        );
        let root = view()
            .child(pop.bind_trigger(view()))
            .child(pop.bind_content(view()))
            .child(tip.bind_content(view()))
            .child(
                tbl.bind_root(
                    view()
                        .child(tbl.bind_row_group(view().child(tbl.bind_column_header(
                            view(),
                            "name",
                            "Name",
                        ))))
                        .child(tbl.bind_row_group(view().child(tbl.bind_row(
                            view().child(tbl.bind_cell(view())),
                            "r1",
                            "Build macOS",
                        )))),
                ),
            );
        *table_slot_w.lock().unwrap() = Some(tbl);
        root
    });

    let tbl_parts = table_slot.lock().unwrap().clone().expect("table mounted");
    harness.with_agent(move |registry| {
        let res = registry.act_batch(
            &[
                AgentStep::new("pop.info", "open"),
                AgentStep::new("tip.help", "open"),
                AgentStep::new("jobs.table", "sort")
                    .with_arg(json!("name"))
                    .with_arg(json!("desc")),
                AgentStep::new("jobs.table", "toggleRow").with_arg(json!("r1")),
                AgentStep::new("jobs.table", "toggleRow").with_arg(json!("r3")),
            ],
            ActOptions::default(),
        );
        assert!(res.ok, "overlay/table act_batch failed: {res:?}");

        let snap = registry.snapshot(&nsh_ui_agent::AgentSnapshotOptions::default());
        let pop = snap
            .iter()
            .find(|c| c.label.as_deref() == Some("Build Info"))
            .unwrap();
        assert_eq!(pop.state.get("open"), Some(&json!(true)));

        let tip = snap
            .iter()
            .find(|c| c.label.as_deref() == Some("Help Hint"))
            .unwrap();
        assert_eq!(tip.state.get("open"), Some(&json!(true)));
        assert_eq!(tip.text, Some(vec!["Press Cmd+K to search".to_string()]));

        let tbl = snap
            .iter()
            .find(|c| c.label.as_deref() == Some("Jobs Table"))
            .unwrap();
        assert_eq!(tbl.state.get("sortBy"), Some(&json!("name")));
        assert_eq!(tbl.state.get("sortDirection"), Some(&json!("desc")));
        assert_eq!(tbl.state.get("selectedRows"), Some(&json!(["r1", "r3"])));
        assert_eq!(tbl.state.get("rowCount"), Some(&json!(3)));

        // Disabled row selection is rejected cleanly.
        let bad = registry.act(
            &[AgentStep::new("jobs.table", "selectRow").with_arg(json!("r2"))],
            None,
        );
        assert!(!bad[0].ok);

        // Sort cycle asc -> desc -> none works through Parts API too.
        tbl_parts.toggle_sort("status").unwrap();
        assert_eq!(tbl_parts.sort_by().as_deref(), Some("status"));
        assert_eq!(tbl_parts.sort_direction(), Some(SortDirection::Asc));
        tbl_parts.toggle_sort("status").unwrap();
        assert_eq!(tbl_parts.sort_direction(), Some(SortDirection::Desc));
        tbl_parts.toggle_sort("status").unwrap();
        assert_eq!(tbl_parts.sort_by(), None);
        assert_eq!(tbl_parts.sort_direction(), None);
    });
}
