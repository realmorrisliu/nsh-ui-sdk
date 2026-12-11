use std::collections::BTreeMap;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use nsh_ui_agent::{
    ActOptions, ActionOutcome, AgentErrorCode, AgentItem, AgentQueryOptions, AgentRegistry,
    AgentRevealBinding, AgentScopeMeta, AgentSnapshotOptions, AgentStep, ChangeSource,
    ComponentDescriptor, RegistrationGuard, current_change_source, with_source,
};
use serde_json::{Value, json};

fn map_of(pairs: &[(&str, Value)]) -> BTreeMap<String, Value> {
    pairs
        .iter()
        .map(|(k, v)| ((*k).to_string(), v.clone()))
        .collect()
}

#[test]
fn scope_meta_merge_joins_sections_and_chains_reveals() {
    let outer = AgentScopeMeta {
        section: Some("Settings".to_string()),
        row: None,
        secret: Some(true),
        hidden: None,
        confirm: Some("Outer confirm".to_string()),
        reveal: Some(AgentRevealBinding::new("c1", "billing")),
        reveals: Vec::new(),
    };
    let inner = AgentScopeMeta {
        section: Some("Billing".to_string()),
        row: Some("row-a".to_string()),
        secret: None,
        hidden: Some(false),
        confirm: None,
        reveal: Some(AgentRevealBinding::new("c2", true)),
        reveals: Vec::new(),
    };

    let merged = outer.merge(&inner);
    assert_eq!(merged.section.as_deref(), Some("Settings > Billing"));
    assert_eq!(merged.secret, Some(true));
    assert_eq!(merged.hidden, Some(false));
    assert_eq!(merged.confirm.as_deref(), Some("Outer confirm"));
    assert_eq!(merged.reveals.len(), 2);
    assert_eq!(merged.reveals[0].revealer, "c1");
    assert_eq!(merged.reveals[1].revealer, "c2");
    assert_eq!(merged.reveal.as_ref().unwrap().revealer, "c2");
}

