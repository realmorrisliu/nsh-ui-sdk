use std::sync::{Arc, Mutex};

use nsh_core::geometry::{Bounds, Size, point, px};
use nsh_core::keymap::Modifiers;
use nsh_core::prelude::{
    Interactive, ParentElement, SharedString, Signal, Styled, effect, signal, view, when,
};
use nsh_core::{
    EventKind, EventPayload, KeyEvent, NodeId, PointerType, ROOT_ID, TouchEvent, TouchPhase,
    TouchPoint,
};
use nsh_ui_sdk::{
    ActOptions, AgentActor, AgentChangeSource, AgentCoreHarness, AgentErrorCode,
    AgentSnapshotOptions, AgentStep, AgentTestHarness, NumberFieldParts, ObserveOptions,
    ObservedChange, RangePartsConfig, ScrubConfig, SliderOrientation, SliderParts, clamp_and_snap,
    use_agent_presence, use_live_agent_bridge, use_number_field_parts, use_slider_parts,
};
use serde_json::json;

fn touch_payload(
    phase: TouchPhase,
    target: NodeId,
    location: (f32, f32),
    page: (f32, f32),
    timestamp: f64,
    modifiers: Modifiers,
) -> EventPayload {
    EventPayload::Touch(Box::new(TouchEvent {
        phase,
        timestamp,
        modifiers,
        activated: None,
        points: vec![TouchPoint {
            id: 1,
            target,
            path: if phase == TouchPhase::Start {
                vec![target]
            } else {
                Vec::new()
            },
            page: point(px(page.0), px(page.1)),
            location: point(px(location.0), px(location.1)),
            changed: true,
            pointer_type: PointerType::Mouse,
            pressure: 1.0,
            tilt_x: 0.0,
            tilt_y: 0.0,
            coalesced: Vec::new(),
            eraser: false,
            barrel: false,
        }],
    }))
}

fn key_payload(key: &'static str, modifiers: Modifiers) -> EventPayload {
    let mut ev = KeyEvent::default();
    ev.key = SharedString::new_static(key);
    ev.modifiers = modifiers;
    EventPayload::Key(ev)
}

fn shift_mods() -> Modifiers {
    Modifiers {
        shift: true,
        ..Default::default()
    }
}

fn bounds(x: f32, y: f32, w: f32, h: f32) -> Bounds<nsh_core::Points> {
    Bounds {
        origin: point(px(x), px(y)),
        size: Size::new(px(w), px(h)),
    }
}

#[test]
fn slider_bind_track_click_drag_preview_commit_and_overdrag_clamping() {
    let previews = Arc::new(Mutex::new(Vec::<f64>::new()));
    let commits = Arc::new(Mutex::new(Vec::<f64>::new()));
    let previews_cb = Arc::clone(&previews);
    let commits_cb = Arc::clone(&commits);

    let (mut harness, (slider, val)) = AgentCoreHarness::mount_with(move || {
        let val = signal(20.0_f64);
        let slider = use_slider_parts(
            RangePartsConfig::from_signal("cadio.param.radius", "Radius", val)
                .bounds(0.0, 100.0, 5.0)
                .on_preview(move |v| {
                    previews_cb.lock().unwrap().push(v);
                })
                .on_commit(move |v| {
                    commits_cb.lock().unwrap().push(v);
                }),
        );
        let track = slider.bind_track_with_test_id(view());
        (track, (slider, val))
    });

    let s = slider.clone();
    let track_node = harness.with_agent(move |_| s.track_ref().node().expect("track mounted"));

    // Before layout (zero extent), pointer grant safely does nothing.
    harness.core_mut().component_event(
        ROOT_ID,
        EventKind::Touch,
        &touch_payload(
            TouchPhase::Start,
            track_node,
            (100.0, 9.0),
            (120.0, 49.0),
            0.0,
            Modifiers::default(),
        ),
    );
    harness.commit();
    let s = slider.clone();
    assert!(!harness.with_agent(move |_| s.is_dragging()));
    assert!(previews.lock().unwrap().is_empty());

    // Deliver layout bounds (200px wide track at x=20, y=40).
    let track_frame = bounds(20.0, 40.0, 200.0, 18.0);
    harness.core_mut().component_event(
        track_node,
        EventKind::Layout,
        &EventPayload::Layout(track_frame),
    );
    harness.commit();
    let s = slider.clone();
    let (tb, ext) = harness.with_agent(move |_| (s.track_bounds(), s.track_extent()));
    assert_eq!(tb, Some(track_frame));
    assert_eq!(ext, 200.0);

    // Observe AgentRegistry changes to verify Pointer diff fires only on release.
    let observed = Arc::new(Mutex::new(Vec::<ObservedChange>::new()));
    let obs_sink = Arc::clone(&observed);
    let _obs_guard = harness.registry().observe(
        move |ev| obs_sink.lock().unwrap().push(ev.clone()),
        ObserveOptions::default(),
    );

    // 1. Pointer down at x=50px (25% -> 25.0): emits preview, NOT commit.
    harness.core_mut().component_event(
        ROOT_ID,
        EventKind::Touch,
        &touch_payload(
            TouchPhase::Start,
            track_node,
            (50.0, 9.0),
            (70.0, 49.0),
            10.0,
            Modifiers::default(),
        ),
    );
    harness.commit();
    let s = slider.clone();
    let (dragging, origin, draft, display, frac, backing) = harness.with_agent(move |_| {
        (
            s.is_dragging(),
            s.drag_origin(),
            s.draft_value(),
            s.display_value(),
            s.fraction(),
            val.get_untracked(),
        )
    });
    assert!(dragging);
    assert_eq!(origin, Some(20.0));
    assert_eq!(draft, Some(25.0));
    assert_eq!(display, 25.0);
    assert!((frac - 0.25).abs() < 1e-9);
    assert_eq!(backing, 20.0, "backing signal waits for commit");
    assert_eq!(*previews.lock().unwrap(), vec![25.0]);
    assert!(commits.lock().unwrap().is_empty());
    assert!(observed.lock().unwrap().is_empty());

    // 2. Drag right +50px -> x=100px (50% -> 50.0), then +2px -> x=102px (51% -> snaps back to 50.0, deduplicated!).
    harness.core_mut().component_event(
        ROOT_ID,
        EventKind::Touch,
        &touch_payload(
            TouchPhase::Move,
            track_node,
            (100.0, 9.0),
            (120.0, 49.0),
            26.0,
            Modifiers::default(),
        ),
    );
    harness.core_mut().component_event(
        ROOT_ID,
        EventKind::Touch,
        &touch_payload(
            TouchPhase::Move,
            track_node,
            (102.0, 9.0),
            (122.0, 49.0),
            42.0,
            Modifiers::default(),
        ),
    );
    // 3. Over-drag far past right edge (+250px -> x=300px -> clamps to 100.0) and pull slightly back while still past edge (x=260px -> stays 100.0!).
    harness.core_mut().component_event(
        ROOT_ID,
        EventKind::Touch,
        &touch_payload(
            TouchPhase::Move,
            track_node,
            (300.0, 9.0),
            (320.0, 49.0),
            58.0,
            Modifiers::default(),
        ),
    );
    harness.core_mut().component_event(
        ROOT_ID,
        EventKind::Touch,
        &touch_payload(
            TouchPhase::Move,
            track_node,
            (260.0, 9.0),
            (280.0, 49.0),
            74.0,
            Modifiers::default(),
        ),
    );
    // 4. Drag back inside track to x=150px (75% -> 75.0).
    harness.core_mut().component_event(
        ROOT_ID,
        EventKind::Touch,
        &touch_payload(
            TouchPhase::Move,
            track_node,
            (150.0, 9.0),
            (170.0, 49.0),
            90.0,
            Modifiers::default(),
        ),
    );
    harness.commit();
    assert_eq!(*previews.lock().unwrap(), vec![25.0, 50.0, 100.0, 75.0]);
    assert!(commits.lock().unwrap().is_empty());
    assert_eq!(harness.with_agent(move |_| val.get_untracked()), 20.0);

    // 5. Release -> commits ONCE with 75.0 and emits Pointer ObservedChange (20.0 -> 75.0).
    harness.core_mut().component_event(
        ROOT_ID,
        EventKind::Touch,
        &touch_payload(
            TouchPhase::End,
            track_node,
            (150.0, 9.0),
            (170.0, 49.0),
            106.0,
            Modifiers::default(),
        ),
    );
    harness.commit();

    let s = slider.clone();
    let (dragging, draft, backing, display) = harness.with_agent(move |_| {
        (
            s.is_dragging(),
            s.draft_value(),
            val.get_untracked(),
            s.display_value(),
        )
    });
    assert!(!dragging);
    assert_eq!(draft, None);
    assert_eq!(backing, 75.0);
    assert_eq!(display, 75.0);
    assert_eq!(*commits.lock().unwrap(), vec![75.0]);
    let obs = observed.lock().unwrap();
    assert_eq!(obs.len(), 1);
    assert_eq!(obs[0].source, AgentChangeSource::Pointer);
    assert_eq!(obs[0].previous, json!(20.0));
    assert_eq!(obs[0].value, json!(75.0));
}

