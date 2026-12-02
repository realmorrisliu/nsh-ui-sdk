//! Ergonomic Tier B composition helpers for custom-styled `nsh_core::view()` apps.
//!
//! Apps that draw custom chrome with `view()` rather than `nsh-base` widgets can
//! call these helpers inline during component setup to wire semantic Agent Bridge
//! disclosure, cold-start `offPage` stubs, LIFO Escape/backdrop layer stack
//! coordination, and declarative [`FocusScopeHandle`](crate::FocusScopeHandle)
//! focus trapping in a single call.

use std::collections::BTreeMap;
use std::sync::Arc;

use nsh_core::prelude::*;
use nsh_ui_agent::{ActionOutcome, ComponentDescriptor, OffPageDescriptor};
use nsh_ui_behaviors::LayerDismissReason;
use serde_json::Value;

use crate::{
    AgentControlHandle, AgentScope, FocusScopeOptions, declare_agent_off_page, provide_focus_scope,
    register_control, use_focus_scope, use_layer_stack, with_agent_scope,
};

/// Configuration for [`use_agent_disclosure_layer`].
#[derive(Clone, Debug)]
pub struct AgentDisclosureLayerOptions {
    /// Semantic component kind reported to the agent tree (default `"dialog"`).
    pub component: String,
    /// Optional section override applied to this disclosure and its `offPage` stubs.
    pub section: Option<String>,
    /// Optional container [`ElementRef`] used to bind declarative [`use_focus_scope`].
    pub focus_container: Option<ElementRef>,
    /// Optional trigger [`ElementRef`] restored when the disclosure closes.
    pub focus_trigger: Option<ElementRef>,
    /// Keep Tab / Shift+Tab cycling within `focus_container` (default `true`).
    pub trap_focus: bool,
    /// Restore focus to trigger (or prior focused origin) on close (default `true`).
    pub restore_focus: bool,
    /// Close via `AgentLayerStack` on [`LayerDismissReason::EscapeKey`] (default `true`).
    pub close_on_escape: bool,
    /// Close via `AgentLayerStack` on [`LayerDismissReason::PressOutside`] (default `true`).
    pub close_on_backdrop: bool,
}

impl Default for AgentDisclosureLayerOptions {
    fn default() -> Self {
        Self::new()
    }
}

impl AgentDisclosureLayerOptions {
    /// Creates default disclosure layer options (`component = "dialog"`, trap & restore enabled).
    pub fn new() -> Self {
        Self {
            component: "dialog".to_string(),
            section: None,
            focus_container: None,
            focus_trigger: None,
            trap_focus: true,
            restore_focus: true,
            close_on_escape: true,
            close_on_backdrop: true,
        }
    }

    /// Overrides the semantic component kind (e.g. `"dialog"`, `"palette"`, `"drawer"`).
    pub fn component(mut self, component: impl Into<String>) -> Self {
        self.component = component.into();
        self
    }

    /// Sets an explicit semantic section for the disclosure and its cold-start stubs.
    pub fn section(mut self, section: impl Into<String>) -> Self {
        self.section = Some(section.into());
        self
    }

    /// Binds declarative [`use_focus_scope`] to `container` and optional `trigger`.
    pub fn focus_scope(mut self, container: ElementRef, trigger: Option<ElementRef>) -> Self {
        self.focus_container = Some(container);
        self.focus_trigger = trigger;
        self
    }

    /// Configures whether Tab / Shift+Tab stays trapped inside `focus_container`.
    pub fn trap_focus(mut self, trap: bool) -> Self {
        self.trap_focus = trap;
        self
    }

    /// Configures whether focus restores when the disclosure closes.
    pub fn restore_focus(mut self, restore: bool) -> Self {
        self.restore_focus = restore;
        self
    }

    /// Configures whether Escape dismissal on [`AgentLayerStack`](crate::AgentLayerStack) closes the layer.
    pub fn close_on_escape(mut self, close: bool) -> Self {
        self.close_on_escape = close;
        self
    }

