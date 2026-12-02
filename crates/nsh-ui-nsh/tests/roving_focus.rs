use std::cell::RefCell;
use std::rc::Rc;

use nsh_core::element::Root;
use nsh_core::prelude::*;
use nsh_core::{ApproxTextEngine, Command, Core, MountItem, NodeId};
use nsh_ui_nsh::{
    RovingActivation, RovingFocus, RovingFocusOptions, RovingItemOptions, RovingOrientation,
    RovingStep, provide_roving_focus, use_roving_focus,
};
use serde_json::json;

fn test_core() -> Core<ApproxTextEngine> {
    Core::new(ApproxTextEngine, size(px(800.0), px(600.0)))
}

fn focus_command_targets(batch: &nsh_core::MountBatch) -> Vec<NodeId> {
    batch
        .items
        .iter()
        .filter_map(|item| match item {
            MountItem::Command {
                id,
                command: Command::Focus,
            } => Some(*id),
            _ => None,
        })
        .collect()
}

// --- Test 1: watch_order shadow-tree ordering & keyed reorder ---

thread_local! {
    static ORDER_SNAPSHOT: RefCell<Vec<String>> = const { RefCell::new(Vec::new()) };
    static LAST_MOVED: RefCell<Option<String>> = const { RefCell::new(None) };
    static ITEM_NODES: RefCell<Vec<(String, Option<NodeId>)>> = const { RefCell::new(Vec::new()) };
}

#[component]
fn ReorderableRovingDemo() -> impl IntoElement {
    let keys = signal(vec![1u32, 2, 3]);
    let group = RovingFocus::new(
        RovingFocusOptions::new()
            .orientation(RovingOrientation::Horizontal)
            .looping(true)
            .activation(RovingActivation::Manual)
            .bind_keys(false),
    );
    provide_roving_focus(group.clone());

    let refs: Rc<Vec<ElementRef>> = Rc::new((0..3).map(|_| element_ref()).collect());
    let members: Rc<Vec<_>> = Rc::new(
        (1u32..=3)
            .map(|n| {
                let node = refs[(n - 1) as usize];
                group.register(n.to_string(), node, RovingItemOptions::new())
            })
            .collect(),
    );

    let g_cmd = group.clone();
    let refs_cmd = refs.clone();
    on_host_event("cmd", move |data| match data.as_str() {
        Some("reorder") => keys.set(vec![3, 1, 2]),
        Some("snapshot_order") => {
            let ordered = g_cmd.ordered_keys();
            ORDER_SNAPSHOT.with(|s| *s.borrow_mut() = ordered);
            let nodes: Vec<(String, Option<NodeId>)> = (1u32..=3)
                .map(|n| (n.to_string(), refs_cmd[(n - 1) as usize].node()))
                .collect();
            ITEM_NODES.with(|m| *m.borrow_mut() = nodes);
        }
        Some("first") => {
            let moved = g_cmd.move_focus(RovingStep::First);
            LAST_MOVED.with(|m| *m.borrow_mut() = moved);
        }
        Some("next") => {
            let moved = g_cmd.move_focus(RovingStep::Next);
            LAST_MOVED.with(|m| *m.borrow_mut() = moved);
        }
        Some("last") => {
            let moved = g_cmd.move_focus(RovingStep::Last);
            LAST_MOVED.with(|m| *m.borrow_mut() = moved);
        }
        _ => {}
    });

    view().child(each(
        keys,
        |n| *n,
        move |item, _| {
            let idx = (item.get_untracked() - 1) as usize;
            members[idx].bind(view())
        },
    ))
}

