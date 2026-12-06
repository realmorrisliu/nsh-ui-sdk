//! Ergonomic Tier B composition helpers for custom-styled `nsh_core::view()` apps.
//!
//! Apps that draw custom chrome with `view()` rather than `nsh-base` widgets can
//! call these helpers inline during component setup to wire semantic Agent Bridge
//! disclosure, cold-start `offPage` stubs, LIFO Escape/backdrop layer stack
//! coordination, and declarative [`FocusScopeHandle`](crate::FocusScopeHandle)
//! focus trapping in a single call.
//!
//! For new code, prefer the composable headless parts in [`crate::parts`]
//! (`use_tabs_parts`, `use_select_parts`, `use_switch_parts`, `use_dialog_parts`,
//! `use_list_parts`, `use_input_parts`, `use_button_parts`, `use_disclosure_parts`,
//! `use_combobox_parts`) paired with [`crate::use_part`] and
//! [`crate::use_revealed_scope`], which bind UI events and Agent semantics from a
//! single controller.

use std::collections::BTreeMap;
use std::sync::Arc;

use nsh_core::prelude::*;
use nsh_ui_agent::{ActionOutcome, AgentChoice, AgentItem, ComponentDescriptor, OffPageDescriptor};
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

pub(crate) fn mount_disclosure_layer<F>(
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
            .auto_observe(true)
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

/// Registers a unified disclosure layer for custom-rendered modals, palettes,
/// sheets, or drawers:
/// 1. Registers a `reveals: true` semantic control (`setOpen` / `open` / `close` / `toggle`).
/// 2. Declares cold-start `offPage: true` stubs under `AgentScope::reveal_by(id, true)`.
/// 3. Registers the overlay on the ambient [`AgentLayerStack`](crate::AgentLayerStack)
///    for LIFO Escape / backdrop dismissal.
/// 4. Optionally attaches [`use_focus_scope`] (and provides [`FocusScopeHandle`](crate::FocusScopeHandle)
///    in context) when `options.focus_container` is set and a GUI/OS runtime is active.
#[deprecated(
    since = "0.9.0",
    note = "Use `use_dialog_parts` / `use_*_parts` from `nsh_ui_nsh` instead"
)]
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
    mount_disclosure_layer(id, label, open, on_set_open, off_page, options)
}

type BoolPredicate = Arc<dyn Fn() -> bool + Send + Sync>;
type ItemsProvider = Arc<dyn Fn() -> Vec<AgentItem> + Send + Sync>;
type StateProvider = Arc<dyn Fn() -> BTreeMap<String, Value> + Send + Sync>;
type TextProvider = Arc<dyn Fn() -> Vec<String> + Send + Sync>;
type StringSetter = Arc<dyn Fn(&str) -> Result<(), String> + Send + Sync>;
type BoolSetter = Arc<dyn Fn(bool) -> Result<(), String> + Send + Sync>;
type ActionRunner = Arc<dyn Fn(&[Value]) -> ActionOutcome + Send + Sync>;

fn outcome_from_result(res: Result<(), String>) -> ActionOutcome {
    match res {
        Ok(()) => ActionOutcome::Ok,
        Err(msg) => ActionOutcome::Error(msg),
    }
}

fn apply_common_descriptor_meta(
    mut desc: ComponentDescriptor,
    id: impl Into<String>,
    label: impl Into<String>,
    confirm: Option<String>,
    disabled_fn: Option<BoolPredicate>,
    hidden_fn: Option<BoolPredicate>,
) -> ComponentDescriptor {
    desc = desc.id(id).label(label).auto_observe(true);
    if let Some(prompt) = confirm {
        desc = desc.confirm(prompt);
    }
    if let Some(pred) = disabled_fn {
        desc = desc.disabled_fn(move || pred());
    }
    if let Some(pred) = hidden_fn {
        desc = desc.hidden_fn(move || pred());
    }
    desc
}

fn validate_closed_item(items: &[AgentItem], candidate: &str) -> Result<String, ActionOutcome> {
    let Some(matched) = items
        .iter()
        .find(|item| item.value.eq_ignore_ascii_case(candidate))
    else {
        return Err(ActionOutcome::Error(format!("invalid-option:{candidate}")));
    };
    if matched.is_disabled() {
        return Err(ActionOutcome::Error(format!(
            "disabled-option:{}",
            matched.value
        )));
    }
    Ok(matched.value.clone())
}

/// Binding configuration for [`use_agent_select`] and [`use_agent_tabs`], supporting
/// domain getter/setter closures (`AppStore`, handle structs), optional dynamic
/// `items_fn`, `hidden_fn`/`disabled_fn`, `confirm`, and cold-start `offPage` children.
#[derive(Clone)]
pub struct AgentSelectBinding {
    pub id: String,
    pub label: String,
    pub component: String,
    pub closed: bool,
    pub reveals: bool,
    items: ItemsProvider,
    get: Arc<dyn Fn() -> Option<String> + Send + Sync>,
    set: StringSetter,
    pub confirm: Option<String>,
    disabled_fn: Option<BoolPredicate>,
    hidden_fn: Option<BoolPredicate>,
    off_page: Vec<(Value, OffPageDescriptor)>,
}

impl AgentSelectBinding {
    /// Creates a closed `"select"` binding backed by getter/setter closures.
    pub fn select<G, S>(
        id: impl Into<String>,
        label: impl Into<String>,
        items: Vec<AgentItem>,
        get: G,
        set: S,
    ) -> Self
    where
        G: Fn() -> Option<String> + Send + Sync + 'static,
        S: Fn(&str) -> Result<(), String> + Send + Sync + 'static,
    {
        let static_items = Arc::new(items);
        Self {
            id: id.into(),
            label: label.into(),
            component: "select".to_string(),
            closed: true,
            reveals: false,
            items: Arc::new(move || (*static_items).clone()),
            get: Arc::new(get),
            set: Arc::new(set),
            confirm: None,
            disabled_fn: None,
            hidden_fn: None,
            off_page: Vec::new(),
        }
    }