#[test]
fn slider_vertical_orientation_maps_bottom_to_min_and_top_to_max() {
    let previews = Arc::new(Mutex::new(Vec::<f64>::new()));
    let commits = Arc::new(Mutex::new(Vec::<f64>::new()));
    let previews_cb = Arc::clone(&previews);
    let commits_cb = Arc::clone(&commits);

    let (mut harness, (slider, val)) = AgentCoreHarness::mount_with(move || {
        let val = signal(0.0_f64);
        let slider = use_slider_parts(
            RangePartsConfig::from_signal("slider.vert", "Gain", val)
                .bounds(-10.0, 10.0, 1.0)
                .orientation(SliderOrientation::Vertical)
                .on_preview(move |v| previews_cb.lock().unwrap().push(v))
                .on_commit(move |v| commits_cb.lock().unwrap().push(v)),
        );
        (slider.bind_track(view()), (slider, val))
    });

    let s = slider.clone();
    let track_node =
        harness.with_agent(move |_| s.track_ref().node().expect("vertical track mounted"));
    harness.core_mut().component_event(
        track_node,
        EventKind::Layout,
        &EventPayload::Layout(bounds(0.0, 0.0, 20.0, 100.0)),
    );
    harness.commit();
    assert_eq!(slider.orientation(), SliderOrientation::Vertical);
    let s = slider.clone();
    assert_eq!(harness.with_agent(move |_| s.track_extent()), 100.0);

    // Click at y=75 (25% from bottom -> -10 + 0.25*20 = -5.0).
    harness.core_mut().component_event(
        ROOT_ID,
        EventKind::Touch,
        &touch_payload(
            TouchPhase::Start,
            track_node,
            (10.0, 75.0),
            (10.0, 75.0),
            0.0,
            Modifiers::default(),
        ),
    );
    // Drag upward by 50px (y=25 -> 75% from bottom -> +5.0).
    harness.core_mut().component_event(
        ROOT_ID,
        EventKind::Touch,
        &touch_payload(
            TouchPhase::Move,
            track_node,
            (10.0, 25.0),
            (10.0, 25.0),
            16.0,
            Modifiers::default(),
        ),
    );
    harness.core_mut().component_event(
        ROOT_ID,
        EventKind::Touch,
        &touch_payload(
            TouchPhase::End,
            track_node,
            (10.0, 25.0),
            (10.0, 25.0),
            32.0,
            Modifiers::default(),
        ),
    );
    harness.commit();

    assert_eq!(*previews.lock().unwrap(), vec![-5.0, 5.0]);
    assert_eq!(*commits.lock().unwrap(), vec![5.0]);
    assert_eq!(harness.with_agent(move |_| val.get_untracked()), 5.0);
}

#[test]
fn slider_escape_cancel_and_terminate_rollback_preview_without_commit() {
    let previews = Arc::new(Mutex::new(Vec::<f64>::new()));
    let commits = Arc::new(Mutex::new(Vec::<f64>::new()));
    let previews_cb = Arc::clone(&previews);
    let commits_cb = Arc::clone(&commits);

    let (mut harness, (slider, val)) = AgentCoreHarness::mount_with(move || {
        let val = signal(30.0_f64);
        let slider = use_slider_parts(
            RangePartsConfig::from_signal("slider.esc", "Extrude", val)
                .bounds(0.0, 100.0, 1.0)
                .on_preview(move |v| previews_cb.lock().unwrap().push(v))
                .on_commit(move |v| commits_cb.lock().unwrap().push(v)),
        );
        (slider.bind_track(view()), (slider, val))
    });

    let s = slider.clone();
    let track_node = harness.with_agent(move |_| {
        s.set_track_extent(100.0);
        // Escape while idle returns Ok(false) so enclosing overlays can dismiss.
        assert_eq!(s.handle_key("Escape", false), Ok(false));
        s.track_ref().node().expect("track mounted")
    });

    // Start drag at x=70 -> previews 70.0.
    harness.core_mut().component_event(
        ROOT_ID,
        EventKind::Touch,
        &touch_payload(
            TouchPhase::Start,
            track_node,
            (70.0, 9.0),
            (70.0, 9.0),
            0.0,
            Modifiers::default(),
        ),
    );
    harness.commit();
    let s = slider.clone();
    assert!(harness.with_agent(move |_| s.is_dragging()));
    assert_eq!(*previews.lock().unwrap(), vec![70.0]);

    // Press Escape via KeyDown mid-drag -> rolls back preview to 30.0, 0 commits.
    harness.core_mut().component_event(
        track_node,
        EventKind::KeyDown,
        &key_payload("Escape", Modifiers::default()),
    );
    harness.commit();
    let s = slider.clone();
    let (dragging, draft, backing) =
        harness.with_agent(move |_| (s.is_dragging(), s.draft_value(), val.get_untracked()));
    assert!(!dragging);
    assert_eq!(draft, None);
    assert_eq!(backing, 30.0);
    assert_eq!(*previews.lock().unwrap(), vec![70.0, 30.0]);
    assert!(commits.lock().unwrap().is_empty());

    // Trailing move & release of the canceled pointer gesture are cleanly ignored.
    harness.core_mut().component_event(
        ROOT_ID,
        EventKind::Touch,
        &touch_payload(
            TouchPhase::Move,
            track_node,
            (90.0, 9.0),
            (90.0, 9.0),
            16.0,
            Modifiers::default(),
        ),
    );
    harness.core_mut().component_event(
        ROOT_ID,
        EventKind::Touch,
        &touch_payload(
            TouchPhase::End,
            track_node,
            (90.0, 9.0),
            (90.0, 9.0),
            32.0,
            Modifiers::default(),
        ),
    );
    harness.commit();
    assert_eq!(*previews.lock().unwrap(), vec![70.0, 30.0]);
    assert!(commits.lock().unwrap().is_empty());
    assert_eq!(harness.with_agent(move |_| val.get_untracked()), 30.0);

    // Responder terminate (TouchPhase::Cancel) also rolls back preview without committing.
    previews.lock().unwrap().clear();
    harness.core_mut().component_event(
        ROOT_ID,
        EventKind::Touch,
        &touch_payload(
            TouchPhase::Start,
            track_node,
            (85.0, 9.0),
            (85.0, 9.0),
            100.0,
            Modifiers::default(),
        ),
    );
    harness.core_mut().component_event(
        ROOT_ID,
        EventKind::Touch,
        &touch_payload(
            TouchPhase::Cancel,
            track_node,
            (85.0, 9.0),
            (85.0, 9.0),
            116.0,
            Modifiers::default(),
        ),
    );
    harness.commit();
    let s = slider.clone();
    assert!(!harness.with_agent(move |_| s.is_dragging()));
    assert_eq!(*previews.lock().unwrap(), vec![85.0, 30.0]);
    assert!(commits.lock().unwrap().is_empty());
    assert_eq!(harness.with_agent(move |_| val.get_untracked()), 30.0);
}

