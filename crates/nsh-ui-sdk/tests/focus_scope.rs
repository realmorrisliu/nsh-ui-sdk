use std::cell::RefCell;

use nsh_core::element::Root;
use nsh_core::prelude::*;
use nsh_core::{ApproxTextEngine, Core};
use nsh_ui_sdk::{
    FocusDismissSource, FocusRestorePolicy, FocusScopeOptions, LayerDismissReason,
    provide_focus_scope, provide_layer_stack, use_focus_scope, use_focus_scope_context,
};
use serde_json::json;

type FocusStateSnapshot = (bool, bool, bool, bool, Option<String>);

thread_local! {
    static STEP_RESULT: RefCell<Option<String>> = const { RefCell::new(None) };
    static STATE_LOG: RefCell<Vec<FocusStateSnapshot>> =
        const { RefCell::new(Vec::new()) };
}

#[component]
fn FocusScopeDemo() -> impl IntoElement {
    let layers = provide_layer_stack();

    let open_outer = signal(false);
    let outer_trigger = element_ref();
    let outer_box = element_ref();
    layers.register_layer("outer", open_outer, move |_| open_outer.set(false));
    let outer_scope = use_focus_scope(
        open_outer,
        outer_box,
        Some(outer_trigger),
        FocusScopeOptions::new().layer_id("outer"),
    );

    let dis_mid = signal(true);
    let o1_ref = element_ref();
    let o2_ref = element_ref();
    let o3_ref = element_ref();
    outer_scope.register_focusable("o1", o1_ref, false);
    outer_scope.register_focusable("o2-disabled", o2_ref, dis_mid);
    outer_scope.register_focusable("o3", o3_ref, false);

    let open_inner = signal(false);
    let inner_trigger = element_ref();
    let inner_box = element_ref();
    layers.register_layer("inner", open_inner, move |_| open_inner.set(false));
    let inner_scope = use_focus_scope(
        open_inner,
        inner_box,
        Some(inner_trigger),
        FocusScopeOptions::new().layer_id("inner"),
    );
    let i1_ref = element_ref();
    let i2_ref = element_ref();
    inner_scope.register_focusable("i1", i1_ref, false);
    inner_scope.register_focusable("i2", i2_ref, false);

    provide_focus_scope(outer_scope.clone());
    assert!(use_focus_scope_context().is_some());

    let outer_for_ev = outer_scope.clone();
    let inner_for_ev = inner_scope.clone();
    let layers_for_ev = layers.clone();
    on_host_event("cmd", move |data| match data.as_str() {
        Some("open_outer") => open_outer.set(true),
        Some("enable_mid") => dis_mid.set(false),
        Some("open_inner") => open_inner.set(true),
        Some("esc") => {
            layers_for_ev.dismiss_top(LayerDismissReason::EscapeKey);
        }
        Some("close_outer") => open_outer.set(false),
        Some("step_outer_next") => {
            let res = outer_for_ev.step_tab(false);
            STEP_RESULT.with(|s| *s.borrow_mut() = res);
        }
        Some("step_outer_prev") => {
            let res = outer_for_ev.step_tab(true);
            STEP_RESULT.with(|s| *s.borrow_mut() = res);
        }
        Some("step_inner_next") => {
            let res = inner_for_ev.step_tab(false);
            STEP_RESULT.with(|s| *s.borrow_mut() = res);
        }
        Some("snapshot") => {
            STATE_LOG.with(|log| {
                log.borrow_mut().push((
                    open_outer.get_untracked(),
                    outer_for_ev.is_active(),
                    open_inner.get_untracked(),
                    inner_for_ev.is_active(),
                    inner_for_ev.active_key(),
                ));
            });
            STEP_RESULT.with(|s| *s.borrow_mut() = outer_for_ev.active_key());
        }
        _ => {}
    });

    view().child(view().element_ref(&outer_trigger)).child(
        view()
            .element_ref(&outer_box)
            .child(view().element_ref(&o1_ref))
            .child(view().element_ref(&o2_ref))
            .child(view().element_ref(&o3_ref))
            .child(view().element_ref(&inner_trigger))
            .child(
                view()
                    .element_ref(&inner_box)
                    .child(view().element_ref(&i1_ref))
                    .child(view().element_ref(&i2_ref)),
            ),
    )
}

