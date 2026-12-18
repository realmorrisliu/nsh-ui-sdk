//! View extension trait binding NSH `View` elements directly to `AgentRegistry`
//! semantic controls, accessibility props, focus scopes, and roving focus.
//!
//! Instead of maintaining a separate `agent_bridge.rs` shadow registration file
//! alongside views, call `.agent_press(...)`, `.agent_guarded_press(...)`,
//! `.agent_toggle(...)`, `.agent_focus_in(...)`, or `.agent_roving_item(...)`
//! directly inline on any `nsh-core` view.

use std::collections::BTreeMap;
use std::sync::Arc;

use nsh_core::Checked;
use nsh_core::prelude::{
    AccessibilityState, Accessible, Interactive, IntoReactive, SharedString, Signal, element_ref,
    untracked,
};
use nsh_ui_agent::{ActionOutcome, ComponentDescriptor};
use serde_json::Value;

use crate::agent::register_control;
use crate::focus::FocusScopeHandle;
use crate::presence::{bind_presence_element, maybe_bind_presence_element};
use crate::roving::{RovingFocus, RovingItemOptions};

/// Extension methods attaching agent semantics, accessibility metadata, focus
/// scopes, and roving-focus registration directly to `nsh-core` views.
pub trait AgentViewExt: Sized {
    /// Registers a semantic `"button"` control (`auto_observe: true`) and binds
    /// the view's accessibility label and `on_press` handler to the same
    /// callback.
    fn agent_press<F, O>(
        self,
        id: impl Into<String>,
        label: impl Into<String>,
        on_press: F,
    ) -> Self
    where
        F: Fn() -> O + Send + Sync + 'static,
        O: Into<ActionOutcome>;

    /// Registers a confirmation-guarded `"button"` control (`confirm: Some(prompt)`,
    /// `auto_observe: true`) and binds the view's accessibility label and
    /// `on_press` handler to the same callback.
    fn agent_guarded_press<F, O>(
        self,
        id: impl Into<String>,
        label: impl Into<String>,
        confirm: impl Into<String>,
        on_press: F,
    ) -> Self
    where
        F: Fn() -> O + Send + Sync + 'static,
        O: Into<ActionOutcome>;

    /// Registers a semantic `"switch"` control (`auto_observe: true`, `checked`,
    /// `setChecked`, `toggle`), and binds accessibility label, reactive checked
    /// accessibility state, and `on_press` toggle behavior to the view.
    fn agent_toggle<F, O>(
        self,
        id: impl Into<String>,
        label: impl Into<String>,
        checked: Signal<bool>,
        on_toggle: F,
    ) -> Self
    where
        F: Fn(bool) -> O + Send + Sync + 'static,
        O: Into<ActionOutcome>;

    /// Creates an [`ElementRef`](nsh_core::prelude::ElementRef), registers it
    /// with `scope` under `key`, and attaches it to this view.
    fn agent_focus_in(
        self,
        scope: &FocusScopeHandle,
        key: impl Into<String>,
        disabled: impl IntoReactive<bool> + 'static,
    ) -> Self;

    /// Creates an [`ElementRef`](nsh_core::prelude::ElementRef), registers it
    /// with `roving` under `key`, and binds `.element_ref`, `.focusable`,
    /// `.on_focus`, and `.on_blur` onto this view.
    fn agent_roving_item(
        self,
        roving: &RovingFocus,
        key: impl Into<String>,
        disabled: impl IntoReactive<bool> + 'static,
    ) -> Self;

    /// Creates an [`ElementRef`](nsh_core::prelude::ElementRef), registers it
    /// with the ambient [`crate::AgentPresenceStore`] under `control_id_or_ref`
    /// (auto-unbinding on `cleanup`), and attaches it to this view.
    fn agent_presence_target(self, control_id_or_ref: impl Into<String>) -> Self;
}