#[test]
fn slider_shift_fine_precision_drag_and_keyboard_stepping() {
    let previews = Arc::new(Mutex::new(Vec::<f64>::new()));
    let commits = Arc::new(Mutex::new(Vec::<f64>::new()));
    let previews_cb = Arc::clone(&previews);
    let commits_cb = Arc::clone(&commits);

    let (mut harness, (slider, val)) = AgentCoreHarness::mount_with(move || {
        let val = signal(50.0_f64);
        let slider = use_slider_parts(
            RangePartsConfig::from_signal("slider.keys", "Fillet", val)
                .bounds(0.0, 100.0, 1.0)
                .large_step(15.0)
                .fine_step_multiplier(0.1)
                .on_preview(move |v| previews_cb.lock().unwrap().push(v))
                .on_commit(move |v| commits_cb.lock().unwrap().push(v)),
        );
        // Nest bind_thumb inside bind_track to also verify zero double-stepping!
        let node = slider.bind_track(view().child(slider.bind_thumb(view())));
        (node, (slider, val))
    });

    let s = slider.clone();
    let (track_node, thumb_node) = harness.with_agent(move |_| {
        s.set_track_extent(200.0);
        (
            s.track_ref().node().expect("track mounted"),
            s.thumb_ref().node().expect("thumb mounted"),
        )
    });

    let send_key = |h: &mut AgentCoreHarness, node: NodeId, key: &'static str, mods: Modifiers| {
        h.core_mut()
            .component_event(node, EventKind::KeyDown, &key_payload(key, mods));
        h.commit();
        h.with_agent(move |_| val.get_untracked())
    };

    assert_eq!(
        send_key(&mut harness, track_node, "ArrowRight", Modifiers::default()),
        51.0
    );
    assert_eq!(
        send_key(&mut harness, track_node, "ArrowUp", Modifiers::default()),
        52.0
    );
    assert_eq!(
        send_key(&mut harness, track_node, "ArrowLeft", Modifiers::default()),
        51.0
    );
    assert_eq!(
        send_key(&mut harness, track_node, "ArrowDown", Modifiers::default()),
        50.0
    );

    // Shift + ArrowRight / ArrowLeft -> fine precision (+0.1 / -0.1) without snapping back to 1.0!
    assert_eq!(
        send_key(&mut harness, track_node, "ArrowRight", shift_mods()),
        50.1
    );
    assert_eq!(
        send_key(&mut harness, track_node, "ArrowUp", shift_mods()),
        50.2
    );
    assert_eq!(
        send_key(&mut harness, track_node, "ArrowLeft", shift_mods()),
        50.1
    );

    // PageUp / PageDown use configured large_step (15.0) snapped to step (1.0).
    assert_eq!(
        send_key(&mut harness, track_node, "PageUp", Modifiers::default()),
        65.0
    );
    assert_eq!(
        send_key(&mut harness, track_node, "PageDown", Modifiers::default()),
        50.0
    );

    // Home / End jump to min / max.
    assert_eq!(
        send_key(&mut harness, track_node, "Home", Modifiers::default()),
        0.0
    );
    // Pressing ArrowLeft again at min is a no-op (no duplicate commit).
    let commits_at_min = commits.lock().unwrap().len();
    assert_eq!(
        send_key(&mut harness, track_node, "ArrowLeft", Modifiers::default()),
        0.0
    );
    assert_eq!(commits.lock().unwrap().len(), commits_at_min);

    assert_eq!(
        send_key(&mut harness, track_node, "End", Modifiers::default()),
        100.0
    );

    // Cmd+ArrowLeft shortcut must be ignored (never hijacks app shortcuts).
    let cmd_mods = Modifiers {
        cmd: true,
        ..Default::default()
    };
    assert_eq!(
        send_key(&mut harness, track_node, "ArrowLeft", cmd_mods),
        100.0
    );

    // Keyboard stepping emits atomic commits ONLY (never calls on_preview).
    assert!(previews.lock().unwrap().is_empty());

    // 2. When nested thumb is focused and receives KeyDown bubbling to track, step occurs ONCE (no double-step!).
    harness
        .core_mut()
        .component_event(thumb_node, EventKind::Focus, &EventPayload::None);
    harness.commit();
    harness.core_mut().component_event(
        thumb_node,
        EventKind::KeyDown,
        &key_payload("ArrowLeft", Modifiers::default()),
    );
    harness.core_mut().component_event(
        track_node,
        EventKind::KeyDown,
        &key_payload("ArrowLeft", Modifiers::default()),
    );
    harness.commit();
    assert_eq!(
        harness.with_agent(move |_| val.get_untracked()),
        99.0,
        "thumb + parent track must not double-step"
    );
    harness
        .core_mut()
        .component_event(thumb_node, EventKind::Blur, &EventPayload::None);
    harness.commit();

    // 3. Pointer drag switching to Shift fine-precision mid-drag scales smoothly without jumping.
    harness.with_agent(move |_| val.set(50.0));
    previews.lock().unwrap().clear();
    commits.lock().unwrap().clear();
    // Grant at x=100 (50.0 on 200px track -> unchanged from 50.0).
    harness.core_mut().component_event(
        ROOT_ID,
        EventKind::Touch,
        &touch_payload(
            TouchPhase::Start,
            track_node,
            (100.0, 9.0),
            (100.0, 9.0),
            0.0,
            Modifiers::default(),
        ),
    );
    // Normal move +20px -> x=120 -> 60.0.
    harness.core_mut().component_event(
        ROOT_ID,
        EventKind::Touch,
        &touch_payload(
            TouchPhase::Move,
            track_node,
            (120.0, 9.0),
            (120.0, 9.0),
            16.0,
            Modifiers::default(),
        ),
    );
    // Engage Shift mid-drag and move +20px (would be +10 normal -> +1.0 fine -> 61.0, zero jump!).
    harness.core_mut().component_event(
        ROOT_ID,
        EventKind::Touch,
        &touch_payload(
            TouchPhase::Move,
            track_node,
            (140.0, 9.0),
            (140.0, 9.0),
            32.0,
            shift_mods(),
        ),
    );
    // Move +2px with Shift (+0.1 fine -> 61.1!).
    harness.core_mut().component_event(
        ROOT_ID,
        EventKind::Touch,
        &touch_payload(
            TouchPhase::Move,
            track_node,
            (142.0, 9.0),
            (142.0, 9.0),
            48.0,
            shift_mods(),
        ),
    );
    // Release commits 61.1 once.
    harness.core_mut().component_event(
        ROOT_ID,
        EventKind::Touch,
        &touch_payload(
            TouchPhase::End,
            track_node,
            (142.0, 9.0),
            (142.0, 9.0),
            64.0,
            shift_mods(),
        ),
    );
    harness.commit();

    assert_eq!(*previews.lock().unwrap(), vec![60.0, 61.0, 61.1]);
    assert_eq!(*commits.lock().unwrap(), vec![61.1]);
    assert_eq!(harness.with_agent(move |_| val.get_untracked()), 61.1);
}

#[test]
fn number_field_bind_scrub_responder_grant_move_shift_release_terminate_and_escape() {
    let previews = Arc::new(Mutex::new(Vec::<f64>::new()));
    let commits = Arc::new(Mutex::new(Vec::<f64>::new()));
    let previews_cb = Arc::clone(&previews);
    let commits_cb = Arc::clone(&commits);

    let (mut harness, (field, val)) = AgentCoreHarness::mount_with(move || {
        let val = signal(10.0_f64);
        let field = use_number_field_parts(
            RangePartsConfig::from_signal("nf.scrub", "Thickness", val)
                .bounds(0.0, 100.0, 0.5)
                .scrub_sensitivity(1.0)
                .on_preview(move |v| previews_cb.lock().unwrap().push(v))
                .on_commit(move |v| commits_cb.lock().unwrap().push(v)),
        );
        (
            field.bind_scrub_responder_with_test_id(view()),
            (field, val),
        )
    });

    let f = field.clone();
    let scrub_node =
        harness.with_agent(move |_| f.scrub_ref().node().expect("scrub responder mounted"));

    // 1. Grant -> move +10 normal (20.0) -> move +10 with Shift (21.0) -> release commits ONCE.
    harness.core_mut().component_event(
        ROOT_ID,
        EventKind::Touch,
        &touch_payload(
            TouchPhase::Start,
            scrub_node,
            (5.0, 5.0),
            (100.0, 50.0),
            0.0,
            Modifiers::default(),
        ),
    );
    harness.commit();
    let f = field.clone();
    let (scrubbing, origin) = harness.with_agent(move |_| (f.is_scrubbing(), f.scrub_origin()));
    assert!(scrubbing);
    assert_eq!(origin, Some(10.0));
    assert!(previews.lock().unwrap().is_empty());

    harness.core_mut().component_event(
        ROOT_ID,
        EventKind::Touch,
        &touch_payload(
            TouchPhase::Move,
            scrub_node,
            (15.0, 5.0),
            (110.0, 50.0),
            16.0,
            Modifiers::default(),
        ),
    );
    harness.core_mut().component_event(
        ROOT_ID,
        EventKind::Touch,
        &touch_payload(
            TouchPhase::Move,
            scrub_node,
            (25.0, 5.0),
            (120.0, 50.0),
            32.0,
            shift_mods(),
        ),
    );
    harness.commit();

    let f = field.clone();
    let (draft, display, backing) =
        harness.with_agent(move |_| (f.scrub_draft(), f.display_value(), val.get_untracked()));
    assert_eq!(draft, Some(21.0));
    assert_eq!(display, 21.0);
    assert_eq!(backing, 10.0, "not committed during scrub");
    assert_eq!(*previews.lock().unwrap(), vec![20.0, 21.0]);
    assert!(commits.lock().unwrap().is_empty());

    harness.core_mut().component_event(
        ROOT_ID,
        EventKind::Touch,
        &touch_payload(
            TouchPhase::End,
            scrub_node,
            (25.0, 5.0),
            (120.0, 50.0),
            48.0,
            shift_mods(),
        ),
    );
    harness.commit();

    let f = field.clone();
    let (scrubbing, backing) = harness.with_agent(move |_| (f.is_scrubbing(), val.get_untracked()));
    assert!(!scrubbing);
    assert_eq!(backing, 21.0);
    assert_eq!(*commits.lock().unwrap(), vec![21.0]);

    // 2. Scrub + Escape key via KeyDown rolls back preview to 21.0 and ignores trailing moves/release.
    previews.lock().unwrap().clear();
    commits.lock().unwrap().clear();
    harness.core_mut().component_event(
        ROOT_ID,
        EventKind::Touch,
        &touch_payload(
            TouchPhase::Start,
            scrub_node,
            (5.0, 5.0),
            (100.0, 50.0),
            100.0,
            Modifiers::default(),
        ),
    );
    harness.core_mut().component_event(
        ROOT_ID,
        EventKind::Touch,
        &touch_payload(
            TouchPhase::Move,
            scrub_node,
            (35.0, 5.0),
            (130.0, 50.0),
            116.0,
            Modifiers::default(),
        ),
    );
    let f = field.clone();
    assert_eq!(harness.with_agent(move |_| f.scrub_draft()), Some(51.0));
    harness.core_mut().component_event(
        scrub_node,
        EventKind::KeyDown,
        &key_payload("Escape", Modifiers::default()),
    );
    // Trailing move & release after Escape must not re-preview or commit.
    harness.core_mut().component_event(
        ROOT_ID,
        EventKind::Touch,
        &touch_payload(
            TouchPhase::Move,
            scrub_node,
            (45.0, 5.0),
            (140.0, 50.0),
            132.0,
            Modifiers::default(),
        ),
    );
    harness.core_mut().component_event(
        ROOT_ID,
        EventKind::Touch,
        &touch_payload(
            TouchPhase::End,
            scrub_node,
            (45.0, 5.0),
            (140.0, 50.0),
            148.0,
            Modifiers::default(),
        ),
    );
    harness.commit();

    let f = field.clone();
    let (scrubbing, backing) = harness.with_agent(move |_| (f.is_scrubbing(), val.get_untracked()));
    assert!(!scrubbing);
    assert_eq!(*previews.lock().unwrap(), vec![51.0, 21.0]);
    assert!(commits.lock().unwrap().is_empty());
    assert_eq!(backing, 21.0);

    // 3. Scrub + TouchPhase::Cancel (on_responder_terminate) rolls back preview without committing.
    previews.lock().unwrap().clear();
    harness.core_mut().component_event(
        ROOT_ID,
        EventKind::Touch,
        &touch_payload(
            TouchPhase::Start,
            scrub_node,
            (5.0, 5.0),
            (100.0, 50.0),
            200.0,
            Modifiers::default(),
        ),
    );
    harness.core_mut().component_event(
        ROOT_ID,
        EventKind::Touch,
        &touch_payload(
            TouchPhase::Move,
            scrub_node,
            (25.0, 5.0),
            (120.0, 50.0),
            216.0,
            Modifiers::default(),
        ),
    );
    harness.core_mut().component_event(
        ROOT_ID,
        EventKind::Touch,
        &touch_payload(
            TouchPhase::Cancel,
            scrub_node,
            (25.0, 5.0),
            (120.0, 50.0),
            232.0,
            Modifiers::default(),
        ),
    );
    harness.commit();

    let f = field.clone();
    let (scrubbing, backing) = harness.with_agent(move |_| (f.is_scrubbing(), val.get_untracked()));
    assert!(!scrubbing);
    assert_eq!(*previews.lock().unwrap(), vec![41.0, 21.0]);
    assert!(commits.lock().unwrap().is_empty());
    assert_eq!(backing, 21.0);
}