    /// Creates a `reveals: true` `"tabs"` binding backed by getter/setter closures.
    pub fn tabs<G, S>(
        id: impl Into<String>,
        label: impl Into<String>,
        items: Vec<AgentItem>,
        get: G,
        set: S,
    ) -> Self
    where
        G: Fn() -> String + Send + Sync + 'static,
        S: Fn(&str) -> Result<(), String> + Send + Sync + 'static,
    {
        Self::select(id, label, items, move || Some(get()), set)
            .component("tabs")
            .reveals(true)
    }

    /// Creates a binding for any [`AgentChoice`] enum using getter/setter closures.
    pub fn from_choice<T, G, S>(
        component: impl Into<String>,
        id: impl Into<String>,
        label: impl Into<String>,
        get: G,
        set: S,
    ) -> Self
    where
        T: AgentChoice,
        G: Fn() -> T + Send + Sync + 'static,
        S: Fn(T) -> Result<(), String> + Send + Sync + 'static,
    {
        let comp = component.into();
        let is_tabs = comp == "tabs";
        Self::select(
            id,
            label,
            T::agent_items(),
            move || Some(get().to_wire().to_string()),
            move |raw| {
                let choice = T::from_wire(raw).ok_or_else(|| format!("unknown option: {raw}"))?;
                set(choice)
            },
        )
        .component(comp)
        .reveals(is_tabs)
    }

    /// Overrides the semantic component kind (`"select"`, `"tabs"`, `"radio-group"`, etc.).
    pub fn component(mut self, component: impl Into<String>) -> Self {
        self.component = component.into();
        self
    }

    /// Overrides whether the selector validates values strictly against `items`.
    pub fn closed(mut self, closed: bool) -> Self {
        self.closed = closed;
        self
    }

    /// Marks this control as revealing hidden descendant subtrees when selected.
    pub fn reveals(mut self, reveals: bool) -> Self {
        self.reveals = reveals;
        self
    }

    /// Replaces the static item list with a dynamic `items_fn`.
    pub fn items_fn<F>(mut self, f: F) -> Self
    where
        F: Fn() -> Vec<AgentItem> + Send + Sync + 'static,
    {
        self.items = Arc::new(f);
        self
    }

    /// Requires explicit confirmation (`confirmToken`) before applying changes.
    pub fn confirm(mut self, prompt: impl Into<String>) -> Self {
        self.confirm = Some(prompt.into());
        self
    }

    /// Conditionally marks this control as disabled.
    pub fn disabled_fn<F>(mut self, f: F) -> Self
    where
        F: Fn() -> bool + Send + Sync + 'static,
    {
        self.disabled_fn = Some(Arc::new(f));
        self
    }

    /// Conditionally hides this control from snapshot/query/act.
    pub fn hidden_fn<F>(mut self, f: F) -> Self
    where
        F: Fn() -> bool + Send + Sync + 'static,
    {
        self.hidden_fn = Some(Arc::new(f));
        self
    }

    /// Declares a cold-start `offPage: true` child control revealed when this control selects `value`.
    pub fn off_page_for(mut self, value: impl Into<Value>, desc: OffPageDescriptor) -> Self {
        self.off_page.push((value.into(), desc));
        self
    }
}

/// Registers an [`AgentSelectBinding`] (with automatic `ObservedChange` diffing,
/// closed-option validation, and optional cold-start `offPage` declarations).
#[deprecated(
    since = "0.9.0",
    note = "Use `use_select_parts` from `nsh_ui_nsh` instead"
)]
pub fn use_agent_select(binding: AgentSelectBinding) -> Option<AgentControlHandle> {
    let items_state = Arc::clone(&binding.items);
    let items_act = Arc::clone(&binding.items);
    let get = Arc::clone(&binding.get);
    let set = Arc::clone(&binding.set);
    let closed = binding.closed;
    let revealer_id = binding.id.clone();

    let mut desc = apply_common_descriptor_meta(
        ComponentDescriptor::new(binding.component),
        binding.id,
        binding.label,
        binding.confirm,
        binding.disabled_fn,
        binding.hidden_fn,
    )
    .closed(closed)
    .reveals(binding.reveals)
    .items_fn(move || items_state())
    .controlled_keys(["value"])
    .state_fn(move || {
        let mut map = BTreeMap::new();
        let val = get().map_or(Value::Null, Value::String);
        map.insert("value".to_string(), val);
        map
    })
    .action("setValue", move |args| {
        let Some(raw) = args.first().and_then(Value::as_str) else {
            return ActionOutcome::Error("expected string option value".to_string());
        };
        let resolved = if closed {
            let live_items = items_act();
            match validate_closed_item(&live_items, raw) {
                Ok(canonical) => canonical,
                Err(outcome) => return outcome,
            }
        } else {
            raw.to_string()
        };
        outcome_from_result(set(&resolved))
    });

    let _ = &mut desc;
    let handle = register_control(desc);

    for (value, stub) in binding.off_page {
        with_agent_scope(
            AgentScope::new().reveal_by(revealer_id.clone(), value),
            || {
                let _ = declare_agent_off_page(stub);
            },
        );
    }

    handle
}

/// Registers an [`AgentSelectBinding`] (alias matching tab semantics cleanly).
#[deprecated(
    since = "0.9.0",
    note = "Use `use_tabs_parts` from `nsh_ui_nsh` instead"
)]
#[allow(deprecated)]
pub fn use_agent_tabs(binding: AgentSelectBinding) -> Option<AgentControlHandle> {
    use_agent_select(binding.component("tabs").reveals(true))
}

/// Getter/setter binding for semantic `"switch"` / `"checkbox"` controls.
#[derive(Clone)]
pub struct AgentToggleBinding {
    pub id: String,
    pub label: String,
    pub component: String,
    get: BoolPredicate,
    set: BoolSetter,
    pub confirm: Option<String>,
    disabled_fn: Option<BoolPredicate>,
    hidden_fn: Option<BoolPredicate>,
}