    /// Configures whether outside-press dismissal on [`AgentLayerStack`](crate::AgentLayerStack) closes the layer.
    pub fn close_on_backdrop(mut self, close: bool) -> Self {
        self.close_on_backdrop = close;
        self
    }
}

/// Registers a unified disclosure layer for custom-rendered modals, palettes,
/// sheets, or drawers:
/// 1. Registers a `reveals: true` semantic control (`setOpen` / `open` / `close` / `toggle`).
/// 2. Declares cold-start `offPage: true` stubs under `AgentScope::reveal_by(id, true)`.
/// 3. Registers the overlay on the ambient [`AgentLayerStack`](crate::AgentLayerStack)
///    for LIFO Escape / backdrop dismissal.
/// 4. Optionally attaches [`use_focus_scope`] (and provides [`FocusScopeHandle`](crate::FocusScopeHandle)
///    in context) when `options.focus_container` is set and a GUI/OS runtime is active.
pub fn use_agent_disclosure_layer<F>(
    id: impl Into<String>,
    label: impl Into<String>,
    open: Signal<bool>,
    on_set_open: F,
    off_page: Vec<OffPageDescriptor>,
    options: AgentDisclosureLayerOptions,
) -> Option<AgentControlHandle>
where
    F: Fn(bool) + Send + Sync + 'static,
{
    let id = id.into();
    let label = label.into();
    let setter = Arc::new(on_set_open);

    let scope_base = match options.section {
        Some(ref section) => AgentScope::new().with_section(section.clone()),
        None => AgentScope::new(),
    };

    let handle = with_agent_scope(scope_base.clone(), || {
        let setter_set_open = Arc::clone(&setter);
        let setter_open = Arc::clone(&setter);
        let setter_close = Arc::clone(&setter);
        let setter_toggle = Arc::clone(&setter);

        let desc = ComponentDescriptor::new(options.component)
            .id(id.clone())
            .label(label)
            .reveals(true)
            .controlled_keys(["open"])
            .state_fn(move || {
                let mut map = BTreeMap::new();
                if let Some(is_open) = untracked(|| open.try_get()) {
                    map.insert("open".to_string(), Value::Bool(is_open));
                }
                map
            })
            .action("setOpen", move |args| {
                let Some(next) = args.first().and_then(Value::as_bool) else {
                    return ActionOutcome::Error("expected boolean open state".to_string());
                };
                setter_set_open(next);
                ActionOutcome::Ok
            })
            .action("open", move |_| {
                setter_open(true);
                ActionOutcome::Ok
            })
            .action("close", move |_| {
                setter_close(false);
                ActionOutcome::Ok
            })
            .action("toggle", move |_| {
                let next = !untracked(|| open.try_get()).unwrap_or(false);
                setter_toggle(next);
                ActionOutcome::Ok
            });

        register_control(desc)
    });

    if !off_page.is_empty() {
        with_agent_scope(scope_base.reveal_by(id.clone(), true), || {
            for stub in off_page {
                declare_agent_off_page(stub);
            }
        });
    }

    if let Some(layers) = use_layer_stack() {
        let dismissible = options.close_on_escape || options.close_on_backdrop;
        let close_escape = options.close_on_escape;
        let close_backdrop = options.close_on_backdrop;
        let setter_dismiss = Arc::clone(&setter);
        layers.register_layer_with_dismissible(
            id.clone(),
            open,
            dismissible,
            move |reason: LayerDismissReason| {
                let allow = match reason {
                    LayerDismissReason::EscapeKey => close_escape,
                    LayerDismissReason::PressOutside => close_backdrop,
                };
                if allow {
                    setter_dismiss(false);
                }
            },
        );
    }

    if let Some(container) = options.focus_container
        && try_os().is_some()
    {
        let focus_scope = use_focus_scope(
            open,
            container,
            options.focus_trigger,
            FocusScopeOptions::new()
                .layer_id(id)
                .trap(options.trap_focus)
                .restore_on_close(options.restore_focus),
        );
        provide_focus_scope(focus_scope);
    }

    handle
}