#[test]
fn number_field_vertical_scrub_and_drag_threshold_respect_disabled() {
    let previews = Arc::new(Mutex::new(Vec::<f64>::new()));
    let commits = Arc::new(Mutex::new(Vec::<f64>::new()));
    let previews_cb = Arc::clone(&previews);
    let commits_cb = Arc::clone(&commits);

    let (mut harness, (field, val, disabled)) = AgentCoreHarness::mount_with(move || {
        let val = signal(50.0_f64);
        let disabled = signal(false);
        let field = use_number_field_parts(
            RangePartsConfig::from_signal("nf.vert", "Elevation", val)
                .bounds(0.0, 100.0, 1.0)
                .orientation(SliderOrientation::Vertical)
                .scrub_config(
                    ScrubConfig::new()
                        .range(0.0, 100.0)
                        .step(1.0)
                        .sensitivity(1.0)
                        .drag_threshold(5.0),
                )
                .on_preview(move |v| previews_cb.lock().unwrap().push(v))
                .on_commit(move |v| commits_cb.lock().unwrap().push(v))
                .disabled_fn(move || disabled.get()),
        );
        (field.bind_scrub_responder(view()), (field, val, disabled))
    });

    let f = field.clone();
    let node = harness.with_agent(move |_| f.scrub_ref().node().expect("mounted"));

    // Small movement below drag_threshold (3px < 5px) must neither preview nor commit.
    harness.core_mut().component_event(
        ROOT_ID,
        EventKind::Touch,
        &touch_payload(
            TouchPhase::Start,
            node,
            (10.0, 10.0),
            (100.0, 200.0),
            0.0,
            Modifiers::default(),
        ),
    );
    harness.core_mut().component_event(
        ROOT_ID,
        EventKind::Touch,
        &touch_payload(
            TouchPhase::Move,
            node,
            (10.0, 7.0),
            (100.0, 197.0),
            16.0,
            Modifiers::default(),
        ),
    );
    harness.core_mut().component_event(
        ROOT_ID,
        EventKind::Touch,
        &touch_payload(
            TouchPhase::End,
            node,
            (10.0, 7.0),
            (100.0, 197.0),
            32.0,
            Modifiers::default(),
        ),
    );
    harness.commit();
    assert!(previews.lock().unwrap().is_empty());
    assert!(commits.lock().unwrap().is_empty());
    assert_eq!(harness.with_agent(move |_| val.get_untracked()), 50.0);

    // Drag upward by 15px (page.y: 200 -> 185) increases value 50 -> 65.
    harness.core_mut().component_event(
        ROOT_ID,
        EventKind::Touch,
        &touch_payload(
            TouchPhase::Start,
            node,
            (10.0, 10.0),
            (100.0, 200.0),
            50.0,
            Modifiers::default(),
        ),
    );
    harness.core_mut().component_event(
        ROOT_ID,
        EventKind::Touch,
        &touch_payload(
            TouchPhase::Move,
            node,
            (10.0, -5.0),
            (100.0, 185.0),
            66.0,
            Modifiers::default(),
        ),
    );
    harness.core_mut().component_event(
        ROOT_ID,
        EventKind::Touch,
        &touch_payload(
            TouchPhase::End,
            node,
            (10.0, -5.0),
            (100.0, 185.0),
            82.0,
            Modifiers::default(),
        ),
    );
    harness.commit();
    assert_eq!(*previews.lock().unwrap(), vec![65.0]);
    assert_eq!(*commits.lock().unwrap(), vec![65.0]);
    assert_eq!(harness.with_agent(move |_| val.get_untracked()), 65.0);

    // When disabled, touch claim is refused and scrub never begins.
    harness.with_agent(move |_| disabled.set(true));
    previews.lock().unwrap().clear();
    commits.lock().unwrap().clear();
    harness.core_mut().component_event(
        ROOT_ID,
        EventKind::Touch,
        &touch_payload(
            TouchPhase::Start,
            node,
            (10.0, 10.0),
            (100.0, 200.0),
            100.0,
            Modifiers::default(),
        ),
    );
    harness.core_mut().component_event(
        ROOT_ID,
        EventKind::Touch,
        &touch_payload(
            TouchPhase::Move,
            node,
            (10.0, -20.0),
            (100.0, 170.0),
            116.0,
            Modifiers::default(),
        ),
    );
    harness.commit();
    let f = field.clone();
    assert!(!harness.with_agent(move |_| f.is_scrubbing()));
    assert!(previews.lock().unwrap().is_empty());
    assert!(commits.lock().unwrap().is_empty());
}