impl AgentToggleBinding {
    /// Creates a semantic `"switch"` binding backed by getter/setter closures.
    pub fn new<G, S>(id: impl Into<String>, label: impl Into<String>, get: G, set: S) -> Self
    where
        G: Fn() -> bool + Send + Sync + 'static,
        S: Fn(bool) -> Result<(), String> + Send + Sync + 'static,
    {
        Self {
            id: id.into(),
            label: label.into(),
            component: "switch".to_string(),
            get: Arc::new(get),
            set: Arc::new(set),
            confirm: None,
            disabled_fn: None,
            hidden_fn: None,
        }
    }

    /// Overrides component kind (`"switch"`, `"checkbox"`, `"toggle"`).
    pub fn component(mut self, component: impl Into<String>) -> Self {
        self.component = component.into();
        self
    }

    /// Attaches a mandatory confirmation prompt enforced via `confirmToken`.
    pub fn confirm(mut self, prompt: impl Into<String>) -> Self {
        self.confirm = Some(prompt.into());
        self
    }

    /// Conditionally marks this control as disabled.
    pub fn disabled_fn<F>(mut self, f: F) -> Self
    where
        F: Fn() -> bool + Send + Sync + 'static,
    {
        self.disabled_fn = Some(Arc::new(f));
        self
    }

    /// Conditionally hides this control from snapshot/query/act.
    pub fn hidden_fn<F>(mut self, f: F) -> Self
    where
        F: Fn() -> bool + Send + Sync + 'static,
    {
        self.hidden_fn = Some(Arc::new(f));
        self
    }
}

/// Registers an [`AgentToggleBinding`] with `setChecked`, `toggle`, and `auto_observe`.
#[deprecated(
    since = "0.9.0",
    note = "Use `use_switch_parts` from `nsh_ui_nsh` instead"
)]
pub fn use_agent_toggle(binding: AgentToggleBinding) -> Option<AgentControlHandle> {
    let get_state = Arc::clone(&binding.get);
    let get_toggle = Arc::clone(&binding.get);
    let set_checked = Arc::clone(&binding.set);
    let set_toggle = Arc::clone(&binding.set);

    let desc = apply_common_descriptor_meta(
        ComponentDescriptor::new(binding.component),
        binding.id,
        binding.label,
        binding.confirm,
        binding.disabled_fn,
        binding.hidden_fn,
    )
    .controlled_keys(["checked"])
    .state_fn(move || BTreeMap::from([("checked".to_string(), Value::Bool(get_state()))]))
    .action("setChecked", move |args| {
        let Some(next) = args.first().and_then(Value::as_bool) else {
            return ActionOutcome::Error("expected boolean checked state".to_string());
        };
        outcome_from_result(set_checked(next))
    })
    .action("toggle", move |_| {
        let next = !get_toggle();
        outcome_from_result(set_toggle(next))
    });

    register_control(desc)
}

/// Getter/setter binding for custom `"input"` and `"search-field"` controls.
#[derive(Clone)]
pub struct AgentTextBinding {
    pub id: String,
    pub label: String,
    pub component: String,
    pub state_key: String,
    pub secret: bool,
    pub clearable: bool,
    get: Arc<dyn Fn() -> String + Send + Sync>,
    set: StringSetter,
    pub confirm: Option<String>,
    disabled_fn: Option<BoolPredicate>,
    hidden_fn: Option<BoolPredicate>,
}

impl AgentTextBinding {
    /// Creates an `"input"` binding with state key `"value"`.
    pub fn input<G, S>(id: impl Into<String>, label: impl Into<String>, get: G, set: S) -> Self
    where
        G: Fn() -> String + Send + Sync + 'static,
        S: Fn(&str) -> Result<(), String> + Send + Sync + 'static,
    {
        Self {
            id: id.into(),
            label: label.into(),
            component: "input".to_string(),
            state_key: "value".to_string(),
            secret: false,
            clearable: false,
            get: Arc::new(get),
            set: Arc::new(set),
            confirm: None,
            disabled_fn: None,
            hidden_fn: None,
        }
    }

    /// Creates a redacted `secret: true` `"input"` binding.
    pub fn secret<G, S>(id: impl Into<String>, label: impl Into<String>, get: G, set: S) -> Self
    where
        G: Fn() -> String + Send + Sync + 'static,
        S: Fn(&str) -> Result<(), String> + Send + Sync + 'static,
    {
        Self::input(id, label, get, set).with_secret(true)
    }

    /// Creates a clearable `"search-field"` binding with state key `"query"`.
    pub fn search<G, S>(id: impl Into<String>, label: impl Into<String>, get: G, set: S) -> Self
    where
        G: Fn() -> String + Send + Sync + 'static,
        S: Fn(&str) -> Result<(), String> + Send + Sync + 'static,
    {
        Self::input(id, label, get, set)
            .component("search-field")
            .state_key("query")
            .clearable(true)
    }

    /// Overrides the semantic component kind.
    pub fn component(mut self, component: impl Into<String>) -> Self {
        self.component = component.into();
        self
    }

    /// Overrides the controlled state key (e.g. `"value"` or `"query"`).
    pub fn state_key(mut self, key: impl Into<String>) -> Self {
        self.state_key = key.into();
        self
    }

    /// Marks the text field value as redacted (`"[redacted]"`).
    pub fn with_secret(mut self, secret: bool) -> Self {
        self.secret = secret;
        self
    }

    /// Enables a `"clear"` action that resets text to empty string `""`.
    pub fn clearable(mut self, clearable: bool) -> Self {
        self.clearable = clearable;
        self
    }

    /// Attaches a mandatory confirmation prompt enforced via `confirmToken`.
    pub fn confirm(mut self, prompt: impl Into<String>) -> Self {
        self.confirm = Some(prompt.into());
        self
    }