#[test]
fn focus_scope_traps_tab_skips_disabled_and_respects_nested_layer_stack() {
    STEP_RESULT.with(|s| *s.borrow_mut() = None);
    STATE_LOG.with(|s| s.borrow_mut().clear());

    let mut core = Core::new(ApproxTextEngine, size(px(800.0), px(600.0)));
    core.mount_root(&Root::new::<FocusScopeDemo>(|| ()));
    core.commit().expect("initial commit");

    // 1. Closed scope ignores Tab steps.
    core.host_event("cmd", &json!("step_outer_next"));
    core.commit();
    assert_eq!(STEP_RESULT.with(|s| s.borrow().clone()), None);

    // 2. Open outer: initial focus lands on o1; Tab skips disabled o2 -> o3 -> wraps to o1.
    core.host_event("cmd", &json!("open_outer"));
    core.commit();
    core.host_event("cmd", &json!("snapshot"));
    core.commit();
    assert_eq!(STEP_RESULT.with(|s| s.borrow().clone()), Some("o1".into()));

    core.host_event("cmd", &json!("step_outer_next"));
    core.commit();
    assert_eq!(STEP_RESULT.with(|s| s.borrow().clone()), Some("o3".into()));

    core.host_event("cmd", &json!("step_outer_next"));
    core.commit();
    assert_eq!(STEP_RESULT.with(|s| s.borrow().clone()), Some("o1".into()));

    core.host_event("cmd", &json!("step_outer_prev"));
    core.commit();
    assert_eq!(STEP_RESULT.with(|s| s.borrow().clone()), Some("o3".into()));

    // 3. Re-enabling o2 puts it back into Shift+Tab cycle.
    core.host_event("cmd", &json!("enable_mid"));
    core.commit();
    core.host_event("cmd", &json!("step_outer_prev"));
    core.commit();
    assert_eq!(
        STEP_RESULT.with(|s| s.borrow().clone()),
        Some("o2-disabled".into())
    );

    // 4. Open inner modal on top: outer yields; inner traps Tab (i1 -> i2 -> i1).
    core.host_event("cmd", &json!("open_inner"));
    core.commit();
    core.host_event("cmd", &json!("step_outer_next"));
    core.commit();
    assert_eq!(STEP_RESULT.with(|s| s.borrow().clone()), None);

    core.host_event("cmd", &json!("step_inner_next"));
    core.commit();
    assert_eq!(STEP_RESULT.with(|s| s.borrow().clone()), Some("i2".into()));

    core.host_event("cmd", &json!("step_inner_next"));
    core.commit();
    assert_eq!(STEP_RESULT.with(|s| s.borrow().clone()), Some("i1".into()));

    // 5. Esc dismisses inner layer first and resumes outer FocusScope trapping!
    core.host_event("cmd", &json!("esc"));
    core.commit();
    core.host_event("cmd", &json!("step_outer_next"));
    core.commit();
    assert_eq!(STEP_RESULT.with(|s| s.borrow().clone()), Some("o3".into()));

    // 6. Close outer calls restore_focus cleanly and disables trap.
    core.host_event("cmd", &json!("close_outer"));
    core.commit();
    core.host_event("cmd", &json!("step_outer_next"));
    core.commit();
    assert_eq!(STEP_RESULT.with(|s| s.borrow().clone()), None);
}

thread_local! {
    static FOCUS_EVENTS: RefCell<Vec<String>> = const { RefCell::new(Vec::new()) };
    static LAST_RESTORE_OK: RefCell<Option<bool>> = const { RefCell::new(None) };
    static ACTIVE_KEY_SNAP: RefCell<Option<String>> = const { RefCell::new(None) };
}