#[test]
fn roving_focus_tracks_live_shadow_tree_order_via_watch_order() {
    ORDER_SNAPSHOT.with(|s| s.borrow_mut().clear());
    LAST_MOVED.with(|m| *m.borrow_mut() = None);

    let mut core = test_core();
    core.mount_root(&Root::new::<ReorderableRovingDemo>(|| ()));
    core.commit().expect("initial commit");

    // Verify initial shadow-tree order [1, 2, 3].
    core.host_event("cmd", &json!("snapshot_order"));
    core.commit();
    assert_eq!(
        ORDER_SNAPSHOT.with(|s| s.borrow().clone()),
        vec!["1", "2", "3"]
    );

    // Reorder keyed children in the shadow tree to [3, 1, 2].
    core.host_event("cmd", &json!("reorder"));
    core.commit();

    // `watch_order` must have automatically reordered `RovingFocus` items.
    core.host_event("cmd", &json!("snapshot_order"));
    core.commit();
    assert_eq!(
        ORDER_SNAPSHOT.with(|s| s.borrow().clone()),
        vec!["3", "1", "2"]
    );

    let node_for = |key: &str| {
        ITEM_NODES.with(|m| {
            m.borrow()
                .iter()
                .find(|(k, _)| k == key)
                .and_then(|(_, id)| *id)
                .expect("element node should be mounted")
        })
    };

    // Moving to First should now target "3" and emit `Command::Focus` for node "3".
    core.host_event("cmd", &json!("first"));
    let batch = core.commit().expect("focus batch");
    assert_eq!(LAST_MOVED.with(|m| m.borrow().clone()), Some("3".into()));
    assert!(
        focus_command_targets(&batch).contains(&node_for("3")),
        "expected Command::Focus for node 3"
    );

    // Next after "3" in [3, 1, 2] should be "1", emitting `Command::Focus` for node "1".
    core.host_event("cmd", &json!("next"));
    let batch = core.commit().expect("next focus batch");
    assert_eq!(LAST_MOVED.with(|m| m.borrow().clone()), Some("1".into()));
    assert!(
        focus_command_targets(&batch).contains(&node_for("1")),
        "expected Command::Focus for node 1"
    );

    // Last in [3, 1, 2] should be "2".
    core.host_event("cmd", &json!("last"));
    core.commit();
    assert_eq!(LAST_MOVED.with(|m| m.borrow().clone()), Some("2".into()));
}

// --- Test 2: disabled skip, looping vs clamping, orientation/RTL, activation, cleanup fallback ---

#[derive(Default, Clone, Debug)]
struct BehaviorTrace {
    activated: Vec<String>,
    stops: Vec<(String, bool)>,
    active_stop: Option<String>,
    key_handled: Vec<bool>,
}

thread_local! {
    static TRACE: RefCell<BehaviorTrace> = RefCell::new(BehaviorTrace::default());
}

