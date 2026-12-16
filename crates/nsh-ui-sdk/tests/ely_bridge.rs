#![cfg(feature = "ely")]

use std::sync::{Arc, Mutex};

use ely_nsh_base::{ButtonVariant, NumberFieldVariant, NumberRange, Size};
use nsh_core::prelude::*;
use nsh_ui_sdk::{
    AgentChoice, AgentCoreHarness, AgentItem, AgentScope, AgentSnapshotOptions, AgentStep,
    ObserveOptions, ObservedChange, REDACTED, ely_button, ely_dialog, ely_inspector,
    ely_number_field, ely_select, ely_slider, ely_switch, ely_tabs, ely_text_field,
    with_agent_scope,
};
use serde_json::json;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum UnitSystem {
    Mm,
    Inch,
}

impl AgentChoice for UnitSystem {
    fn agent_items() -> Vec<AgentItem> {
        vec![
            AgentItem::new("mm", "Millimeters"),
            AgentItem::new("in", "Inches"),
        ]
    }

    fn to_wire(&self) -> &'static str {
        match self {
            Self::Mm => "mm",
            Self::Inch => "in",
        }
    }

    fn from_wire(raw: &str) -> Option<Self> {
        match raw {
            "mm" => Some(Self::Mm),
            "in" => Some(Self::Inch),
            _ => None,
        }
    }
}