    /// Conditionally marks this control as disabled.
    pub fn disabled_fn<F>(mut self, f: F) -> Self
    where
        F: Fn() -> bool + Send + Sync + 'static,
    {
        self.disabled_fn = Some(Arc::new(f));
        self
    }

    /// Conditionally hides this control from snapshot/query/act.
    pub fn hidden_fn<F>(mut self, f: F) -> Self
    where
        F: Fn() -> bool + Send + Sync + 'static,
    {
        self.hidden_fn = Some(Arc::new(f));
        self
    }
}

/// Registers an [`AgentTextBinding`] with `setValue` (plus `setQuery` when
/// `state_key == "query"` and `clear` when `clearable`) and `auto_observe`.
#[deprecated(
    since = "0.9.0",
    note = "Use `use_input_parts` from `nsh_ui_nsh` instead"
)]
pub fn use_agent_text(binding: AgentTextBinding) -> Option<AgentControlHandle> {
    let get = Arc::clone(&binding.get);
    let set_val = Arc::clone(&binding.set);
    let set_query = Arc::clone(&binding.set);
    let set_clear = Arc::clone(&binding.set);
    let state_key = binding.state_key.clone();
    let action_name = if state_key == "query" {
        "setQuery"
    } else {
        "setValue"
    };

    let mut desc = apply_common_descriptor_meta(
        ComponentDescriptor::new(binding.component),
        binding.id,
        binding.label,
        binding.confirm,
        binding.disabled_fn,
        binding.hidden_fn,
    )
    .secret(binding.secret)
    .controlled_keys([state_key.clone()])
    .state_fn(move || BTreeMap::from([(state_key.clone(), Value::String(get()))]))
    .action(action_name, move |args| {
        let Some(next) = args.first().and_then(Value::as_str) else {
            return ActionOutcome::Error("expected string value".to_string());
        };
        outcome_from_result(set_val(next))
    });

    if action_name != "setValue" {
        desc = desc.action("setValue", move |args| {
            let Some(next) = args.first().and_then(Value::as_str) else {
                return ActionOutcome::Error("expected string value".to_string());
            };
            outcome_from_result(set_query(next))
        });
    }

    if binding.clearable {
        desc = desc.action("clear", move |_| outcome_from_result(set_clear("")));
    }

    register_control(desc)
}

/// Binding configuration for stateless/domain button actions with explicit ID,
/// optional `confirm` prompt, dynamic `disabled_fn`/`hidden_fn`, and optional `state_fn`.
#[derive(Clone)]
pub struct AgentActionBinding {
    pub id: String,
    pub label: String,
    pub component: String,
    on_press: Arc<dyn Fn() -> Result<(), String> + Send + Sync>,
    pub confirm: Option<String>,
    disabled_fn: Option<BoolPredicate>,
    hidden_fn: Option<BoolPredicate>,
    state_fn: Option<StateProvider>,
}

impl AgentActionBinding {
    /// Creates a `"button"` action binding with explicit `id` and `label`.
    pub fn new<F>(id: impl Into<String>, label: impl Into<String>, on_press: F) -> Self
    where
        F: Fn() -> Result<(), String> + Send + Sync + 'static,
    {
        Self {
            id: id.into(),
            label: label.into(),
            component: "button".to_string(),
            on_press: Arc::new(on_press),
            confirm: None,
            disabled_fn: None,
            hidden_fn: None,
            state_fn: None,
        }
    }

    /// Overrides the semantic component kind.
    pub fn component(mut self, component: impl Into<String>) -> Self {
        self.component = component.into();
        self
    }

    /// Attaches a mandatory confirmation prompt enforced via `confirmToken`.
    pub fn confirm(mut self, prompt: impl Into<String>) -> Self {
        self.confirm = Some(prompt.into());
        self
    }

    /// Conditionally marks this button as disabled.
    pub fn disabled_fn<F>(mut self, f: F) -> Self
    where
        F: Fn() -> bool + Send + Sync + 'static,
    {
        self.disabled_fn = Some(Arc::new(f));
        self
    }

    /// Conditionally hides this button from snapshot/query/act.
    pub fn hidden_fn<F>(mut self, f: F) -> Self
    where
        F: Fn() -> bool + Send + Sync + 'static,
    {
        self.hidden_fn = Some(Arc::new(f));
        self
    }

    /// Optional state snapshot provider (e.g. pending/active flags) auto-observed around `"press"`.
    pub fn state_fn<F>(mut self, f: F) -> Self
    where
        F: Fn() -> BTreeMap<String, Value> + Send + Sync + 'static,
    {
        self.state_fn = Some(Arc::new(f));
        self
    }
}

/// Registers an [`AgentActionBinding`] (`"press"` + synonyms + `auto_observe`).
#[deprecated(
    since = "0.9.0",
    note = "Use `use_button_parts` from `nsh_ui_nsh` instead"
)]
pub fn use_agent_action_ctl(binding: AgentActionBinding) -> Option<AgentControlHandle> {
    let on_press = Arc::clone(&binding.on_press);
    let mut desc = apply_common_descriptor_meta(
        ComponentDescriptor::new(binding.component),
        binding.id,
        binding.label,
        binding.confirm,
        binding.disabled_fn,
        binding.hidden_fn,
    )
    .action("press", move |_| outcome_from_result(on_press()));

    if let Some(state_fn) = binding.state_fn {
        desc = desc.state_fn(move || state_fn());
    }

    register_control(desc)
}

/// Binding configuration for custom `"combobox"` controls with query + selection closures.
#[derive(Clone)]
pub struct AgentComboboxBinding {
    pub id: String,
    pub label: String,
    pub closed: bool,
    query_get: Arc<dyn Fn() -> String + Send + Sync>,
    query_set: StringSetter,
    value_get: Arc<dyn Fn() -> Option<String> + Send + Sync>,
    value_set: StringSetter,
    clear_fn: Option<Arc<dyn Fn() -> Result<(), String> + Send + Sync>>,
    items: ItemsProvider,
    pub confirm: Option<String>,
    disabled_fn: Option<BoolPredicate>,
    hidden_fn: Option<BoolPredicate>,
}