#[test]
fn nsh_agent_actions_and_preview_commit_invariance_without_focus_stealing() {
    let slider_previews = Arc::new(Mutex::new(Vec::<f64>::new()));
    let slider_commits = Arc::new(Mutex::new(Vec::<f64>::new()));
    let nf_previews = Arc::new(Mutex::new(Vec::<f64>::new()));
    let nf_commits = Arc::new(Mutex::new(Vec::<f64>::new()));
    let focus_hits = Arc::new(Mutex::new(0usize));

    let sp = Arc::clone(&slider_previews);
    let sc = Arc::clone(&slider_commits);
    let np = Arc::clone(&nf_previews);
    let nc = Arc::clone(&nf_commits);
    let fh = Arc::clone(&focus_hits);

    let (mut harness, (slider, field, s_val, n_val, disabled)) =
        AgentCoreHarness::mount_with(move || {
            let s_val = signal(20.0_f64);
            let n_val = signal(5.0_f64);
            let disabled = signal(false);

            let slider = use_slider_parts(
                RangePartsConfig::from_signal("agent.slider", "Height", s_val)
                    .bounds(0.0, 100.0, 5.0)
                    .on_preview(move |v| sp.lock().unwrap().push(v))
                    .on_commit(move |v| sc.lock().unwrap().push(v))
                    .disabled_fn(move || disabled.get()),
            );
            let field = use_number_field_parts(
                RangePartsConfig::from_signal("agent.number", "Bevel", n_val)
                    .bounds(0.0, 20.0, 1.0)
                    .on_preview(move |v| np.lock().unwrap().push(v))
                    .on_commit(move |v| nc.lock().unwrap().push(v)),
            );

            let fh2 = Arc::clone(&fh);
            let root = view()
                .child(slider.bind_track(view().on_focus(move || {
                    *fh.lock().unwrap() += 1;
                })))
                .child(field.bind_scrub_responder(view().on_focus(move || {
                    *fh2.lock().unwrap() += 1;
                })));
            (root, (slider, field, s_val, n_val, disabled))
        });

    let observed = Arc::new(Mutex::new(Vec::<ObservedChange>::new()));
    let obs_sink = Arc::clone(&observed);
    let _obs_guard = harness.registry().observe(
        move |ev| obs_sink.lock().unwrap().push(ev.clone()),
        ObserveOptions::default(),
    );

    // Snapshot exposes both controls with expected state keys.
    let snap = harness.snapshot(AgentSnapshotOptions::default());
    let s_comp = snap
        .iter()
        .find(|c| c.label.as_deref() == Some("Height"))
        .expect("slider in snapshot");
    assert_eq!(s_comp.component, "slider");
    assert_eq!(s_comp.state.get("value"), Some(&json!(20.0)));
    assert_eq!(s_comp.state.get("min"), Some(&json!(0.0)));
    assert_eq!(s_comp.state.get("max"), Some(&json!(100.0)));
    assert_eq!(s_comp.state.get("step"), Some(&json!(5.0)));

    // Agent actions: setValue, increment, decrement (including clamped setValue at max!).
    let res = harness.act(&[
        AgentStep::new("agent.slider", "setValue").with_arg(json!(42.0)), // snaps to 40.0
        AgentStep::new("agent.slider", "increment").with_arg(json!(2.0)), // -> 50.0
        AgentStep::new("agent.slider", "decrement"),                      // -> 45.0
        AgentStep::new("agent.slider", "setValue").with_arg(json!(999.0)), // clamps to 100.0
        AgentStep::new("agent.slider", "setValue").with_arg(json!(999.0)), // already at 100.0 -> still ok!
        AgentStep::new("agent.number", "setValue").with_arg(json!(12.0)),
        AgentStep::new("agent.number", "increment").with_arg(json!(3.0)), // -> 15.0
        AgentStep::new("agent.number", "decrement").with_arg(json!(5.0)), // -> 10.0
    ]);
    for step in &res {
        assert!(step.ok, "agent step failed: {step:?}");
    }

    let (sv, nv) = harness.with_agent(move |_| (s_val.get_untracked(), n_val.get_untracked()));
    assert_eq!(sv, 100.0);
    assert_eq!(nv, 10.0);
    assert_eq!(
        *slider_commits.lock().unwrap(),
        vec![40.0, 50.0, 45.0, 100.0, 100.0]
    );
    assert_eq!(*nf_commits.lock().unwrap(), vec![12.0, 15.0, 10.0]);
    // Agent actions must NEVER invoke live drag previews or steal OS focus.
    assert!(slider_previews.lock().unwrap().is_empty());
    assert!(nf_previews.lock().unwrap().is_empty());
    assert_eq!(*focus_hits.lock().unwrap(), 0);

    // Observed changes carry AgentChangeSource::Agent.
    let obs = observed.lock().unwrap();
    assert!(
        obs.iter()
            .any(|ev| ev.source == AgentChangeSource::Agent && ev.value == json!(40.0))
    );
    assert!(
        obs.iter()
            .any(|ev| ev.source == AgentChangeSource::Agent && ev.value == json!(10.0))
    );

    // Disabled control rejects agent mutations with AgentErrorCode::Disabled.
    harness.with_agent(move |_| disabled.set(true));
    let denied = harness.act(&[AgentStep::new("agent.slider", "setValue").with_arg(json!(10.0))]);
    assert!(!denied[0].ok);
    assert_eq!(denied[0].error, Some(AgentErrorCode::Disabled));
    let (sv, nv) = harness.with_agent(move |_| (slider.value(), field.value()));
    assert_eq!(sv, 100.0);
    assert_eq!(nv, 10.0);
}

#[test]
fn cadio_focus_mode_pattern_rejected_preview_and_atomic_undo_commit() {
    // Simulates Cadio Focus Mode parameter sliders where `on_preview` runs a fallible
    // 60fps geometry preview (mutating live evaluated state) and `on_set` commits a single
    // undo entry using the pre-drag value without hand-rolled `DragSession` code.
    let live_param = Arc::new(Mutex::new(10.0_f64));
    let committed_history = Arc::new(Mutex::new(Vec::<(f64, f64)>::new()));
    let preview_log = Arc::new(Mutex::new(Vec::<f64>::new()));

    let live_get = Arc::clone(&live_param);
    let live_preview = Arc::clone(&live_param);
    let live_commit = Arc::clone(&live_param);
    let history_cb = Arc::clone(&committed_history);
    let preview_log_cb = Arc::clone(&preview_log);
    let start_slot = Arc::new(Mutex::new(10.0_f64));
    let start_commit = Arc::clone(&start_slot);

    let (mut harness, slider) = AgentCoreHarness::mount_with(move || {
        let slider = use_slider_parts(
            RangePartsConfig::new(
                "cadio.focus:param:fillet_r",
                "fillet_r",
                move || *live_get.lock().unwrap(),
                move |next| {
                    let prev = *start_commit.lock().unwrap();
                    *live_commit.lock().unwrap() = next;
                    *start_commit.lock().unwrap() = next;
                    history_cb.lock().unwrap().push((prev, next));
                    Ok(())
                },
            )
            .bounds(1.0, 20.0, 1.0)
            .on_preview(move |next| {
                // Simulate B-Rep kernel refusing fillet radius > 15mm!
                if next > 15.0 {
                    return Err("fillet radius exceeds edge length".to_string());
                }
                *live_preview.lock().unwrap() = next;
                preview_log_cb.lock().unwrap().push(next);
                Ok(())
            }),
        );
        (slider.bind_track(view()), slider)
    });

    let observed = Arc::new(Mutex::new(Vec::<ObservedChange>::new()));
    let obs_sink = Arc::clone(&observed);
    let _obs_guard = harness.registry().observe(
        move |ev| obs_sink.lock().unwrap().push(ev.clone()),
        ObserveOptions::default(),
    );

    harness.with_agent(move |_| {
        slider.set_track_extent(190.0); // 10px per 1.0 unit across [1.0, 20.0]

        // Drag from 10.0 -> 14.0 (accepted) -> 18.0 (refused by B-Rep!) -> release commits 14.0!
        assert_eq!(slider.begin_drag_at(130.0, false), Some(14.0)); // 1 + 13 = 14
        assert_eq!(slider.update_drag_to(170.0, false), Some(14.0)); // 18 refused -> stays 14
        assert_eq!(slider.draft_value(), Some(14.0));
        let commit = slider.commit_drag().unwrap().expect("should commit");
        assert_eq!(commit.previous, 10.0);
        assert_eq!(commit.value, 14.0);
        assert!(commit.changed);
    });

    assert_eq!(*preview_log.lock().unwrap(), vec![14.0]);
    assert_eq!(*committed_history.lock().unwrap(), vec![(10.0, 14.0)]);
    // Even though `on_preview` already mutated `live_param` to 14.0 before release,
    // `AgentRegistry` still observes the accurate `10.0 -> 14.0` Pointer transition!
    let obs = observed.lock().unwrap();
    assert_eq!(obs.len(), 1);
    assert_eq!(obs[0].previous, json!(10.0));
    assert_eq!(obs[0].value, json!(14.0));
    assert_eq!(obs[0].source, AgentChangeSource::Pointer);
}

#[test]
fn clamp_and_snap_and_legacy_range_callers_remain_backward_compatible() {
    assert_eq!(clamp_and_snap(f64::NAN, 10.0, 20.0, 1.0), 10.0);
    assert_eq!(clamp_and_snap(15.3, 20.0, 10.0, 0.5), 15.5);
    assert_eq!(
        clamp_and_snap(-0.0, -10.0, 10.0, 1.0).to_bits(),
        0.0_f64.to_bits()
    );
    assert_eq!(clamp_and_snap(5.37, 0.0, 10.0, 0.0), 5.37);

    // Legacy caller using RangePartsConfig::new without on_preview / on_commit.
    AgentTestHarness::with_setup(
        |_reg| {
            let s_get = Arc::new(Mutex::new(25.0_f64));
            let s_set = Arc::clone(&s_get);
            let slider: SliderParts = use_slider_parts(
                RangePartsConfig::new(
                    "legacy.slider",
                    "Legacy",
                    move || *s_get.lock().unwrap(),
                    move |next| {
                        *s_set.lock().unwrap() = next;
                        Ok(())
                    },
                )
                .bounds(0.0, 100.0, 5.0),
            );
            let nf_val: Signal<f64> = signal(4.0);
            let nf: NumberFieldParts = use_number_field_parts(
                RangePartsConfig::from_signal("legacy.nf", "Count", nf_val).bounds(0.0, 10.0, 1.0),
            );
            (slider, nf, nf_val)
        },
        |_reg, (slider, nf, nf_val)| {
            slider.set_track_extent(100.0);
            assert_eq!(slider.value_for_fraction(0.53), 55.0);
            assert_eq!(slider.begin_drag_at(60.0, false), Some(60.0));
            assert_eq!(slider.value(), 25.0);
            assert_eq!(slider.display_value(), 60.0);
            let committed = slider.commit_drag().unwrap().unwrap();
            assert_eq!(committed.value, 60.0);
            assert_eq!(slider.value(), 60.0);

            nf.increment(2.0).unwrap();
            assert_eq!(nf_val.get_untracked(), 6.0);
            nf.decrement(1.0).unwrap();
            assert_eq!(nf_val.get_untracked(), 5.0);
        },
    );
}

