use std::sync::{Arc, Mutex};

use nsh_core::geometry::{Bounds, Size, point, px};
use nsh_core::keymap::Modifiers;
use nsh_core::prelude::{Interactive, ParentElement, SharedString, Signal, signal, view};
use nsh_core::{
    EventKind, EventPayload, KeyEvent, NodeId, PointerType, ROOT_ID, TouchEvent, TouchPhase,
    TouchPoint,
};
use nsh_ui_sdk::{
    AgentChangeSource, AgentCoreHarness, AgentErrorCode, AgentSnapshotOptions, AgentStep,
    AgentTestHarness, NumberFieldParts, ObserveOptions, ObservedChange, RangePartsConfig,
    ScrubConfig, SliderOrientation, SliderParts, clamp_and_snap, use_number_field_parts,
    use_slider_parts,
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
