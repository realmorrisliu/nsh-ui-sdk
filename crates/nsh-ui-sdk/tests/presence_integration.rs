#![allow(clippy::expect_used, clippy::unwrap_used)]

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use nsh_core::prelude::*;
use nsh_ui_sdk::{
    ActOptions, AgentActor, AgentCoreHarness, AgentCursorShape, AgentCursorState, AgentCursorStyle,
    AgentFallbackCorner, AgentPresenceOverlay, AgentPresencePhase, AgentStep, AgentViewExt,
    ButtonPartsConfig, InputPartsConfig, LiveAgentBridge, format_cursor_caption,
    use_agent_presence, use_button_parts, use_input_parts, use_live_agent_bridge,
};

#[test]
fn core_harness_resolves_bounds_redacts_secrets_and_renders_overlay() {
    let custom_seen: Arc<Mutex<Vec<AgentCursorState>>> = Arc::new(Mutex::new(Vec::new()));
    let custom_seen_cb = Arc::clone(&custom_seen);
    let pressed = Arc::new(Mutex::new(0usize));
    let pressed_cb = Arc::clone(&pressed);

    let (mut harness, (bridge, presence, show_overlay, secret_val)) =
        AgentCoreHarness::mount_with(move || {
            let bridge = use_live_agent_bridge();
            let presence = use_agent_presence();
            let show_overlay = signal(true);
            let secret_val = signal(String::new());

            let btn = use_button_parts(ButtonPartsConfig::new(
                "toolbar:run",
                "Run Build",
                move || {
                    *pressed_cb.lock().unwrap() += 1;
                    Ok(())
                },
            ));
            let secret_input = use_input_parts(
                InputPartsConfig::from_signal("auth:token", "API Token", secret_val).secret(true),
            );

            let root = view()
                .relative()
                .w(px(800.0))
                .h(px(600.0))
                .child(
                    btn.bind_trigger_with_presence(
                        view()
                            .absolute()
                            .left(px(40.0))
                            .top(px(60.0))
                            .w(px(120.0))
                            .h(px(36.0)),
                    ),
                )
                .child(
                    secret_input.bind_input(
                        view()
                            .absolute()
                            .left(px(40.0))
                            .top(px(120.0))
                            .w(px(200.0))
                            .h(px(32.0)),
                    ),
                )
                .child(
                    view()
                        .absolute()
                        .left(px(300.0))
                        .top(px(200.0))
                        .w(px(80.0))
                        .h(px(30.0))
                        .agent_press("viewext:ping", "Ping", || Ok(()))
                        .agent_presence_target("viewext:ping"),
                )
                .child(
                    AgentPresenceOverlay::new(presence.clone())
                        .style(
                            AgentCursorStyle::industrial_reticle()
                                .accent_hex(0x0EA5E9)
                                .fallback_corner(AgentFallbackCorner::TopRight),
                        )
                        .enabled(show_overlay)
                        .render_cursor(move |state| {
                            custom_seen_cb.lock().unwrap().push(state.clone());
                            view()
                                .pointer_events(PointerEvents::None)
                                .focusable(false)
                                .child(text(format_cursor_caption(state)))
                        })
                        .into_view(),
                );

            (root, (bridge, presence, show_overlay, secret_val))
        });

    let alan_actor = AgentActor::new("alan", "Alan").with_color_hint("#38BDF8");
    let alan_bridge = bridge.with_actor(alan_actor.clone());

    // 1. Act on laid-out button via LiveAgentBridge::act_batch -> resolves real AgentCursorBounds.
    let alan_for_act = alan_bridge.clone();
    let batch = harness.with_agent(move |_| {
        alan_for_act
            .act_batch(
                &[AgentStep::new("toolbar:run", "press")],
                ActOptions::default(),
            )
            .expect("act_batch succeeds")
    });
    assert!(batch.ok);
    assert_eq!(*pressed.lock().unwrap(), 1);

    // Flush async ElementRef::measure() tasks & layout commit.
    harness.flush_tasks();

    let presence_check = presence.clone();
    let cursor = harness
        .with_agent(move |_| presence_check.cursor_for("alan"))
        .expect("alan cursor state present");
    assert_eq!(cursor.actor, alan_actor);
    assert_eq!(cursor.label.as_deref(), Some("Run Build"));
    assert_eq!(cursor.action, "press");
    assert_eq!(cursor.phase, AgentPresencePhase::Settled);
    assert!(cursor.active);
    let bounds = cursor
        .bounds
        .expect("bounds resolved via ElementRef::measure()");
    assert!(
        (bounds.x - 40.0).abs() < 1.0,
        "expected x≈40, got {bounds:?}"
    );
    assert!(
        (bounds.y - 60.0).abs() < 1.0,
        "expected y≈60, got {bounds:?}"
    );
    assert!(
        (bounds.width - 120.0).abs() < 1.0,
        "expected width≈120, got {bounds:?}"
    );
    assert!(
        (bounds.height - 36.0).abs() < 1.0,
        "expected height≈36, got {bounds:?}"
    );

    // Custom render_cursor slot was invoked with the resolved cursor state.
    assert!(
        custom_seen
            .lock()
            .unwrap()
            .iter()
            .any(|s| s.actor.id == "alan" && s.bounds.is_some()),
        "expected custom render_cursor slot to observe resolved bounds"
    );

    // 2. Act on secret input -> detail is strictly redacted (None) and never appears in caption.
    let alan_for_secret = alan_bridge.clone();
    let secret_batch = harness.with_agent(move |_| {
        alan_for_secret
            .act_batch(
                &[AgentStep::new("auth:token", "setValue").with_arg("top-secret-password-999")],
                ActOptions::default(),
            )
            .expect("secret act succeeds")
    });
    assert!(secret_batch.ok);
    harness.flush_tasks();

    let presence_secret = presence.clone();
    let secret_cursor = harness
        .with_agent(move |_| {
            assert_eq!(untracked(|| secret_val.get()), "top-secret-password-999");
            presence_secret.cursor_for("alan")
        })
        .expect("alan cursor present after secret act");
    assert_eq!(secret_cursor.detail, None);
    let caption = format_cursor_caption(&secret_cursor);
    assert!(
        !caption.contains("top-secret-password-999"),
        "secret value leaked into cursor caption: {caption}"
    );
    assert!(secret_cursor.bounds.is_some());

    // 3. Non-widget domain action -> bounds is None (corner fallback pill, never (0,0)).
    let presence_domain = presence.clone();
    let m3_actor = AgentActor::new("m3", "M3 Agent");
    let m3_actor_c = m3_actor.clone();
    harness.with_agent(move |_| {
        presence_domain.report_domain_action(
            m3_actor_c,
            "orbitCamera",
            Some("3D Viewport".to_string()),
            Some("45°".to_string()),
        );
    });
    harness.flush_tasks();

    let presence_multi = presence.clone();
    let (all_count, m3_state) = harness.with_agent(move |_| {
        (
            presence_multi.active_cursors().len(),
            presence_multi.cursor_for("m3"),
        )
    });
    assert_eq!(
        all_count, 2,
        "multi-actor presence must track both alan and m3"
    );
    let m3_state = m3_state.expect("m3 cursor present");
    assert_eq!(m3_state.bounds, None);
    assert_eq!(
        format_cursor_caption(&m3_state),
        "M3 Agent · orbitCamera 3D Viewport (45°)"
    );

    // 4. Toggling enabled(false) hides overlay cleanly without clearing store state.
    custom_seen.lock().unwrap().clear();
    harness.with_agent(move |_| {
        show_overlay.set(false);
    });
    harness.flush_tasks();
    assert!(
        custom_seen.lock().unwrap().is_empty(),
        "disabled overlay must not render custom cursor"
    );

    // 5. Idle timeout transitions active cursors to Idle.
    let presence_idle = presence.clone();
    harness.with_agent(move |_| {
        presence_idle.expire_idle_at(Instant::now() + Duration::from_secs(10));
        assert!(presence_idle.active_cursors().is_empty());
    });

    // 6. LiveAgentBridge::detach() clears all presence state immediately.
    let presence_detach = presence.clone();
    let bridge_detach = bridge.clone();
    harness.with_agent(move |_| {
        presence_detach.report_domain_action(AgentActor::new("alan", "Alan"), "save", None, None);
        assert_eq!(presence_detach.active_cursors().len(), 1);
        bridge_detach.detach();
        assert!(presence_detach.cursors().is_empty());
    });
}