impl AgentComboboxBinding {
    /// Creates a `"combobox"` binding backed by query + selected-value closures and dynamic `items_fn`.
    pub fn new<QG, QS, VG, VS, IF>(
        id: impl Into<String>,
        label: impl Into<String>,
        query_get: QG,
        query_set: QS,
        value_get: VG,
        value_set: VS,
        items_fn: IF,
    ) -> Self
    where
        QG: Fn() -> String + Send + Sync + 'static,
        QS: Fn(&str) -> Result<(), String> + Send + Sync + 'static,
        VG: Fn() -> Option<String> + Send + Sync + 'static,
        VS: Fn(&str) -> Result<(), String> + Send + Sync + 'static,
        IF: Fn() -> Vec<AgentItem> + Send + Sync + 'static,
    {
        Self {
            id: id.into(),
            label: label.into(),
            closed: false,
            query_get: Arc::new(query_get),
            query_set: Arc::new(query_set),
            value_get: Arc::new(value_get),
            value_set: Arc::new(value_set),
            clear_fn: None,
            items: Arc::new(items_fn),
            confirm: None,
            disabled_fn: None,
            hidden_fn: None,
        }
    }

    /// Validates `select`/`setValue` strictly against `items_fn` when `true`.
    pub fn closed(mut self, closed: bool) -> Self {
        self.closed = closed;
        self
    }

    /// Attaches a `"clear"` handler.
    pub fn on_clear<F>(mut self, f: F) -> Self
    where
        F: Fn() -> Result<(), String> + Send + Sync + 'static,
    {
        self.clear_fn = Some(Arc::new(f));
        self
    }

    /// Attaches a mandatory confirmation prompt enforced via `confirmToken`.
    pub fn confirm(mut self, prompt: impl Into<String>) -> Self {
        self.confirm = Some(prompt.into());
        self
    }

    /// Conditionally marks this combobox as disabled.
    pub fn disabled_fn<F>(mut self, f: F) -> Self
    where
        F: Fn() -> bool + Send + Sync + 'static,
    {
        self.disabled_fn = Some(Arc::new(f));
        self
    }

    /// Conditionally hides this combobox from snapshot/query/act.
    pub fn hidden_fn<F>(mut self, f: F) -> Self
    where
        F: Fn() -> bool + Send + Sync + 'static,
    {
        self.hidden_fn = Some(Arc::new(f));
        self
    }
}

/// Registers an [`AgentComboboxBinding`] (`setQuery`, `select`, `setValue`, optional
/// `clear`, and `auto_observe`).
#[deprecated(
    since = "0.9.0",
    note = "Use `use_combobox_parts` from `nsh_ui_nsh` instead"
)]
pub fn use_agent_combobox_ctl(binding: AgentComboboxBinding) -> Option<AgentControlHandle> {
    let q_get = Arc::clone(&binding.query_get);
    let q_set = Arc::clone(&binding.query_set);
    let v_get = Arc::clone(&binding.value_get);
    let v_set_sel = Arc::clone(&binding.value_set);
    let v_set_val = Arc::clone(&binding.value_set);
    let items_snap = Arc::clone(&binding.items);
    let items_sel = Arc::clone(&binding.items);
    let items_val = Arc::clone(&binding.items);
    let closed = binding.closed;

    let mut desc = apply_common_descriptor_meta(
        ComponentDescriptor::new("combobox"),
        binding.id,
        binding.label,
        binding.confirm,
        binding.disabled_fn,
        binding.hidden_fn,
    )
    .closed(closed)
    .items_fn(move || items_snap())
    .controlled_keys(["query", "value"])
    .state_fn(move || {
        BTreeMap::from([
            ("query".to_string(), Value::String(q_get())),
            (
                "value".to_string(),
                v_get().map_or(Value::Null, Value::String),
            ),
        ])
    })
    .action("setQuery", move |args| {
        let Some(next) = args.first().and_then(Value::as_str) else {
            return ActionOutcome::Error("expected query string".to_string());
        };
        outcome_from_result(q_set(next))
    })
    .action("select", move |args| {
        let Some(raw) = args.first().and_then(Value::as_str) else {
            return ActionOutcome::Error("expected option string".to_string());
        };
        let resolved = if closed {
            let live_items = items_sel();
            match validate_closed_item(&live_items, raw) {
                Ok(canonical) => canonical,
                Err(outcome) => return outcome,
            }
        } else {
            raw.to_string()
        };
        outcome_from_result(v_set_sel(&resolved))
    })
    .action("setValue", move |args| {
        let Some(raw) = args.first().and_then(Value::as_str) else {
            return ActionOutcome::Error("expected option string".to_string());
        };
        let resolved = if closed {
            let live_items = items_val();
            match validate_closed_item(&live_items, raw) {
                Ok(canonical) => canonical,
                Err(outcome) => return outcome,
            }
        } else {
            raw.to_string()
        };
        outcome_from_result(v_set_val(&resolved))
    });

    if let Some(clear_fn) = binding.clear_fn {
        desc = desc.action("clear", move |_| outcome_from_result(clear_fn()));
    }

    register_control(desc)
}

/// Binding configuration for custom `"list"` controls (e.g. shelves, watchlists, feeds).
#[derive(Clone)]
pub struct AgentListBinding {
    pub id: String,
    pub label: String,
    pub closed: bool,
    items: ItemsProvider,
    selected_fn: Option<Arc<dyn Fn() -> Option<String> + Send + Sync>>,
    on_select: StringSetter,
    on_open: Option<StringSetter>,
    extra_state_fn: Option<StateProvider>,
    disabled_fn: Option<BoolPredicate>,
    hidden_fn: Option<BoolPredicate>,
}

