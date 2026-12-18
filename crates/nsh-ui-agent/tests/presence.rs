#![allow(clippy::expect_used, clippy::unwrap_used)]

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

use nsh_ui_agent::{
    ActOptions, ActionOutcome, AgentActor, AgentPresenceEvent, AgentPresencePhase, AgentRegistry,
    AgentScopeMeta, AgentStep, ComponentDescriptor, current_agent_actor, with_agent_actor,
};
use serde_json::Value;

#[test]
fn presence_sink_and_raii_guard_lifecycle() {
    let reg = AgentRegistry::new();
    let captured: Arc<Mutex<Vec<AgentPresenceEvent>>> = Arc::new(Mutex::new(Vec::new()));
    let sink_cap = Arc::clone(&captured);

    let guard = reg.subscribe_presence(Arc::new(move |ev| {
        sink_cap.lock().unwrap().push(ev);
    }));

    reg.emit_presence(AgentPresenceEvent {
        actor: AgentActor::new("alan", "Alan").with_color_hint("#0EA5E9"),
        target_ref: Some("c1".to_string()),
        control_id: Some("btn:save".to_string()),
        label: Some("Save".to_string()),
        section: Some("Toolbar".to_string()),
        action: "press".to_string(),
        detail: None,
        phase: AgentPresencePhase::Hovering,
        secret: false,
        seq: 0,
    });
    assert_eq!(captured.lock().unwrap().len(), 1);
    assert_eq!(captured.lock().unwrap()[0].seq, 1);

    // Dropping the RAII guard unsubscribes immediately.
    drop(guard);

    reg.emit_presence(AgentPresenceEvent {
        actor: AgentActor::default(),
        target_ref: Some("c1".to_string()),
        control_id: Some("btn:save".to_string()),
        label: Some("Save".to_string()),
        section: None,
        action: "press".to_string(),
        detail: None,
        phase: AgentPresencePhase::Acting,
        secret: false,
        seq: 0,
    });
    assert_eq!(captured.lock().unwrap().len(), 1);
}

#[test]
fn act_batch_emits_acting_and_settled_with_actor_attribution() {
    let reg = AgentRegistry::new();
    let val = Arc::new(Mutex::new(String::new()));
    let val_read = Arc::clone(&val);
    let val_write = Arc::clone(&val);

    let _ctrl = reg.register(
        ComponentDescriptor::new("input")
            .id("param:height")
            .label("Height")
            .scope(AgentScopeMeta {
                section: Some("Inspector".to_string()),
                ..Default::default()
            })
            .state_fn(move || {
                let mut m = BTreeMap::new();
                m.insert(
                    "value".to_string(),
                    Value::String(val_read.lock().unwrap().clone()),
                );
                m
            })
            .action("setValue", move |args| {
                let next = args.first().and_then(Value::as_str).unwrap_or_default();
                *val_write.lock().unwrap() = next.to_string();
                ActionOutcome::Ok
            }),
    );

    let events: Arc<Mutex<Vec<AgentPresenceEvent>>> = Arc::new(Mutex::new(Vec::new()));
    let sink_events = Arc::clone(&events);
    let _sub = reg.subscribe_presence(Arc::new(move |ev| {
        sink_events.lock().unwrap().push(ev);
    }));

    assert!(current_agent_actor().is_none());
    let actor = AgentActor::new("alan-1", "Alan").with_color_hint("#38BDF8");
    let res = with_agent_actor(actor.clone(), || {
        assert_eq!(current_agent_actor().as_ref(), Some(&actor));
        reg.act_batch(
            &[AgentStep::new("param:height", "setValue").with_arg("42mm")],
            ActOptions::default(),
        )
    });
    assert!(current_agent_actor().is_none());
    assert!(res.ok);

    let recorded = events.lock().unwrap();
    assert_eq!(recorded.len(), 2);
    assert_eq!(recorded[0].phase, AgentPresencePhase::Acting);
    assert_eq!(recorded[1].phase, AgentPresencePhase::Settled);
    assert!(recorded[1].seq > recorded[0].seq);
    for ev in recorded.iter() {
        assert_eq!(ev.actor, actor);
        assert_eq!(ev.control_id.as_deref(), Some("param:height"));
        assert_eq!(ev.label.as_deref(), Some("Height"));
        assert_eq!(ev.section.as_deref(), Some("Inspector"));
        assert_eq!(ev.action, "setValue");
        assert_eq!(ev.detail.as_deref(), Some("42mm"));
        assert!(!ev.secret);
    }
}

#[test]
fn secret_controls_redact_detail_and_hidden_controls_never_emit() {
    let reg = AgentRegistry::new();
    let secret_val = Arc::new(Mutex::new(String::new()));
    let s_read = Arc::clone(&secret_val);
    let s_write = Arc::clone(&secret_val);

    let _secret_ctrl = reg.register(
        ComponentDescriptor::new("input")
            .id("auth:api_key")
            .label("API Key")
            .secret(true)
            .state_fn(move || {
                let mut m = BTreeMap::new();
                m.insert(
                    "value".to_string(),
                    Value::String(s_read.lock().unwrap().clone()),
                );
                m
            })
            .action("setValue", move |args| {
                let next = args.first().and_then(Value::as_str).unwrap_or_default();
                *s_write.lock().unwrap() = next.to_string();
                ActionOutcome::Ok
            }),
    );

    let _hidden_ctrl = reg.register(
        ComponentDescriptor::new("button")
            .id("internal:hidden")
            .label("Hidden")
            .hidden(true)
            .action("press", |_| ActionOutcome::Ok),
    );

    let events: Arc<Mutex<Vec<AgentPresenceEvent>>> = Arc::new(Mutex::new(Vec::new()));
    let sink_events = Arc::clone(&events);
    let _sub = reg.subscribe_presence(Arc::new(move |ev| {
        sink_events.lock().unwrap().push(ev);
    }));

    let res = reg.act_batch(
        &[AgentStep::new("auth:api_key", "setValue").with_arg("sk-super-secret-12345")],
        ActOptions::default(),
    );
    assert!(res.ok);

    // Direct emit_presence must also strip detail if secret == true.
    reg.emit_presence(AgentPresenceEvent {
        actor: AgentActor::default(),
        target_ref: Some("c1".to_string()),
        control_id: Some("auth:api_key".to_string()),
        label: Some("API Key".to_string()),
        section: None,
        action: "setValue".to_string(),
        detail: Some("should-never-appear".to_string()),
        phase: AgentPresencePhase::Acting,
        secret: true,
        seq: 0,
    });

    let recorded = events.lock().unwrap();
    assert_eq!(recorded.len(), 3);
    for ev in recorded.iter() {
        assert!(ev.secret);
        assert_eq!(
            ev.detail, None,
            "secret detail must never be echoed: {ev:?}"
        );
    }
}
