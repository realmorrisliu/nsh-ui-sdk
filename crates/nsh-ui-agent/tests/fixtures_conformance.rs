use std::collections::BTreeMap;
use std::fs;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use nsh_ui_agent::{
    ActionOutcome, AgentComponent, AgentErrorCode, AgentItem, AgentQueryOptions, AgentRegistry,
    AgentScopeMeta, AgentSnapshotOptions, AgentStep, AgentStepResult, ChangeSource,
    ComponentDescriptor, IpcEvent, IpcRequest, IpcResponse, ObserveOptions, ObservedChange,
    PROTOCOL_VERSION, REDACTED, RegistrationGuard, ResolvedAction, resolve_action_synonym,
};
use serde_json::{Value, json};

fn load_fixture(name: &str) -> Value {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../spec/fixtures")
        .join(name);
    let raw = fs::read_to_string(&path)
        .unwrap_or_else(|e| panic!("failed to read fixture {}: {e}", path.display()));
    serde_json::from_str(&raw)
        .unwrap_or_else(|e| panic!("failed to parse fixture {}: {e}", path.display()))
}

fn map_of(pairs: &[(&str, Value)]) -> BTreeMap<String, Value> {
    pairs
        .iter()
        .map(|(k, v)| ((*k).to_string(), v.clone()))
        .collect()
}

#[test]
fn conformance_snapshot_basic() {
    let fixture = load_fixture("snapshot-basic.json");
    let registry = AgentRegistry::new();

    let _g1 = registry.register(
        ComponentDescriptor::new("search-field")
            .label("Filter items")
            .scope(AgentScopeMeta {
                section: Some("Search".to_string()),
                ..Default::default()
            })
            .state(map_of(&[("value", json!(""))]))
            .action("setValue", |_| ActionOutcome::Ok)
            .action("clear", |_| ActionOutcome::Ok),
    );

    let _g2 = registry.register(
        ComponentDescriptor::new("tabs")
            .label("Main Tabs")
            .reveals(true)
            .scope(AgentScopeMeta {
                section: Some("Workspace".to_string()),
                ..Default::default()
            })
            .state(map_of(&[("value", json!("general"))]))
            .items(vec![
                AgentItem::new("general", "General"),
                AgentItem::new("security", "Security"),
            ])
            .action("setValue", |_| ActionOutcome::Ok),
    );

    let country_items: Vec<AgentItem> = (1..=30)
        .map(|i| AgentItem::new(format!("opt-{i:02}"), format!("Option {i:02}")))
        .collect();
    let _g3 = registry.register(
        ComponentDescriptor::new("combobox")
            .label("Country")
            .scope(AgentScopeMeta {
                section: Some("Workspace > Profile".to_string()),
                ..Default::default()
            })
            .state(map_of(&[
                ("value", json!("us")),
                ("open", json!(false)),
                ("query", json!("")),
            ]))
            .items(country_items)
            .action("setValue", |_| ActionOutcome::Ok)
            .action("setOpen", |_| ActionOutcome::Ok)
            .action("setQuery", |_| ActionOutcome::Ok),
    );

    let snap = registry.snapshot(&AgentSnapshotOptions::default());
    let snap_json = serde_json::to_value(&snap).unwrap();
    assert_eq!(snap_json, fixture["snapshot"]);

    // Verify fixture deserializes cleanly into Vec<AgentComponent> as well.
    let parsed_fixture_snap: Vec<AgentComponent> =
        serde_json::from_value(fixture["snapshot"].clone()).unwrap();
    assert_eq!(snap, parsed_fixture_snap);

    for q in fixture["queries"].as_array().unwrap() {
        let opts: AgentQueryOptions = serde_json::from_value(q["options"].clone()).unwrap();
        let res = registry.query(&opts);
        let actual_refs: Vec<&str> = res.components.iter().map(|c| c.ref_id()).collect();
        let expected_refs: Vec<&str> = q["expectedRefs"]
            .as_array()
            .unwrap()
            .iter()
            .map(|v| v.as_str().unwrap())
            .collect();
        assert_eq!(
            actual_refs, expected_refs,
            "query {} refs mismatch",
            q["name"]
        );

        if let Some(expected_items) = q.get("expectedItems") {
            let actual_items = serde_json::to_value(res.items.unwrap_or_default()).unwrap();
            assert_eq!(
                actual_items, *expected_items,
                "query {} items mismatch",
                q["name"]
            );
        }
    }
}