fn push_focus_event(label: &str) {
    FOCUS_EVENTS.with(|log| log.borrow_mut().push(label.to_string()));
}

#[component]
fn FallbackTriggerDemo() -> impl IntoElement {
    let show_trigger = signal(true);
    let open = signal(false);
    let trigger_ref = element_ref();
    let fallback_ref = element_ref();
    let container_ref = element_ref();

    let scope = use_focus_scope(
        open,
        container_ref,
        Some(trigger_ref),
        FocusScopeOptions::new().auto_focus_first(false),
    );
    scope.set_fallback_focus(fallback_ref);

    let scope_ev = scope.clone();
    on_host_event("cmd", move |data| match data.as_str() {
        Some("open") => open.set(true),
        Some("unmount_trigger") => show_trigger.set(false),
        Some("close") => open.set(false),
        Some("check_trigger_mounted") => {
            LAST_RESTORE_OK.with(|c| *c.borrow_mut() = Some(trigger_ref.node().is_some()));
        }
        Some("manual_restore") => {
            let ok = scope_ev.restore_focus();
            LAST_RESTORE_OK.with(|c| *c.borrow_mut() = Some(ok));
        }
        _ => {}
    });

    view()
        .child(when(show_trigger, move || {
            view()
                .focusable(true)
                .element_ref(&trigger_ref)
                .on_focus(|| push_focus_event("trigger"))
        }))
        .child(
            view()
                .focusable(true)
                .element_ref(&fallback_ref)
                .on_focus(|| push_focus_event("fallback")),
        )
        .child(view().element_ref(&container_ref))
}

#[test]
fn focus_scope_falls_back_when_original_trigger_unmounts() {
    FOCUS_EVENTS.with(|l| l.borrow_mut().clear());
    LAST_RESTORE_OK.with(|c| *c.borrow_mut() = None);

    let mut core = Core::new(ApproxTextEngine, size(px(800.0), px(600.0)));
    core.mount_root(&Root::new::<FallbackTriggerDemo>(|| ()));
    core.commit().expect("initial commit");

    // Open while trigger is mounted, then unmount trigger, then close.
    core.host_event("cmd", &json!("open"));
    core.commit();
    core.host_event("cmd", &json!("unmount_trigger"));
    core.commit();
    core.host_event("cmd", &json!("check_trigger_mounted"));
    core.commit();
    assert_eq!(LAST_RESTORE_OK.with(|c| *c.borrow()), Some(false));

    // Closing must fall back to fallback_ref (not panic or drop focus).
    core.host_event("cmd", &json!("close"));
    core.commit();
    core.host_event("cmd", &json!("manual_restore"));
    core.commit();
    assert_eq!(LAST_RESTORE_OK.with(|c| *c.borrow()), Some(true));
}

#[component]
fn KeyboardOnlyPolicyDemo() -> impl IntoElement {
    let open = signal(false);
    let trigger_ref = element_ref();
    let container_ref = element_ref();

    let scope = use_focus_scope(
        open,
        container_ref,
        Some(trigger_ref),
        FocusScopeOptions::new()
            .auto_focus_first(false)
            .restore_policy(FocusRestorePolicy::KeyboardOnly),
    );

    let scope_ev = scope.clone();
    on_host_event("cmd", move |data| match data.as_str() {
        Some("open") => open.set(true),
        Some("dismiss_pointer") => {
            scope_ev.mark_dismiss_source(FocusDismissSource::Pointer);
            let ok = scope_ev.restore_focus();
            LAST_RESTORE_OK.with(|c| *c.borrow_mut() = Some(ok));
            open.set(false);
        }
        Some("dismiss_keyboard") => {
            scope_ev.mark_dismiss_source(FocusDismissSource::Keyboard);
            let ok = scope_ev.restore_focus();
            LAST_RESTORE_OK.with(|c| *c.borrow_mut() = Some(ok));
            open.set(false);
        }
        _ => {}
    });

    view()
        .child(view().focusable(true).element_ref(&trigger_ref))
        .child(view().element_ref(&container_ref))
}