impl<V> AgentViewExt for V
where
    V: Accessible + Interactive + Sized,
{
    fn agent_press<F, O>(self, id: impl Into<String>, label: impl Into<String>, on_press: F) -> Self
    where
        F: Fn() -> O + Send + Sync + 'static,
        O: Into<ActionOutcome>,
    {
        let id = id.into();
        let label = label.into();
        let cb = Arc::new(on_press);
        let cb_agent = Arc::clone(&cb);

        let _ = register_control(
            ComponentDescriptor::new("button")
                .id(id.clone())
                .label(label.clone())
                .auto_observe(true)
                .action("press", move |_| cb_agent().into()),
        );

        maybe_bind_presence_element(self, &id)
            .label(SharedString::from(label))
            .on_press(move || {
                let _ = cb();
            })
    }

    fn agent_guarded_press<F, O>(
        self,
        id: impl Into<String>,
        label: impl Into<String>,
        confirm: impl Into<String>,
        on_press: F,
    ) -> Self
    where
        F: Fn() -> O + Send + Sync + 'static,
        O: Into<ActionOutcome>,
    {
        let id = id.into();
        let label = label.into();
        let cb = Arc::new(on_press);
        let cb_agent = Arc::clone(&cb);

        let _ = register_control(
            ComponentDescriptor::new("button")
                .id(id.clone())
                .label(label.clone())
                .confirm(confirm)
                .auto_observe(true)
                .action("press", move |_| cb_agent().into()),
        );

        maybe_bind_presence_element(self, &id)
            .label(SharedString::from(label))
            .on_press(move || {
                let _ = cb();
            })
    }

    fn agent_toggle<F, O>(
        self,
        id: impl Into<String>,
        label: impl Into<String>,
        checked: Signal<bool>,
        on_toggle: F,
    ) -> Self
    where
        F: Fn(bool) -> O + Send + Sync + 'static,
        O: Into<ActionOutcome>,
    {
        let id = id.into();
        let label = label.into();
        let cb = Arc::new(on_toggle);
        let cb_set = Arc::clone(&cb);
        let cb_toggle = Arc::clone(&cb);
        let cb_press = Arc::clone(&cb);

        let _ = register_control(
            ComponentDescriptor::new("switch")
                .id(id.clone())
                .label(label.clone())
                .auto_observe(true)
                .controlled_keys(["checked"])
                .state_fn(move || {
                    let mut map = BTreeMap::new();
                    if let Some(val) = untracked(|| checked.try_get()) {
                        map.insert("checked".to_string(), Value::Bool(val));
                    }
                    map
                })
                .action("setChecked", move |args| {
                    let Some(next) = args.first().and_then(Value::as_bool) else {
                        return ActionOutcome::Error("expected boolean checked state".to_string());
                    };
                    cb_set(next).into()
                })
                .action("toggle", move |_| {
                    let next = !untracked(|| checked.try_get()).unwrap_or(false);
                    cb_toggle(next).into()
                }),
        );

        maybe_bind_presence_element(self, &id)
            .label(SharedString::from(label))
            .accessibility_state(move || AccessibilityState {
                checked: Some(if checked.try_get().unwrap_or(false) {
                    Checked::True
                } else {
                    Checked::False
                }),
                ..Default::default()
            })
            .on_press(move || {
                let next = !untracked(|| checked.try_get()).unwrap_or(false);
                let _ = cb_press(next);
            })
    }

    fn agent_focus_in(
        self,
        scope: &FocusScopeHandle,
        key: impl Into<String>,
        disabled: impl IntoReactive<bool> + 'static,
    ) -> Self {
        let node = element_ref();
        scope.register_focusable(key, node, disabled);
        self.element_ref(&node)
    }

    fn agent_roving_item(
        self,
        roving: &RovingFocus,
        key: impl Into<String>,
        disabled: impl IntoReactive<bool> + 'static,
    ) -> Self {
        let node = element_ref();
        roving
            .register(key, node, RovingItemOptions::new().disabled(disabled))
            .bind(self)
    }

    fn agent_presence_target(self, control_id_or_ref: impl Into<String>) -> Self {
        let node = element_ref();
        bind_presence_element(control_id_or_ref, node);
        self.element_ref(&node)
    }
}