#[test]
fn conformance_guardrails() {
    let fixture = load_fixture("guardrails.json");
    assert_eq!(fixture["redactedSentinel"], json!(REDACTED));

    let registry = AgentRegistry::new();
    let observed = Arc::new(Mutex::new(Vec::<ObservedChange>::new()));
    let observed_clone = Arc::clone(&observed);
    let _obs = registry.observe(
        move |change| {
            observed_clone.lock().unwrap().push(change.clone());
        },
        ObserveOptions::default(),
    );

    // c1: secret search-field
    let secret_val = Arc::new(Mutex::new("top-secret-key".to_string()));
    let secret_val_r = Arc::clone(&secret_val);
    let secret_val_w = Arc::clone(&secret_val);
    let reg_for_secret = registry.clone();
    let g1 = registry.register(
        ComponentDescriptor::new("search-field")
            .id("secret-1")
            .label("API Secret")
            .secret(true)
            .scope(AgentScopeMeta {
                section: Some("Credentials".to_string()),
                ..Default::default()
            })
            .state_fn(move || map_of(&[("value", json!(secret_val_r.lock().unwrap().clone()))]))
            .text(vec!["raw secret text".to_string()])
            .action("setValue", move |args| {
                let next = args
                    .first()
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string();
                let mut guard = secret_val_w.lock().unwrap();
                let prev = guard.clone();
                *guard = next.clone();
                drop(guard);
                reg_for_secret.emit_change(
                    "secret-1",
                    "value",
                    json!(next),
                    json!(prev),
                    "imperative",
                    ChangeSource::Agent,
                );
                ActionOutcome::Ok
            })
            .action("clear", |_| ActionOutcome::Ok),
    );
    assert_eq!(g1.ref_id(), "c1");

    // c2: confirm-gated switch
    let billing_checked = Arc::new(Mutex::new(false));
    let billing_r = Arc::clone(&billing_checked);
    let billing_w = Arc::clone(&billing_checked);
    let g2 = registry.register(
        ComponentDescriptor::new("switch")
            .label("Auto Renew")
            .scope(AgentScopeMeta {
                section: Some("Billing".to_string()),
                confirm: Some("Approve billing change".to_string()),
                ..Default::default()
            })
            .state_fn(move || map_of(&[("checked", json!(*billing_r.lock().unwrap()))]))
            .action("setChecked", move |args| {
                if let Some(b) = args.first().and_then(Value::as_bool) {
                    *billing_w.lock().unwrap() = b;
                }
                ActionOutcome::Ok
            }),
    );
    assert_eq!(g2.ref_id(), "c2");

    // c3: non-confirm switch
    let c3_checked = Arc::new(Mutex::new(true));
    let c3_r = Arc::clone(&c3_checked);
    let c3_w = Arc::clone(&c3_checked);
    let g3 = registry.register(
        ComponentDescriptor::new("switch")
            .label("Normal Switch")
            .state_fn(move || map_of(&[("checked", json!(*c3_r.lock().unwrap()))]))
            .action("setChecked", move |args| {
                if let Some(b) = args.first().and_then(Value::as_bool) {
                    *c3_w.lock().unwrap() = b;
                }
                ActionOutcome::Ok
            }),
    );
    assert_eq!(g3.ref_id(), "c3");

    // c4: disabled switch
    let g4 = registry.register(
        ComponentDescriptor::new("switch")
            .label("Readonly Toggle")
            .disabled(true)
            .state(map_of(&[("checked", json!(false))]))
            .action("setChecked", |_| ActionOutcome::Ok),
    );
    assert_eq!(g4.ref_id(), "c4");

    // c5: closed select
    let c5_val = Arc::new(Mutex::new("".to_string()));
    let c5_r = Arc::clone(&c5_val);
    let c5_w = Arc::clone(&c5_val);
    let g5 = registry.register(
        ComponentDescriptor::new("select")
            .label("Language")
            .closed(true)
            .items(vec![
                AgentItem::with_disabled("rust", "Rust", false),
                AgentItem::with_disabled("legacy", "Legacy", true),
            ])
            .state_fn(move || map_of(&[("value", json!(c5_r.lock().unwrap().clone()))]))
            .action("setValue", move |args| {
                if let Some(s) = args.first().and_then(Value::as_str) {
                    *c5_w.lock().unwrap() = s.to_string();
                }
                ActionOutcome::Ok
            }),
    );
    assert_eq!(g5.ref_id(), "c5");

    // c6: cancelable input
    let g6 = registry.register(
        ComponentDescriptor::new("number-input")
            .label("Quantity")
            .state(map_of(&[("value", json!(1))]))
            .action("setValue", |args| {
                if args.first().and_then(Value::as_i64).is_some_and(|v| v < 0) {
                    ActionOutcome::Canceled
                } else {
                    ActionOutcome::Ok
                }
            }),
    );
    assert_eq!(g6.ref_id(), "c6");

    // c7: controlled input that silently rejects changes (ignores setValue)
    let g7 = registry.register(
        ComponentDescriptor::new("text-field")
            .label("Controlled Field")
            .controlled_keys(["value"])
            .state(map_of(&[("value", json!("same"))]))
            .action("setValue", |_| ActionOutcome::Ok),
    );
    assert_eq!(g7.ref_id(), "c7");

    // Hidden debug component (excluded from snapshot, query, act, observe)
    let _g_hidden = registry.register(
        ComponentDescriptor::new("text-field")
            .id("hidden-1")
            .label("Hidden Debug")
            .scope(AgentScopeMeta {
                hidden: Some(true),
                ..Default::default()
            })
            .state(map_of(&[("value", json!(""))]))
            .action("setValue", |_| ActionOutcome::Ok),
    );

    let cases = fixture["cases"].as_array().unwrap();
    for case in cases {
        let id = case["id"].as_str().unwrap();
        match id {
            "secret-redacts-snapshot-and-observe" => {
                let snap = registry.snapshot(&AgentSnapshotOptions::default());
                let c1 = snap.iter().find(|c| c.ref_id() == "c1").unwrap();
                assert_eq!(serde_json::to_value(c1).unwrap(), case["component"]);

                let res = registry.act(
                    &[AgentStep::new("c1", "setValue").with_arg("new-secret")],
                    None,
                );
                assert!(res[0].ok);
                let changes = observed.lock().unwrap();
                assert_eq!(changes.len(), 1);
                assert_eq!(
                    serde_json::to_value(&changes[0]).unwrap(),
                    case["observedChange"]
                );
            }
            "hidden-excluded-from-snapshot-and-act" => {
                let snap = registry.snapshot(&AgentSnapshotOptions::default());
                assert!(
                    snap.iter()
                        .all(|c| c.label.as_deref() != Some("Hidden Debug"))
                );

                let step: AgentStep = serde_json::from_value(case["step"].clone()).unwrap();
                let res = registry.act(&[step], None);
                assert_eq!(serde_json::to_value(&res[0]).unwrap(), case["expected"]);

                // Emitting change on hidden component must not fire observe listeners.
                let before_len = observed.lock().unwrap().len();
                registry.emit_change(
                    "hidden-1",
                    "value",
                    json!("a"),
                    json!(""),
                    "imperative",
                    ChangeSource::Programmatic,
                );
                assert_eq!(observed.lock().unwrap().len(), before_len);
            }
            "confirm-fail-closed-without-allow" => {
                let snap = registry.snapshot(&AgentSnapshotOptions::default());
                let c2 = snap.iter().find(|c| c.ref_id() == "c2").unwrap();
                assert_eq!(serde_json::to_value(c2).unwrap(), case["component"]);

                let step: AgentStep = serde_json::from_value(case["step"].clone()).unwrap();
                let res = registry.act(&[step], None);
                assert_eq!(serde_json::to_value(&res[0]).unwrap(), case["expected"]);
                assert!(!*billing_checked.lock().unwrap());
            }
            "confirm-approved-by-allow" => {
                let step: AgentStep = serde_json::from_value(case["step"].clone()).unwrap();
                let res = registry.act(&[step], Some(&|req| req.confirm.is_some()));
                assert_eq!(serde_json::to_value(&res[0]).unwrap(), case["expected"]);
                assert!(*billing_checked.lock().unwrap());
            }
            "non-confirm-denied-by-allow" => {
                let step: AgentStep = serde_json::from_value(case["step"].clone()).unwrap();
                let res = registry.act(&[step], Some(&|_| false));
                assert_eq!(serde_json::to_value(&res[0]).unwrap(), case["expected"]);
                assert!(*c3_checked.lock().unwrap());
            }
            "disabled-has-empty-actions-and-rejects-act" => {
                let snap = registry.snapshot(&AgentSnapshotOptions::default());
                let c4 = snap.iter().find(|c| c.ref_id() == "c4").unwrap();
                assert_eq!(serde_json::to_value(c4).unwrap(), case["component"]);

                let step: AgentStep = serde_json::from_value(case["step"].clone()).unwrap();
                let res = registry.act(&[step], None);
                assert_eq!(serde_json::to_value(&res[0]).unwrap(), case["expected"]);
            }
            "closed-rejects-invalid-and-disabled-options" => {
                let invalid_step: AgentStep =
                    serde_json::from_value(case["invalidStep"].clone()).unwrap();
                let r1 = registry.act(&[invalid_step], None);
                assert_eq!(
                    serde_json::to_value(&r1[0]).unwrap(),
                    case["expectedInvalid"]
                );

                let disabled_step: AgentStep =
                    serde_json::from_value(case["disabledItemStep"].clone()).unwrap();
                let r2 = registry.act(&[disabled_step], None);
                assert_eq!(
                    serde_json::to_value(&r2[0]).unwrap(),
                    case["expectedDisabledItem"]
                );

                let label_step: AgentStep =
                    serde_json::from_value(case["labelResolutionStep"].clone()).unwrap();
                let r3 = registry.act(&[label_step], None);
                assert_eq!(r3[0].ok, case["expectedLabelResolution"]["ok"]);
                assert_eq!(r3[0].r#ref, case["expectedLabelResolution"]["ref"]);
                assert_eq!(r3[0].action, case["expectedLabelResolution"]["action"]);
                assert_eq!(
                    *c5_val.lock().unwrap(),
                    case["expectedLabelResolution"]["resolvedValue"]
                );
            }
            "canceled-by-change-handler" => {
                let step: AgentStep = serde_json::from_value(case["step"].clone()).unwrap();
                let res = registry.act(&[step], None);
                assert_eq!(serde_json::to_value(&res[0]).unwrap(), case["expected"]);
            }
            "controlled-silent-rejection-reports-did-not-take" => {
                let step: AgentStep = serde_json::from_value(case["step"].clone()).unwrap();
                let res = registry.act(&[step], None);
                assert_eq!(serde_json::to_value(&res[0]).unwrap(), case["expected"]);
            }
            "idempotent-noop-succeeds" => {
                let step: AgentStep = serde_json::from_value(case["step"].clone()).unwrap();
                let res = registry.act(&[step], None);
                assert_eq!(serde_json::to_value(&res[0]).unwrap(), case["expected"]);
            }
            "secret-anti-side-channel-redacts-error-and-skips-oracle" => {
                let _secret_err = registry.register(
                    ComponentDescriptor::new("search-field")
                        .id("secret-oracle-fixture")
                        .label("Secret Oracle Fixture")
                        .secret(true)
                        .state_fn(|| {
                            map_of(&[
                                ("value", json!("4242")),
                                ("error", json!("mismatch against 4242")),
                            ])
                        })
                        .action("setValue", |_| ActionOutcome::Ok),
                );
                let wrong = registry.act(
                    &[AgentStep::new("secret-oracle-fixture", "setValue").with_arg(json!("0000"))],
                    None,
                );
                let exact = registry.act(
                    &[AgentStep::new("secret-oracle-fixture", "setValue").with_arg(json!("4242"))],
                    None,
                );
                assert_eq!(wrong[0].ok, case["expectedWriteOk"].as_bool().unwrap());
                assert_eq!(exact[0].ok, case["expectedWriteOk"].as_bool().unwrap());
                assert_eq!(
                    serde_json::to_value(&wrong[0].state).unwrap(),
                    case["expectedState"]
                );
                assert_eq!(
                    serde_json::to_value(&exact[0].state).unwrap(),
                    case["expectedState"]
                );
            }
            other => panic!("unhandled guardrails case: {other}"),
        }
    }
}

#[test]
fn conformance_act_synonyms() {
    let fixture = load_fixture("act-synonyms.json");
    let cases = fixture["cases"].as_array().unwrap();

    for case in cases {
        let id = case["id"].as_str().unwrap();
        let available: Vec<String> =
            serde_json::from_value(case["availableActions"].clone()).unwrap();
        let initial_state: BTreeMap<String, Value> =
            serde_json::from_value(case["state"].clone()).unwrap();
        let step: AgentStep = serde_json::from_value(case["step"].clone()).unwrap();

        let resolved = resolve_action_synonym(&step.action, &step.args, &available, &initial_state);
        if case["resolved"].is_null() {
            assert_eq!(resolved, None, "case {id} should not resolve");
        } else {
            let expected_resolved: ResolvedAction =
                serde_json::from_value(case["resolved"].clone()).unwrap();
            assert_eq!(
                resolved,
                Some(expected_resolved),
                "case {id} resolved mismatch"
            );
        }

        // Also test live execution via AgentRegistry with exact ref numbering.
        let registry = AgentRegistry::new();
        let target_num: usize = step.r#ref.strip_prefix('c').unwrap().parse().unwrap();
        let mut filler_guards = Vec::new();
        for i in 1..target_num {
            filler_guards.push(
                registry.register(ComponentDescriptor::new("filler").label(format!("Filler {i}"))),
            );
        }

        let live_state = Arc::new(Mutex::new(initial_state.clone()));
        let mut desc = ComponentDescriptor::new("control").label(id);
        {
            let st_r = Arc::clone(&live_state);
            desc = desc.state_fn(move || st_r.lock().unwrap().clone());
        }
        for action_name in &available {
            let st_w = Arc::clone(&live_state);
            let name = action_name.clone();
            desc = desc.action(name.clone(), move |args| {
                let mut st = st_w.lock().unwrap();
                match name.as_str() {
                    "setOpen" => {
                        if let Some(v) = args.first() {
                            st.insert("open".to_string(), v.clone());
                        }
                    }
                    "setChecked" => {
                        if let Some(v) = args.first() {
                            st.insert("checked".to_string(), v.clone());
                        }
                    }
                    "setPressed" => {
                        if let Some(v) = args.first() {
                            st.insert("pressed".to_string(), v.clone());
                        }
                    }
                    "setValue" => {
                        if let Some(v) = args.first() {
                            st.insert("value".to_string(), v.clone());
                        }
                    }
                    "toggle" => {
                        let cur = st.get("checked").and_then(Value::as_bool).unwrap_or(false);
                        st.insert("checked".to_string(), json!(!cur));
                    }
                    _ => {}
                }
                ActionOutcome::Ok
            });
        }
        let _target_guard = registry.register(desc);

        let results = registry.act(&[step], None);
        assert_eq!(
            serde_json::to_value(&results[0]).unwrap(),
            case["expectedResult"],
            "case {id} execution mismatch"
        );
    }
}

#[test]
fn conformance_offpage_reveals() {
    let fixture = load_fixture("offpage-reveals.json");
    let phases = fixture["phases"].as_array().unwrap();

    let registry = AgentRegistry::new();
    let active_tab = Arc::new(Mutex::new("general".to_string()));
    let compact_mode = Arc::new(Mutex::new(false));
    let two_factor = Arc::new(Mutex::new(false));
    let mounted_panel_guard: Arc<Mutex<Option<RegistrationGuard>>> = Arc::new(Mutex::new(None));

    let mount_panel = {
        let registry = registry.clone();
        let compact_mode = Arc::clone(&compact_mode);
        let two_factor = Arc::clone(&two_factor);
        let mounted_panel_guard = Arc::clone(&mounted_panel_guard);
        Arc::new(move |tab: &str| {
            // Unmount current tab panel first so it transitions to offPage.
            mounted_panel_guard.lock().unwrap().take();

            let guard = match tab {
                "general" => {
                    let cm_r = Arc::clone(&compact_mode);
                    let cm_w = Arc::clone(&compact_mode);
                    registry.register(
                        ComponentDescriptor::new("switch")
                            .label("Compact Mode")
                            .scope(AgentScopeMeta {
                                section: Some("Workspace".to_string()),
                                ..Default::default()
                            })
                            .reveal_by("c1", "general")
                            .state_fn(move || map_of(&[("checked", json!(*cm_r.lock().unwrap()))]))
                            .action("setChecked", move |args| {
                                if let Some(b) = args.first().and_then(Value::as_bool) {
                                    *cm_w.lock().unwrap() = b;
                                }
                                ActionOutcome::Ok
                            }),
                    )
                }
                "security" => {
                    let tf_r = Arc::clone(&two_factor);
                    let tf_w = Arc::clone(&two_factor);
                    registry.register(
                        ComponentDescriptor::new("switch")
                            .label("Two-Factor Auth")
                            .scope(AgentScopeMeta {
                                section: Some("Workspace".to_string()),
                                confirm: Some("Approve security change".to_string()),
                                ..Default::default()
                            })
                            .reveal_by("c1", "security")
                            .state_fn(move || map_of(&[("checked", json!(*tf_r.lock().unwrap()))]))
                            .action("setChecked", move |args| {
                                if let Some(b) = args.first().and_then(Value::as_bool) {
                                    *tf_w.lock().unwrap() = b;
                                }
                                ActionOutcome::Ok
                            }),
                    )
                }
                other => panic!("unknown tab: {other}"),
            };

            *mounted_panel_guard.lock().unwrap() = Some(guard);
        })
    };

    // Register tabs revealer (c1).
    let tab_r = Arc::clone(&active_tab);
    let tab_w = Arc::clone(&active_tab);
    let mount_on_switch = Arc::clone(&mount_panel);
    let tabs_guard = registry.register(
        ComponentDescriptor::new("tabs")
            .label("Main Tabs")
            .reveals(true)
            .scope(AgentScopeMeta {
                section: Some("Workspace".to_string()),
                ..Default::default()
            })
            .state_fn(move || map_of(&[("value", json!(tab_r.lock().unwrap().clone()))]))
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
                *tab_w.lock().unwrap() = next.clone();
                mount_on_switch(&next);
                ActionOutcome::Ok
            }),
    );
    assert_eq!(tabs_guard.ref_id(), "c1");

    // Phase 1: initial-general-tab
    mount_panel("general");
    let snap1 = serde_json::to_value(registry.snapshot(&AgentSnapshotOptions::default())).unwrap();
    assert_eq!(snap1, phases[0]["snapshot"]);

    // Phase 2: after-switching-to-security-tab
    let sw = registry.act(
        &[AgentStep::new("c1", "setValue").with_arg("security")],
        None,
    );
    assert!(sw[0].ok);
    let snap2 = serde_json::to_value(registry.snapshot(&AgentSnapshotOptions::default())).unwrap();
    assert_eq!(snap2, phases[1]["snapshot"]);

    // Phase 3: act-on-offpage-expands-revealer-and-reuses-ref
    let step3: AgentStep = serde_json::from_value(phases[2]["step"].clone()).unwrap();
    let res3 = registry.act(&[step3], None);
    assert_eq!(
        serde_json::to_value(&res3[0]).unwrap(),
        phases[2]["expectedResult"]
    );
    assert_eq!(
        *active_tab.lock().unwrap(),
        phases[2]["expectedActiveTabAfter"]
    );
    let snap3 = registry.snapshot(&AgentSnapshotOptions::default());
    let c2_after = snap3.iter().find(|c| c.ref_id() == "c2").unwrap();
    assert_eq!(
        serde_json::to_value(c2_after).unwrap(),
        phases[2]["expectedComponentAfter"]
    );

    // Phase 4: denied-confirm-on-offpage-does-not-switch-tab
    assert_eq!(*active_tab.lock().unwrap(), phases[3]["activeTabBefore"]);
    let step4: AgentStep = serde_json::from_value(phases[3]["step"].clone()).unwrap();
    let res4 = registry.act(&[step4], Some(&|_| false));
    assert_eq!(
        serde_json::to_value(&res4[0]).unwrap(),
        phases[3]["expectedResult"]
    );
    assert_eq!(
        *active_tab.lock().unwrap(),
        phases[3]["expectedActiveTabAfter"]
    );

    // Phase 5 (cascade purge): when the revealer unmounts, all dependent offPage entries vanish.
    drop(tabs_guard);
    mounted_panel_guard.lock().unwrap().take();
    let after_teardown = registry.snapshot(&AgentSnapshotOptions::default());
    assert!(
        after_teardown.is_empty(),
        "expected cascade purge of offPage entries, got {after_teardown:?}"
    );
}