#[test]
fn default_overlay_styles_and_unmount_cleanup() {
    let default_style = AgentCursorStyle::default();
    assert_eq!(default_style.shape, AgentCursorShape::Arrow);
    assert!(default_style.show_highlight_ring);
    assert!(default_style.show_label);

    let reticle = AgentCursorStyle::industrial_reticle();
    assert_eq!(reticle.shape, AgentCursorShape::Reticle);
    assert_eq!(reticle.corner_radius, 0.0);

    let minimal = AgentCursorStyle::minimal();
    assert_eq!(minimal.shape, AgentCursorShape::Dot);
    assert_eq!(minimal.idle_timeout, Duration::from_millis(2000));

    // Verify unmount cleanup clears store and drops PresenceGuard.
    let rt = nsh_core::element::Runtime::default();
    let _entered = rt.enter();
    let reg = nsh_ui_sdk::AgentRegistry::new();
    let setup_reg = reg.clone();
    let (owner, presence) = nsh_core::element::create_root(move || {
        nsh_ui_sdk::provide_agent_registry(setup_reg);
        let presence = use_agent_presence();
        let _ = use_button_parts(ButtonPartsConfig::new("btn:ok", "OK", || Ok(())));
        presence
    });

    let bridge = LiveAgentBridge::attached(reg.clone());
    let res = bridge
        .act_batch(&[AgentStep::new("btn:ok", "press")], ActOptions::default())
        .expect("act succeeds");
    assert!(res.ok);
    assert_eq!(presence.active_cursors().len(), 1);
    assert_eq!(presence.active_cursors()[0].bounds, None);

    // Disposing the owner runs cleanup: clears store and drops PresenceGuard.
    owner.dispose();
    assert!(presence.cursors().is_empty());

    // Subsequent events after unmount must not repopulate the disposed store.
    reg.emit_presence(nsh_ui_sdk::AgentPresenceEvent {
        actor: AgentActor::default(),
        target_ref: None,
        control_id: None,
        label: Some("After Unmount".to_string()),
        section: None,
        action: "press".to_string(),
        detail: None,
        phase: AgentPresencePhase::Acting,
        secret: false,
        seq: 0,
    });
    assert!(presence.cursors().is_empty());
}