impl AgentListBinding {
    /// Creates a semantic `"list"` binding with dynamic `items_fn` and selection handler.
    pub fn new<IF, OS>(
        id: impl Into<String>,
        label: impl Into<String>,
        items_fn: IF,
        on_select: OS,
    ) -> Self
    where
        IF: Fn() -> Vec<AgentItem> + Send + Sync + 'static,
        OS: Fn(&str) -> Result<(), String> + Send + Sync + 'static,
    {
        Self {
            id: id.into(),
            label: label.into(),
            closed: true,
            items: Arc::new(items_fn),
            selected_fn: None,
            on_select: Arc::new(on_select),
            on_open: None,
            extra_state_fn: None,
            disabled_fn: None,
            hidden_fn: None,
        }
    }

    /// Configures whether `select` / `open` validate against `items_fn` (default `true`).
    pub fn closed(mut self, closed: bool) -> Self {
        self.closed = closed;
        self
    }

    /// Supplies the currently selected item value for `"value"` state & `auto_observe`.
    pub fn selected_fn<F>(mut self, f: F) -> Self
    where
        F: Fn() -> Option<String> + Send + Sync + 'static,
    {
        self.selected_fn = Some(Arc::new(f));
        self
    }

    /// Adds an `"open"` action for opening/activating a list entry.
    pub fn on_open<F>(mut self, f: F) -> Self
    where
        F: Fn(&str) -> Result<(), String> + Send + Sync + 'static,
    {
        self.on_open = Some(Arc::new(f));
        self
    }

    /// Merges extra state keys (e.g. `count`, `filter`) into list snapshots.
    pub fn extra_state_fn<F>(mut self, f: F) -> Self
    where
        F: Fn() -> BTreeMap<String, Value> + Send + Sync + 'static,
    {
        self.extra_state_fn = Some(Arc::new(f));
        self
    }

    /// Conditionally marks this list as disabled.
    pub fn disabled_fn<F>(mut self, f: F) -> Self
    where
        F: Fn() -> bool + Send + Sync + 'static,
    {
        self.disabled_fn = Some(Arc::new(f));
        self
    }

    /// Conditionally hides this list from snapshot/query/act.
    pub fn hidden_fn<F>(mut self, f: F) -> Self
    where
        F: Fn() -> bool + Send + Sync + 'static,
    {
        self.hidden_fn = Some(Arc::new(f));
        self
    }
}

/// Registers an [`AgentListBinding`] (`select`, optional `open`, `items_fn`, `auto_observe`).
#[deprecated(
    since = "0.9.0",
    note = "Use `use_list_parts` from `nsh_ui_nsh` instead"
)]
pub fn use_agent_list(binding: AgentListBinding) -> Option<AgentControlHandle> {
    let items_snap = Arc::clone(&binding.items);
    let items_sel = Arc::clone(&binding.items);
    let items_open = Arc::clone(&binding.items);
    let selected_fn = binding.selected_fn.clone();
    let extra_state_fn = binding.extra_state_fn.clone();
    let on_select = Arc::clone(&binding.on_select);
    let closed = binding.closed;

    let mut desc = apply_common_descriptor_meta(
        ComponentDescriptor::new("list"),
        binding.id,
        binding.label,
        None,
        binding.disabled_fn,
        binding.hidden_fn,
    )
    .closed(closed)
    .items_fn(move || items_snap())
    .state_fn(move || {
        let mut map = extra_state_fn
            .as_ref()
            .map_or_else(BTreeMap::new, |extra| extra());
        if let Some(ref sel) = selected_fn {
            map.insert(
                "value".to_string(),
                sel().map_or(Value::Null, Value::String),
            );
        }
        map
    })
    .action("select", move |args| {
        let Some(raw) = args.first().and_then(Value::as_str) else {
            return ActionOutcome::Error("expected list item string".to_string());
        };
        let resolved = if closed {
            let live_items = items_sel();
            match validate_closed_item(&live_items, raw) {
                Ok(canonical) => canonical,
                Err(outcome) => return outcome,
            }
        } else {
            raw.to_string()
        };
        outcome_from_result(on_select(&resolved))
    });

    if binding.selected_fn.is_some() {
        desc = desc.controlled_keys(["value"]);
    }

    if let Some(on_open) = binding.on_open {
        desc = desc.action("open", move |args| {
            let Some(raw) = args.first().and_then(Value::as_str) else {
                return ActionOutcome::Error("expected list item string".to_string());
            };
            let resolved = if closed {
                let live_items = items_open();
                match validate_closed_item(&live_items, raw) {
                    Ok(canonical) => canonical,
                    Err(outcome) => return outcome,
                }
            } else {
                raw.to_string()
            };
            outcome_from_result(on_open(&resolved))
        });
    }

    register_control(desc)
}

/// Binding configuration for semantic `"status"` / `"reader"` / `"panel"` controls
/// exposing state, readable text, and optional custom actions with `auto_observe`.
#[derive(Clone)]
pub struct AgentStatusBinding {
    pub id: String,
    pub label: String,
    pub component: String,
    state_fn: StateProvider,
    text_fn: Option<TextProvider>,
    disabled_fn: Option<BoolPredicate>,
    hidden_fn: Option<BoolPredicate>,
    controlled_keys: Vec<String>,
    actions: Vec<(String, ActionRunner)>,
}

impl AgentStatusBinding {
    /// Creates a status binding (`component = "status"` by default).
    pub fn new<SF>(id: impl Into<String>, label: impl Into<String>, state_fn: SF) -> Self
    where
        SF: Fn() -> BTreeMap<String, Value> + Send + Sync + 'static,
    {
        Self {
            id: id.into(),
            label: label.into(),
            component: "status".to_string(),
            state_fn: Arc::new(state_fn),
            text_fn: None,
            disabled_fn: None,
            hidden_fn: None,
            controlled_keys: Vec::new(),
            actions: Vec::new(),
        }
    }

    /// Overrides component kind (e.g. `"reader"`, `"panel"`, `"status"`).
    pub fn component(mut self, component: impl Into<String>) -> Self {
        self.component = component.into();
        self
    }