#[test]
fn conformance_ipc_wire_envelopes() {
    let fixture = load_fixture("ipc-wire.json");
    assert_eq!(fixture["protocol"], json!(PROTOCOL_VERSION));

    let exchanges = fixture["exchanges"].as_array().unwrap();
    for ex in exchanges {
        let method = ex["method"].as_str().unwrap();

        let req: IpcRequest = serde_json::from_value(ex["request"].clone())
            .unwrap_or_else(|e| panic!("failed to parse request for {method}: {e}"));
        assert_eq!(serde_json::to_value(&req).unwrap(), ex["request"]);

        let resp: IpcResponse = serde_json::from_value(ex["response"].clone())
            .unwrap_or_else(|e| panic!("failed to parse response for {method}: {e}"));
        assert_eq!(serde_json::to_value(&resp).unwrap(), ex["response"]);

        if let Some(ev_val) = ex.get("streamEvent") {
            let ev: IpcEvent = serde_json::from_value(ev_val.clone())
                .unwrap_or_else(|e| panic!("failed to parse streamEvent for {method}: {e}"));
            assert_eq!(serde_json::to_value(&ev).unwrap(), *ev_val);
        }
    }

    // Verify error code round-trips for all canonical codes.
    let canonical = [
        ("not-found", AgentErrorCode::NotFound),
        ("ambiguous", AgentErrorCode::Ambiguous),
        ("disabled", AgentErrorCode::Disabled),
        ("unsupported-action", AgentErrorCode::UnsupportedAction),
        (
            "invalid-option:cobol",
            AgentErrorCode::InvalidOption("cobol".to_string()),
        ),
        ("confirmation-denied", AgentErrorCode::ConfirmationDenied),
        (
            "confirmation-required",
            AgentErrorCode::ConfirmationRequired,
        ),
        ("expectation-failed", AgentErrorCode::ExpectationFailed),
        ("denied", AgentErrorCode::Denied),
        ("canceled", AgentErrorCode::Canceled),
        ("did-not-take", AgentErrorCode::DidNotTake),
    ];
    for (wire, expected) in canonical {
        let step_res = AgentStepResult::failure("c1", "setValue", expected.clone());
        let encoded = serde_json::to_value(&step_res).unwrap();
        assert_eq!(encoded["error"], json!(wire));
        let decoded: AgentStepResult = serde_json::from_value(encoded).unwrap();
        assert_eq!(decoded.error, Some(expected));
    }
}