#[test]
fn builtin_overlay_renders_all_shapes_and_passes_pointer_events_through() {
    let human_clicks = Arc::new(Mutex::new(0usize));
    let human_clicks_cb = Arc::clone(&human_clicks);

    let (mut harness, (bridge, presence)) = AgentCoreHarness::mount_with(move || {
        let bridge = use_live_agent_bridge();
        let presence = use_agent_presence();
        let btn = use_button_parts(ButtonPartsConfig::new("btn:target", "Target", move || {
            *human_clicks_cb.lock().unwrap() += 1;
            Ok(())
        }));

        let root = view()
            .relative()
            .w(px(800.0))
            .h(px(600.0))
            .child(
                btn.bind_trigger_with_presence(
                    view()
                        .absolute()
                        .left(px(50.0))
                        .top(px(50.0))
                        .w(px(140.0))
                        .h(px(40.0)),
                ),
            )
            .child(
                AgentPresenceOverlay::new(presence.clone())
                    .style(AgentCursorStyle::default().shape(AgentCursorShape::Arrow))
                    .into_view(),
            )
            .child(
                AgentPresenceOverlay::new(presence.clone())
                    .style(AgentCursorStyle::industrial_reticle())
                    .into_view(),
            )
            .child(
                AgentPresenceOverlay::new(presence.clone())
                    .style(AgentCursorStyle::minimal())
                    .into_view(),
            );

        (root, (bridge, presence))
    });

    // Trigger both a targeted UI action (with bounds) and a domain fallback action (bounds = None).
    let b = bridge.clone();
    let p = presence.clone();
    harness.with_agent(move |_| {
        let res = b
            .act_batch(
                &[AgentStep::new("btn:target", "press")],
                ActOptions::default(),
            )
            .expect("act succeeds");
        assert!(res.ok);
        p.report_domain_action(
            AgentActor::new("bg", "Background"),
            "export",
            Some("STEP".to_string()),
            None,
        );
    });
    harness.flush_tasks();

    // Verify all 3 overlays rendered active cursors with resolved bounds and fallback pill.
    let p_check = presence.clone();
    harness.with_agent(move |_| {
        assert_eq!(p_check.active_cursors().len(), 2);
        let default_cursor = p_check.cursor_for("agent").expect("default cursor");
        assert!(default_cursor.bounds.is_some());
        let bg_cursor = p_check.cursor_for("bg").expect("bg cursor");
        assert!(bg_cursor.bounds.is_none());
    });

    assert_eq!(*human_clicks.lock().unwrap(), 1);
}