    /// Attaches readable summary text lines for snapshots & queries.
    pub fn text_fn<TF>(mut self, f: TF) -> Self
    where
        TF: Fn() -> Vec<String> + Send + Sync + 'static,
    {
        self.text_fn = Some(Arc::new(f));
        self
    }

    /// Declares controlled state keys so `act()` verification requires matching changes.
    pub fn controlled_keys<I, S>(mut self, keys: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        self.controlled_keys = keys.into_iter().map(Into::into).collect();
        self
    }

    /// Conditionally marks this component as disabled.
    pub fn disabled_fn<F>(mut self, f: F) -> Self
    where
        F: Fn() -> bool + Send + Sync + 'static,
    {
        self.disabled_fn = Some(Arc::new(f));
        self
    }

    /// Conditionally hides this component from snapshot/query/act.
    pub fn hidden_fn<F>(mut self, f: F) -> Self
    where
        F: Fn() -> bool + Send + Sync + 'static,
    {
        self.hidden_fn = Some(Arc::new(f));
        self
    }

    /// Registers a named action on this semantic status/panel component.
    pub fn action<F, O>(mut self, name: impl Into<String>, handler: F) -> Self
    where
        F: Fn(&[Value]) -> O + Send + Sync + 'static,
        O: Into<ActionOutcome>,
    {
        self.actions
            .push((name.into(), Arc::new(move |args| handler(args).into())));
        self
    }
}

/// Registers an [`AgentStatusBinding`] (`auto_observe` enabled).
#[deprecated(
    since = "0.9.0",
    note = "Use `use_status_parts` from `nsh_ui_nsh` instead"
)]
pub fn use_agent_status(binding: AgentStatusBinding) -> Option<AgentControlHandle> {
    let state_fn = Arc::clone(&binding.state_fn);
    let mut desc = apply_common_descriptor_meta(
        ComponentDescriptor::new(binding.component),
        binding.id,
        binding.label,
        None,
        binding.disabled_fn,
        binding.hidden_fn,
    )
    .state_fn(move || state_fn());

    if !binding.controlled_keys.is_empty() {
        desc = desc.controlled_keys(binding.controlled_keys);
    }
    if let Some(tf) = binding.text_fn {
        desc = desc.text_fn(move || tf());
    }
    for (name, runner) in binding.actions {
        desc = desc.action(name, move |args| runner(args));
    }

    register_control(desc)
}

/// Configuration for [`use_agent_command_palette`].
#[derive(Clone)]
pub struct AgentCommandPaletteOptions {
    pub id: String,
    pub label: String,
    pub query_id: String,
    pub query_label: String,
    pub query_component: String,
    pub results_id: String,
    pub results_label: String,
    pub section: Option<String>,
    pub focus_container: Option<ElementRef>,
    pub focus_trigger: Option<ElementRef>,
    pub trap_focus: bool,
    pub restore_focus: bool,
    pub close_on_escape: bool,
    pub close_on_backdrop: bool,
}

impl AgentCommandPaletteOptions {
    /// Creates palette options with sensible default child IDs
    /// (`"{id}.query"` and `"{id}.results"`).
    pub fn new(id: impl Into<String>, label: impl Into<String>) -> Self {
        let id = id.into();
        let query_id = format!("{id}.query");
        let results_id = format!("{id}.results");
        Self {
            id,
            label: label.into(),
            query_id,
            query_label: "Search".to_string(),
            query_component: "search-field".to_string(),
            results_id,
            results_label: "Results".to_string(),
            section: None,
            focus_container: None,
            focus_trigger: None,
            trap_focus: true,
            restore_focus: true,
            close_on_escape: true,
            close_on_backdrop: true,
        }
    }

    pub fn query_id(mut self, query_id: impl Into<String>) -> Self {
        self.query_id = query_id.into();
        self
    }

    pub fn query_label(mut self, query_label: impl Into<String>) -> Self {
        self.query_label = query_label.into();
        self
    }

    /// Overrides the semantic component kind for the search query control
    /// (default `"search-field"`, matching `AgentTextBinding::search`).
    pub fn query_component(mut self, component: impl Into<String>) -> Self {
        self.query_component = component.into();
        self
    }

    pub fn results_id(mut self, results_id: impl Into<String>) -> Self {
        self.results_id = results_id.into();
        self
    }

    pub fn results_label(mut self, results_label: impl Into<String>) -> Self {
        self.results_label = results_label.into();
        self
    }

    pub fn section(mut self, section: impl Into<String>) -> Self {
        self.section = Some(section.into());
        self
    }

    pub fn focus_scope(mut self, container: ElementRef, trigger: Option<ElementRef>) -> Self {
        self.focus_container = Some(container);
        self.focus_trigger = trigger;
        self
    }

    pub fn trap_focus(mut self, trap: bool) -> Self {
        self.trap_focus = trap;
        self
    }

    pub fn restore_focus(mut self, restore: bool) -> Self {
        self.restore_focus = restore;
        self
    }

    pub fn close_on_escape(mut self, close: bool) -> Self {
        self.close_on_escape = close;
        self
    }

    pub fn close_on_backdrop(mut self, close: bool) -> Self {
        self.close_on_backdrop = close;
        self
    }
}