#[test]
fn slider_nested_bind_thumb_drags_without_coordinate_jump_horizontal_and_vertical() {
    // P1 #1 regression: grabbing a nested bind_thumb whose TouchPoint::location is thumb-local
    // (e.g. (5, 5)) must anchor at the current value and drag via gesture.delta without jumping.
    let previews = Arc::new(Mutex::new(Vec::<f64>::new()));
    let commits = Arc::new(Mutex::new(Vec::<(f64, f64)>::new()));
    let previews_cb = Arc::clone(&previews);
    let commits_cb = Arc::clone(&commits);

    let (mut harness, (h_slider, h_val, v_slider, v_val)) =
        AgentCoreHarness::mount_with(move || {
            let h_val = signal(50.0_f64);
            let h_slider = use_slider_parts(
                RangePartsConfig::from_signal("slider.thumb.h", "Horizontal", h_val)
                    .bounds(0.0, 100.0, 1.0)
                    .on_preview(move |v| previews_cb.lock().unwrap().push(v))
                    .on_commit_change(move |prev, next| {
                        commits_cb.lock().unwrap().push((prev, next))
                    }),
            );
            let v_val = signal(0.0_f64);
            let v_slider = use_slider_parts(
                RangePartsConfig::from_signal("slider.thumb.v", "Vertical", v_val)
                    .bounds(-10.0, 10.0, 1.0)
                    .orientation(SliderOrientation::Vertical),
            );
            let root = view()
                .child(h_slider.bind_track(view().child(h_slider.bind_thumb(view()))))
                .child(v_slider.bind_track(view().child(v_slider.bind_thumb(view()))));
            (root, (h_slider, h_val, v_slider, v_val))
        });

    let hs = h_slider.clone();
    let vs = v_slider.clone();
    let (h_thumb, v_thumb) = harness.with_agent(move |_| {
        hs.set_track_extent(200.0);
        vs.set_track_extent(100.0);
        (
            hs.thumb_ref().node().expect("h thumb mounted"),
            vs.thumb_ref().node().expect("v thumb mounted"),
        )
    });

    // Horizontal thumb click with thumb-local location=(5, 5): must stay at 50.0 (NOT jump to 2.5!).
    harness.core_mut().component_event(
        ROOT_ID,
        EventKind::Touch,
        &touch_payload(
            TouchPhase::Start,
            h_thumb,
            (5.0, 5.0),
            (120.0, 40.0),
            0.0,
            Modifiers::default(),
        ),
    );
    harness.commit();
    let hs = h_slider.clone();
    let (dragging, draft) = harness.with_agent(move |_| (hs.is_dragging(), hs.draft_value()));
    assert!(dragging);
    assert_eq!(draft, Some(50.0));
    assert!(
        previews.lock().unwrap().is_empty(),
        "thumb press must not jump or emit bogus preview"
    );

    // Drag right +40px on 200px track (+20.0 -> 70.0) and release.
    harness.core_mut().component_event(
        ROOT_ID,
        EventKind::Touch,
        &touch_payload(
            TouchPhase::Move,
            h_thumb,
            (45.0, 5.0),
            (160.0, 40.0),
            16.0,
            Modifiers::default(),
        ),
    );
    harness.core_mut().component_event(
        ROOT_ID,
        EventKind::Touch,
        &touch_payload(
            TouchPhase::End,
            h_thumb,
            (45.0, 5.0),
            (160.0, 40.0),
            32.0,
            Modifiers::default(),
        ),
    );
    harness.commit();
    assert_eq!(*previews.lock().unwrap(), vec![70.0]);
    assert_eq!(*commits.lock().unwrap(), vec![(50.0, 70.0)]);
    assert_eq!(harness.with_agent(move |_| h_val.get_untracked()), 70.0);

    // Vertical thumb drag upward by 20px on 100px track (-10..10 span 20 -> +4.0).
    harness.core_mut().component_event(
        ROOT_ID,
        EventKind::Touch,
        &touch_payload(
            TouchPhase::Start,
            v_thumb,
            (6.0, 6.0),
            (30.0, 150.0),
            50.0,
            Modifiers::default(),
        ),
    );
    harness.core_mut().component_event(
        ROOT_ID,
        EventKind::Touch,
        &touch_payload(
            TouchPhase::Move,
            v_thumb,
            (6.0, -14.0),
            (30.0, 130.0),
            66.0,
            Modifiers::default(),
        ),
    );
    harness.core_mut().component_event(
        ROOT_ID,
        EventKind::Touch,
        &touch_payload(
            TouchPhase::End,
            v_thumb,
            (6.0, -14.0),
            (30.0, 130.0),
            82.0,
            Modifiers::default(),
        ),
    );
    harness.commit();
    assert_eq!(harness.with_agent(move |_| v_val.get_untracked()), 4.0);
}

#[test]
fn dragging_and_scrubbing_signals_avoid_per_frame_churn() {
    // P1 #2 regression: is_dragging() / is_scrubbing() must only notify on start/end transitions,
    // never on intermediate 60fps move frames; no-op scrub moves must not bump scrub_revision.
    let drag_effect_runs = Arc::new(Mutex::new(Vec::<bool>::new()));
    let scrub_effect_runs = Arc::new(Mutex::new(Vec::<bool>::new()));
    let scrub_state_runs = Arc::new(Mutex::new(0usize));

    let drag_runs_cb = Arc::clone(&drag_effect_runs);
    let scrub_runs_cb = Arc::clone(&scrub_effect_runs);
    let state_runs_cb = Arc::clone(&scrub_state_runs);

    let (mut harness, (slider, field)) = AgentCoreHarness::mount_with(move || {
        let s_val = signal(20.0_f64);
        let n_val = signal(10.0_f64);
        let slider = use_slider_parts(
            RangePartsConfig::from_signal("churn.slider", "Slider", s_val).bounds(0.0, 100.0, 1.0),
        );
        let field = use_number_field_parts(
            RangePartsConfig::from_signal("churn.nf", "Field", n_val)
                .bounds(0.0, 100.0, 5.0)
                .scrub_sensitivity(1.0),
        );

        let s_watch = slider.clone();
        effect(move || {
            drag_runs_cb.lock().unwrap().push(s_watch.is_dragging());
        });
        let f_watch = field.clone();
        effect(move || {
            scrub_runs_cb.lock().unwrap().push(f_watch.is_scrubbing());
        });
        let f_state_watch = field.clone();
        effect(move || {
            let _ = f_state_watch.scrub_state();
            *state_runs_cb.lock().unwrap() += 1;
        });

        let root = view()
            .child(slider.bind_track(view()))
            .child(field.bind_scrub_responder(view()));
        (root, (slider, field))
    });

    harness.commit();
    assert_eq!(*drag_effect_runs.lock().unwrap(), vec![false]);
    assert_eq!(*scrub_effect_runs.lock().unwrap(), vec![false]);

    // Drive 6 distinct slider drag move frames between start and end.
    let s = slider.clone();
    harness.with_agent(move |_| {
        s.set_track_extent(100.0);
        s.begin_drag_at(20.0, false);
    });
    harness.commit();
    for delta in [5.0, 10.0, 15.0, 20.0, 25.0, 30.0] {
        let s = slider.clone();
        harness.with_agent(move |_| {
            s.update_drag_by(delta, false);
        });
        harness.commit();
    }
    let s = slider.clone();
    harness.with_agent(move |_| {
        let _ = s.commit_drag();
    });
    harness.commit();
    assert_eq!(
        *drag_effect_runs.lock().unwrap(),
        vec![false, true, false],
        "is_dragging effect must fire only on initial/start/end"
    );

    // Drive scrub moves: several real moves + several over-drag no-op moves at max (100.0).
    let f = field.clone();
    harness.with_agent(move |_| f.begin_scrub(0.0));
    harness.commit();
    for pos in [10.0, 20.0, 40.0, 90.0] {
        let f = field.clone();
        harness.with_agent(move |_| {
            f.update_scrub(pos, false);
        });
        harness.commit();
    }
    let state_runs_at_max = *scrub_state_runs.lock().unwrap();
    // Further moves clamped at 100.0 neither change ScrubState nor last_accepted -> 0 bumps!
    for pos in [120.0, 150.0, 200.0] {
        let f = field.clone();
        harness.with_agent(move |_| {
            f.update_scrub(pos, false);
        });
        harness.commit();
    }
    assert_eq!(
        *scrub_state_runs.lock().unwrap(),
        state_runs_at_max,
        "clamped no-op scrub frames must not bump scrub_revision"
    );
    let f = field.clone();
    harness.with_agent(move |_| {
        let _ = f.commit_scrub();
    });
    harness.commit();
    assert_eq!(
        *scrub_effect_runs.lock().unwrap(),
        vec![false, true, false],
        "is_scrubbing effect must fire only on initial/start/end"
    );
}