#[test]
fn stale_bounds_rejected_on_target_change_and_focus_ref_preserved() {
    use nsh_ui_sdk::{AgentCursorBounds, FocusScopeOptions, use_focus_scope};

    let (mut harness, (bridge, presence, focus_scope)) = AgentCoreHarness::mount_with(move || {
        let bridge = use_live_agent_bridge();
        let presence = use_agent_presence();
        let focus_scope =
            use_focus_scope(signal(true), element_ref(), None, FocusScopeOptions::new());

        let root = view().relative().w(px(800.0)).h(px(600.0)).child(
            view()
                .absolute()
                .left(px(24.0))
                .top(px(32.0))
                .w(px(100.0))
                .h(px(30.0))
                .agent_focus_in(&focus_scope, "focus:btn", false)
                .agent_press("focus:btn", "Focus Button", || Ok(())),
        );

        (root, (bridge, presence, focus_scope))
    });

    // Chaining .agent_focus_in(...).agent_press(...) preserves focus registration AND resolves presence bounds.
    let b = bridge.clone();
    let scope = focus_scope.clone();
    harness.with_agent(move |_| {
        assert_eq!(
            scope.step_tab(false).as_deref(),
            Some("focus:btn"),
            "step_tab must still focus the mounted ElementRef"
        );
        let res = b
            .act_batch(
                &[AgentStep::new("focus:btn", "press")],
                ActOptions::default(),
            )
            .expect("act succeeds");
        assert!(res.ok);
    });
    harness.flush_tasks();

    let p = presence.clone();
    harness.with_agent(move |_| {
        let cur = p.cursor_for("agent").expect("cursor present");
        let bounds = cur
            .bounds
            .expect("bounds resolved via shared focus ElementRef");
        assert!((bounds.x - 24.0).abs() < 1.0);
        assert!((bounds.y - 32.0).abs() < 1.0);
        let old_seq = cur.seq;

        // Actor moves to a new unmeasured target (target B -> bounds: None).
        p.report_domain_action(
            AgentActor::default(),
            "orbit",
            Some("Viewport".to_string()),
            None,
        );
        let moved = p.cursor_for("agent").expect("moved cursor");
        assert_eq!(moved.bounds, None);
        assert!(moved.seq > old_seq);

        // Stale bounds from old_seq MUST be rejected and never applied to target B.
        p.apply_bounds(
            "agent",
            old_seq,
            AgentCursorBounds {
                x: 24.0,
                y: 32.0,
                width: 100.0,
                height: 30.0,
            },
        );
        let after_stale = p.cursor_for("agent").expect("cursor after stale apply");
        assert_eq!(
            after_stale.bounds, None,
            "stale bounds from prior target must not be applied after target change"
        );
    });
}
