use std::cell::RefCell;

use nsh_core::element::Root;
use nsh_core::prelude::*;
use nsh_core::{ApproxTextEngine, Core};
use nsh_ui_nsh::{
    FocusScopeOptions, LayerDismissReason, provide_focus_scope, provide_layer_stack,
    use_focus_scope, use_focus_scope_context,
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

    // 6. Close outer calls focus_back cleanly and disables trap.
    core.host_event("cmd", &json!("close_outer"));
    core.commit();
    core.host_event("cmd", &json!("step_outer_next"));
    core.commit();
    assert_eq!(STEP_RESULT.with(|s| s.borrow().clone()), None);
}