#[test]
fn number_field_custom_scrub_config_inherits_bounds_and_trims_fp_noise() {
    // P1 #3 regression: passing a partial ScrubConfig (without min/max/step) must inherit
    // RangePartsConfig bounds, and 0.1-step snapping must trim FP noise (0.3, not 0.30000000000000004).
    let previews = Arc::new(Mutex::new(Vec::<f64>::new()));
    let commits = Arc::new(Mutex::new(Vec::<f64>::new()));
    let previews_cb = Arc::clone(&previews);
    let commits_cb = Arc::clone(&commits);

    let (mut harness, (inherited, explicit, v_inh, v_exp)) =
        AgentCoreHarness::mount_with(move || {
            let v_inh = signal(0.0_f64);
            let inherited = use_number_field_parts(
                RangePartsConfig::from_signal("nf.inherit", "Radius", v_inh)
                    .bounds(0.0, 10.0, 0.1)
                    .scrub_config(ScrubConfig::new().drag_threshold(5.0).sensitivity(0.1))
                    .on_preview(move |v| previews_cb.lock().unwrap().push(v))
                    .on_commit(move |v| commits_cb.lock().unwrap().push(v)),
            );
            let v_exp = signal(15.0_f64);
            let explicit = use_number_field_parts(
                RangePartsConfig::from_signal("nf.explicit", "Explicit", v_exp)
                    .bounds(0.0, 100.0, 1.0)
                    .scrub_config(ScrubConfig::new().range(10.0, 20.0).step(2.0)),
            );
            (view(), (inherited, explicit, v_inh, v_exp))
        });

    let f = inherited.clone();
    harness.with_agent(move |_| {
        f.begin_scrub(0.0);
        // Below 5px threshold -> ignored.
        assert_eq!(f.update_scrub(3.0, false), Some(0.0));
        // Wait: crossing threshold at 3px? No, move to 6px (>5px): delta from start=6 * 0.1 = 0.6 -> 0.6,
        // then -3px -> 0.3 (exact 0.3 without binary FP noise!).
        assert_eq!(f.update_scrub(6.0, false), Some(0.6));
        assert_eq!(f.update_scrub(3.0, false), Some(0.3));
        // Over-drag way past max (10.0) clamps to 10.0 (inherited from config.bounds!).
        assert_eq!(f.update_scrub(500.0, false), Some(10.0));
        // Drop back to 0.3 and commit.
        assert_eq!(f.update_scrub(403.0, false), Some(0.3));
        let commit = f.commit_scrub().unwrap().expect("committed");
        assert_eq!(commit.value, 0.3);
    });
    assert_eq!(*previews.lock().unwrap(), vec![0.6, 0.3, 10.0, 0.3]);
    assert_eq!(*commits.lock().unwrap(), vec![0.3]);
    assert_eq!(harness.with_agent(move |_| v_inh.get_untracked()), 0.3);

    // Explicit min/max/step on ScrubConfig still override config.bounds.
    let e = explicit.clone();
    harness.with_agent(move |_| {
        e.begin_scrub(0.0);
        assert_eq!(e.update_scrub(50.0, false), Some(20.0));
        assert_eq!(e.update_scrub(-50.0, false), Some(10.0));
        let commit = e.commit_scrub().unwrap().expect("committed");
        assert_eq!(commit.value, 10.0);
    });
    assert_eq!(harness.with_agent(move |_| v_exp.get_untracked()), 10.0);
}

#[test]
fn failed_commit_rolls_back_preview_and_backing_signal_without_observed_change() {
    // P1 #4 regression: failed on_commit / on_commit_change rolls back on_preview(origin),
    // restores from_signal backing Signal<f64>, and emits zero ObservedChange.
    let slider_previews = Arc::new(Mutex::new(Vec::<f64>::new()));
    let nf_previews = Arc::new(Mutex::new(Vec::<f64>::new()));
    let sp = Arc::clone(&slider_previews);
    let np = Arc::clone(&nf_previews);

    let (mut harness, (slider, field, s_val, n_val)) = AgentCoreHarness::mount_with(move || {
        let s_val = signal(20.0_f64);
        let slider = use_slider_parts(
            RangePartsConfig::from_signal("rollback.slider", "Slider", s_val)
                .bounds(0.0, 100.0, 1.0)
                .on_preview(move |v| sp.lock().unwrap().push(v))
                .on_commit_change(move |_prev, _next| Err("commit rejected".to_string())),
        );
        let n_val = signal(10.0_f64);
        let field = use_number_field_parts(
            RangePartsConfig::from_signal("rollback.nf", "Field", n_val)
                .bounds(0.0, 100.0, 1.0)
                .scrub_sensitivity(1.0)
                .on_preview(move |v| np.lock().unwrap().push(v))
                .on_commit(move |_next| Err("scrub rejected".to_string())),
        );
        (view(), (slider, field, s_val, n_val))
    });

    let observed = Arc::new(Mutex::new(Vec::<ObservedChange>::new()));
    let obs_sink = Arc::clone(&observed);
    let _obs_guard = harness.registry().observe(
        move |ev| obs_sink.lock().unwrap().push(ev.clone()),
        ObserveOptions::default(),
    );

    let s = slider.clone();
    harness.with_agent(move |_| {
        s.set_track_extent(100.0);
        assert_eq!(s.begin_drag_at(60.0, false), Some(60.0));
        let err = s.commit_drag().expect_err("commit should fail");
        assert_eq!(err, "commit rejected");
        assert!(!s.is_dragging());
    });
    assert_eq!(*slider_previews.lock().unwrap(), vec![60.0, 20.0]);
    assert_eq!(harness.with_agent(move |_| s_val.get_untracked()), 20.0);

    let f = field.clone();
    harness.with_agent(move |_| {
        f.begin_scrub(0.0);
        assert_eq!(f.update_scrub(25.0, false), Some(35.0));
        let err = f.commit_scrub().expect_err("scrub commit should fail");
        assert_eq!(err, "scrub rejected");
        assert!(!f.is_scrubbing());
    });
    assert_eq!(*nf_previews.lock().unwrap(), vec![35.0, 10.0]);
    assert_eq!(harness.with_agent(move |_| n_val.get_untracked()), 10.0);

    // Agent setValue failing on_commit also restores backing signal cleanly.
    let agent_res = harness.act(&[AgentStep::new("rollback.nf", "setValue").with_arg(json!(50.0))]);
    assert!(!agent_res[0].ok);
    assert_eq!(harness.with_agent(move |_| n_val.get_untracked()), 10.0);
    assert!(
        observed.lock().unwrap().is_empty(),
        "failed commits must not emit ObservedChange"
    );
}

#[test]
fn math_edge_cases_infinities_large_magnitudes_continuous_step_and_non_finite_steps() {
    // P1 #5 regression: +/-INF clamping, large finite values, step <= 0.0 stepping, and non-finite steps.
    assert_eq!(clamp_and_snap(f64::INFINITY, 0.0, 100.0, 1.0), 100.0);
    assert_eq!(clamp_and_snap(f64::NEG_INFINITY, 0.0, 100.0, 1.0), 0.0);
    assert_eq!(clamp_and_snap(f64::NAN, 10.0, 20.0, 1.0), 10.0);
    let big = clamp_and_snap(1e295, 0.0, 1e300, 1.0);
    assert!(big.is_finite() && big == 1e295);

    let (mut harness, (slider, field, s_val, n_val)) = AgentCoreHarness::mount_with(move || {
        let s_val = signal(50.0_f64);
        // Continuous range (step = 0.0): effective_step is 1% of [0, 100] = 1.0!
        let slider = use_slider_parts(
            RangePartsConfig::from_signal("math.slider", "Continuous", s_val)
                .bounds(0.0, 100.0, 0.0),
        );
        let n_val = signal(50.0_f64);
        let field = use_number_field_parts(
            RangePartsConfig::from_signal("math.nf", "ContinuousNF", n_val).bounds(0.0, 100.0, 0.0),
        );
        (view(), (slider, field, s_val, n_val))
    });

    let s = slider.clone();
    let f = field.clone();
    harness.with_agent(move |_| {
        assert_eq!(s.increment(1.0), Ok(()));
        assert_eq!(s_val.get_untracked(), 51.0);
        assert_eq!(s.decrement(1.0), Ok(()));
        assert_eq!(s_val.get_untracked(), 50.0);
        assert_eq!(s.step_by(1.0, false), Ok(51.0));
        assert_eq!(s.step_by(1.0, true), Ok(51.1));

        assert_eq!(f.increment(2.0), Ok(()));
        assert_eq!(n_val.get_untracked(), 52.0);
        assert_eq!(f.decrement(2.0), Ok(()));
        assert_eq!(n_val.get_untracked(), 50.0);

        // Non-finite steps must be rejected without mutating!
        assert!(s.increment(f64::NAN).is_err());
        assert!(s.decrement(f64::INFINITY).is_err());
        assert!(s.step_by(f64::NAN, false).is_err());
        assert!(f.increment(f64::NEG_INFINITY).is_err());
        assert_eq!(s_val.get_untracked(), 51.1);
        assert_eq!(n_val.get_untracked(), 50.0);
    });

    // Agent increment with huge finite step count overflows prev+delta to +INF -> clamps to max (100.0), NOT min!
    let res = harness.act(&[
        AgentStep::new("math.slider", "increment").with_arg(json!(1e308)),
        AgentStep::new("math.nf", "decrement").with_arg(json!(1e308)),
        AgentStep::new("math.nf", "increment").with_arg(json!("bad")),
    ]);
    assert!(res[0].ok);
    assert!(res[1].ok);
    assert!(!res[2].ok);
    let (sv, nv) = harness.with_agent(move |_| (s_val.get_untracked(), n_val.get_untracked()));
    assert_eq!(sv, 100.0);
    assert_eq!(nv, 0.0);
}

