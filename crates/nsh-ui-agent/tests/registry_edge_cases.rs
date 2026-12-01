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
        secret: Some(true),
        hidden: None,
        confirm: Some("Outer confirm".to_string()),
        reveal: Some(AgentRevealBinding::new("c1", "billing")),
        reveals: Vec::new(),
    };
    let inner = AgentScopeMeta {
        section: Some("Billing".to_string()),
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