#[component]
fn RovingBehaviorDemo() -> impl IntoElement {
    let show_first = signal(true);
    let disable_second = signal(true);

    // Automatic horizontal looping group.
    let auto_group = RovingFocus::new(
        RovingFocusOptions::new()
            .orientation(RovingOrientation::Horizontal)
            .looping(true)
            .activation(RovingActivation::Automatic)
            .bind_keys(false),
    );
    provide_roving_focus(auto_group.clone());
    assert!(use_roving_focus().is_some());

    // Manual vertical non-looping group.
    let manual_group = RovingFocus::new(
        RovingFocusOptions::new()
            .orientation(RovingOrientation::Vertical)
            .looping(false)
            .activation(RovingActivation::Manual)
            .bind_keys(false),
    );

    let r_a = element_ref();
    let r_b = element_ref();
    let r_c = element_ref();

    let m_b = auto_group.register(
        "b",
        r_b,
        RovingItemOptions::new()
            .disabled(disable_second)
            .on_activate(|| TRACE.with(|t| t.borrow_mut().activated.push("b".into()))),
    );
    let m_c = auto_group.register(
        "c",
        r_c,
        RovingItemOptions::new()
            .on_activate(|| TRACE.with(|t| t.borrow_mut().activated.push("c".into()))),
    );

    // Register 2 items in the manual vertical group.
    let mv_1 = manual_group.register(
        "v1",
        element_ref(),
        RovingItemOptions::new()
            .on_activate(|| TRACE.with(|t| t.borrow_mut().activated.push("v1".into()))),
    );
    let mv_2 = manual_group.register(
        "v2",
        element_ref(),
        RovingItemOptions::new()
            .on_activate(|| TRACE.with(|t| t.borrow_mut().activated.push("v2".into()))),
    );

    let m_a_slot: Rc<RefCell<Option<nsh_ui_nsh::RovingMember>>> = Rc::new(RefCell::new(None));
    let m_a_capture = m_a_slot.clone();
    let auto_for_when = auto_group.clone();

    let auto_cmd = auto_group.clone();
    let manual_cmd = manual_group.clone();
    let m_b_cmd = m_b.clone();
    let m_c_cmd = m_c.clone();
    let mv_1_cmd = mv_1.clone();
    let mv_2_cmd = mv_2.clone();
    let m_a_cmd = m_a_slot.clone();

    on_host_event("step", move |data| match data.as_str() {
        Some("record_auto") => {
            let mut stops = Vec::new();
            if let Some(ma) = m_a_cmd.borrow().as_ref() {
                stops.push(("a".into(), untracked(|| ma.is_stop())));
            }
            stops.push(("b".into(), untracked(|| m_b_cmd.is_stop())));
            stops.push(("c".into(), untracked(|| m_c_cmd.is_stop())));
            let active = untracked(|| auto_cmd.active_stop());
            TRACE.with(|t| {
                let mut t = t.borrow_mut();
                t.stops = stops;
                t.active_stop = active;
            });
        }
        Some("auto_right") => {
            let handled = auto_cmd.handle_key_with_rtl("ArrowRight", false);
            TRACE.with(|t| t.borrow_mut().key_handled.push(handled));
        }
        Some("auto_up_ignored") => {
            let handled = auto_cmd.handle_key_with_rtl("ArrowUp", false);
            TRACE.with(|t| t.borrow_mut().key_handled.push(handled));
        }
        Some("auto_rtl_left") => {
            // In RTL horizontal mode, ArrowLeft moves to Next!
            let handled = auto_cmd.handle_key_with_rtl("ArrowLeft", true);
            TRACE.with(|t| t.borrow_mut().key_handled.push(handled));
        }
        Some("unmount_a") => {
            *m_a_cmd.borrow_mut() = None;
            show_first.set(false);
        }
        Some("manual_down_twice") => {
            manual_cmd.focus_key("v1");
            let h1 = manual_cmd.handle_key_with_rtl("ArrowDown", false);
            // Clamped at v2 (looping = false)
            let h2 = manual_cmd.handle_key_with_rtl("ArrowDown", false);
            // Horizontal arrow ignored in Vertical mode
            let h3 = manual_cmd.handle_key_with_rtl("ArrowRight", false);
            TRACE.with(|t| {
                t.borrow_mut().key_handled.extend([h1, h2, h3]);
            });
        }
        Some("record_manual") => {
            let active = untracked(|| manual_cmd.active_stop());
            let stops = vec![
                ("v1".into(), untracked(|| mv_1_cmd.is_stop())),
                ("v2".into(), untracked(|| mv_2_cmd.is_stop())),
            ];
            TRACE.with(|t| {
                let mut t = t.borrow_mut();
                t.active_stop = active;
                t.stops = stops;
            });
        }
        Some("manual_activate_v2") => {
            mv_2_cmd.activate();
        }
        _ => {}
    });

    view()
        .child(when(show_first, move || {
            let m_a = auto_for_when.register(
                "a",
                r_a,
                RovingItemOptions::new()
                    .on_activate(|| TRACE.with(|t| t.borrow_mut().activated.push("a".into()))),
            );
            *m_a_capture.borrow_mut() = Some(m_a.clone());
            m_a.bind(view())
        }))
        .child(m_b.bind(view()))
        .child(m_c.bind(view()))
        .child(mv_1.bind(view()))
        .child(mv_2.bind(view()))
}