#[test]
fn cadio_drop_in_dynamic_bounds_on_commit_change_and_on_cancel_without_shadow_state() {
    // P2 #1 regression: dynamic bounds_fn + set_bounds + on_commit_change(prev, next) + on_cancel(origin)
    // work live without remounting or shadow start_slot tracking.
    let history = Arc::new(Mutex::new(Vec::<(f64, f64)>::new()));
    let cancels = Arc::new(Mutex::new(Vec::<f64>::new()));
    let previews = Arc::new(Mutex::new(Vec::<f64>::new()));
    let hist_cb = Arc::clone(&history);
    let cancel_cb = Arc::clone(&cancels);
    let prev_cb = Arc::clone(&previews);

    let (mut harness, (slider, field, bounds_sig, val, nf_val)) =
        AgentCoreHarness::mount_with(move || {
            let bounds_sig = signal((0.0_f64, 20.0_f64, 1.0_f64));
            let val = signal(10.0_f64);
            let slider = use_slider_parts(
                RangePartsConfig::from_signal("cadio.dyn.slider", "Radius", val)
                    .bounds_fn(move || bounds_sig.get())
                    .on_preview(move |v| prev_cb.lock().unwrap().push(v))
                    .on_commit_change(move |prev, next| {
                        hist_cb.lock().unwrap().push((prev, next));
                    })
                    .on_cancel(move |origin| {
                        cancel_cb.lock().unwrap().push(origin);
                    }),
            );

            let nf_val = signal(10.0_f64);
            let field = use_number_field_parts(
                RangePartsConfig::from_signal("cadio.dyn.nf", "Width", nf_val)
                    .bounds(0.0, 20.0, 1.0)
                    .scrub_sensitivity(1.0),
            );
            (
                view().child(slider.bind_track(view())),
                (slider, field, bounds_sig, val, nf_val),
            )
        });

    let s = slider.clone();
    harness.with_agent(move |_| {
        s.set_track_extent(200.0);
        // Drag 10.0 -> 15.0 and cancel: fires on_preview(10.0) rollback + on_cancel(10.0), 0 commits.
        assert_eq!(s.begin_drag_at(150.0, false), Some(15.0));
        assert_eq!(s.cancel_drag(), Some(10.0));
    });
    assert_eq!(*previews.lock().unwrap(), vec![15.0, 10.0]);
    assert_eq!(*cancels.lock().unwrap(), vec![10.0]);
    assert!(history.lock().unwrap().is_empty());

    // Update bounds live to [0.0, 50.0, 0.5] WITHOUT remounting.
    harness.with_agent(move |_| bounds_sig.set((0.0, 50.0, 0.5)));
    harness.commit();

    // Agent snapshot immediately reflects updated bounds.
    let snap = harness.snapshot(AgentSnapshotOptions::default());
    let comp = snap
        .iter()
        .find(|c| c.label.as_deref() == Some("Radius"))
        .expect("dynamic slider in snapshot");
    assert_eq!(comp.state.get("max"), Some(&json!(50.0)));
    assert_eq!(comp.state.get("step"), Some(&json!(0.5)));

    // Drag to 75% on updated [0, 50] range -> 37.5, commits (10.0, 37.5) via on_commit_change!
    let s = slider.clone();
    harness.with_agent(move |_| {
        assert_eq!((s.min(), s.max(), s.step()), (0.0, 50.0, 0.5));
        assert!((s.fraction() - 0.2).abs() < 1e-9); // 10 / 50 = 0.2
        assert_eq!(s.begin_drag_at(150.0, false), Some(37.5));
        let commit = s.commit_drag().unwrap().expect("committed");
        assert_eq!((commit.previous, commit.value), (10.0, 37.5));
    });
    assert_eq!(*history.lock().unwrap(), vec![(10.0, 37.5)]);
    assert_eq!(harness.with_agent(move |_| val.get_untracked()), 37.5);

    // NumberFieldParts::set_bounds dynamically expands scrub range & step.
    let f = field.clone();
    harness.with_agent(move |_| {
        f.set_bounds(0.0, 200.0, 2.0);
        f.begin_scrub(0.0);
        assert_eq!(f.update_scrub(150.0, false), Some(160.0));
        let commit = f.commit_scrub().unwrap().expect("committed");
        assert_eq!(commit.value, 160.0);
    });
    assert_eq!(harness.with_agent(move |_| nf_val.get_untracked()), 160.0);
}

#[test]
fn slider_track_extent_is_reactive_and_thumb_unmount_preserves_keyboard_and_presence() {
    // P2 #2 & #3 regression:
    // - track_extent() notifies reactive effects when layout or set_track_extent updates.
    // - Unmounting a focused conditional bind_thumb resets thumb_focused (so track regains
    //   keyboard stepping) AND preserves the track's AgentPresenceStore element binding.
    let observed_extents = Arc::new(Mutex::new(Vec::<f64>::new()));
    let ext_cb = Arc::clone(&observed_extents);

    let (mut harness, (slider, bridge, presence, show_thumb, val)) =
        AgentCoreHarness::mount_with(move || {
            let bridge = use_live_agent_bridge();
            let presence = use_agent_presence();
            let show_thumb = signal(true);
            let val = signal(50.0_f64);
            let slider = use_slider_parts(
                RangePartsConfig::from_signal("slider.lifecycle", "Depth", val)
                    .bounds(0.0, 100.0, 1.0),
            );

            let s_ext = slider.clone();
            effect(move || {
                ext_cb.lock().unwrap().push(s_ext.track_extent());
            });

            let s_thumb = slider.clone();
            let root = view().relative().w(px(400.0)).h(px(200.0)).child(
                slider.bind_track(
                    view()
                        .absolute()
                        .left(px(20.0))
                        .top(px(40.0))
                        .w(px(200.0))
                        .h(px(20.0))
                        .child(when(
                            move || show_thumb.get(),
                            move || s_thumb.bind_thumb(view().w(px(12.0)).h(px(20.0))),
                        )),
                ),
            );
            (root, (slider, bridge, presence, show_thumb, val))
        });

    harness.commit();
    assert_eq!(*observed_extents.lock().unwrap(), vec![0.0]);

    let s = slider.clone();
    let (track_node, thumb_node) = harness.with_agent(move |_| {
        (
            s.track_ref().node().expect("track mounted"),
            s.thumb_ref().node().expect("thumb mounted"),
        )
    });

    // Layout event updates reactive track_extent() effect.
    harness.core_mut().component_event(
        track_node,
        EventKind::Layout,
        &EventPayload::Layout(bounds(20.0, 40.0, 240.0, 20.0)),
    );
    harness.commit();
    assert_eq!(*observed_extents.lock().unwrap(), vec![0.0, 240.0]);

    // Explicit set_track_extent also notifies reactive track_extent() effect.
    let s = slider.clone();
    harness.with_agent(move |_| s.set_track_extent(300.0));
    harness.commit();
    assert_eq!(*observed_extents.lock().unwrap(), vec![0.0, 240.0, 300.0]);

    // Focus the thumb, then unmount it WITHOUT sending Blur.
    harness
        .core_mut()
        .component_event(thumb_node, EventKind::Focus, &EventPayload::None);
    harness.commit();
    harness.with_agent(move |_| show_thumb.set(false));
    harness.commit();

    // Track must immediately handle KeyDown (thumb_focused was cleared by cleanup!).
    harness.core_mut().component_event(
        track_node,
        EventKind::KeyDown,
        &key_payload("ArrowRight", Modifiers::default()),
    );
    harness.commit();
    assert_eq!(
        harness.with_agent(move |_| val.get_untracked()),
        51.0,
        "track must regain keyboard stepping after focused thumb unmounts"
    );

    // AgentPresenceStore must STILL have the surviving track bound (resolving real bounds!).
    let actor = AgentActor::new("alan", "Alan");
    let alan = bridge.with_actor(actor);
    let batch = harness.with_agent(move |_| {
        alan.act_batch(
            &[AgentStep::new("slider.lifecycle", "increment").with_arg(json!(4.0))],
            ActOptions::default(),
        )
        .expect("act_batch succeeds")
    });
    assert!(batch.ok);
    harness.flush_tasks();
    let cursor = harness
        .with_agent(move |_| presence.cursor_for("alan"))
        .expect("cursor recorded");
    assert!(
        cursor.bounds.is_some(),
        "track presence binding must survive conditional thumb unmount"
    );
    assert_eq!(harness.with_agent(move |_| val.get_untracked()), 55.0);
}