#[test]
fn focus_scope_keyboard_only_policy_skips_pointer_dismissal_and_restores_on_keyboard() {
    LAST_RESTORE_OK.with(|c| *c.borrow_mut() = None);

    let mut core = Core::new(ApproxTextEngine, size(px(800.0), px(600.0)));
    core.mount_root(&Root::new::<KeyboardOnlyPolicyDemo>(|| ()));
    core.commit().expect("initial commit");

    // Pointer dismissal must skip restore under KeyboardOnly policy.
    core.host_event("cmd", &json!("open"));
    core.commit();
    core.host_event("cmd", &json!("dismiss_pointer"));
    core.commit();
    assert_eq!(LAST_RESTORE_OK.with(|c| *c.borrow()), Some(false));

    // Keyboard dismissal must restore focus to mounted trigger.
    core.host_event("cmd", &json!("open"));
    core.commit();
    core.host_event("cmd", &json!("dismiss_keyboard"));
    core.commit();
    assert_eq!(LAST_RESTORE_OK.with(|c| *c.borrow()), Some(true));
}

#[component]
fn NestedParentFallbackDemo() -> impl IntoElement {
    let layers = provide_layer_stack();
    let outer_open = signal(true);
    let inner_open = signal(false);

    let outer_box = element_ref();
    let o1_ref = element_ref();
    let o2_ref = element_ref();
    layers.register_layer("outer", outer_open, move |_| outer_open.set(false));
    let outer_scope = use_focus_scope(
        outer_open,
        outer_box,
        None,
        FocusScopeOptions::new().layer_id("outer"),
    );
    outer_scope.register_focusable("o1", o1_ref, false);
    outer_scope.register_focusable("o2", o2_ref, false);
    provide_focus_scope(outer_scope.clone());

    let inner_box = element_ref();
    let i1_ref = element_ref();
    layers.register_layer("inner", inner_open, move |_| inner_open.set(false));
    // Inner scope has NO trigger of its own; it captures `outer_scope` from context.
    let inner_scope = use_focus_scope(
        inner_open,
        inner_box,
        None,
        FocusScopeOptions::new().layer_id("inner"),
    );
    inner_scope.register_focusable("i1", i1_ref, false);

    let outer_ev = outer_scope.clone();
    let inner_ev = inner_scope.clone();
    on_host_event("cmd", move |data| match data.as_str() {
        Some("focus_o2") => outer_ev.mark_focused("o2"),
        Some("open_inner") => inner_open.set(true),
        Some("close_inner_and_restore") => {
            inner_open.set(false);
            let ok = inner_ev.restore_focus();
            LAST_RESTORE_OK.with(|c| *c.borrow_mut() = Some(ok));
            ACTIVE_KEY_SNAP.with(|s| *s.borrow_mut() = outer_ev.active_key());
        }
        _ => {}
    });

    view().child(
        view()
            .element_ref(&outer_box)
            .child(view().focusable(true).element_ref(&o1_ref))
            .child(view().focusable(true).element_ref(&o2_ref))
            .child(
                view()
                    .element_ref(&inner_box)
                    .child(view().focusable(true).element_ref(&i1_ref)),
            ),
    )
}

#[test]
fn focus_scope_nested_overlay_restores_parent_active_item_when_inner_trigger_missing() {
    LAST_RESTORE_OK.with(|c| *c.borrow_mut() = None);
    ACTIVE_KEY_SNAP.with(|s| *s.borrow_mut() = None);

    let mut core = Core::new(ApproxTextEngine, size(px(800.0), px(600.0)));
    core.mount_root(&Root::new::<NestedParentFallbackDemo>(|| ()));
    core.commit().expect("initial commit");

    core.host_event("cmd", &json!("focus_o2"));
    core.commit();
    core.host_event("cmd", &json!("open_inner"));
    core.commit();
    core.host_event("cmd", &json!("close_inner_and_restore"));
    core.commit();

    assert_eq!(LAST_RESTORE_OK.with(|c| *c.borrow()), Some(true));
    assert_eq!(
        ACTIVE_KEY_SNAP.with(|s| s.borrow().clone()),
        Some("o2".into())
    );
}