#[test]
fn nested_revealers_expand_outermost_to_innermost_and_cascade_purge() {
    let registry = AgentRegistry::new();
    let outer_tab = Arc::new(Mutex::new("a".to_string()));
    let inner_open = Arc::new(Mutex::new(false));
    let leaf_val = Arc::new(Mutex::new("init".to_string()));

    let inner_guard: Arc<Mutex<Option<RegistrationGuard>>> = Arc::new(Mutex::new(None));
    let leaf_guard: Arc<Mutex<Option<RegistrationGuard>>> = Arc::new(Mutex::new(None));

    let mount_leaf = {
        let registry = registry.clone();
        let leaf_val = Arc::clone(&leaf_val);
        let leaf_guard = Arc::clone(&leaf_guard);
        Arc::new(move |open: bool| {
            leaf_guard.lock().unwrap().take();
            if open {
                let lv_r = Arc::clone(&leaf_val);
                let lv_w = Arc::clone(&leaf_val);
                let g = registry.register(
                    ComponentDescriptor::new("text-field")
                        .label("Deep Input")
                        .scope(
                            AgentScopeMeta {
                                reveal: Some(AgentRevealBinding::new("c1", "a")),
                                ..Default::default()
                            }
                            .merge(&AgentScopeMeta {
                                reveal: Some(AgentRevealBinding::new("c2", true)),
                                ..Default::default()
                            }),
                        )
                        .state_fn(move || map_of(&[("value", json!(lv_r.lock().unwrap().clone()))]))
                        .action("setValue", move |args| {
                            if let Some(s) = args.first().and_then(Value::as_str) {
                                *lv_w.lock().unwrap() = s.to_string();
                            }
                            ActionOutcome::Ok
                        }),
                );
                *leaf_guard.lock().unwrap() = Some(g);
            }
        })
    };

    let mount_inner = {
        let registry = registry.clone();
        let inner_open = Arc::clone(&inner_open);
        let inner_guard = Arc::clone(&inner_guard);
        let mount_leaf = Arc::clone(&mount_leaf);
        Arc::new(move |tab: &str| {
            mount_leaf(false);
            inner_guard.lock().unwrap().take();
            if tab == "a" {
                let io_r = Arc::clone(&inner_open);
                let io_w = Arc::clone(&inner_open);
                let ml = Arc::clone(&mount_leaf);
                let g = registry.register(
                    ComponentDescriptor::new("collapsible")
                        .label("Advanced")
                        .reveals(true)
                        .reveal_by("c1", "a")
                        .state_fn(move || map_of(&[("open", json!(*io_r.lock().unwrap()))]))
                        .action("setOpen", move |args| {
                            if let Some(b) = args.first().and_then(Value::as_bool) {
                                *io_w.lock().unwrap() = b;
                                ml(b);
                            }
                            ActionOutcome::Ok
                        }),
                );
                *inner_guard.lock().unwrap() = Some(g);
                if *inner_open.lock().unwrap() {
                    mount_leaf(true);
                }
            }
        })
    };

    let ot_r = Arc::clone(&outer_tab);
    let ot_w = Arc::clone(&outer_tab);
    let mi = Arc::clone(&mount_inner);
    let outer_guard = registry.register(
        ComponentDescriptor::new("tabs")
            .label("Outer Tabs")
            .reveals(true)
            .state_fn(move || map_of(&[("value", json!(ot_r.lock().unwrap().clone()))]))
            .action("setValue", move |args| {
                let next = args
                    .first()
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string();
                *ot_w.lock().unwrap() = next.clone();
                mi(&next);
                ActionOutcome::Ok
            }),
    );
    assert_eq!(outer_guard.ref_id(), "c1");

    // Mount tab "a", open collapsible, mount leaf -> refs c1, c2, c3.
    mount_inner("a");
    let open_res = registry.act(&[AgentStep::new("c2", "open")], None);
    assert!(open_res[0].ok);
    assert_eq!(registry.snapshot(&AgentSnapshotOptions::default()).len(), 3);

    // Switch outer tab away to "b": both c2 and c3 become offPage.
    let sw = registry.act(&[AgentStep::new("c1", "select").with_arg("b")], None);
    assert!(sw[0].ok);
    let live_only = registry.snapshot(&AgentSnapshotOptions {
        section: None,
        include_off_page: Some(false),
        limit: None,
    });
    assert_eq!(live_only.len(), 1);

    // Act directly on offPage c3 ("Deep Input"): expands c1 -> "a", then c2 -> true, then sets value!
    let act_leaf = registry.act(
        &[AgentStep::new("Deep Input", "setValue").with_arg("updated")],
        None,
    );
    assert!(act_leaf[0].ok);
    assert_eq!(act_leaf[0].r#ref, "c3");
    assert_eq!(*outer_tab.lock().unwrap(), "a");
    assert!(*inner_open.lock().unwrap());
    assert_eq!(*leaf_val.lock().unwrap(), "updated");

    // Switch away again, then tear down outer tabs -> cascade purge removes c2 and c3.
    registry.act(&[AgentStep::new("c1", "select").with_arg("b")], None);
    drop(outer_guard);
    assert!(
        registry
            .snapshot(&AgentSnapshotOptions::default())
            .is_empty()
    );
}

#[test]
fn settle_hook_and_within_query_on_offpage_and_idempotent_clear() {
    let registry = AgentRegistry::new();
    let settles = Arc::new(AtomicUsize::new(0));
    let settles_hook = Arc::clone(&settles);
    registry.set_settle_hook(move || {
        settles_hook.fetch_add(1, Ordering::SeqCst);
    });

    let tab_val = Arc::new(Mutex::new("tab1".to_string()));
    let tv_r = Arc::clone(&tab_val);
    let _tabs = registry.register(
        ComponentDescriptor::new("tabs")
            .label("Tabs")
            .reveals(true)
            .state_fn(move || map_of(&[("value", json!(tv_r.lock().unwrap().clone()))]))
            .action("setValue", |_| ActionOutcome::Ok),
    );

    // Register a combobox under tab1 with 30 items, then drop it so it goes offPage.
    let items: Vec<AgentItem> = (1..=30)
        .map(|i| AgentItem::new(format!("id-{i}"), format!("Item {i}")))
        .collect();
    let combo = registry.register(
        ComponentDescriptor::new("combobox")
            .label("OffPage Combo")
            .reveal_by("c1", "tab1")
            .items(items)
            .state(map_of(&[("value", json!(""))]))
            .action("clear", |_| ActionOutcome::Ok),
    );
    let combo_ref = combo.ref_id().to_string();

    // Test idempotent clear when already empty + per-call settle hook.
    let per_call_settles = Arc::new(AtomicUsize::new(0));
    let pcs = Arc::clone(&per_call_settles);
    let settle_cb = move || {
        pcs.fetch_add(1, Ordering::SeqCst);
    };
    let clear_res = registry.act_with_options(
        &[AgentStep::new(&combo_ref, "clear")],
        ActOptions {
            allow: None,
            settle: Some(&settle_cb),
            ..Default::default()
        },
    );
    assert!(clear_res[0].ok);
    assert_eq!(per_call_settles.load(Ordering::SeqCst), 1);
    assert_eq!(settles.load(Ordering::SeqCst), 1);

    // Drop combo -> transitions to offPage. Query `within` still searches uncapped 30 items.
    drop(combo);
    let q = registry.query(&AgentQueryOptions {
        within: Some("OffPage Combo".to_string()),
        text: Some("29".to_string()),
        ..Default::default()
    });
    assert_eq!(q.components.len(), 1);
    assert!(q.components[0].is_off_page());
    let found_items = q.items.unwrap();
    assert_eq!(found_items.len(), 1);
    assert_eq!(found_items[0].value, "id-29");

    // Excluded when includeOffPage is false.
    let q_excluded = registry.query(&AgentQueryOptions {
        within: Some("OffPage Combo".to_string()),
        include_off_page: Some(false),
        ..Default::default()
    });
    assert!(q_excluded.components.is_empty());
    assert!(q_excluded.items.unwrap().is_empty());
}

#[test]
fn with_source_sets_and_restores_ambient_source() {
    assert_eq!(current_change_source(), None);
    with_source(ChangeSource::Agent, || {
        assert_eq!(current_change_source(), Some(ChangeSource::Agent));
        with_source(ChangeSource::Keyboard, || {
            assert_eq!(current_change_source(), Some(ChangeSource::Keyboard));
        });
        assert_eq!(current_change_source(), Some(ChangeSource::Agent));
    });
    assert_eq!(current_change_source(), None);
}

#[test]
fn custom_error_and_stateless_button_actions() {
    let registry = AgentRegistry::new();
    let clicks = Arc::new(AtomicUsize::new(0));
    let clicks_w = Arc::clone(&clicks);
    let _btn = registry.register(
        ComponentDescriptor::new("button")
            .label("Submit")
            .action("press", move |_| {
                clicks_w.fetch_add(1, Ordering::SeqCst);
                ActionOutcome::Ok
            })
            .action("fail", |_| ActionOutcome::Error("boom".to_string())),
    );

    let res = registry.act(
        &[
            AgentStep::new("Submit", "press"),
            AgentStep::new("Submit", "fail"),
        ],
        None,
    );
    assert!(res[0].ok);
    assert_eq!(clicks.load(Ordering::SeqCst), 1);
    assert!(!res[1].ok);
    assert_eq!(
        res[1].error,
        Some(AgentErrorCode::Other("boom".to_string()))
    );
}

#[test]
fn action_with_context_provides_id_ref_emit_change_and_emit_commit() {
    let registry = AgentRegistry::new();
    let observed = Arc::new(Mutex::new(Vec::new()));
    let observed_sink = Arc::clone(&observed);
    let _obs = registry.observe(
        move |change| {
            observed_sink.lock().unwrap().push(change.clone());
        },
        nsh_ui_agent::ObserveOptions::default(),
    );

    let mode = Arc::new(Mutex::new("split".to_string()));
    let mode_r = Arc::clone(&mode);
    let mode_w = Arc::clone(&mode);
    let seen_ctx = Arc::new(Mutex::new(None::<(String, String)>));
    let seen_ctx_w = Arc::clone(&seen_ctx);

    // No explicit `.id(...)` and no cloned `AgentRegistry` needed!
    let guard = registry.register(
        ComponentDescriptor::new("tabs")
            .label("Stage Mode")
            .state_fn(move || map_of(&[("value", json!(mode_r.lock().unwrap().clone()))]))
            .action_with_context("setValue", move |ctx, args| {
                let next = args
                    .first()
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string();
                let mut current = mode_w.lock().unwrap();
                let prev = current.clone();
                *current = next.clone();
                drop(current);
                *seen_ctx_w.lock().unwrap() =
                    Some((ctx.id().to_string(), ctx.ref_id().to_string()));
                ctx.emit_change("value", json!(next), json!(prev), "domain-action");
                ActionOutcome::Ok
            })
            .action("reset", |_| ActionOutcome::Ok),
    );

    // Verify insertion order when mixing `action_with_context` and `action`.
    let snap = registry.snapshot(&AgentSnapshotOptions::default());
    assert_eq!(snap[0].actions, vec!["setValue", "reset"]);

    let res = registry.act(
        &[AgentStep::new("Stage Mode", "select").with_arg("immersive")],
        None,
    );
    assert!(res[0].ok);
    assert_eq!(*mode.lock().unwrap(), "immersive");
    assert_eq!(
        *seen_ctx.lock().unwrap(),
        Some((guard.id().to_string(), guard.ref_id().to_string()))
    );

    let events = observed.lock().unwrap();
    assert_eq!(events.len(), 1);
    assert_eq!(events[0].id, guard.id());
    assert_eq!(events[0].r#ref, guard.ref_id());
    assert_eq!(events[0].key, "value");
    assert_eq!(events[0].previous, json!("split"));
    assert_eq!(events[0].value, json!("immersive"));
    assert_eq!(events[0].reason, "domain-action");
    assert_eq!(events[0].source, ChangeSource::Agent);

    // Commit-only uncontrolled control satisfies settle verification via `ctx.emit_commit()`.
    let _commit_only = registry.register(
        ComponentDescriptor::new("input")
            .label("Commit Only")
            .state(map_of(&[("value", json!("initial"))]))
            .action_with_context("setValue", |ctx, _args| {
                ctx.emit_commit();
                ActionOutcome::Ok
            }),
    );
    let commit_res = registry.act(
        &[AgentStep::new("Commit Only", "setValue").with_arg("next")],
        None,
    );
    assert!(commit_res[0].ok, "emit_commit should satisfy verification");
}

#[test]
fn target_lookup_resolves_ref_then_label_then_id_fallback() {
    let registry = AgentRegistry::new();

    let tab_val = Arc::new(Mutex::new("inbox".to_string()));
    let tab_r = Arc::clone(&tab_val);
    let tab_w = Arc::clone(&tab_val);
    let panel_val = Arc::new(Mutex::new(false));
    let panel_guard: Arc<Mutex<Option<RegistrationGuard>>> = Arc::new(Mutex::new(None));

    let mount_panel = {
        let registry = registry.clone();
        let panel_val = Arc::clone(&panel_val);
        let panel_guard = Arc::clone(&panel_guard);
        Arc::new(move |tab: &str| {
            panel_guard.lock().unwrap().take();
            if tab == "settings" {
                let pv_r = Arc::clone(&panel_val);
                let pv_w = Arc::clone(&panel_val);
                let g = registry.register(
                    ComponentDescriptor::new("switch")
                        .id("m3.settings.compact")
                        .label("Compact Layout")
                        .reveal_by("m3.workspace.tabs", "settings")
                        .state_fn(move || map_of(&[("checked", json!(*pv_r.lock().unwrap()))]))
                        .action("setChecked", move |args| {
                            if let Some(b) = args.first().and_then(Value::as_bool) {
                                *pv_w.lock().unwrap() = b;
                            }
                            ActionOutcome::Ok
                        }),
                );
                *panel_guard.lock().unwrap() = Some(g);
            }
        })
    };

    let mp = Arc::clone(&mount_panel);
    let _tabs = registry.register(
        ComponentDescriptor::new("tabs")
            .id("m3.workspace.tabs")
            .label("Workspace Tabs")
            .reveals(true)
            .closed(true)
            .items(vec![
                AgentItem::new("inbox", "Inbox"),
                AgentItem::new("settings", "Settings"),
            ])
            .state_fn(move || map_of(&[("value", json!(tab_r.lock().unwrap().clone()))]))
            .action("setValue", move |args| {
                if let Some(s) = args.first().and_then(Value::as_str) {
                    *tab_w.lock().unwrap() = s.to_string();
                    mp(s);
                }
                ActionOutcome::Ok
            }),
    );

    // Hidden control with explicit id must remain unaddressable even via id fallback.
    let _hidden = registry.register(
        ComponentDescriptor::new("switch")
            .id("m3.internal.hidden")
            .label("Hidden Flag")
            .hidden(true)
            .state(map_of(&[("checked", json!(false))]))
            .action("setChecked", |_| ActionOutcome::Ok),
    );

    // 1. Live lookup by explicit `id` works in `act()` and `query({ within })`.
    let q = registry.query(&AgentQueryOptions {
        within: Some("m3.workspace.tabs".to_string()),
        text: Some("set".to_string()),
        ..Default::default()
    });
    assert_eq!(q.components.len(), 1);
    assert_eq!(q.components[0].ref_id(), "c1");
    assert_eq!(q.items.unwrap().len(), 1);

    let sw = registry.act(
        &[AgentStep::new("m3.workspace.tabs", "select").with_arg("settings")],
        None,
    );
    assert!(sw[0].ok);
    assert_eq!(sw[0].r#ref, "c1");
    assert_eq!(*tab_val.lock().unwrap(), "settings");

    // 2. Switch back to inbox so `m3.settings.compact` transitions to `offPage`,
    // then target it by explicit `id` -> auto-reveals and toggles!
    let back = registry.act(
        &[AgentStep::new("m3.workspace.tabs", "select").with_arg("inbox")],
        None,
    );
    assert!(back[0].ok);

    let act_off = registry.act(&[AgentStep::new("m3.settings.compact", "toggle")], None);
    assert!(
        act_off[0].ok,
        "offPage lookup by id failed: {:?}",
        act_off[0]
    );
    assert_eq!(*tab_val.lock().unwrap(), "settings");
    assert!(*panel_val.lock().unwrap());

    // 3. Hidden control cannot be addressed by explicit `id`.
    let hidden_res = registry.act(&[AgentStep::new("m3.internal.hidden", "toggle")], None);
    assert!(!hidden_res[0].ok);
    assert_eq!(hidden_res[0].error, Some(AgentErrorCode::NotFound));

    // 4. Precedence check: label match beats another component's explicit `id`.
    let label_hit = Arc::new(Mutex::new(false));
    let id_hit = Arc::new(Mutex::new(false));
    let lh = Arc::clone(&label_hit);
    let ih = Arc::clone(&id_hit);
    let _by_id_comp = registry.register(
        ComponentDescriptor::new("button")
            .id("shared-token")
            .label("Unrelated Label")
            .action("press", move |_| {
                *ih.lock().unwrap() = true;
                ActionOutcome::Ok
            }),
    );
    let _by_label_comp = registry.register(
        ComponentDescriptor::new("button")
            .id("distinct-id")
            .label("shared-token")
            .action("press", move |_| {
                *lh.lock().unwrap() = true;
                ActionOutcome::Ok
            }),
    );
    let prec = registry.act(&[AgentStep::new("shared-token", "press")], None);
    assert!(prec[0].ok);
    assert!(
        *label_hit.lock().unwrap(),
        "label match must precede id fallback"
    );
    assert!(!*id_hit.lock().unwrap());
}

#[test]
fn offpage_explicit_ids_do_not_hijack_sibling_refs_on_same_label() {
    let registry = AgentRegistry::new();
    let active_tab = Arc::new(Mutex::new("a".to_string()));
    let tab_r = Arc::clone(&active_tab);
    let tab_w = Arc::clone(&active_tab);

    let _tabs = registry.register(
        ComponentDescriptor::new("tabs")
            .id("nav-tabs")
            .label("Nav Tabs")
            .reveals(true)
            .state_fn(move || map_of(&[("value", json!(tab_r.lock().unwrap().clone()))]))
            .action("setValue", move |args| {
                if let Some(s) = args.first().and_then(Value::as_str) {
                    *tab_w.lock().unwrap() = s.to_string();
                }
                ActionOutcome::Ok
            }),
    );

    let child_a = registry.register(
        ComponentDescriptor::new("switch")
            .id("panel.a.flag")
            .label("Enable Feature")
            .scope(AgentScopeMeta {
                section: Some("Workspace".to_string()),
                reveal: Some(AgentRevealBinding::new("nav-tabs", json!("a"))),
                ..Default::default()
            })
            .state(map_of(&[("checked", json!(false))])),
    );
    let ref_a = child_a.ref_id().to_string();
    drop(child_a);

    // Mounting a DIFFERENT explicit ID with identical component/label/section must NOT reclaim `ref_a`.
    let child_b = registry.register(
        ComponentDescriptor::new("switch")
            .id("panel.b.flag")
            .label("Enable Feature")
            .scope(AgentScopeMeta {
                section: Some("Workspace".to_string()),
                reveal: Some(AgentRevealBinding::new("nav-tabs", json!("a"))),
                ..Default::default()
            })
            .state(map_of(&[("checked", json!(false))])),
    );
    assert_ne!(child_b.ref_id(), ref_a);

    // Remounting `panel.a.flag` still reclaims its original `ref_a`.
    let child_a_remounted = registry.register(
        ComponentDescriptor::new("switch")
            .id("panel.a.flag")
            .label("Enable Feature")
            .scope(AgentScopeMeta {
                section: Some("Workspace".to_string()),
                reveal: Some(AgentRevealBinding::new("nav-tabs", json!("a"))),
                ..Default::default()
            })
            .state(map_of(&[("checked", json!(false))])),
    );
    assert_eq!(child_a_remounted.ref_id(), ref_a);
}

#[test]
fn duplicate_explicit_id_and_label_bound_revealer_cascade_cleanup() {
    let registry = AgentRegistry::new();

    // 1. Registering duplicate live explicit ID replaces previous entry cleanly in snapshot().
    let _first = registry.register(
        ComponentDescriptor::new("button")
            .id("dup.btn")
            .label("Dup Button A")
            .action("press", |_| ActionOutcome::Ok),
    );
    let second = registry.register(
        ComponentDescriptor::new("button")
            .id("dup.btn")
            .label("Dup Button B")
            .action("press", |_| ActionOutcome::Ok),
    );
    let snap = registry.snapshot(&AgentSnapshotOptions::default());
    assert_eq!(snap.len(), 1);
    assert_eq!(snap[0].r#ref, second.ref_id());
    assert_eq!(snap[0].label.as_deref(), Some("Dup Button B"));

    // 2. Label-bound `revealer_target` cascades purge when the revealer unmounts.
    let tabs = registry.register(
        ComponentDescriptor::new("tabs")
            .id("tabs.by-id")
            .label("Label Bound Tabs")
            .reveals(true)
            .state(map_of(&[("value", json!("one"))]))
            .action("setValue", |_| ActionOutcome::Ok),
    );
    let child = registry.register(
        ComponentDescriptor::new("switch")
            .id("child.by-label-revealer")
            .label("Inner Switch")
            .scope(AgentScopeMeta {
                reveal: Some(AgentRevealBinding::new("Label Bound Tabs", json!("two"))),
                ..Default::default()
            })
            .state(map_of(&[("checked", json!(false))])),
    );
    let child_ref = child.ref_id().to_string();
    drop(child);

    // Retained offPage while revealer is mounted.
    assert!(
        registry
            .snapshot(&AgentSnapshotOptions::default())
            .iter()
            .any(|c| c.r#ref == child_ref && c.is_off_page())
    );

    // Dropping revealer purges the label-bound offPage stub cleanly.
    drop(tabs);
    assert!(
        !registry
            .snapshot(&AgentSnapshotOptions::default())
            .iter()
            .any(|c| c.r#ref == child_ref),
        "label-bound offPage child must be purged when revealer unmounts"
    );
}

#[test]
fn did_not_take_checks_exact_mutation_key_and_supports_action_pending() {
    let registry = AgentRegistry::new();
    let val = Arc::new(Mutex::new("initial".to_string()));
    let noise = Arc::new(Mutex::new(0u32));

    let val_r = Arc::clone(&val);
    let noise_r = Arc::clone(&noise);
    let noise_w = Arc::clone(&noise);

    // Rejects updating `value`, while mutating unrelated `noise` field.
    let _guarded = registry.register(
        ComponentDescriptor::new("input")
            .id("exact-key-input")
            .label("Exact Key Input")
            .state_fn(move || {
                map_of(&[
                    ("value", json!(val_r.lock().unwrap().clone())),
                    ("noise", json!(*noise_r.lock().unwrap())),
                ])
            })
            .action("setValue", move |_| {
                *noise_w.lock().unwrap() += 1;
                ActionOutcome::Ok
            }),
    );

    let [res] = registry
        .act(
            &[AgentStep::new("exact-key-input", "setValue").with_arg("rejected")],
            None,
        )
        .try_into()
        .unwrap();
    assert!(!res.ok);
    assert_eq!(res.error, Some(AgentErrorCode::DidNotTake));

    // Asynchronous `ActionOutcome::Pending` succeeds immediately without tripping `did-not-take`.
    let async_val = Arc::new(Mutex::new("before".to_string()));
    let av_r = Arc::clone(&async_val);
    let _async_ctrl = registry.register(
        ComponentDescriptor::new("input")
            .id("async-input")
            .label("Async Input")
            .state_fn(move || map_of(&[("value", json!(av_r.lock().unwrap().clone()))]))
            .action("setValue", |_| ActionOutcome::Pending),
    );
    let [async_res] = registry
        .act(
            &[AgentStep::new("async-input", "setValue").with_arg("after-async")],
            None,
        )
        .try_into()
        .unwrap();
    assert!(
        async_res.ok,
        "ActionOutcome::Pending must succeed: {async_res:?}"
    );
}

#[test]
fn two_phase_confirm_token_checks_tamper_expiry_mismatch_and_allow_decision() {
    use nsh_ui_agent::{
        AllowDecision, ConfirmTokenError, DEFAULT_CONFIRM_TOKEN_TTL, mint_confirm_token_at,
        verify_confirm_token_at,
    };
    use std::time::Duration;

    let registry = AgentRegistry::new();
    let presses = Arc::new(Mutex::new(0usize));
    let pw = Arc::clone(&presses);
    let _btn = registry.register(
        ComponentDescriptor::new("button")
            .id("danger-btn")
            .label("Delete Vault")
            .scope(AgentScopeMeta {
                confirm: Some("Delete vault permanently?".to_string()),
                ..Default::default()
            })
            .action("press", move |_| {
                *pw.lock().unwrap() += 1;
                ActionOutcome::Ok
            }),
    );

    let hook_calls = Arc::new(Mutex::new(Vec::<String>::new()));
    let hc = Arc::clone(&hook_calls);
    registry.set_confirm_request_hook(move |req, token| {
        hc.lock()
            .unwrap()
            .push(format!("{}:{}:{token}", req.r#ref, req.action));
    });

    // 1. RequireConfirmation via allow_decision mints a token and fires hook.
    let step = AgentStep::new("c1", "press");
    let decider = |_: &nsh_ui_agent::AgentActionRequest| AllowDecision::RequireConfirmation;
    let r1 = registry.act_batch(
        std::slice::from_ref(&step),
        ActOptions {
            allow_decision: Some(&decider),
            ..Default::default()
        },
    );
    assert!(!r1.ok);
    assert_eq!(r1.stopped_at, Some(0));
    assert_eq!(
        r1.results[0].error,
        Some(AgentErrorCode::ConfirmationRequired)
    );
    assert_eq!(
        r1.results[0].detail.as_deref(),
        Some("Delete vault permanently?")
    );
    let token = r1.results[0].confirm_token.clone().unwrap();
    assert_eq!(hook_calls.lock().unwrap().len(), 1);
    assert_eq!(*presses.lock().unwrap(), 0);

    // 2. Malformed or tampered token is rejected.
    let bad = registry.act(
        &[step.clone().with_confirm_token("not-a-valid-token")],
        None,
    );
    assert_eq!(bad[0].error, Some(AgentErrorCode::ConfirmationDenied));
    assert_eq!(
        bad[0].detail.as_deref(),
        Some("Malformed confirmation token")
    );

    let mut tampered = token.clone();
    let last = tampered.pop().unwrap();
    tampered.push(if last == '0' { '1' } else { '0' });
    let bad_mac = registry.act(&[step.clone().with_confirm_token(tampered)], None);
    assert_eq!(bad_mac[0].error, Some(AgentErrorCode::ConfirmationDenied));
    assert!(
        bad_mac[0]
            .detail
            .as_deref()
            .unwrap()
            .contains("does not match")
    );

    // 3. Valid token under RequireConfirmation executes action; explicit Deny overrides even valid token.
    let denied_decider = |_: &nsh_ui_agent::AgentActionRequest| AllowDecision::Deny;
    let r_deny = registry.act_batch(
        &[step.clone().with_confirm_token(token.clone())],
        ActOptions {
            allow_decision: Some(&denied_decider),
            ..Default::default()
        },
    );
    assert_eq!(
        r_deny.results[0].error,
        Some(AgentErrorCode::ConfirmationDenied)
    );
    assert_eq!(*presses.lock().unwrap(), 0);

    let r2 = registry.act_batch(
        &[step.clone().with_confirm_token(token.clone())],
        ActOptions {
            allow_decision: Some(&decider),
            ..Default::default()
        },
    );
    assert!(r2.ok);
    assert_eq!(*presses.lock().unwrap(), 1);

    // 3b. Replaying the exact same single-use token is rejected.
    let r_replay = registry.act_batch(
        &[step.clone().with_confirm_token(token)],
        ActOptions {
            allow_decision: Some(&decider),
            ..Default::default()
        },
    );
    assert!(!r_replay.ok);
    assert_eq!(
        r_replay.results[0].error,
        Some(AgentErrorCode::ConfirmationDenied)
    );
    assert_eq!(
        r_replay.results[0].detail.as_deref(),
        Some("Confirmation token has already been used")
    );
    assert_eq!(*presses.lock().unwrap(), 1);

    // 4. Deterministic expiry check via mint_confirm_token_at / verify_confirm_token_at.
    let req = nsh_ui_agent::AgentActionRequest {
        r#ref: "c1".to_string(),
        component: "button".to_string(),
        label: Some("Delete Vault".to_string()),
        section: None,
        action: "press".to_string(),
        args: vec![],
        confirm: Some("Delete vault permanently?".to_string()),
    };
    let test_key = b"deterministic-test-hmac-key-0123";
    let tok = mint_confirm_token_at(&req, 1000, Duration::from_secs(5), test_key);
    assert!(tok.starts_with("ct2."));
    assert!(verify_confirm_token_at(&tok, &req, 1004, test_key).is_ok());
    assert_eq!(
        verify_confirm_token_at(&tok, &req, 1006, test_key),
        Err(ConfirmTokenError::Expired)
    );
    assert_eq!(DEFAULT_CONFIRM_TOKEN_TTL, Duration::from_secs(60));
}

#[test]
fn scale_500_components_snapshot_page_and_appeared_refs() {
    let registry = AgentRegistry::new();
    let guards: Vec<_> = (0..500)
        .map(|i| {
            registry.register(
                ComponentDescriptor::new("switch")
                    .id(format!("scale-sw-{i}"))
                    .label(format!("Switch {i}"))
                    .scope(AgentScopeMeta {
                        section: Some(format!("Group {}", i / 50)),
                        ..Default::default()
                    })
                    .state(map_of(&[("checked", json!(false))])),
            )
        })
        .collect();

    let default_page = registry.snapshot_page(&AgentSnapshotOptions::default());
    assert_eq!(default_page.components.len(), 100);
    assert_eq!(default_page.more, Some(400));

    let unlimited = registry.snapshot_page(&AgentSnapshotOptions {
        limit: Some(0),
        ..Default::default()
    });
    assert_eq!(unlimited.components.len(), 500);
    assert_eq!(unlimited.more, None);

    // Triggering action that mounts a new control reports `appeared`.
    let dynamic_guard: Arc<Mutex<Option<nsh_ui_agent::RegistrationGuard>>> =
        Arc::new(Mutex::new(None));
    let dg = Arc::clone(&dynamic_guard);
    let reg_clone = registry.clone();
    let _launcher = registry.register(
        ComponentDescriptor::new("button")
            .id("mount-dynamic")
            .label("Mount Extra")
            .action("press", move |_| {
                let g = reg_clone.register(
                    ComponentDescriptor::new("button")
                        .id("dynamic-child")
                        .label("Dynamic Child"),
                );
                *dg.lock().unwrap() = Some(g);
                ActionOutcome::Ok
            }),
    );

    let batch = registry.act_batch(
        &[AgentStep::new("Mount Extra", "press")],
        ActOptions::default(),
    );
    assert!(batch.ok);
    assert_eq!(batch.appeared, vec!["c502".to_string()]);
    drop(guards);
}

#[test]
fn cold_start_declare_off_page_reveals_and_reclaims_ref_before_first_mount() {
    use nsh_ui_agent::{AgentSnapshotOptions, OffPageDescriptor};
    use std::sync::atomic::AtomicBool;

    let registry = AgentRegistry::new();
    let open = Arc::new(AtomicBool::new(false));
    let child_guard: Arc<Mutex<Option<nsh_ui_agent::RegistrationGuard>>> =
        Arc::new(Mutex::new(None));
    let tab_value = Arc::new(Mutex::new("general".to_string()));

    let open_set = Arc::clone(&open);
    let reg_child = registry.clone();
    let cg = Arc::clone(&child_guard);
    let tv_state = Arc::clone(&tab_value);
    let tv_set = Arc::clone(&tab_value);

    let _modal = registry.register(
        ComponentDescriptor::new("disclosure")
            .id("prefs.modal")
            .label("Preferences Modal")
            .reveals(true)
            .state_fn({
                let open_read = Arc::clone(&open);
                move || map_of(&[("open", json!(open_read.load(Ordering::SeqCst)))])
            })
            .action("setOpen", move |args| {
                let next = args.first().and_then(Value::as_bool).unwrap_or(false);
                open_set.store(next, Ordering::SeqCst);
                if next {
                    let g = reg_child.register(
                        ComponentDescriptor::new("tabs")
                            .id("prefs.tab")
                            .label("Settings Tab")
                            .closed(true)
                            .items(vec![
                                AgentItem::new("general", "General"),
                                AgentItem::new("ai", "AI"),
                            ])
                            .scope(AgentScopeMeta {
                                section: Some("Preferences".to_string()),
                                reveal: Some(AgentRevealBinding::new("prefs.modal", true)),
                                ..Default::default()
                            })
                            .state_fn({
                                let tv = Arc::clone(&tv_state);
                                move || map_of(&[("value", json!(tv.lock().unwrap().clone()))])
                            })
                            .action("setValue", {
                                let tv = Arc::clone(&tv_set);
                                move |args| {
                                    *tv.lock().unwrap() =
                                        args.first().and_then(Value::as_str).unwrap().to_string();
                                    ActionOutcome::Ok
                                }
                            }),
                    );
                    *cg.lock().unwrap() = Some(g);
                } else {
                    *cg.lock().unwrap() = None;
                }
                ActionOutcome::Ok
            }),
    );

    // Cold-start declaration BEFORE `prefs.tab` has ever mounted.
    let declared = registry.declare_off_page(
        OffPageDescriptor::new("tabs")
            .id("prefs.tab")
            .label("Settings Tab")
            .section("Preferences")
            .closed(true)
            .items(vec![
                AgentItem::new("general", "General"),
                AgentItem::new("ai", "AI"),
            ])
            .reveal_by("prefs.modal", true),
    );
    let declared_ref = declared.ref_id().to_string();

    // Visible in off-page snapshot immediately at cold start!
    let snap = registry.snapshot(&AgentSnapshotOptions::default());
    let off = snap
        .iter()
        .find(|c| c.label.as_deref() == Some("Settings Tab"))
        .expect("cold-start offPage stub should be visible in snapshot");
    assert_eq!(off.off_page, Some(true));
    assert_eq!(off.r#ref, declared_ref);

    // Direct `act()` on cold-start offPage stub opens modal, mounts child reclaiming ref, and applies value.
    let res = registry.act(
        &[AgentStep::new("Settings Tab", "select").with_arg("ai")],
        None,
    );
    assert!(res[0].ok, "cold-start offPage reveal failed: {res:?}");
    assert_eq!(res[0].r#ref, declared_ref);
    assert!(open.load(Ordering::SeqCst));
    assert_eq!(*tab_value.lock().unwrap(), "ai");

    let live_snap = registry.snapshot(&AgentSnapshotOptions {
        include_off_page: Some(false),
        ..Default::default()
    });
    let live = live_snap
        .iter()
        .find(|c| c.label.as_deref() == Some("Settings Tab"))
        .expect("mounted live control should be present");
    assert_eq!(live.off_page, None);
    assert_eq!(live.r#ref, declared_ref);

    // Dropping the declaration guard after child was promoted does NOT remove live child,
    // and when child unmounts later, parent still keeps it offPage if still declared/active.
    drop(declared);
    assert_eq!(
        registry
            .snapshot(&AgentSnapshotOptions {
                include_off_page: Some(false),
                ..Default::default()
            })
            .iter()
            .filter(|c| c.label.as_deref() == Some("Settings Tab"))
            .count(),
        1
    );
}

#[test]
fn auto_observe_diffs_state_and_skips_duplicates_when_handler_emits_manually() {
    let registry = AgentRegistry::new();
    let seen = Arc::new(Mutex::new(Vec::new()));
    let seen_cb = Arc::clone(&seen);
    let _sub = registry.observe(
        move |ev| {
            seen_cb.lock().unwrap().push(ev.clone());
        },
        nsh_ui_agent::ObserveOptions::default(),
    );

    let secret_state = Arc::new(Mutex::new("old-token".to_string()));
    let secret_r = Arc::clone(&secret_state);
    let secret_w = Arc::clone(&secret_state);
    let _g_secret = registry.register(
        ComponentDescriptor::new("input")
            .id("auth.token")
            .label("API Token")
            .secret(true)
            .auto_observe(true)
            .controlled_keys(["value"])
            .state_fn(move || map_of(&[("value", json!(secret_r.lock().unwrap().clone()))]))
            .action("setValue", move |args| {
                let Some(next) = args.first().and_then(Value::as_str) else {
                    return ActionOutcome::Error("expected string".into());
                };
                *secret_w.lock().unwrap() = next.to_string();
                ActionOutcome::Ok
            }),
    );

    let manual_state = Arc::new(Mutex::new(false));
    let manual_r = Arc::clone(&manual_state);
    let manual_w = Arc::clone(&manual_state);
    let _g_manual = registry.register(
        ComponentDescriptor::new("switch")
            .id("manual.flag")
            .label("Manual Flag")
            .auto_observe(true)
            .controlled_keys(["checked"])
            .state_fn(move || map_of(&[("checked", json!(*manual_r.lock().unwrap()))]))
            .action_with_context("setChecked", move |ctx, args| {
                let next = args.first().and_then(Value::as_bool).unwrap_or(false);
                let prev = {
                    let mut lock = manual_w.lock().unwrap();
                    let p = *lock;
                    *lock = next;
                    p
                };
                ctx.emit_change("checked", json!(next), json!(prev), "custom");
                ActionOutcome::Ok
            }),
    );

    let res = registry.act(
        &[
            AgentStep::new("auth.token", "setValue").with_arg("new-token"),
            AgentStep::new("manual.flag", "setChecked").with_arg(true),
        ],
        None,
    );
    assert!(res.iter().all(|r| r.ok), "act failed: {res:?}");

    let events = seen.lock().unwrap();
    assert_eq!(
        events.len(),
        2,
        "expected exact 2 events without duplicate: {events:?}"
    );
    assert_eq!(events[0].id, "auth.token");
    assert_eq!(events[0].key, "value");
    assert_eq!(events[0].previous, json!(nsh_ui_agent::REDACTED));
    assert_eq!(events[0].value, json!(nsh_ui_agent::REDACTED));
    assert_eq!(events[0].reason, "agent-action");
    assert_eq!(events[0].source, ChangeSource::Agent);

    assert_eq!(events[1].id, "manual.flag");
    assert_eq!(events[1].reason, "custom");
}

#[test]
fn multi_listener_on_settle_runs_reentrantly_on_reveal_and_cleans_up_on_drop() {
    use nsh_ui_agent::OffPageDescriptor;
    use std::sync::atomic::{AtomicUsize, Ordering};

    let reg_a = AgentRegistry::new();
    let reg_b = AgentRegistry::new();
    assert_ne!(reg_a.instance_id(), reg_b.instance_id());

    let modal_open = Arc::new(Mutex::new(false));
    let modal_r = Arc::clone(&modal_open);
    let modal_w = Arc::clone(&modal_open);

    let _modal = reg_a.register(
        ComponentDescriptor::new("dialog")
            .id("app.modal")
            .label("Modal")
            .reveals(true)
            .state_fn(move || map_of(&[("open", json!(*modal_r.lock().unwrap()))]))
            .action("setOpen", move |args| {
                *modal_w.lock().unwrap() = args.first().and_then(Value::as_bool).unwrap_or(false);
                ActionOutcome::Ok
            }),
    );

    let _declared_save = reg_a.declare_off_page(
        OffPageDescriptor::new("button")
            .id("app.modal.save")
            .label("Save Draft")
            .reveal_by("app.modal", true),
    );

    let child_guard: Arc<Mutex<Option<RegistrationGuard>>> = Arc::new(Mutex::new(None));
    let save_clicks = Arc::new(AtomicUsize::new(0));
    let listener1_calls = Arc::new(AtomicUsize::new(0));
    let listener2_calls = Arc::new(AtomicUsize::new(0));

    let g1 = reg_a.on_settle({
        let reg = reg_a.clone();
        let modal_open = Arc::clone(&modal_open);
        let child_guard = Arc::clone(&child_guard);
        let save_clicks = Arc::clone(&save_clicks);
        let listener1_calls = Arc::clone(&listener1_calls);
        move || {
            listener1_calls.fetch_add(1, Ordering::SeqCst);
            let open = *modal_open.lock().unwrap();
            let mut slot = child_guard.lock().unwrap();
            if open && slot.is_none() {
                let clicks = Arc::clone(&save_clicks);
                *slot = Some(
                    reg.register(
                        ComponentDescriptor::new("button")
                            .id("app.modal.save")
                            .label("Save Draft")
                            .reveal_by("app.modal", true)
                            .action("press", move |_| {
                                clicks.fetch_add(1, Ordering::SeqCst);
                                ActionOutcome::Ok
                            }),
                    ),
                );
            } else if !open && slot.is_some() {
                slot.take();
            }
        }
    });

    let g2 = reg_a.on_settle({
        let listener2_calls = Arc::clone(&listener2_calls);
        move || {
            listener2_calls.fetch_add(1, Ordering::SeqCst);
        }
    });

    // Cold-start `act` targets offPage button: `expand_reveal_chain` fires `on_settle`,
    // listener 1 re-entrantly registers `app.modal.save`, and `act` presses it in the same batch!
    let res = reg_a.act(&[AgentStep::new("app.modal.save", "press")], None);
    assert!(
        res[0].ok,
        "expected auto-revealed save press to pass: {res:?}"
    );
    assert_eq!(save_clicks.load(Ordering::SeqCst), 1);
    assert!(listener1_calls.load(Ordering::SeqCst) >= 2);
    assert_eq!(
        listener1_calls.load(Ordering::SeqCst),
        listener2_calls.load(Ordering::SeqCst)
    );

    // Dropping g2 unsubscribes listener 2 while listener 1 stays active.
    drop(g2);
    let l2_before = listener2_calls.load(Ordering::SeqCst);
    let close_res = reg_a.act(&[AgentStep::new("app.modal", "close")], None);
    assert!(close_res[0].ok);
    assert_eq!(listener2_calls.load(Ordering::SeqCst), l2_before);
    assert!(child_guard.lock().unwrap().is_none());

    g1.unsubscribe();
    drop(child_guard);
}

#[test]
fn host_out_of_band_approval_prevents_self_approval_and_is_single_use() {
    use nsh_ui_agent::{AllowDecision, ApprovalStatus};

    let registry = AgentRegistry::new();
    let presses = Arc::new(Mutex::new(0usize));
    let pw = Arc::clone(&presses);
    let _btn = registry.register(
        ComponentDescriptor::new("button")
            .id("nuke-btn")
            .label("Nuke Database")
            .scope(AgentScopeMeta {
                confirm: Some("Irreversibly delete database?".to_string()),
                ..Default::default()
            })
            .action("press", move |_| {
                *pw.lock().unwrap() += 1;
                ActionOutcome::Ok
            }),
    );

    let hook_ids = Arc::new(Mutex::new(Vec::<String>::new()));
    let h_clone = Arc::clone(&hook_ids);
    registry.set_host_approval_hook(move |approval_id, req| {
        h_clone
            .lock()
            .unwrap()
            .push(format!("{approval_id}:{}", req.action));
    });

    let decider = |_: &nsh_ui_agent::AgentActionRequest| AllowDecision::RequireHostApproval;
    let step = AgentStep::new("c1", "press");

    // 1. Initial call returns pending-approval + approvalId and NO confirmToken.
    let r1 = registry.act_batch(
        std::slice::from_ref(&step),
        ActOptions {
            allow_decision: Some(&decider),
            ..Default::default()
        },
    );
    assert!(!r1.ok);
    assert_eq!(r1.results[0].error, Some(AgentErrorCode::PendingApproval));
    assert!(r1.results[0].confirm_token.is_none());
    let approval_id = r1.results[0]
        .approval_id
        .clone()
        .expect("approvalId expected");
    assert!(approval_id.starts_with("apr_"));
    assert_eq!(hook_ids.lock().unwrap().len(), 1);
    assert_eq!(registry.pending_approvals().len(), 1);
    assert_eq!(
        registry.pending_approvals()[0].status,
        ApprovalStatus::Pending
    );
    assert_eq!(*presses.lock().unwrap(), 0);

    // 2. Untrusted caller retrying immediately with approvalId CANNOT self-approve.
    let r_self = registry.act_batch(
        &[step.clone().with_approval_id(approval_id.clone())],
        ActOptions {
            allow_decision: Some(&decider),
            ..Default::default()
        },
    );
    assert!(!r_self.ok);
    assert_eq!(
        r_self.results[0].error,
        Some(AgentErrorCode::PendingApproval)
    );
    assert_eq!(*presses.lock().unwrap(), 0);

    // 3. Host approves in-process -> caller retries with approvalId -> executes once.
    assert!(registry.approve_request(&approval_id));
    assert!(!registry.approve_request(&approval_id)); // already approved
    let r_ok = registry.act_batch(
        &[step.clone().with_approval_id(approval_id.clone())],
        ActOptions {
            allow_decision: Some(&decider),
            ..Default::default()
        },
    );
    assert!(r_ok.ok);
    assert_eq!(*presses.lock().unwrap(), 1);

    // 4. Replaying the same approvalId fails (single-use).
    let r_replay = registry.act_batch(
        &[step.clone().with_approval_id(approval_id)],
        ActOptions {
            allow_decision: Some(&decider),
            ..Default::default()
        },
    );
    assert!(!r_replay.ok);
    assert_eq!(
        r_replay.results[0].error,
        Some(AgentErrorCode::ConfirmationDenied)
    );
    assert_eq!(*presses.lock().unwrap(), 1);

    // 5. Host denies a second request -> caller gets confirmation-denied.
    let r_second = registry.act_batch(
        std::slice::from_ref(&step),
        ActOptions {
            allow_decision: Some(&decider),
            ..Default::default()
        },
    );
    let deny_id = r_second.results[0].approval_id.clone().unwrap();
    assert!(registry.deny_request(&deny_id));
    let r_denied = registry.act_batch(
        &[step.with_approval_id(deny_id)],
        ActOptions {
            allow_decision: Some(&decider),
            ..Default::default()
        },
    );
    assert!(!r_denied.ok);
    assert_eq!(
        r_denied.results[0].error,
        Some(AgentErrorCode::ConfirmationDenied)
    );
    assert_eq!(
        r_denied.results[0].detail.as_deref(),
        Some("Host denied approval")
    );
    assert_eq!(*presses.lock().unwrap(), 1);
}

#[test]
fn act_batch_captures_cascading_changes_redacts_secrets_and_filters_hidden() {
    use nsh_ui_agent::REDACTED;

    let registry = AgentRegistry::new();
    let primary = Arc::new(Mutex::new("free".to_string()));
    let sibling_enabled = Arc::new(Mutex::new(false));
    let secret_key = Arc::new(Mutex::new("old-secret".to_string()));
    let hidden_flag = Arc::new(Mutex::new(false));

    let p_r = Arc::clone(&primary);
    let p_w = Arc::clone(&primary);
    let sib_w = Arc::clone(&sibling_enabled);
    let sec_w = Arc::clone(&secret_key);
    let hid_w = Arc::clone(&hidden_flag);
    let reg_cascade = registry.clone();

    let _g1 = registry.register(
        ComponentDescriptor::new("select")
            .id("plan")
            .label("Plan")
            .auto_observe(true)
            .state_fn(move || {
                let mut m = BTreeMap::new();
                m.insert("value".to_string(), json!(p_r.lock().unwrap().clone()));
                m
            })
            .action("setValue", move |args| {
                let next = args[0].as_str().unwrap().to_string();
                *p_w.lock().unwrap() = next.clone();
                // Causally attributed cascading side effects on sibling, secret, and hidden controls.
                let next_sso = next == "enterprise";
                let prev_sso = std::mem::replace(&mut *sib_w.lock().unwrap(), next_sso);
                reg_cascade.emit_change(
                    "sso",
                    "checked",
                    json!(next_sso),
                    json!(prev_sso),
                    "cascade",
                    ChangeSource::Agent,
                );
                let prev_sec =
                    std::mem::replace(&mut *sec_w.lock().unwrap(), "new-top-secret".to_string());
                reg_cascade.emit_change(
                    "token",
                    "value",
                    json!("new-top-secret"),
                    json!(prev_sec),
                    "cascade",
                    ChangeSource::Agent,
                );
                *hid_w.lock().unwrap() = true;
                reg_cascade.emit_change(
                    "internal",
                    "checked",
                    json!(true),
                    json!(false),
                    "cascade",
                    ChangeSource::Agent,
                );
                ActionOutcome::Ok
            }),
    );

    let sib_r = Arc::clone(&sibling_enabled);
    let _g2 = registry.register(
        ComponentDescriptor::new("switch")
            .id("sso")
            .label("SSO Enabled")
            .auto_observe(true)
            .state_fn(move || {
                let mut m = BTreeMap::new();
                m.insert("checked".to_string(), json!(*sib_r.lock().unwrap()));
                m
            }),
    );

    let sec_r = Arc::clone(&secret_key);
    let _g3 = registry.register(
        ComponentDescriptor::new("input")
            .id("token")
            .label("API Token")
            .secret(true)
            .auto_observe(true)
            .state_fn(move || {
                let mut m = BTreeMap::new();
                m.insert("value".to_string(), json!(sec_r.lock().unwrap().clone()));
                m
            }),
    );

    let hid_r = Arc::clone(&hidden_flag);
    let _g4 = registry.register(
        ComponentDescriptor::new("switch")
            .id("internal")
            .label("Internal Debug")
            .hidden(true)
            .auto_observe(true)
            .state_fn(move || {
                let mut m = BTreeMap::new();
                m.insert("checked".to_string(), json!(*hid_r.lock().unwrap()));
                m
            }),
    );

    let batch = registry.act_batch(
        &[AgentStep::new("plan", "setValue").with_arg(json!("enterprise"))],
        ActOptions::default(),
    );
    assert!(batch.ok);

    // 1. Primary change captured
    assert!(
        batch
            .changes
            .iter()
            .any(|c| c.id == "plan" && c.key == "value" && c.value == json!("enterprise"))
    );
    // 2. Cascading sibling change captured
    assert!(
        batch
            .changes
            .iter()
            .any(|c| c.id == "sso" && c.key == "checked" && c.value == json!(true))
    );
    // 3. Secret sibling change captured with [redacted] values
    let sec_ch = batch
        .changes
        .iter()
        .find(|c| c.id == "token" && c.key == "value")
        .expect("secret change should be captured with redaction");
    assert_eq!(sec_ch.value, json!(REDACTED));
    assert_eq!(sec_ch.previous, json!(REDACTED));
    // 4. Hidden control change is strictly excluded
    assert!(!batch.changes.iter().any(|c| c.id == "internal"));
}

#[test]
fn query_closed_invokes_readonly_probe_hook_without_mutating_live_revealers() {
    use nsh_ui_agent::OffPageDescriptor;

    let registry = AgentRegistry::new();
    let active_tab = Arc::new(Mutex::new("general".to_string()));
    let tab_mutations = Arc::new(Mutex::new(0usize));
    let confirm_opened = Arc::new(Mutex::new(false));
    let hook_called = Arc::new(Mutex::new(0usize));
    let declared_guards: Arc<Mutex<Vec<nsh_ui_agent::RegistrationGuard>>> =
        Arc::new(Mutex::new(Vec::new()));

    let t_r = Arc::clone(&active_tab);
    let t_w = Arc::clone(&active_tab);
    let tm_w = Arc::clone(&tab_mutations);
    let _tabs = registry.register(
        ComponentDescriptor::new("tabs")
            .id("main.tabs")
            .label("Main Tabs")
            .reveals(true)
            .items(vec![
                AgentItem::new("general", "General"),
                AgentItem::new("security", "Security"),
            ])
            .state_fn(move || {
                let mut m = BTreeMap::new();
                m.insert("value".to_string(), json!(t_r.lock().unwrap().clone()));
                m
            })
            .action("setValue", move |args| {
                *tm_w.lock().unwrap() += 1;
                *t_w.lock().unwrap() = args[0].as_str().unwrap().to_string();
                ActionOutcome::Ok
            }),
    );

    // Re-entrant `hidden_fn` reading `registry.app_name()` MUST NOT deadlock `act_batch` or `query`.
    let reg_reentrant = registry.clone();
    let _reentrant = registry.register(
        ComponentDescriptor::new("status")
            .id("reentrant.hidden")
            .label("Reentrant Visibility")
            .auto_observe(true)
            .hidden_fn(move || reg_reentrant.app_name().as_deref() == Some("hide-me")),
    );

    // Confirm-gated disclosure MUST NEVER be opened by query({ closed: true }).
    let co_r = Arc::clone(&confirm_opened);
    let co_w = Arc::clone(&confirm_opened);
    let _danger_dlg = registry.register(
        ComponentDescriptor::new("dialog")
            .id("danger.dialog")
            .label("Danger Modal")
            .reveals(true)
            .confirm("Open dangerous modal?")
            .state_fn(move || {
                let mut m = BTreeMap::new();
                m.insert("open".to_string(), json!(*co_r.lock().unwrap()));
                m
            })
            .action("setOpen", move |args| {
                *co_w.lock().unwrap() = args[0].as_bool().unwrap();
                ActionOutcome::Ok
            }),
    );

    // Host read-only probe hook lazily declares cold-start offPage stubs on demand.
    let hc = Arc::clone(&hook_called);
    let dg = Arc::clone(&declared_guards);
    registry.set_closed_probe_hook(move |reg| {
        *hc.lock().unwrap() += 1;
        let mut guards = dg.lock().unwrap();
        if guards.is_empty() {
            guards.push(
                reg.declare_off_page(
                    OffPageDescriptor::new("switch")
                        .id("sec.mfa")
                        .label("Require MFA")
                        .reveal_by("main.tabs", "security"),
                ),
            );
        }
    });

    // Before query({ closed: true }), Security control is unknown.
    let before = registry.query(&AgentQueryOptions {
        text: Some("MFA".to_string()),
        ..Default::default()
    });
    assert!(before.components.is_empty());

    // Re-entrant hidden_fn must not deadlock `act_batch`.
    let _ = registry.act_batch(
        &[AgentStep::new("main.tabs", "expect").with_arg(json!({ "value": "general" }))],
        ActOptions::default(),
    );

    // query({ closed: true }) invokes read-only probe hook, discovers Require MFA as offPage,
    // and invokes ZERO setters on live revealers!
    let probed = registry.query(&AgentQueryOptions {
        text: Some("MFA".to_string()),
        closed: Some(true),
        ..Default::default()
    });
    assert_eq!(probed.components.len(), 1);
    assert_eq!(probed.components[0].label.as_deref(), Some("Require MFA"));
    assert_eq!(probed.components[0].off_page, Some(true));
    assert_eq!(*active_tab.lock().unwrap(), "general");
    assert_eq!(*tab_mutations.lock().unwrap(), 0);
    assert!(!*confirm_opened.lock().unwrap());
    assert_eq!(*hook_called.lock().unwrap(), 1);
}

#[test]
fn host_approval_rejects_post_reveal_live_action_drift_and_per_step_auto_observe() {
    use nsh_ui_agent::{AllowDecision, OffPageDescriptor};

    let registry = AgentRegistry::new();
    let panel_open = Arc::new(Mutex::new(false));
    let switch_checked = Arc::new(Mutex::new(true)); // Live state differs from retained offPage `false`!
    let switch_calls = Arc::new(Mutex::new(0usize));
    let child_guard: Arc<Mutex<Option<nsh_ui_agent::RegistrationGuard>>> =
        Arc::new(Mutex::new(None));

    let po_r = Arc::clone(&panel_open);
    let po_w = Arc::clone(&panel_open);
    let _panel = registry.register(
        ComponentDescriptor::new("disclosure")
            .id("sec.panel")
            .label("Security Panel")
            .reveals(true)
            .state_fn(move || {
                let mut m = BTreeMap::new();
                m.insert("open".to_string(), json!(*po_r.lock().unwrap()));
                m
            })
            .action("setOpen", move |args| {
                *po_w.lock().unwrap() = args[0].as_bool().unwrap();
                ActionOutcome::Ok
            }),
    );

    // Declare offPage stub with absent `checked` (falsy, so `toggle` resolves to `setChecked([true])`).
    let _stub = registry.declare_off_page(
        OffPageDescriptor::new("switch")
            .id("sec.lock")
            .label("Lockdown")
            .reveal_by("sec.panel", true)
            .confirm("Toggle lockdown?")
            .actions(["setChecked"]),
    );

    let reg_s = registry.clone();
    let po_s = Arc::clone(&panel_open);
    let sc_r = Arc::clone(&switch_checked);
    let sc_w = Arc::clone(&switch_checked);
    let calls_w = Arc::clone(&switch_calls);
    let cg = Arc::clone(&child_guard);
    let _settle = registry.on_settle(move || {
        let is_open = *po_s.lock().unwrap();
        let mut slot = cg.lock().unwrap();
        if is_open && slot.is_none() {
            let sr = Arc::clone(&sc_r);
            let sw = Arc::clone(&sc_w);
            let cw = Arc::clone(&calls_w);
            *slot = Some(
                reg_s.register(
                    ComponentDescriptor::new("switch")
                        .id("sec.lock")
                        .label("Lockdown")
                        .reveal_by("sec.panel", true)
                        .confirm("Toggle lockdown?")
                        .state_fn(move || {
                            let mut m = BTreeMap::new();
                            m.insert("checked".to_string(), json!(*sr.lock().unwrap()));
                            m
                        })
                        .action("setChecked", move |args| {
                            *cw.lock().unwrap() += 1;
                            *sw.lock().unwrap() = args[0].as_bool().unwrap();
                            ActionOutcome::Ok
                        }),
                ),
            );
        }
    });

    let decider = |req: &nsh_ui_agent::AgentActionRequest| {
        if req.component == "switch" {
            AllowDecision::RequireHostApproval
        } else {
            AllowDecision::Allow
        }
    };
    let step = AgentStep::new("sec.lock", "toggle");
    let r1 = registry.act_batch(
        std::slice::from_ref(&step),
        ActOptions {
            allow_decision: Some(&decider),
            ..Default::default()
        },
    );
    let apr_id = r1.results[0].approval_id.clone().unwrap();
    assert!(registry.approve_request(&apr_id));

    // When revealed, live `sec.lock` has `checked: true`, so `toggle` re-resolves to
    // `setChecked([false])` != approved `setChecked([true])` -> MUST reject without invoking!
    let r2 = registry.act_batch(
        &[step.with_approval_id(apr_id)],
        ActOptions {
            allow_decision: Some(&decider),
            ..Default::default()
        },
    );
    assert!(!r2.ok);
    assert_eq!(
        r2.results[0].error,
        Some(AgentErrorCode::ConfirmationDenied)
    );
    assert_eq!(*switch_calls.lock().unwrap(), 0);

    // Per-step auto_observe: step 1 sets `flag` to true, step 2 indirectly resets `flag` to false
    // via a sibling button -> `batch.changes` captures BOTH transitions!
    let flag = Arc::new(Mutex::new(false));
    let fr = Arc::clone(&flag);
    let fw1 = Arc::clone(&flag);
    let fw2 = Arc::clone(&flag);
    let _g_flag = registry.register(
        ComponentDescriptor::new("switch")
            .id("multi.flag")
            .label("Multi Flag")
            .auto_observe(true)
            .state_fn(move || {
                let mut m = BTreeMap::new();
                m.insert("checked".to_string(), json!(*fr.lock().unwrap()));
                m
            })
            .action("setChecked", move |args| {
                *fw1.lock().unwrap() = args[0].as_bool().unwrap();
                ActionOutcome::Ok
            }),
    );
    let reg_reset = registry.clone();
    let _g_reset = registry.register(
        ComponentDescriptor::new("button")
            .id("multi.reset")
            .label("Reset Flag")
            .action("press", move |_| {
                let prev = std::mem::replace(&mut *fw2.lock().unwrap(), false);
                reg_reset.emit_change(
                    "multi.flag",
                    "checked",
                    json!(false),
                    json!(prev),
                    "cascade",
                    ChangeSource::Agent,
                );
                ActionOutcome::Ok
            }),
    );

    let multi = registry.act_batch(
        &[
            AgentStep::new("multi.flag", "setChecked").with_arg(json!(true)),
            AgentStep::new("multi.reset", "press"),
        ],
        ActOptions::default(),
    );
    assert!(multi.ok);
    let flag_events: Vec<Value> = multi
        .changes
        .iter()
        .filter(|c| c.id == "multi.flag" && c.key == "checked")
        .map(|c| c.value.clone())
        .collect();
    assert_eq!(flag_events, vec![json!(true), json!(false)]);

    // Cross-registry confirmToken isolation: token minted by registry A cannot validate on registry B.
    let reg_a = AgentRegistry::new();
    let reg_b = AgentRegistry::new();
    reg_a.set_two_phase_confirm(true, std::time::Duration::from_secs(60));
    reg_b.set_two_phase_confirm(true, std::time::Duration::from_secs(60));
    let b_presses = Arc::new(Mutex::new(0usize));
    let bp = Arc::clone(&b_presses);
    let _ga = reg_a.register(
        ComponentDescriptor::new("button")
            .id("danger")
            .label("Danger")
            .confirm("Confirm?")
            .action("press", |_| ActionOutcome::Ok),
    );
    let _gb = reg_b.register(
        ComponentDescriptor::new("button")
            .id("danger")
            .label("Danger")
            .confirm("Confirm?")
            .action("press", move |_| {
                *bp.lock().unwrap() += 1;
                ActionOutcome::Ok
            }),
    );
    let ch_a = reg_a.act(&[AgentStep::new("c1", "press")], None);
    let tok_a = ch_a[0].confirm_token.clone().unwrap();
    let cross = reg_b.act(
        &[AgentStep::new("c1", "press").with_confirm_token(tok_a)],
        None,
    );
    assert!(!cross[0].ok);
    assert_eq!(cross[0].error, Some(AgentErrorCode::ConfirmationDenied));
    assert_eq!(*b_presses.lock().unwrap(), 0);

    // Non-auto_observe target state change is still captured in ActResult.changes.
    let sib_val = Arc::new(Mutex::new("v0".to_string()));
    let sv_r = Arc::clone(&sib_val);
    let sv_w = Arc::clone(&sib_val);
    let _g_no_auto = reg_a.register(
        ComponentDescriptor::new("input")
            .id("non.auto")
            .label("Non Auto")
            .state_fn(move || {
                let mut m = BTreeMap::new();
                m.insert("value".to_string(), json!(sv_r.lock().unwrap().clone()));
                m
            })
            .action("setValue", move |args| {
                *sv_w.lock().unwrap() = args[0].as_str().unwrap().to_string();
                ActionOutcome::Ok
            }),
    );
    let b_no_auto = reg_a.act_batch(
        &[AgentStep::new("non.auto", "setValue").with_arg(json!("v1"))],
        ActOptions::default(),
    );
    assert!(b_no_auto.ok);
    assert!(
        b_no_auto
            .changes
            .iter()
            .any(|c| c.id == "non.auto" && c.key == "value" && c.value == json!("v1"))
    );
}