#[test]
fn ely_workbench_adapters_register_and_roundtrip_via_agent_bridge() {
    let tokens = ely_nsh_base::theme::tokens("orthographic").expect("orthographic theme");
    let (mut harness, (clicks, deleted)) =
        AgentCoreHarness::mount_with_tokens(Some(tokens), || {
            let clicks = signal(0u32);
            let deleted = signal(0u32);
            let grid = signal(true);
            let name = signal("Motor Plate".to_string());
            let width = signal(46.0_f64);
            let opacity = signal(50.0_f64);
            let unit = signal(UnitSystem::Mm);
            let tab = signal(0u32);
            let confirm_open = signal(false);
            let inspector_values = signal(vec!["46.0".to_string(), "6.0".to_string()]);

            let root = view()
                .child(
                    ely_button("Rebuild", move || clicks.update(|n| *n += 1))
                        .map(|b| b.variant(ButtonVariant::Primary).size(Size::Small)),
                )
                .child(
                    ely_button("Delete", move || deleted.update(|n| *n += 1))
                        .disabled(true)
                        .map(|b| b.size(Size::Small)),
                )
                .child(ely_switch("Show Grid", grid).map(|s| s.size(Size::Small)))
                .child(ely_text_field("Part Name", name).map(|f| f.size(Size::Small)))
                .child(
                    ely_number_field("Width", width, NumberRange::new(1.0, 200.0, 0.5)).map(|n| {
                        n.variant(NumberFieldVariant::Unit)
                            .units(vec!["mm".into(), "in".into()])
                            .size(Size::Small)
                    }),
                )
                .child(ely_slider(
                    "Opacity",
                    opacity,
                    NumberRange::new(0.0, 100.0, 5.0),
                ))
                .child(ely_select("Units", unit).map(|s| s.size(Size::Small)))
                .child(ely_tabs(
                    "Workspace",
                    vec!["Model".into(), "Code".into(), "Review".into()],
                    tab,
                ))
                .child(ely_dialog(
                    "Confirm Reset",
                    confirm_open,
                    text("Reset all parameters?"),
                ))
                .child(ely_inspector(
                    "Parameters",
                    vec!["Dimensions".into()],
                    vec![2],
                    vec!["Width".into(), "Thickness".into()],
                    inspector_values,
                ));
            (root, (clicks, deleted))
        });

    let snap = harness.snapshot(AgentSnapshotOptions::default());
    assert!(
        snap.len() >= 10,
        "expected all 10 ely adapters registered, got {}",
        snap.len()
    );

    let find = |kind: &str, label: &str| -> String {
        snap.iter()
            .find(|c| c.component == kind && c.label.as_deref() == Some(label))
            .unwrap_or_else(|| panic!("expected {kind} '{label}' in snapshot: {snap:?}"))
            .r#ref
            .clone()
    };

    let btn_id = find("button", "Rebuild");
    let del_id = find("button", "Delete");
    let switch_id = find("switch", "Show Grid");
    let input_id = find("input", "Part Name");
    let num_id = find("number-field", "Width");
    let slider_id = find("slider", "Opacity");
    let select_id = find("select", "Units");
    let tabs_id = find("tabs", "Workspace");
    let dialog_id = find("dialog", "Confirm Reset");
    let inspector_id = find("inspector", "Parameters");

    // Disabled button must reject agent activation and skip the callback.
    let disabled_res = harness.act(&[AgentStep::new(&del_id, "press")]);
    assert!(!disabled_res[0].ok, "disabled button should reject press");
    assert_eq!(harness.with_agent(move |_| deleted.get_untracked()), 0);

    let observed = Arc::new(Mutex::new(Vec::<ObservedChange>::new()));
    let observed_capture = Arc::clone(&observed);
    let _guard = harness.registry().observe(
        move |change| {
            observed_capture
                .lock()
                .expect("lock observed")
                .push(change.clone());
        },
        ObserveOptions {
            r#ref: Some(inspector_id.clone()),
            ..Default::default()
        },
    );

    let results = harness.act(&[
        AgentStep::new(&btn_id, "press"),
        AgentStep::new(&switch_id, "setChecked").with_args(vec![json!(false)]),
        AgentStep::new(&input_id, "setValue").with_args(vec![json!("Bracket")]),
        AgentStep::new(&num_id, "setValue").with_args(vec![json!(52.4)]),
        AgentStep::new(&num_id, "increment"),
        AgentStep::new(&slider_id, "setValue").with_args(vec![json!(75.0)]),
        AgentStep::new(&select_id, "select").with_args(vec![json!("in")]),
        AgentStep::new(&tabs_id, "select").with_args(vec![json!("Code")]),
        AgentStep::new(&dialog_id, "open"),
        AgentStep::new(&inspector_id, "setField").with_args(vec![json!("Thickness"), json!("8.0")]),
    ]);
    assert!(
        results.iter().all(|r| r.ok),
        "ely act batch failed: {results:?}"
    );

    let after = harness.snapshot(AgentSnapshotOptions::default());
    let state_of = |id: &str| {
        after
            .iter()
            .find(|c| c.r#ref == id)
            .expect("component exists")
            .state
            .clone()
    };

    assert_eq!(harness.with_agent(move |_| clicks.get_untracked()), 1);
    assert_eq!(state_of(&switch_id)["checked"], json!(false));
    assert_eq!(state_of(&input_id)["value"], json!("Bracket"));
    // 52.4 snaps to 52.5 (step 0.5), then increment -> 53.0
    assert_eq!(state_of(&num_id)["value"], json!(53.0));
    assert_eq!(state_of(&slider_id)["value"], json!(75.0));
    assert_eq!(state_of(&select_id)["value"], json!("in"));
    assert_eq!(state_of(&tabs_id)["value"], json!("1"));
    assert_eq!(state_of(&dialog_id)["open"], json!(true));
    assert_eq!(state_of(&inspector_id)["values"]["Thickness"], json!("8.0"));

    let changes = observed.lock().expect("lock observed");
    let inspector_change = changes
        .iter()
        .find(|c| c.key == "values")
        .expect("inspector values change observed");
    assert_eq!(
        inspector_change.value,
        json!({"Width": "46.0", "Thickness": "8.0"})
    );
    assert_eq!(
        inspector_change.previous,
        json!({"Width": "46.0", "Thickness": "6.0"})
    );
}

#[test]
fn ely_adapters_support_explicit_stable_ids() {
    let tokens = ely_nsh_base::theme::tokens("orthographic").expect("orthographic theme");
    let (mut harness, (clicks, width, tab, confirm_open)) =
        AgentCoreHarness::mount_with_tokens(Some(tokens), || {
            let clicks = signal(0u32);
            let width = signal(20.0_f64);
            let tab = signal(0u32);
            let confirm_open = signal(false);

            let root = view()
                .child(
                    ely_button("Keep editing", move || clicks.update(|n| *n += 1))
                        .id("cadio.confirm:cancel")
                        .map(|b| b.variant(ButtonVariant::Outline).size(Size::Small)),
                )
                .child(
                    ely_number_field("Width", width, NumberRange::new(1.0, 200.0, 0.5))
                        .id("cadio.task:field:width")
                        .map(|n| n.size(Size::Small)),
                )
                .child(
                    ely_tabs("Workspace", vec!["Model".into(), "Code".into()], tab)
                        .id("cadio.workspace"),
                )
                .child(
                    ely_dialog("Discard unsaved changes", confirm_open, text("Discard?"))
                        .id("cadio.confirm"),
                );
            (root, (clicks, width, tab, confirm_open))
        });

    let results = harness.act(&[
        AgentStep::new("cadio.confirm:cancel", "press"),
        AgentStep::new("cadio.task:field:width", "setValue").with_args([json!(42.0)]),
        AgentStep::new("cadio.workspace", "select").with_args([json!("Code")]),
        AgentStep::new("cadio.confirm", "open"),
    ]);
    for step in &results {
        assert!(step.ok, "explicit id step failed: {step:?}");
    }

    assert_eq!(harness.with_agent(move |_| clicks.get_untracked()), 1);
    assert_eq!(harness.with_agent(move |_| width.get_untracked()), 42.0);
    assert_eq!(harness.with_agent(move |_| tab.get_untracked()), 1);
    assert!(harness.with_agent(move |_| confirm_open.get_untracked()));
}

#[test]
fn ely_adapters_preserve_construction_time_agent_scope() {
    let tokens = ely_nsh_base::theme::tokens("orthographic").expect("orthographic theme");
    let (mut harness, _token) = AgentCoreHarness::mount_with_tokens(Some(tokens), || {
        let token = signal("sk-live-secret".to_string());
        let root = view()
            .child(with_agent_scope(AgentScope::new().secret(true), || {
                ely_text_field("API Token", token).id("cadio.secret_token")
            }))
            .child(with_agent_scope(AgentScope::section("Settings"), || {
                view().child(ely_button("Save", || {}).id("cadio.settings_save"))
            }));
        (root, token)
    });

    let snap = harness.snapshot(AgentSnapshotOptions::default());
    let entry = snap
        .iter()
        .find(|c| c.label.as_deref() == Some("API Token"))
        .expect("secret token control registered");
    assert_eq!(entry.state["value"], json!(REDACTED));

    let save = snap
        .iter()
        .find(|c| c.label.as_deref() == Some("Save"))
        .expect("sectioned save control registered");
    assert_eq!(save.section.as_deref(), Some("Settings"));
}