/// Composes [`use_agent_disclosure_layer`], [`use_agent_text`] (search query),
/// and [`use_agent_list`] (filtered results) for a command palette overlay.
///
/// Cold-start `offPage` stubs for both `query_id` and `results_id` are declared
/// while closed (`reveal_by(options.id, true)`). When `open` flips to `true`,
/// live `"search"` and `"list"` controls mount automatically inside the reveal
/// scope, reclaiming those stubs so agent auto-reveal calls (`nsh_act` targeting
/// `query_id` or `results_id`) open the palette and apply the action in one turn.
#[deprecated(
    since = "0.9.0",
    note = "Use `use_dialog_parts` + `use_input_parts` + `use_list_parts` + `use_revealed_scope` instead"
)]
#[allow(deprecated)]
pub fn use_agent_command_palette<FO, FQ, FI, FS>(
    open: Signal<bool>,
    on_set_open: FO,
    query: Signal<String>,
    on_query: FQ,
    items: FI,
    on_select: FS,
    options: AgentCommandPaletteOptions,
) -> Option<AgentControlHandle>
where
    FO: Fn(bool) + Send + Sync + 'static,
    FQ: Fn(&str) -> Result<(), String> + Send + Sync + 'static,
    FI: Fn() -> Vec<AgentItem> + Send + Sync + 'static,
    FS: Fn(&str) -> Result<(), String> + Send + Sync + 'static,
{
    let off_page = vec![
        OffPageDescriptor::new(&options.query_component)
            .id(&options.query_id)
            .label(&options.query_label),
        OffPageDescriptor::new("list")
            .id(&options.results_id)
            .label(&options.results_label),
    ];

    let mut layer_opts = AgentDisclosureLayerOptions::new()
        .component("dialog")
        .trap_focus(options.trap_focus)
        .restore_focus(options.restore_focus)
        .close_on_escape(options.close_on_escape)
        .close_on_backdrop(options.close_on_backdrop);
    if let Some(ref section) = options.section {
        layer_opts = layer_opts.section(section.clone());
    }
    if let Some(container) = options.focus_container {
        layer_opts = layer_opts.focus_scope(container, options.focus_trigger);
    }

    let palette_id = options.id.clone();
    let palette_label = options.label;
    let query_id = options.query_id;
    let query_label = options.query_label;
    let query_component = options.query_component;
    let results_id = options.results_id;
    let results_label = options.results_label;

    let mut reveal_scope = AgentScope::new().reveal_by(palette_id.clone(), true);
    if let Some(ref section) = options.section {
        reveal_scope = reveal_scope.with_section(section.clone());
    }

    let ambient_registry = crate::use_agent_registry();
    let on_query = Arc::new(on_query);
    let items = Arc::new(items);
    let on_select = Arc::new(on_select);
    let child_owner: Arc<std::sync::Mutex<Option<Owner>>> = Arc::new(std::sync::Mutex::new(None));

    let sync_mount = {
        let child_owner = Arc::clone(&child_owner);
        let reveal_scope = reveal_scope.clone();
        let on_query = Arc::clone(&on_query);
        let items = Arc::clone(&items);
        let on_select = Arc::clone(&on_select);
        let q_id = query_id.clone();
        let q_label = query_label.clone();
        let q_component = query_component.clone();
        let r_id = results_id.clone();
        let r_label = results_label.clone();

        Arc::new(move |is_open: bool| {
            if is_open {
                let already_mounted = child_owner
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .is_some();
                if already_mounted {
                    return;
                }
                let q_setter = Arc::clone(&on_query);
                let i_fn = Arc::clone(&items);
                let s_fn = Arc::clone(&on_select);
                let q_id = q_id.clone();
                let q_label = q_label.clone();
                let q_component = q_component.clone();
                let r_id = r_id.clone();
                let r_label = r_label.clone();
                let reg = ambient_registry.clone();
                let scope = reveal_scope.clone();

                let (owner, ()) = nsh_core::element::create_root(move || {
                    if let Some(ref reg) = reg {
                        crate::provide_agent_registry(reg.clone());
                    }
                    with_agent_scope(scope, || {
                        let _ = use_agent_text(
                            AgentTextBinding::search(
                                q_id,
                                q_label,
                                move || untracked(|| query.try_get()).unwrap_or_default(),
                                move |next| q_setter(next),
                            )
                            .component(q_component),
                        );
                        let _ = use_agent_list(AgentListBinding::new(
                            r_id,
                            r_label,
                            move || i_fn(),
                            move |selected| s_fn(selected),
                        ));
                    });
                });
                let previous = {
                    let mut guard = child_owner.lock().unwrap_or_else(|e| e.into_inner());
                    guard.replace(owner)
                };
                if let Some(prev) = previous {
                    prev.dispose();
                }
            } else {
                let previous = {
                    let mut guard = child_owner.lock().unwrap_or_else(|e| e.into_inner());
                    guard.take()
                };
                if let Some(prev) = previous {
                    prev.dispose();
                }
            }
        })
    };

    let sync_mount_setter = Arc::clone(&sync_mount);
    let wrapped_on_set_open = move |next: bool| {
        on_set_open(next);
        sync_mount_setter(next);
    };

    let handle = use_agent_disclosure_layer(
        palette_id,
        palette_label,
        open,
        wrapped_on_set_open,
        off_page,
        layer_opts,
    );

    let sync_mount_eff = Arc::clone(&sync_mount);
    effect(move || {
        sync_mount_eff(open.get());
    });

    let cleanup_owner = Arc::clone(&child_owner);
    cleanup(move || {
        let previous = {
            let mut guard = cleanup_owner.lock().unwrap_or_else(|e| e.into_inner());
            guard.take()
        };
        if let Some(prev) = previous {
            prev.dispose();
        }
    });

    handle
}

/// Composes [`use_agent_tabs`] with a native [`crate::RovingFocus`] group for
/// accessible keyboard navigation (`ArrowLeft`/`ArrowRight`/`Home`/`End`).
///
/// Provide the returned `RovingFocus` alongside [`AgentViewExt::agent_roving_item`]
/// on each tab trigger view.
#[deprecated(
    since = "0.9.0",
    note = "Use `use_tabs_parts` from `nsh_ui_nsh` instead"
)]
#[allow(deprecated)]
pub fn use_agent_tabs_group(
    binding: AgentSelectBinding,
    roving_options: crate::RovingFocusOptions,
) -> (Option<AgentControlHandle>, crate::RovingFocus) {
    let handle = use_agent_tabs(binding);
    let roving = crate::RovingFocus::new(roving_options);
    crate::provide_roving_focus(roving.clone());
    (handle, roving)
}