#[component]
fn ItemUnmountAndDisposeDemo() -> impl IntoElement {
    let show_item_a = signal(true);
    let show_modal = signal(true);
    let modal_open = signal(true);
    let trigger_ref = element_ref();
    let container_ref = element_ref();
    let item_b_ref = element_ref();

    let scope_holder: std::rc::Rc<RefCell<Option<nsh_ui_sdk::FocusScopeHandle>>> =
        std::rc::Rc::new(RefCell::new(None));
    let scope_holder_ev = std::rc::Rc::clone(&scope_holder);

    on_host_event("cmd", move |data| match data.as_str() {
        Some("unmount_a") => show_item_a.set(false),
        Some("read_active") => {
            let active = scope_holder_ev
                .borrow()
                .as_ref()
                .and_then(|s| s.active_key());
            ACTIVE_KEY_SNAP.with(|s| *s.borrow_mut() = active);
        }
        Some("unmount_modal_while_open") => show_modal.set(false),
        _ => {}
    });

    view()
        .child(view().focusable(true).element_ref(&trigger_ref))
        .child(when(show_modal, move || {
            let scope = use_focus_scope(
                modal_open,
                container_ref,
                Some(trigger_ref),
                FocusScopeOptions::new(),
            );
            *scope_holder.borrow_mut() = Some(scope.clone());

            let scope_a = scope.clone();
            scope.register_focusable("item_b", item_b_ref, false);

            view()
                .element_ref(&container_ref)
                .child(when(show_item_a, move || {
                    let item_a_ref = element_ref();
                    scope_a.register_focusable("item_a", item_a_ref, false);
                    scope_a.mark_focused("item_a");
                    view().focusable(true).element_ref(&item_a_ref)
                }))
                .child(view().focusable(true).element_ref(&item_b_ref))
        }))
}

#[test]
fn focus_scope_recovers_when_active_item_unmounts_and_when_scope_disposes_while_open() {
    ACTIVE_KEY_SNAP.with(|s| *s.borrow_mut() = None);

    let mut core = Core::new(ApproxTextEngine, size(px(800.0), px(600.0)));
    core.mount_root(&Root::new::<ItemUnmountAndDisposeDemo>(|| ()));
    core.commit().expect("initial commit");

    core.host_event("cmd", &json!("read_active"));
    core.commit();
    assert_eq!(
        ACTIVE_KEY_SNAP.with(|s| s.borrow().clone()),
        Some("item_a".into())
    );

    // Unmounting active item_a must automatically recover focus to item_b.
    core.host_event("cmd", &json!("unmount_a"));
    core.commit();
    core.host_event("cmd", &json!("read_active"));
    core.commit();
    assert_eq!(
        ACTIVE_KEY_SNAP.with(|s| s.borrow().clone()),
        Some("item_b".into())
    );

    // Unmounting the entire modal while modal_open is still true runs cleanup cleanly.
    core.host_event("cmd", &json!("unmount_modal_while_open"));
    core.commit();
    core.host_event("cmd", &json!("read_active"));
    core.commit();
    assert_eq!(ACTIVE_KEY_SNAP.with(|s| s.borrow().clone()), None);
}