#[test]
fn roving_focus_disabled_skip_loop_rtl_activation_and_cleanup_fallback() {
    TRACE.with(|t| *t.borrow_mut() = BehaviorTrace::default());

    let mut core = test_core();
    core.mount_root(&Root::new::<RovingBehaviorDemo>(|| ()));
    core.commit().expect("initial commit");

    // Initial stop is "a" (single tab stop).
    core.host_event("step", &json!("record_auto"));
    core.commit();
    let t = TRACE.with(|t| t.borrow().clone());
    assert_eq!(t.active_stop.as_deref(), Some("a"));
    assert_eq!(
        t.stops,
        vec![("a".into(), true), ("b".into(), false), ("c".into(), false)]
    );

    // ArrowUp is ignored in Horizontal mode.
    core.host_event("step", &json!("auto_up_ignored"));
    // ArrowRight skips disabled "b" and lands on "c" (Automatic activation fires "c").
    core.host_event("step", &json!("auto_right"));
    core.host_event("step", &json!("record_auto"));
    core.commit();
    let t = TRACE.with(|t| t.borrow().clone());
    assert_eq!(t.key_handled, vec![false, true]);
    assert_eq!(t.active_stop.as_deref(), Some("c"));
    assert_eq!(t.activated, vec!["c"]);
    assert_eq!(
        t.stops,
        vec![("a".into(), false), ("b".into(), false), ("c".into(), true)]
    );

    // RTL ArrowLeft moves Next (wrapping around from "c" -> "a" because looping=true).
    core.host_event("step", &json!("auto_rtl_left"));
    core.host_event("step", &json!("record_auto"));
    core.commit();
    let t = TRACE.with(|t| t.borrow().clone());
    assert_eq!(t.active_stop.as_deref(), Some("a"));
    assert_eq!(t.activated, vec!["c", "a"]);

    // Unmount "a" via `when(false)` -> Owner cleanup removes "a", stop falls back past disabled "b" to "c"!
    core.host_event("step", &json!("unmount_a"));
    core.commit();
    core.host_event("step", &json!("record_auto"));
    core.commit();
    let t = TRACE.with(|t| t.borrow().clone());
    assert_eq!(t.active_stop.as_deref(), Some("c"));
    assert_eq!(t.stops, vec![("b".into(), false), ("c".into(), true)]);

    // Manual vertical non-looping group: ArrowDown moves v1 -> v2, clamps at v2, does NOT auto-activate.
    core.host_event("step", &json!("manual_down_twice"));
    core.host_event("step", &json!("record_manual"));
    core.commit();
    let t = TRACE.with(|t| t.borrow().clone());
    assert_eq!(t.active_stop.as_deref(), Some("v2"));
    assert_eq!(t.stops, vec![("v1".into(), false), ("v2".into(), true)]);
    assert_eq!(t.key_handled, vec![false, true, true, true, true, false]);
    assert_eq!(
        t.activated,
        vec!["c", "a"],
        "manual mode must not invoke on_activate on focus move"
    );

    // Explicit manual activation invokes v2's callback.
    core.host_event("step", &json!("manual_activate_v2"));
    core.commit();
    let t = TRACE.with(|t| t.borrow().clone());
    assert_eq!(t.activated, vec!["c", "a", "v2"]);
}

#[component]
fn BindKeysEnabledDemo() -> impl IntoElement {
    let group = RovingFocus::new(
        RovingFocusOptions::new()
            .orientation(RovingOrientation::Horizontal)
            .looping(true)
            .activation(RovingActivation::Automatic)
            .respect_rtl(true)
            .bind_keys(true),
    );
    let r1 = element_ref();
    let r2 = element_ref();
    let m1 = group.register(
        "first",
        r1,
        RovingItemOptions::new()
            .on_activate(|| TRACE.with(|t| t.borrow_mut().activated.push("first".into()))),
    );
    let m2 = group.register(
        "second",
        r2,
        RovingItemOptions::new()
            .on_activate(|| TRACE.with(|t| t.borrow_mut().activated.push("second".into()))),
    );
    let g_cmd = group.clone();
    on_host_event("bk_step", move |data| {
        if data.as_str() == Some("focus_first") {
            g_cmd.move_focus(RovingStep::First);
        }
    });
    view().child(m1.bind(view())).child(m2.bind(view()))
}

#[test]
fn roving_focus_bind_keys_true_mounts_cleanly_and_handles_navigation() {
    TRACE.with(|t| *t.borrow_mut() = BehaviorTrace::default());
    let mut core = test_core();
    core.mount_root(&Root::new::<BindKeysEnabledDemo>(|| ()));
    core.commit()
        .expect("commit with bind_keys(true) must succeed");

    core.host_event("bk_step", &json!("focus_first"));
    let batch = core.commit().expect("focus_first commit");
    assert_eq!(focus_command_targets(&batch).len(), 1);
    let t = TRACE.with(|t| t.borrow().clone());
    assert_eq!(t.activated, vec!["first"]);
}
