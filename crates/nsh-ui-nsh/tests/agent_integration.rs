use std::cell::RefCell;
use std::collections::BTreeMap;
use std::rc::Rc;
use std::sync::{Arc, Mutex};

use nsh_core::element::{Runtime, create_root};
use nsh_core::prelude::signal;
use nsh_ui_nsh::{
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
                nsh_ui_nsh::ActOptions::default(),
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
                    nsh_ui_nsh::ActOptions {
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
                nsh_ui_nsh::ActOptions::default(),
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
                    nsh_ui_nsh::ActOptions {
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

nsh_ui_nsh::agent_choice! {
    ViewDensity {
        Compact => ("compact", "Compact"),
        Comfortable => ("comfortable", "Comfortable"),
    }
}

#[test]
fn view_local_hooks_agent_choice_and_observe_dedupe() {
    with_runtime(|| {
        let registry = AgentRegistry::new();
        let recorded = Arc::new(Mutex::new(Vec::<nsh_ui_nsh::ObservedChange>::new()));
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

        let _h_choice = nsh_ui_nsh::use_agent_choice("tabs", "Density", density).unwrap();
        let _h_sw = nsh_ui_nsh::use_agent_switch("Auto Save", enabled).unwrap();
        let _h_in = nsh_ui_nsh::use_agent_input("Workspace Name", text).unwrap();
        let _h_btn = nsh_ui_nsh::use_agent_action("Apply Now", move || {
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
            nsh_ui_nsh::ActOptions::default(),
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
    let (server, receiver) = nsh_ui_nsh::start_agent_ipc(
        registry,
        nsh_ui_nsh::AgentIpcOptions {
            socket_path: Some(sock.clone()),
            timeout: Some(std::time::Duration::from_millis(40)),
            ..Default::default()
        },
    )
    .unwrap();

    // Send IPC request while nobody is pumping `receiver` yet -> dispatcher hits 40ms timeout.
    let err_resp = nsh_ui_nsh::nsh_ui_agent::ipc::send_request(
        &sock,
        &nsh_ui_nsh::nsh_ui_agent::ipc::IpcRequest::new(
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
    use nsh_ui_nsh::{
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
                                nsh_ui_nsh::register_mapped_signal_control(
                                    nsh_ui_nsh::MappedSignalControl::from_choice(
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
                nsh_ui_nsh::register_signal_control(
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
    use nsh_ui_nsh::{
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
fn inline_disclosure_layer_handles_off_page_reveal_and_layer_dismiss() {
    use nsh_core::prelude::*;
    use nsh_ui_nsh::{
        AgentDisclosureLayerOptions, LayerDismissReason, OffPageDescriptor, provide_layer_stack,
        use_agent_disclosure_layer,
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

            let _handle = use_agent_disclosure_layer(
                "inline.prefs",
                "Preferences Modal",
                open,
                move |next| {
                    callback_count_setter.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                    open.set(next);
                },
                vec![
                    OffPageDescriptor::new("input")
                        .id("inline.prefs.endpoint")
                        .label("API Endpoint"),
                ],
                AgentDisclosureLayerOptions::new()
                    .component("dialog")
                    .section("Preferences"),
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
    use nsh_ui_nsh::{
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
                    allow_decision: Some(&|_| AllowDecision::RequireConfirmation),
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
                    allow_decision: Some(&|_| AllowDecision::RequireConfirmation),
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