#[test]
fn focus_scope_does_not_steal_focus_when_opened_during_agent_action() {
    use nsh_ui_sdk::{
        ActOptions, AgentStep, DialogPartsConfig, LiveAgentBridge, use_dialog_parts,
        use_live_agent_bridge,
    };

    thread_local! {
        static CO_USE_BRIDGE: RefCell<Option<LiveAgentBridge>> = const { RefCell::new(None) };
        static CO_USE_ACTIVE_KEY: RefCell<Option<String>> = const { RefCell::new(None) };
        static CO_USE_OPEN: RefCell<bool> = const { RefCell::new(false) };
    }

    #[component]
    fn CoUseDialogDemo() -> impl IntoElement {
        let bridge = use_live_agent_bridge();
        let open = signal(false);
        let dialog = use_dialog_parts(DialogPartsConfig::new(
            "co-use:dialog",
            "Settings",
            move || open.get(),
            move |next| {
                let _ = open.try_set(next);
                Ok(())
            },
        ));
        let container_ref = element_ref();
        let field_ref = element_ref();
        let scope = use_focus_scope(
            open,
            container_ref,
            Some(dialog.trigger_ref()),
            FocusScopeOptions::new(),
        );
        scope.register_focusable("first-field", field_ref, false);

        CO_USE_BRIDGE.with(|b| *b.borrow_mut() = Some(bridge));

        let scope_for_ev = scope.clone();
        on_host_event("cmd", move |data| match data.as_str() {
            Some("agent_open") => {
                let b = CO_USE_BRIDGE.with(|slot| slot.borrow().clone());
                if let Some(b) = b {
                    let res = b
                        .act_batch(
                            &[AgentStep::new("co-use:dialog", "setOpen")
                                .with_args(vec![json!(true)])],
                            ActOptions::default(),
                        )
                        .expect("agent setOpen(true)");
                    assert!(res.ok, "{res:?}");
                }
            }
            Some("agent_close") => {
                let b = CO_USE_BRIDGE.with(|slot| slot.borrow().clone());
                if let Some(b) = b {
                    let res = b
                        .act_batch(
                            &[AgentStep::new("co-use:dialog", "setOpen")
                                .with_args(vec![json!(false)])],
                            ActOptions::default(),
                        )
                        .expect("agent setOpen(false)");
                    assert!(res.ok, "{res:?}");
                }
            }
            Some("human_open") => open.set(true),
            Some("read") => {
                CO_USE_OPEN.with(|o| *o.borrow_mut() = open.get_untracked());
                CO_USE_ACTIVE_KEY.with(|k| *k.borrow_mut() = scope_for_ev.active_key());
            }
            _ => {}
        });

        view()
            .child(view().focusable(true).element_ref(&dialog.trigger_ref()))
            .child(
                view()
                    .element_ref(&container_ref)
                    .child(view().focusable(true).element_ref(&field_ref)),
            )
    }

    CO_USE_BRIDGE.with(|b| *b.borrow_mut() = None);
    CO_USE_ACTIVE_KEY.with(|k| *k.borrow_mut() = None);
    CO_USE_OPEN.with(|o| *o.borrow_mut() = false);

    let mut core = Core::new(ApproxTextEngine, size(px(800.0), px(600.0)));
    core.mount_root(&Root::new::<CoUseDialogDemo>(|| ()));
    core.commit().expect("initial commit");

    // Agent opens dialog -> must NOT steal human focus (active_key stays None).
    core.host_event("cmd", &json!("agent_open"));
    core.commit();
    core.host_event("cmd", &json!("read"));
    core.commit();
    assert!(CO_USE_OPEN.with(|o| *o.borrow()));
    assert_eq!(
        CO_USE_ACTIVE_KEY.with(|k| k.borrow().clone()),
        None,
        "Agent-initiated dialog open must not auto-focus and steal human text input focus"
    );

    // Agent closes dialog -> state resets cleanly without triggering focus restore.
    core.host_event("cmd", &json!("agent_close"));
    core.commit();
    core.host_event("cmd", &json!("read"));
    core.commit();
    assert!(!CO_USE_OPEN.with(|o| *o.borrow()));
    assert_eq!(CO_USE_ACTIVE_KEY.with(|k| k.borrow().clone()), None);

    // Human opens dialog directly (outside agent action) -> auto_focus_first works as expected.
    core.host_event("cmd", &json!("human_open"));
    core.commit();
    core.host_event("cmd", &json!("read"));
    core.commit();
    assert_eq!(
        CO_USE_ACTIVE_KEY.with(|k| k.borrow().clone()),
        Some("first-field".to_string())
    );
}