#[test]
fn conformance_act_v03() {
    let fixture = load_fixture("act-v03.json");
    let cases = fixture["cases"].as_array().unwrap();

    let registry = AgentRegistry::new();
    let sync_checked = Arc::new(Mutex::new(false));
    let sync_r = Arc::clone(&sync_checked);
    let sync_w = Arc::clone(&sync_checked);
    let _g1 = registry.register(
        ComponentDescriptor::new("switch")
            .id("sync-switch")
            .label("Enable Sync")
            .auto_observe(true)
            .scope(AgentScopeMeta {
                section: Some("Settings > General".to_string()),
                ..Default::default()
            })
            .state_fn(move || map_of(&[("checked", json!(*sync_r.lock().unwrap()))]))
            .action("setChecked", move |args| {
                if let Some(b) = args.first().and_then(Value::as_bool) {
                    *sync_w.lock().unwrap() = b;
                }
                ActionOutcome::Ok
            }),
    );
    let _g2 = registry.register(
        ComponentDescriptor::new("button")
            .id("del-row-1")
            .label("Delete")
            .scope(AgentScopeMeta {
                section: Some("Items".to_string()),
                row: Some("item-1".to_string()),
                ..Default::default()
            })
            .action("press", |_| ActionOutcome::Ok),
    );
    let _g3 = registry.register(
        ComponentDescriptor::new("button")
            .id("del-row-2")
            .label("Delete")
            .scope(AgentScopeMeta {
                section: Some("Items".to_string()),
                row: Some("item-2".to_string()),
                ..Default::default()
            })
            .action("press", |_| ActionOutcome::Ok),
    );
    let reset_count = Arc::new(Mutex::new(0usize));
    let reset_w = Arc::clone(&reset_count);
    let _g4 = registry.register(
        ComponentDescriptor::new("button")
            .id("reset-acct")
            .label("Reset Account")
            .scope(AgentScopeMeta {
                confirm: Some("Type RESET to confirm".to_string()),
                ..Default::default()
            })
            .action("press", move |_| {
                *reset_w.lock().unwrap() += 1;
                ActionOutcome::Ok
            }),
    );

    for case in cases {
        let id = case["id"].as_str().unwrap();
        match id {
            "fail-fast-stops-at-first-failure" => {
                let steps: Vec<AgentStep> = serde_json::from_value(case["steps"].clone()).unwrap();
                let res = registry.act_batch(&steps, nsh_ui_agent::ActOptions::default());
                assert_eq!(serde_json::to_value(&res).unwrap(), case["expected"]);
                assert!(!*sync_checked.lock().unwrap());
            }
            "continue-on-error-runs-remaining-steps" => {
                let steps: Vec<AgentStep> = serde_json::from_value(case["steps"].clone()).unwrap();
                let res = registry.act_batch(
                    &steps,
                    nsh_ui_agent::ActOptions {
                        continue_on_error: true,
                        ..Default::default()
                    },
                );
                assert_eq!(serde_json::to_value(&res).unwrap(), case["expected"]);
                assert!(*sync_checked.lock().unwrap());
            }
            "ambiguous-label-and-row-disambiguation" => {
                let amb: AgentStep = serde_json::from_value(case["ambiguousStep"].clone()).unwrap();
                let r1 = registry.act(&[amb], None);
                assert_eq!(r1[0].error, Some(AgentErrorCode::Ambiguous));
                assert!(r1[0].detail.as_deref().unwrap().contains("row=item-1"));

                let row_step: AgentStep = serde_json::from_value(case["rowStep"].clone()).unwrap();
                let r2 = registry.act(&[row_step], None);
                assert!(r2[0].ok);
                assert_eq!(r2[0].r#ref, case["expectedRowRef"].as_str().unwrap());
            }
            "expect-pass-and-fail" => {
                let pass: AgentStep = serde_json::from_value(case["passStep"].clone()).unwrap();
                let r1 = registry.act(&[pass], None);
                assert_eq!(serde_json::to_value(&r1[0]).unwrap(), case["expectedPass"]);

                let fail: AgentStep = serde_json::from_value(case["failStep"].clone()).unwrap();
                let r2 = registry.act(&[fail], None);
                assert_eq!(r2[0].error, Some(AgentErrorCode::ExpectationFailed));
                assert!(
                    r2[0]
                        .detail
                        .as_deref()
                        .unwrap()
                        .contains("Expected checked=false")
                );
            }
            "two-phase-confirm-token" => {
                registry.set_two_phase_confirm(true, std::time::Duration::ZERO);
                let step: AgentStep = serde_json::from_value(case["step"].clone()).unwrap();
                let r1 = registry.act(std::slice::from_ref(&step), None);
                assert_eq!(r1[0].error, Some(AgentErrorCode::ConfirmationRequired));
                let token = r1[0].confirm_token.clone().expect("confirmToken expected");
                if let Some(prefix) = case["expectedTokenPrefix"].as_str() {
                    assert!(
                        token.starts_with(prefix),
                        "expected token prefix `{prefix}`, got `{token}`"
                    );
                }
                assert_eq!(*reset_count.lock().unwrap(), 0);

                let r2 = registry.act(&[step.clone().with_confirm_token(token.clone())], None);
                assert_eq!(
                    serde_json::to_value(&r2[0]).unwrap(),
                    case["expectedRetryResult"]
                );
                assert_eq!(*reset_count.lock().unwrap(), 1);

                // Replaying the same single-use confirmToken must be denied.
                let r3 = registry.act(&[step.with_confirm_token(token)], None);
                assert!(!r3[0].ok);
                assert_eq!(
                    serde_json::to_value(&r3[0].error).unwrap(),
                    case["expectedReplayError"]
                );
                assert_eq!(*reset_count.lock().unwrap(), 1);
                registry.set_two_phase_confirm(false, std::time::Duration::ZERO);
            }
            "act-batch-captures-redacted-changes" => {
                let step: AgentStep = serde_json::from_value(case["step"].clone()).unwrap();
                let batch = registry.act_batch(&[step], nsh_ui_agent::ActOptions::default());
                assert!(batch.ok);
                assert!(
                    batch.changes.iter().any(|ch| {
                        ch.key == case["expectedChangeKey"].as_str().unwrap()
                            && ch.value == case["expectedChangeValue"]
                            && ch.previous == case["expectedChangePrevious"]
                    }),
                    "expected captured change in ActResult.changes, got {:?}",
                    batch.changes
                );
            }
            "status-pending-clears-true-to-false" => {
                use std::sync::atomic::{AtomicBool, Ordering};
                let pending_flag = Arc::new(AtomicBool::new(true));
                let p_read = Arc::clone(&pending_flag);
                let p_write = Arc::clone(&pending_flag);
                let _pending_btn = registry.register(
                    ComponentDescriptor::new("button")
                        .id("pending-task-btn")
                        .label("Finish Pending Task")
                        .pending_fn(move || p_read.load(Ordering::SeqCst))
                        .action("press", move |_| {
                            p_write.store(false, Ordering::SeqCst);
                            ActionOutcome::Ok
                        })
                        .auto_observe(true),
                );
                let step: AgentStep = serde_json::from_value(case["step"].clone()).unwrap();
                let batch = registry.act_batch(&[step], nsh_ui_agent::ActOptions::default());
                assert!(batch.ok);
                assert!(
                    batch.changes.iter().any(|ch| {
                        ch.key == case["expectedChangeKey"].as_str().unwrap()
                            && ch.value == case["expectedChangeValue"]
                            && ch.previous == case["expectedChangePrevious"]
                    }),
                    "expected normalized pending true->false change, got {:?}",
                    batch.changes
                );
            }
            other => panic!("unhandled act-v03 case: {other}"),
        }
    }
}
