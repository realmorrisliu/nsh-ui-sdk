//! Composable Headless Parts for custom-styled `nsh_core::view()` applications.
//!
//! Each `use_*_parts` hook is the single source of truth connecting:
//! - Semantic `AgentRegistry` control registration (`auto_observe: true` by default)
//! - Two-way state synchronization (`ChangeSource::Pointer` from UI events, `ChangeSource::Agent` from `act`)
//! - Native accessibility props (`role`, `label`, `accessibility_state`, `accessibility_orientation`)
//! - Native keyboard navigation (`RovingFocus` + `FocusScopeHandle` + `AgentLayerStack`)
//!
//! Instead of maintaining a parallel shadow registration file alongside custom views,
//! create the parts controller once in the owning component and bind `.bind_*()` onto
//! the actual rendered `View` nodes.

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

use nsh_core::Checked;
use nsh_core::geometry::Axis;
use nsh_core::prelude::{
    AccessibilityRole, AccessibilityState, Accessible, ElementRef, Interactive, SharedString,
    Signal, element_ref, untracked,
};
use nsh_ui_agent::{
    ActionContext, ActionOutcome, AgentChoice, AgentItem, ChangeSource as AgentChangeSource,
    ComponentDescriptor, OffPageDescriptor, REDACTED, with_source as with_agent_source,
};
use serde_json::Value;

use crate::agent::{AgentControlHandle, AgentScope, register_control, with_agent_scope};
use crate::focus::{FocusScopeHandle, FocusScopeOptions, provide_focus_scope, use_focus_scope};
use crate::inline::{AgentDisclosureLayerOptions, use_agent_disclosure_layer};
use crate::parts_store::register_part_handle;
use crate::roving::{
    RovingActivation, RovingFocus, RovingFocusOptions, RovingItemOptions, RovingOrientation,
    provide_roving_focus,
};

type BoolPredicate = Arc<dyn Fn() -> bool + Send + Sync>;
type ItemsProvider = Arc<dyn Fn() -> Vec<AgentItem> + Send + Sync>;
type TextProvider = Arc<dyn Fn() -> Vec<String> + Send + Sync>;
type ExtraStateProvider = Arc<dyn Fn() -> BTreeMap<String, Value> + Send + Sync>;
type StringGetter = Arc<dyn Fn() -> String + Send + Sync>;
type StringOptGetter = Arc<dyn Fn() -> Option<String> + Send + Sync>;
type StringSetter = Arc<dyn Fn(&str) -> Result<(), String> + Send + Sync>;
type StringBeforeHook = Arc<dyn Fn(&str) -> bool + Send + Sync>;
type BoolGetter = Arc<dyn Fn() -> bool + Send + Sync>;
type BoolSetter = Arc<dyn Fn(bool) -> Result<(), String> + Send + Sync>;
type BoolBeforeHook = Arc<dyn Fn(bool) -> bool + Send + Sync>;
type ActionRunner = Arc<dyn Fn(&[Value]) -> ActionOutcome + Send + Sync>;
type ContextActionRunner = Arc<dyn Fn(&ActionContext, &[Value]) -> ActionOutcome + Send + Sync>;

fn outcome_from_result(res: Result<(), String>) -> ActionOutcome {
    match res {
        Ok(()) => ActionOutcome::Ok,
        Err(msg) => ActionOutcome::Error(msg),
    }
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

fn axis_for_orientation(orientation: RovingOrientation) -> Option<Axis> {
    match orientation {
        RovingOrientation::Horizontal => Some(Axis::Horizontal),
        RovingOrientation::Vertical => Some(Axis::Vertical),
        RovingOrientation::Both => None,
    }
}

fn scope_for(section: Option<&str>, reveal_by: Option<&(String, Value)>) -> AgentScope {
    let mut scope = AgentScope::new();
    if let Some(sec) = section {
        scope = scope.with_section(sec.to_string());
    }
    if let Some((revealer, val)) = reveal_by {
        scope = scope.reveal_by(revealer.clone(), val.clone());
    }
    scope
}

fn emit_user_diff(handle: &Option<AgentControlHandle>, key: &str, previous: Value, next: Value) {
    if previous != next
        && let Some(h) = handle
    {
        h.emit_change(
            key,
            next,
            previous,
            "user-press",
            AgentChangeSource::Pointer,
        );
    }
}

// ============================================================================
// 1. TabsParts (`use_tabs_parts`)
// ============================================================================

/// Configuration for [`use_tabs_parts`].
#[derive(Clone)]
pub struct TabsPartsConfig {
    pub id: String,
    pub label: String,
    section: Option<String>,
    reveal_by: Option<(String, Value)>,
    pub closed: bool,
    pub reveals: bool,
    items: ItemsProvider,
    get: StringGetter,
    on_select: StringSetter,
    extra_state_fn: Option<ExtraStateProvider>,
    disabled_fn: Option<BoolPredicate>,
    hidden_fn: Option<BoolPredicate>,
    off_page: Vec<(Value, OffPageDescriptor)>,
    actions: Vec<(String, ActionRunner)>,
    pub roving_options: RovingFocusOptions,
}

impl TabsPartsConfig {
    /// Creates a tabs parts config backed by static items and getter/setter closures.
    pub fn new<G, S>(
        id: impl Into<String>,
        label: impl Into<String>,
        items: Vec<AgentItem>,
        get: G,
        on_select: S,
    ) -> Self
    where
        G: Fn() -> String + Send + Sync + 'static,
        S: Fn(&str) -> Result<(), String> + Send + Sync + 'static,
    {
        let items = Arc::new(items);
        Self {
            id: id.into(),
            label: label.into(),
            section: None,
            reveal_by: None,
            closed: true,
            reveals: true,
            items: Arc::new(move || (*items).clone()),
            get: Arc::new(get),
            on_select: Arc::new(on_select),
            extra_state_fn: None,
            disabled_fn: None,
            hidden_fn: None,
            off_page: Vec::new(),
            actions: Vec::new(),
            roving_options: RovingFocusOptions::new()
                .orientation(RovingOrientation::Horizontal)
                .looping(true)
                .activation(RovingActivation::Manual),
        }
    }

    /// Creates a tabs parts config bound to an [`AgentChoice`] enum signal and change handler.
    pub fn from_choice<T, S>(
        id: impl Into<String>,
        label: impl Into<String>,
        signal: Signal<T>,
        on_select: S,
    ) -> Self
    where
        T: AgentChoice,
        S: Fn(T) -> Result<(), String> + Send + Sync + 'static,
    {
        Self::new(
            id,
            label,
            T::agent_items(),
            move || {
                untracked(|| signal.try_get())
                    .map(|val| val.to_wire().to_string())
                    .unwrap_or_default()
            },
            move |raw| {
                let parsed =
                    T::from_wire(raw).ok_or_else(|| format!("unknown tab option `{raw}`"))?;
                on_select(parsed)
            },
        )
    }

    /// Creates a tabs parts config directly updating an [`AgentChoice`] signal.
    pub fn from_signal_choice<T: AgentChoice>(
        id: impl Into<String>,
        label: impl Into<String>,
        signal: Signal<T>,
    ) -> Self {
        Self::from_choice(id, label, signal, move |next| {
            if signal.try_set(next) {
                Ok(())
            } else {
                Err("tab signal disposed".to_string())
            }
        })
    }

    pub fn section(mut self, section: impl Into<String>) -> Self {
        self.section = Some(section.into());
        self
    }

    pub fn reveal_by(mut self, revealer: impl Into<String>, value: impl Into<Value>) -> Self {
        self.reveal_by = Some((revealer.into(), value.into()));
        self
    }

    pub fn orientation(mut self, orientation: RovingOrientation) -> Self {
        self.roving_options = self.roving_options.orientation(orientation);
        self
    }

    pub fn roving_options(mut self, opts: RovingFocusOptions) -> Self {
        self.roving_options = opts;
        self
    }

    pub fn closed(mut self, closed: bool) -> Self {
        self.closed = closed;
        self
    }

    pub fn reveals(mut self, reveals: bool) -> Self {
        self.reveals = reveals;
        self
    }

    pub fn items_fn<F>(mut self, f: F) -> Self
    where
        F: Fn() -> Vec<AgentItem> + Send + Sync + 'static,
    {
        self.items = Arc::new(f);
        self
    }

    pub fn extra_state_fn<F>(mut self, f: F) -> Self
    where
        F: Fn() -> BTreeMap<String, Value> + Send + Sync + 'static,
    {
        self.extra_state_fn = Some(Arc::new(f));
        self
    }

    pub fn action<F, O>(mut self, name: impl Into<String>, handler: F) -> Self
    where
        F: Fn(&[Value]) -> O + Send + Sync + 'static,
        O: Into<ActionOutcome>,
    {
        self.actions
            .push((name.into(), Arc::new(move |args| handler(args).into())));
        self
    }

    pub fn disabled_fn<F>(mut self, f: F) -> Self
    where
        F: Fn() -> bool + Send + Sync + 'static,
    {
        self.disabled_fn = Some(Arc::new(f));
        self
    }

    pub fn hidden_fn<F>(mut self, f: F) -> Self
    where
        F: Fn() -> bool + Send + Sync + 'static,
    {
        self.hidden_fn = Some(Arc::new(f));
        self
    }

    pub fn off_page_for(mut self, value: impl Into<Value>, desc: OffPageDescriptor) -> Self {
        self.off_page.push((value.into(), desc));
        self
    }
}

/// Composed headless tabs controller binding rendered tab triggers to `RovingFocus`,
/// accessibility props, and `AgentRegistry`.
#[derive(Clone)]
pub struct TabsParts {
    handle: Option<AgentControlHandle>,
    roving: RovingFocus,
    orientation: RovingOrientation,
    get: StringGetter,
    on_select: StringSetter,
}

impl TabsParts {
    pub fn handle(&self) -> Option<&AgentControlHandle> {
        self.handle.as_ref()
    }

    pub fn roving(&self) -> &RovingFocus {
        &self.roving
    }

    pub fn value(&self) -> String {
        (self.get)()
    }

    pub fn is_selected(&self, key: &str) -> bool {
        untracked(|| (self.get)()) == key
    }

    /// Selects a tab from UI interaction under `ChangeSource::User` and notifies observers.
    pub fn select(&self, key: &str) -> Result<(), String> {
        let prev = untracked(|| (self.get)());
        with_agent_source(AgentChangeSource::Pointer, || (self.on_select)(key))?;
        let next = untracked(|| (self.get)());
        emit_user_diff(
            &self.handle,
            "value",
            Value::String(prev),
            Value::String(next),
        );
        Ok(())
    }

    /// Attaches tablist ARIA role and orientation to the tab group container.
    pub fn bind_list<V: Accessible>(&self, view: V) -> V {
        view.role(AccessibilityRole::Tablist)
            .accessibility_orientation(axis_for_orientation(self.orientation))
    }

    /// Binds a custom tab trigger view with `Tab` role, label, reactive `selected` state,
    /// `on_press`, and `RovingFocus` registration.
    pub fn bind_trigger<V: Accessible + Interactive>(
        &self,
        view: V,
        key: impl Into<String>,
        label: impl Into<SharedString>,
    ) -> V {
        let key = key.into();
        let label = label.into();
        let node = element_ref();
        let get_state = Arc::clone(&self.get);
        let key_state = key.clone();
        let get_current = Arc::clone(&self.get);
        let key_current = key.clone();
        let this_press = self.clone();
        let key_press = key.clone();

        let member = self.roving.register(
            key,
            node,
            RovingItemOptions::new().current(move || get_current() == key_current),
        );

        let bound = view
            .accessible(true)
            .role(AccessibilityRole::Tab)
            .label(label)
            .accessibility_state(move || AccessibilityState {
                selected: get_state() == key_state,
                ..Default::default()
            })
            .on_press(move || {
                let _ = this_press.select(&key_press);
            });

        member.bind(bound)
    }
}

/// Mounts a [`TabsParts`] controller on the ambient [`AgentRegistry`] and active `Owner`.
pub fn use_tabs_parts(config: TabsPartsConfig) -> TabsParts {
    let part_id = config.id.clone();
    let revealer_id = config.id.clone();
    let scope = scope_for(config.section.as_deref(), config.reveal_by.as_ref());
    let items_state = Arc::clone(&config.items);
    let items_act = Arc::clone(&config.items);
    let get_state = Arc::clone(&config.get);
    let get_val = Arc::clone(&config.get);
    let set_act = Arc::clone(&config.on_select);
    let set_ui = Arc::clone(&config.on_select);
    let extra_state = config.extra_state_fn.clone();
    let closed = config.closed;

    let handle = with_agent_scope(scope.clone(), || {
        let mut desc = ComponentDescriptor::new("tabs")
            .id(config.id)
            .label(config.label)
            .closed(closed)
            .reveals(config.reveals)
            .auto_observe(true)
            .controlled_keys(["value"])
            .items_fn(move || items_state())
            .state_fn(move || {
                let mut map = extra_state.as_ref().map_or_else(BTreeMap::new, |f| f());
                map.insert("value".to_string(), Value::String(get_state()));
                map
            })
            .action("setValue", move |args| {
                let Some(raw) = args.first().and_then(Value::as_str) else {
                    return ActionOutcome::Error("expected string tab value".to_string());
                };
                let resolved = if closed {
                    let live = items_act();
                    match validate_closed_item(&live, raw) {
                        Ok(canonical) => canonical,
                        Err(err) => return err,
                    }
                } else {
                    raw.to_string()
                };
                outcome_from_result(set_act(&resolved))
            });

        if let Some(df) = config.disabled_fn {
            desc = desc.disabled_fn(move || df());
        }
        if let Some(hf) = config.hidden_fn {
            desc = desc.hidden_fn(move || hf());
        }
        for (name, runner) in config.actions {
            desc = desc.action(name, move |args| runner(args));
        }

        let h = register_control(desc);
        for (value, stub) in config.off_page {
            with_agent_scope(
                AgentScope::new().reveal_by(revealer_id.clone(), value),
                || {
                    let _ = crate::agent::declare_agent_off_page(stub);
                },
            );
        }
        h
    });

    let roving = RovingFocus::new(config.roving_options);
    provide_roving_focus(roving.clone());

    let parts = TabsParts {
        handle,
        roving,
        orientation: config.roving_options.orientation,
        get: get_val,
        on_select: set_ui,
    };
    register_part_handle(&part_id, parts.clone());
    parts
}

// ============================================================================
// 2. SelectParts (`use_select_parts`)
// ============================================================================

/// Configuration for [`use_select_parts`].
#[derive(Clone)]
pub struct SelectPartsConfig {
    pub id: String,
    pub label: String,
    section: Option<String>,
    reveal_by: Option<(String, Value)>,
    pub closed: bool,
    pub confirm: Option<String>,
    items: ItemsProvider,
    get: StringOptGetter,
    on_select: StringSetter,
    on_select_args: Option<ContextActionRunner>,
    on_before_set: Option<StringBeforeHook>,
    extra_state_fn: Option<ExtraStateProvider>,
    disabled_fn: Option<BoolPredicate>,
    hidden_fn: Option<BoolPredicate>,
    off_page: Vec<(Value, OffPageDescriptor)>,
    pub roving_options: RovingFocusOptions,
}

impl SelectPartsConfig {
    pub fn new<G, S>(
        id: impl Into<String>,
        label: impl Into<String>,
        items: Vec<AgentItem>,
        get: G,
        on_select: S,
    ) -> Self
    where
        G: Fn() -> Option<String> + Send + Sync + 'static,
        S: Fn(&str) -> Result<(), String> + Send + Sync + 'static,
    {
        let items = Arc::new(items);
        Self {
            id: id.into(),
            label: label.into(),
            section: None,
            reveal_by: None,
            closed: true,
            confirm: None,
            items: Arc::new(move || (*items).clone()),
            get: Arc::new(get),
            on_select: Arc::new(on_select),
            on_select_args: None,
            on_before_set: None,
            extra_state_fn: None,
            disabled_fn: None,
            hidden_fn: None,
            off_page: Vec::new(),
            roving_options: RovingFocusOptions::new()
                .orientation(RovingOrientation::Horizontal)
                .looping(true)
                .activation(RovingActivation::Manual),
        }
    }

    pub fn from_choice<T, S>(
        id: impl Into<String>,
        label: impl Into<String>,
        signal: Signal<T>,
        on_select: S,
    ) -> Self
    where
        T: AgentChoice,
        S: Fn(T) -> Result<(), String> + Send + Sync + 'static,
    {
        Self::new(
            id,
            label,
            T::agent_items(),
            move || untracked(|| signal.try_get()).map(|v| v.to_wire().to_string()),
            move |raw| {
                let parsed = T::from_wire(raw).ok_or_else(|| format!("unknown option `{raw}`"))?;
                on_select(parsed)
            },
        )
    }

    pub fn from_signal(
        id: impl Into<String>,
        label: impl Into<String>,
        items: Vec<AgentItem>,
        signal: Signal<String>,
    ) -> Self {
        Self::new(
            id,
            label,
            items,
            move || untracked(|| signal.try_get()),
            move |next| {
                if signal.try_set(next.to_string()) {
                    Ok(())
                } else {
                    Err("select signal disposed".to_string())
                }
            },
        )
    }

    pub fn section(mut self, section: impl Into<String>) -> Self {
        self.section = Some(section.into());
        self
    }

    pub fn reveal_by(mut self, revealer: impl Into<String>, value: impl Into<Value>) -> Self {
        self.reveal_by = Some((revealer.into(), value.into()));
        self
    }

    pub fn orientation(mut self, orientation: RovingOrientation) -> Self {
        self.roving_options = self.roving_options.orientation(orientation);
        self
    }

    pub fn closed(mut self, closed: bool) -> Self {
        self.closed = closed;
        self
    }

    pub fn confirm(mut self, prompt: impl Into<String>) -> Self {
        self.confirm = Some(prompt.into());
        self
    }

    pub fn items_fn<F>(mut self, f: F) -> Self
    where
        F: Fn() -> Vec<AgentItem> + Send + Sync + 'static,
    {
        self.items = Arc::new(f);
        self
    }

    pub fn extra_state_fn<F>(mut self, f: F) -> Self
    where
        F: Fn() -> BTreeMap<String, Value> + Send + Sync + 'static,
    {
        self.extra_state_fn = Some(Arc::new(f));
        self
    }

    pub fn on_before_set<F>(mut self, f: F) -> Self
    where
        F: Fn(&str) -> bool + Send + Sync + 'static,
    {
        self.on_before_set = Some(Arc::new(f));
        self
    }

    /// Overrides the Agent `setValue` action handler with access to full
    /// [`ActionContext`] and positional arguments (e.g. extra row/target args
    /// or `ctx.emit_commit()`), while UI option clicks continue using `on_select`.
    pub fn on_select_args<F, O>(mut self, f: F) -> Self
    where
        F: Fn(&ActionContext, &[Value]) -> O + Send + Sync + 'static,
        O: Into<ActionOutcome>,
    {
        self.on_select_args = Some(Arc::new(move |ctx, args| f(ctx, args).into()));
        self
    }

    pub fn disabled_fn<F>(mut self, f: F) -> Self
    where
        F: Fn() -> bool + Send + Sync + 'static,
    {
        self.disabled_fn = Some(Arc::new(f));
        self
    }

    pub fn hidden_fn<F>(mut self, f: F) -> Self
    where
        F: Fn() -> bool + Send + Sync + 'static,
    {
        self.hidden_fn = Some(Arc::new(f));
        self
    }

    pub fn off_page_for(mut self, value: impl Into<Value>, desc: OffPageDescriptor) -> Self {
        self.off_page.push((value.into(), desc));
        self
    }
}

/// Composed headless selection controller binding custom option triggers to
/// `RovingFocus`, accessibility props, and `AgentRegistry`.
#[derive(Clone)]
pub struct SelectParts {
    handle: Option<AgentControlHandle>,
    roving: RovingFocus,
    orientation: RovingOrientation,
    get: StringOptGetter,
    on_select: StringSetter,
    on_before_set: Option<StringBeforeHook>,
}

impl SelectParts {
    pub fn handle(&self) -> Option<&AgentControlHandle> {
        self.handle.as_ref()
    }

    pub fn roving(&self) -> &RovingFocus {
        &self.roving
    }

    pub fn value(&self) -> Option<String> {
        (self.get)()
    }

    pub fn is_selected(&self, key: &str) -> bool {
        untracked(|| (self.get)()).as_deref() == Some(key)
    }

    /// Selects an option from UI interaction under `ChangeSource::User`.
    pub fn select(&self, key: &str) -> Result<(), String> {
        if let Some(ref hook) = self.on_before_set
            && !hook(key)
        {
            return Ok(());
        }
        let prev = untracked(|| (self.get)()).map_or(Value::Null, Value::String);
        with_agent_source(AgentChangeSource::Pointer, || (self.on_select)(key))?;
        let next = untracked(|| (self.get)()).map_or(Value::Null, Value::String);
        emit_user_diff(&self.handle, "value", prev, next);
        Ok(())
    }

    /// Attaches radiogroup ARIA role and orientation to the option container.
    pub fn bind_group<V: Accessible>(&self, view: V) -> V {
        view.role(AccessibilityRole::Radiogroup)
            .accessibility_orientation(axis_for_orientation(self.orientation))
    }

    /// Binds a custom option button view with `Option` role, label, reactive
    /// `selected` state, `on_press`, and `RovingFocus` registration.
    pub fn bind_option<V: Accessible + Interactive>(
        &self,
        view: V,
        key: impl Into<String>,
        label: impl Into<SharedString>,
    ) -> V {
        let key = key.into();
        let label = label.into();
        let node = element_ref();
        let get_state = Arc::clone(&self.get);
        let key_state = key.clone();
        let get_current = Arc::clone(&self.get);
        let key_current = key.clone();
        let this_press = self.clone();
        let key_press = key.clone();

        let member = self.roving.register(
            key,
            node,
            RovingItemOptions::new()
                .current(move || get_current().as_deref() == Some(&key_current)),
        );

        let bound = view
            .accessible(true)
            .role(AccessibilityRole::Option)
            .label(label)
            .accessibility_state(move || AccessibilityState {
                selected: get_state().as_deref() == Some(&key_state),
                ..Default::default()
            })
            .on_press(move || {
                let _ = this_press.select(&key_press);
            });

        member.bind(bound)
    }
}

/// Mounts a [`SelectParts`] controller on the ambient [`AgentRegistry`] and active `Owner`.
pub fn use_select_parts(config: SelectPartsConfig) -> SelectParts {
    let part_id = config.id.clone();
    let revealer_id = config.id.clone();
    let scope = scope_for(config.section.as_deref(), config.reveal_by.as_ref());
    let items_state = Arc::clone(&config.items);
    let items_act = Arc::clone(&config.items);
    let get_state = Arc::clone(&config.get);
    let get_val = Arc::clone(&config.get);
    let set_act = Arc::clone(&config.on_select);
    let set_args_act = config.on_select_args.clone();
    let set_ui = Arc::clone(&config.on_select);
    let before_act = config.on_before_set.clone();
    let before_ui = config.on_before_set.clone();
    let extra_state = config.extra_state_fn.clone();
    let closed = config.closed;

    let handle = with_agent_scope(scope, || {
        let mut desc = ComponentDescriptor::new("select")
            .id(config.id)
            .label(config.label)
            .closed(closed)
            .auto_observe(true)
            .controlled_keys(["value"])
            .items_fn(move || items_state())
            .state_fn(move || {
                let mut map = extra_state.as_ref().map_or_else(BTreeMap::new, |f| f());
                let val = get_state().map_or(Value::Null, Value::String);
                map.insert("value".to_string(), val);
                map
            });

        desc = if let Some(args_handler) = set_args_act {
            desc.action_with_context("setValue", move |ctx, args| {
                let Some(raw) = args.first().and_then(Value::as_str) else {
                    return ActionOutcome::Error("expected string option value".to_string());
                };
                let resolved = if closed {
                    let live = items_act();
                    match validate_closed_item(&live, raw) {
                        Ok(canonical) => canonical,
                        Err(err) => return err,
                    }
                } else {
                    raw.to_string()
                };
                if let Some(ref hook) = before_act
                    && !hook(&resolved)
                {
                    return ActionOutcome::Canceled;
                }
                let mut normalized = Vec::with_capacity(args.len());
                normalized.push(Value::String(resolved));
                normalized.extend(args.iter().skip(1).cloned());
                args_handler(ctx, &normalized)
            })
        } else {
            desc.action("setValue", move |args| {
                let Some(raw) = args.first().and_then(Value::as_str) else {
                    return ActionOutcome::Error("expected string option value".to_string());
                };
                let resolved = if closed {
                    let live = items_act();
                    match validate_closed_item(&live, raw) {
                        Ok(canonical) => canonical,
                        Err(err) => return err,
                    }
                } else {
                    raw.to_string()
                };
                if let Some(ref hook) = before_act
                    && !hook(&resolved)
                {
                    return ActionOutcome::Canceled;
                }
                outcome_from_result(set_act(&resolved))
            })
        };

        if let Some(prompt) = config.confirm {
            desc = desc.confirm(prompt);
        }
        if let Some(df) = config.disabled_fn {
            desc = desc.disabled_fn(move || df());
        }
        if let Some(hf) = config.hidden_fn {
            desc = desc.hidden_fn(move || hf());
        }

        let h = register_control(desc);
        for (value, stub) in config.off_page {
            with_agent_scope(
                AgentScope::new().reveal_by(revealer_id.clone(), value),
                || {
                    let _ = crate::agent::declare_agent_off_page(stub);
                },
            );
        }
        h
    });

    let roving = RovingFocus::new(config.roving_options);
    provide_roving_focus(roving.clone());

    let parts = SelectParts {
        handle,
        roving,
        orientation: config.roving_options.orientation,
        get: get_val,
        on_select: set_ui,
        on_before_set: before_ui,
    };
    register_part_handle(&part_id, parts.clone());
    parts
}

// ============================================================================
// 3. SwitchParts (`use_switch_parts`)
// ============================================================================

/// Configuration for [`use_switch_parts`].
#[derive(Clone)]
pub struct SwitchPartsConfig {
    pub id: String,
    pub label: String,
    section: Option<String>,
    reveal_by: Option<(String, Value)>,
    get: BoolGetter,
    on_set: BoolSetter,
    on_before_set: Option<BoolBeforeHook>,
    pub confirm: Option<String>,
    disabled_fn: Option<BoolPredicate>,
    hidden_fn: Option<BoolPredicate>,
}

impl SwitchPartsConfig {
    pub fn new<G, S>(id: impl Into<String>, label: impl Into<String>, get: G, on_set: S) -> Self
    where
        G: Fn() -> bool + Send + Sync + 'static,
        S: Fn(bool) -> Result<(), String> + Send + Sync + 'static,
    {
        Self {
            id: id.into(),
            label: label.into(),
            section: None,
            reveal_by: None,
            get: Arc::new(get),
            on_set: Arc::new(on_set),
            on_before_set: None,
            confirm: None,
            disabled_fn: None,
            hidden_fn: None,
        }
    }

    pub fn from_signal(
        id: impl Into<String>,
        label: impl Into<String>,
        signal: Signal<bool>,
    ) -> Self {
        Self::new(
            id,
            label,
            move || untracked(|| signal.try_get()).unwrap_or(false),
            move |next| {
                if signal.try_set(next) {
                    Ok(())
                } else {
                    Err("switch signal disposed".to_string())
                }
            },
        )
    }

    pub fn section(mut self, section: impl Into<String>) -> Self {
        self.section = Some(section.into());
        self
    }

    pub fn reveal_by(mut self, revealer: impl Into<String>, value: impl Into<Value>) -> Self {
        self.reveal_by = Some((revealer.into(), value.into()));
        self
    }

    pub fn confirm(mut self, prompt: impl Into<String>) -> Self {
        self.confirm = Some(prompt.into());
        self
    }

    pub fn on_before_set<F>(mut self, f: F) -> Self
    where
        F: Fn(bool) -> bool + Send + Sync + 'static,
    {
        self.on_before_set = Some(Arc::new(f));
        self
    }

    pub fn disabled_fn<F>(mut self, f: F) -> Self
    where
        F: Fn() -> bool + Send + Sync + 'static,
    {
        self.disabled_fn = Some(Arc::new(f));
        self
    }

    pub fn hidden_fn<F>(mut self, f: F) -> Self
    where
        F: Fn() -> bool + Send + Sync + 'static,
    {
        self.hidden_fn = Some(Arc::new(f));
        self
    }
}

/// Composed headless switch controller binding custom toggle views to
/// `Switch` ARIA semantics, reactive `Checked` state, and `AgentRegistry`.
#[derive(Clone)]
pub struct SwitchParts {
    handle: Option<AgentControlHandle>,
    label: String,
    get: BoolGetter,
    on_set: BoolSetter,
    on_before_set: Option<BoolBeforeHook>,
    disabled_fn: Option<BoolPredicate>,
}

impl SwitchParts {
    pub fn handle(&self) -> Option<&AgentControlHandle> {
        self.handle.as_ref()
    }

    pub fn checked(&self) -> bool {
        (self.get)()
    }

    pub fn set_checked(&self, next: bool) -> Result<(), String> {
        if let Some(ref hook) = self.on_before_set
            && !hook(next)
        {
            return Ok(());
        }
        let prev = untracked(|| (self.get)());
        with_agent_source(AgentChangeSource::Pointer, || (self.on_set)(next))?;
        let after = untracked(|| (self.get)());
        emit_user_diff(
            &self.handle,
            "checked",
            Value::Bool(prev),
            Value::Bool(after),
        );
        Ok(())
    }

    pub fn toggle(&self) -> Result<(), String> {
        let next = !untracked(|| (self.get)());
        self.set_checked(next)
    }

    /// Binds a custom toggle view with `Switch` role, label, reactive `checked`/`disabled`
    /// accessibility state, and `on_press` toggle.
    pub fn bind<V: Accessible + Interactive>(&self, view: V) -> V {
        let get_state = Arc::clone(&self.get);
        let disabled_fn = self.disabled_fn.clone();
        let this_press = self.clone();

        view.accessible(true)
            .role(AccessibilityRole::Switch)
            .label(SharedString::from(self.label.clone()))
            .accessibility_state(move || AccessibilityState {
                disabled: disabled_fn.as_ref().is_some_and(|f| f()),
                checked: Some(if get_state() {
                    Checked::True
                } else {
                    Checked::False
                }),
                ..Default::default()
            })
            .on_press(move || {
                let _ = this_press.toggle();
            })
    }
}

/// Mounts a [`SwitchParts`] controller on the ambient [`AgentRegistry`] and active `Owner`.
pub fn use_switch_parts(config: SwitchPartsConfig) -> SwitchParts {
    let part_id = config.id.clone();
    let scope = scope_for(config.section.as_deref(), config.reveal_by.as_ref());
    let get_state = Arc::clone(&config.get);
    let get_toggle = Arc::clone(&config.get);
    let get_ui = Arc::clone(&config.get);
    let set_val = Arc::clone(&config.on_set);
    let set_toggle = Arc::clone(&config.on_set);
    let set_ui = Arc::clone(&config.on_set);
    let before_set = config.on_before_set.clone();
    let before_toggle = config.on_before_set.clone();
    let before_ui = config.on_before_set.clone();
    let disabled_ui = config.disabled_fn.clone();
    let label = config.label.clone();

    let handle = with_agent_scope(scope, || {
        let mut desc = ComponentDescriptor::new("switch")
            .id(config.id)
            .label(config.label)
            .auto_observe(true)
            .controlled_keys(["checked"])
            .state_fn(move || BTreeMap::from([("checked".to_string(), Value::Bool(get_state()))]))
            .action("setChecked", move |args| {
                let Some(next) = args.first().and_then(Value::as_bool) else {
                    return ActionOutcome::Error("expected boolean checked state".to_string());
                };
                if let Some(ref hook) = before_set
                    && !hook(next)
                {
                    return ActionOutcome::Canceled;
                }
                outcome_from_result(set_val(next))
            })
            .action("toggle", move |_| {
                let next = !get_toggle();
                if let Some(ref hook) = before_toggle
                    && !hook(next)
                {
                    return ActionOutcome::Canceled;
                }
                outcome_from_result(set_toggle(next))
            });

        if let Some(prompt) = config.confirm {
            desc = desc.confirm(prompt);
        }
        if let Some(df) = config.disabled_fn {
            desc = desc.disabled_fn(move || df());
        }
        if let Some(hf) = config.hidden_fn {
            desc = desc.hidden_fn(move || hf());
        }
        register_control(desc)
    });

    let parts = SwitchParts {
        handle,
        label,
        get: get_ui,
        on_set: set_ui,
        on_before_set: before_ui,
        disabled_fn: disabled_ui,
    };
    register_part_handle(&part_id, parts.clone());
    parts
}

// ============================================================================
// 4. DialogParts (`use_dialog_parts`)
// ============================================================================

/// Configuration for [`use_dialog_parts`].
#[derive(Clone)]
pub struct DialogPartsConfig {
    pub id: String,
    pub label: String,
    pub component: String,
    pub section: Option<String>,
    reveal_by: Option<(String, Value)>,
    pub open: Signal<bool>,
    on_set_open: Arc<dyn Fn(bool) + Send + Sync>,
    pub off_page: Vec<OffPageDescriptor>,
    pub trap_focus: bool,
    pub restore_focus: bool,
    pub close_on_escape: bool,
    pub close_on_backdrop: bool,
}

impl DialogPartsConfig {
    pub fn new<F>(
        id: impl Into<String>,
        label: impl Into<String>,
        open: Signal<bool>,
        on_set_open: F,
    ) -> Self
    where
        F: Fn(bool) + Send + Sync + 'static,
    {
        Self {
            id: id.into(),
            label: label.into(),
            component: "dialog".to_string(),
            section: None,
            reveal_by: None,
            open,
            on_set_open: Arc::new(on_set_open),
            off_page: Vec::new(),
            trap_focus: true,
            restore_focus: true,
            close_on_escape: true,
            close_on_backdrop: true,
        }
    }

    pub fn from_signal(
        id: impl Into<String>,
        label: impl Into<String>,
        open: Signal<bool>,
    ) -> Self {
        Self::new(id, label, open, move |next| {
            open.try_set(next);
        })
    }

    pub fn component(mut self, component: impl Into<String>) -> Self {
        self.component = component.into();
        self
    }

    pub fn section(mut self, section: impl Into<String>) -> Self {
        self.section = Some(section.into());
        self
    }

    pub fn reveal_by(mut self, revealer: impl Into<String>, value: impl Into<Value>) -> Self {
        self.reveal_by = Some((revealer.into(), value.into()));
        self
    }

    pub fn off_page(mut self, stubs: Vec<OffPageDescriptor>) -> Self {
        self.off_page = stubs;
        self
    }

    pub fn off_page_stub(mut self, stub: OffPageDescriptor) -> Self {
        self.off_page.push(stub);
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

/// Composed headless dialog/drawer controller uniting `use_agent_disclosure_layer`,
/// `AgentLayerStack`, `FocusScopeHandle`, trigger/backdrop/content/close bindings,
/// and cold-start `offPage` declarations.
#[derive(Clone)]
pub struct DialogParts {
    id: String,
    handle: Option<AgentControlHandle>,
    open: Signal<bool>,
    on_set_open: Arc<dyn Fn(bool) + Send + Sync>,
    trigger_ref: Arc<Mutex<Option<ElementRef>>>,
    container_ref: Arc<Mutex<Option<ElementRef>>>,
    trap_focus: bool,
    restore_focus: bool,
    close_on_backdrop: bool,
}

fn lazy_element_ref(slot: &Arc<Mutex<Option<ElementRef>>>) -> ElementRef {
    let mut guard = slot.lock().unwrap_or_else(|e| e.into_inner());
    *guard.get_or_insert_with(element_ref)
}

impl DialogParts {
    pub fn handle(&self) -> Option<&AgentControlHandle> {
        self.handle.as_ref()
    }

    pub fn is_open(&self) -> bool {
        untracked(|| self.open.try_get()).unwrap_or(false)
    }

    pub fn set_open(&self, next: bool) {
        let prev = self.is_open();
        with_agent_source(AgentChangeSource::Pointer, || (self.on_set_open)(next));
        let after = self.is_open();
        emit_user_diff(&self.handle, "open", Value::Bool(prev), Value::Bool(after));
    }

    pub fn open(&self) {
        self.set_open(true);
    }

    pub fn close(&self) {
        self.set_open(false);
    }

    pub fn toggle(&self) {
        self.set_open(!self.is_open());
    }

    /// Returns the attached `ElementRef` for the dialog trigger (for focus restore).
    pub fn trigger_ref(&self) -> ElementRef {
        lazy_element_ref(&self.trigger_ref)
    }

    /// Returns the attached `ElementRef` for the dialog content container.
    pub fn container_ref(&self) -> ElementRef {
        lazy_element_ref(&self.container_ref)
    }

    /// Binds the trigger element that opens/toggles the dialog (`has_popup: true`, `expanded`).
    pub fn bind_trigger<V: Accessible + Interactive>(
        &self,
        view: V,
        label: impl Into<SharedString>,
    ) -> V {
        let open_sig = self.open;
        let trigger_ref = self.trigger_ref();
        let this = self.clone();
        view.accessible(true)
            .role(AccessibilityRole::Button)
            .label(label.into())
            .element_ref(&trigger_ref)
            .accessibility_state(move || AccessibilityState {
                expanded: Some(open_sig.try_get().unwrap_or(false)),
                has_popup: true,
                ..Default::default()
            })
            .on_press(move || this.toggle())
    }

    /// Binds a backdrop scrim view to dismiss the dialog when clicked (if `close_on_backdrop`).
    pub fn bind_backdrop<V: Interactive>(&self, view: V) -> V {
        let allow = self.close_on_backdrop;
        let this = self.clone();
        view.on_press(move || {
            if allow {
                this.close();
            }
        })
    }

    /// Binds the dialog content surface, attaching `Region` role, `container_ref`,
    /// and a [`FocusScopeHandle`] provided into context for child focusable controls.
    pub fn bind_content<V: Accessible>(&self, view: V) -> (V, FocusScopeHandle) {
        let container_ref = self.container_ref();
        let restore_target = self.restore_focus.then(|| self.trigger_ref());
        let scope = use_focus_scope(
            self.open,
            container_ref,
            restore_target,
            FocusScopeOptions::new()
                .layer_id(self.id.clone())
                .trap(self.trap_focus)
                .restore_on_close(self.restore_focus),
        );
        provide_focus_scope(scope.clone());
        (
            view.accessible(true)
                .role(AccessibilityRole::Region)
                .element_ref(&container_ref),
            scope,
        )
    }

    /// Binds a dialog close button (`Button` role + label + `on_press` close).
    pub fn bind_close<V: Accessible + Interactive>(
        &self,
        view: V,
        label: impl Into<SharedString>,
    ) -> V {
        let this = self.clone();
        view.accessible(true)
            .role(AccessibilityRole::Button)
            .label(label.into())
            .on_press(move || this.close())
    }
}

/// Mounts a [`DialogParts`] controller (calling `use_agent_disclosure_layer`)
/// on the ambient [`AgentRegistry`], active `AgentLayerStack`, and active `Owner`.
pub fn use_dialog_parts(config: DialogPartsConfig) -> DialogParts {
    let mut layer_opts = AgentDisclosureLayerOptions::new()
        .component(config.component)
        .trap_focus(config.trap_focus)
        .restore_focus(config.restore_focus)
        .close_on_escape(config.close_on_escape)
        .close_on_backdrop(config.close_on_backdrop);
    if let Some(ref section) = config.section {
        layer_opts = layer_opts.section(section.clone());
    }

    let on_set = Arc::clone(&config.on_set_open);
    let id = config.id.clone();
    let label = config.label;
    let open = config.open;
    let off_page = config.off_page;

    let handle = if let Some((revealer, val)) = config.reveal_by {
        let scope = scope_for(config.section.as_deref(), Some(&(revealer, val)));
        with_agent_scope(scope, move || {
            use_agent_disclosure_layer(
                id,
                label,
                open,
                move |next| on_set(next),
                off_page,
                layer_opts,
            )
        })
    } else {
        use_agent_disclosure_layer(
            id,
            label,
            open,
            move |next| on_set(next),
            off_page,
            layer_opts,
        )
    };

    let parts = DialogParts {
        id: config.id.clone(),
        handle,
        open: config.open,
        on_set_open: config.on_set_open,
        trigger_ref: Arc::new(Mutex::new(None)),
        container_ref: Arc::new(Mutex::new(None)),
        trap_focus: config.trap_focus,
        restore_focus: config.restore_focus,
        close_on_backdrop: config.close_on_backdrop,
    };
    register_part_handle(&config.id, parts.clone());
    parts
}

// ============================================================================
// 5. ListParts (`use_list_parts`)
// ============================================================================

/// Configuration for [`use_list_parts`].
#[derive(Clone)]
pub struct ListPartsConfig {
    pub id: String,
    pub label: String,
    section: Option<String>,
    reveal_by: Option<(String, Value)>,
    pub closed: bool,
    items: ItemsProvider,
    selected_fn: Option<StringOptGetter>,
    on_select: StringSetter,
    on_open: Option<StringSetter>,
    text_fn: Option<TextProvider>,
    extra_state_fn: Option<ExtraStateProvider>,
    disabled_fn: Option<BoolPredicate>,
    hidden_fn: Option<BoolPredicate>,
    pub roving_options: RovingFocusOptions,
}

impl ListPartsConfig {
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
            section: None,
            reveal_by: None,
            closed: true,
            items: Arc::new(items_fn),
            selected_fn: None,
            on_select: Arc::new(on_select),
            on_open: None,
            text_fn: None,
            extra_state_fn: None,
            disabled_fn: None,
            hidden_fn: None,
            roving_options: RovingFocusOptions::new()
                .orientation(RovingOrientation::Vertical)
                .looping(false)
                .activation(RovingActivation::Manual),
        }
    }

    pub fn section(mut self, section: impl Into<String>) -> Self {
        self.section = Some(section.into());
        self
    }

    pub fn reveal_by(mut self, revealer: impl Into<String>, value: impl Into<Value>) -> Self {
        self.reveal_by = Some((revealer.into(), value.into()));
        self
    }

    pub fn closed(mut self, closed: bool) -> Self {
        self.closed = closed;
        self
    }

    pub fn orientation(mut self, orientation: RovingOrientation) -> Self {
        self.roving_options = self.roving_options.orientation(orientation);
        self
    }

    pub fn roving_options(mut self, opts: RovingFocusOptions) -> Self {
        self.roving_options = opts;
        self
    }

    pub fn selected_fn<F>(mut self, f: F) -> Self
    where
        F: Fn() -> Option<String> + Send + Sync + 'static,
    {
        self.selected_fn = Some(Arc::new(f));
        self
    }

    pub fn on_open<F>(mut self, f: F) -> Self
    where
        F: Fn(&str) -> Result<(), String> + Send + Sync + 'static,
    {
        self.on_open = Some(Arc::new(f));
        self
    }

    pub fn text_fn<F>(mut self, f: F) -> Self
    where
        F: Fn() -> Vec<String> + Send + Sync + 'static,
    {
        self.text_fn = Some(Arc::new(f));
        self
    }

    pub fn extra_state_fn<F>(mut self, f: F) -> Self
    where
        F: Fn() -> BTreeMap<String, Value> + Send + Sync + 'static,
    {
        self.extra_state_fn = Some(Arc::new(f));
        self
    }

    pub fn disabled_fn<F>(mut self, f: F) -> Self
    where
        F: Fn() -> bool + Send + Sync + 'static,
    {
        self.disabled_fn = Some(Arc::new(f));
        self
    }

    pub fn hidden_fn<F>(mut self, f: F) -> Self
    where
        F: Fn() -> bool + Send + Sync + 'static,
    {
        self.hidden_fn = Some(Arc::new(f));
        self
    }
}

/// Composed headless list controller binding custom list item views to
/// `RovingFocus`, accessibility props, and `AgentRegistry`.
#[derive(Clone)]
pub struct ListParts {
    handle: Option<AgentControlHandle>,
    roving: RovingFocus,
    orientation: RovingOrientation,
    selected_fn: Option<StringOptGetter>,
    on_select: StringSetter,
    on_open: Option<StringSetter>,
}

impl ListParts {
    pub fn handle(&self) -> Option<&AgentControlHandle> {
        self.handle.as_ref()
    }

    pub fn roving(&self) -> &RovingFocus {
        &self.roving
    }

    pub fn selected(&self) -> Option<String> {
        self.selected_fn.as_ref().and_then(|f| f())
    }

    pub fn select(&self, key: &str) -> Result<(), String> {
        let prev = self
            .selected_fn
            .as_ref()
            .and_then(|f| untracked(|| f()))
            .map_or(Value::Null, Value::String);
        with_agent_source(AgentChangeSource::Pointer, || (self.on_select)(key))?;
        let next = self
            .selected_fn
            .as_ref()
            .and_then(|f| untracked(|| f()))
            .map_or(Value::Null, Value::String);
        emit_user_diff(&self.handle, "value", prev, next);
        Ok(())
    }

    pub fn open(&self, key: &str) -> Result<(), String> {
        if let Some(ref open_cb) = self.on_open {
            with_agent_source(AgentChangeSource::Pointer, || open_cb(key))
        } else {
            self.select(key)
        }
    }

    pub fn bind_list<V: Accessible>(&self, view: V) -> V {
        view.role(AccessibilityRole::List)
            .accessibility_orientation(axis_for_orientation(self.orientation))
    }

    /// Binds a list row item view with `Option` role, label, reactive `selected`
    /// state, `on_press` (`open` if configured, otherwise `select`), and `RovingFocus`.
    pub fn bind_item<V: Accessible + Interactive>(
        &self,
        view: V,
        key: impl Into<String>,
        label: impl Into<SharedString>,
    ) -> V {
        let key = key.into();
        let label = label.into();
        let node = element_ref();
        let sel_state = self.selected_fn.clone();
        let key_state = key.clone();
        let sel_current = self.selected_fn.clone();
        let key_current = key.clone();
        let this_press = self.clone();
        let key_press = key.clone();

        let member = self.roving.register(
            key,
            node,
            RovingItemOptions::new().current(move || {
                sel_current.as_ref().and_then(|f| f()).as_deref() == Some(&key_current)
            }),
        );

        let bound = view
            .accessible(true)
            .role(AccessibilityRole::Option)
            .label(label)
            .accessibility_state(move || AccessibilityState {
                selected: sel_state.as_ref().and_then(|f| f()).as_deref() == Some(&key_state),
                ..Default::default()
            })
            .on_press(move || {
                let _ = this_press.open(&key_press);
            });

        member.bind(bound)
    }
}

/// Mounts a [`ListParts`] controller on the ambient [`AgentRegistry`] and active `Owner`.
pub fn use_list_parts(config: ListPartsConfig) -> ListParts {
    let part_id = config.id.clone();
    let scope = scope_for(config.section.as_deref(), config.reveal_by.as_ref());
    let items_state = Arc::clone(&config.items);
    let items_act = Arc::clone(&config.items);
    let items_open = Arc::clone(&config.items);
    let sel_state = config.selected_fn.clone();
    let sel_ui = config.selected_fn.clone();
    let extra_state = config.extra_state_fn.clone();
    let select_act = Arc::clone(&config.on_select);
    let select_ui = Arc::clone(&config.on_select);
    let on_open_act = config.on_open.clone();
    let on_open_ui = config.on_open.clone();
    let closed = config.closed;

    let handle = with_agent_scope(scope, || {
        let mut desc = ComponentDescriptor::new("list")
            .id(config.id)
            .label(config.label)
            .closed(closed)
            .auto_observe(true)
            .items_fn(move || items_state())
            .state_fn(move || {
                let mut map = extra_state.as_ref().map_or_else(BTreeMap::new, |f| f());
                if let Some(ref sf) = sel_state {
                    let val = sf().map_or(Value::Null, Value::String);
                    map.insert("value".to_string(), val);
                }
                map
            })
            .action("select", move |args| {
                let Some(raw) = args.first().and_then(Value::as_str) else {
                    return ActionOutcome::Error("expected item value string".to_string());
                };
                let resolved = if closed {
                    let live = items_act();
                    match validate_closed_item(&live, raw) {
                        Ok(canonical) => canonical,
                        Err(err) => return err,
                    }
                } else {
                    raw.to_string()
                };
                outcome_from_result(select_act(&resolved))
            });

        if config.selected_fn.is_some() {
            desc = desc.controlled_keys(["value"]);
        }
        if let Some(tf) = config.text_fn {
            desc = desc.text_fn(move || tf());
        }
        if let Some(open_cb) = on_open_act {
            desc = desc.action("open", move |args| {
                let Some(raw) = args.first().and_then(Value::as_str) else {
                    return ActionOutcome::Error("expected item value string".to_string());
                };
                let resolved = if closed {
                    let live = items_open();
                    match validate_closed_item(&live, raw) {
                        Ok(canonical) => canonical,
                        Err(err) => return err,
                    }
                } else {
                    raw.to_string()
                };
                outcome_from_result(open_cb(&resolved))
            });
        }
        if let Some(df) = config.disabled_fn {
            desc = desc.disabled_fn(move || df());
        }
        if let Some(hf) = config.hidden_fn {
            desc = desc.hidden_fn(move || hf());
        }

        register_control(desc)
    });

    let roving = RovingFocus::new(config.roving_options);
    provide_roving_focus(roving.clone());

    let parts = ListParts {
        handle,
        roving,
        orientation: config.roving_options.orientation,
        selected_fn: sel_ui,
        on_select: select_ui,
        on_open: on_open_ui,
    };
    register_part_handle(&part_id, parts.clone());
    parts
}

// ============================================================================
// 6. InputParts (`use_input_parts`)
// ============================================================================

/// Configuration for [`use_input_parts`].
#[derive(Clone)]
pub struct InputPartsConfig {
    pub id: String,
    pub label: String,
    pub component: String,
    pub state_key: String,
    pub secret: bool,
    pub include_set_value: bool,
    section: Option<String>,
    reveal_by: Option<(String, Value)>,
    get: StringGetter,
    on_change: StringSetter,
    on_clear: Option<Arc<dyn Fn() -> Result<(), String> + Send + Sync>>,
    on_before_set: Option<StringBeforeHook>,
    extra_state_fn: Option<ExtraStateProvider>,
    disabled_fn: Option<BoolPredicate>,
    hidden_fn: Option<BoolPredicate>,
    actions: Vec<(String, ActionRunner)>,
}

impl InputPartsConfig {
    /// Creates an input parts config (`component: "input"`, key `"value"`, `setValue` + `clear`).
    pub fn new<G, S>(id: impl Into<String>, label: impl Into<String>, get: G, on_change: S) -> Self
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
            include_set_value: true,
            section: None,
            reveal_by: None,
            get: Arc::new(get),
            on_change: Arc::new(on_change),
            on_clear: None,
            on_before_set: None,
            extra_state_fn: None,
            disabled_fn: None,
            hidden_fn: None,
            actions: Vec::new(),
        }
    }

    /// Creates a search input parts config (`component: "search-field"`, key `"query"`,
    /// `setQuery` + `setValue` + `clear`).
    pub fn search<G, S>(
        id: impl Into<String>,
        label: impl Into<String>,
        get: G,
        on_change: S,
    ) -> Self
    where
        G: Fn() -> String + Send + Sync + 'static,
        S: Fn(&str) -> Result<(), String> + Send + Sync + 'static,
    {
        Self::new(id, label, get, on_change)
            .component("search-field")
            .state_key("query")
    }

    /// Creates an input parts config backed directly by a reactive `Signal<String>`.
    pub fn from_signal(
        id: impl Into<String>,
        label: impl Into<String>,
        signal: Signal<String>,
    ) -> Self {
        Self::new(
            id,
            label,
            move || untracked(|| signal.try_get()).unwrap_or_default(),
            move |next| {
                if signal.try_set(next.to_string()) {
                    Ok(())
                } else {
                    Err("input signal disposed".to_string())
                }
            },
        )
    }

    pub fn component(mut self, component: impl Into<String>) -> Self {
        self.component = component.into();
        self
    }

    pub fn state_key(mut self, key: impl Into<String>) -> Self {
        self.state_key = key.into();
        self
    }

    pub fn include_set_value(mut self, include: bool) -> Self {
        self.include_set_value = include;
        self
    }

    pub fn secret(mut self, secret: bool) -> Self {
        self.secret = secret;
        self
    }

    pub fn section(mut self, section: impl Into<String>) -> Self {
        self.section = Some(section.into());
        self
    }

    pub fn reveal_by(mut self, revealer: impl Into<String>, value: impl Into<Value>) -> Self {
        self.reveal_by = Some((revealer.into(), value.into()));
        self
    }

    pub fn on_clear<F>(mut self, f: F) -> Self
    where
        F: Fn() -> Result<(), String> + Send + Sync + 'static,
    {
        self.on_clear = Some(Arc::new(f));
        self
    }

    pub fn on_before_set<F>(mut self, f: F) -> Self
    where
        F: Fn(&str) -> bool + Send + Sync + 'static,
    {
        self.on_before_set = Some(Arc::new(f));
        self
    }

    pub fn extra_state_fn<F>(mut self, f: F) -> Self
    where
        F: Fn() -> BTreeMap<String, Value> + Send + Sync + 'static,
    {
        self.extra_state_fn = Some(Arc::new(f));
        self
    }

    pub fn disabled_fn<F>(mut self, f: F) -> Self
    where
        F: Fn() -> bool + Send + Sync + 'static,
    {
        self.disabled_fn = Some(Arc::new(f));
        self
    }

    pub fn hidden_fn<F>(mut self, f: F) -> Self
    where
        F: Fn() -> bool + Send + Sync + 'static,
    {
        self.hidden_fn = Some(Arc::new(f));
        self
    }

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

/// Composed headless input / search-field controller connecting rendered text
/// inputs to accessibility props, focus management, and `AgentRegistry`.
#[derive(Clone)]
pub struct InputParts {
    id: String,
    handle: Option<AgentControlHandle>,
    state_key: String,
    secret: bool,
    label: String,
    get: StringGetter,
    on_change: StringSetter,
    on_clear: Option<Arc<dyn Fn() -> Result<(), String> + Send + Sync>>,
    on_before_set: Option<StringBeforeHook>,
    disabled_fn: Option<BoolPredicate>,
    input_ref: Arc<Mutex<Option<ElementRef>>>,
}

impl InputParts {
    pub fn id(&self) -> &str {
        &self.id
    }

    pub fn handle(&self) -> Option<&AgentControlHandle> {
        self.handle.as_ref()
    }

    pub fn value(&self) -> String {
        (self.get)()
    }

    /// Updates the input value from UI interaction under `ChangeSource::Pointer`.
    pub fn set_value(&self, next: &str) -> Result<(), String> {
        if let Some(ref hook) = self.on_before_set
            && !hook(next)
        {
            return Ok(());
        }
        let prev = untracked(|| (self.get)());
        with_agent_source(AgentChangeSource::Pointer, || (self.on_change)(next))?;
        let after = untracked(|| (self.get)());
        let (prev_val, next_val) = if self.secret {
            (
                Value::String(if prev.is_empty() {
                    String::new()
                } else {
                    REDACTED.to_string()
                }),
                Value::String(if after.is_empty() {
                    String::new()
                } else {
                    REDACTED.to_string()
                }),
            )
        } else {
            (Value::String(prev), Value::String(after))
        };
        emit_user_diff(&self.handle, &self.state_key, prev_val, next_val);
        Ok(())
    }

    /// Clears the input value from UI interaction under `ChangeSource::Pointer`.
    pub fn clear(&self) -> Result<(), String> {
        if let Some(ref clear_fn) = self.on_clear {
            let prev = untracked(|| (self.get)());
            with_agent_source(AgentChangeSource::Pointer, || clear_fn())?;
            let after = untracked(|| (self.get)());
            let (prev_val, next_val) = if self.secret {
                (
                    Value::String(if prev.is_empty() {
                        String::new()
                    } else {
                        REDACTED.to_string()
                    }),
                    Value::String(if after.is_empty() {
                        String::new()
                    } else {
                        REDACTED.to_string()
                    }),
                )
            } else {
                (Value::String(prev), Value::String(after))
            };
            emit_user_diff(&self.handle, &self.state_key, prev_val, next_val);
            Ok(())
        } else {
            self.set_value("")
        }
    }

    /// Returns the attached [`ElementRef`] for focusing the rendered input.
    pub fn input_ref(&self) -> ElementRef {
        lazy_element_ref(&self.input_ref)
    }

    /// Focuses the bound input element if mounted.
    pub fn focus(&self) {
        self.input_ref().focus();
    }

    /// Attaches accessibility role, label, disabled state, and `element_ref` to an input view.
    pub fn bind_input<V: Accessible>(&self, view: V) -> V {
        let disabled_fn = self.disabled_fn.clone();
        let role = if self.state_key == "query" {
            AccessibilityRole::Search
        } else {
            AccessibilityRole::Textbox
        };
        let input_ref = self.input_ref();
        view.accessible(true)
            .role(role)
            .label(SharedString::from(self.label.clone()))
            .element_ref(&input_ref)
            .accessibility_state(move || AccessibilityState {
                disabled: disabled_fn.as_ref().is_some_and(|f| f()),
                ..Default::default()
            })
    }

    /// Attaches a clear trigger button (`Button` role + `on_press` -> `clear()`).
    pub fn bind_clear_button<V: Accessible + Interactive>(
        &self,
        view: V,
        label: impl Into<SharedString>,
    ) -> V {
        let this = self.clone();
        view.accessible(true)
            .role(AccessibilityRole::Button)
            .label(label.into())
            .on_press(move || {
                let _ = this.clear();
            })
    }
}

/// Mounts an [`InputParts`] controller on the ambient [`AgentRegistry`] and active `Owner`.
pub fn use_input_parts(config: InputPartsConfig) -> InputParts {
    let part_id = config.id.clone();
    let scope = scope_for(config.section.as_deref(), config.reveal_by.as_ref());
    let key = config.state_key.clone();
    let is_query = key == "query";
    let key_state = key.clone();
    let get_state = Arc::clone(&config.get);
    let get_ui = Arc::clone(&config.get);
    let set_primary = Arc::clone(&config.on_change);
    let set_secondary = Arc::clone(&config.on_change);
    let set_ui = Arc::clone(&config.on_change);
    let clear_cb = config.on_clear.clone();
    let clear_set = Arc::clone(&config.on_change);
    let clear_ui = config.on_clear.clone();
    let before_primary = config.on_before_set.clone();
    let before_secondary = config.on_before_set.clone();
    let before_ui = config.on_before_set.clone();
    let extra_state = config.extra_state_fn.clone();
    let disabled_ui = config.disabled_fn.clone();
    let label = config.label.clone();
    let secret = config.secret;

    let handle = with_agent_scope(scope, || {
        let mut desc = ComponentDescriptor::new(config.component)
            .id(config.id)
            .label(config.label)
            .secret(secret)
            .auto_observe(true)
            .controlled_keys([key.as_str()])
            .state_fn(move || {
                let mut map = extra_state.as_ref().map_or_else(BTreeMap::new, |f| f());
                let raw = get_state();
                let val = if secret && !raw.is_empty() {
                    Value::String(REDACTED.to_string())
                } else {
                    Value::String(raw)
                };
                map.insert(key_state.clone(), val);
                map
            });

        let apply_text = move |args: &[Value],
                               before: &Option<StringBeforeHook>,
                               setter: &StringSetter|
              -> ActionOutcome {
            let Some(next) = args.first().and_then(Value::as_str) else {
                return ActionOutcome::Error("expected string value".to_string());
            };
            if let Some(hook) = before
                && !hook(next)
            {
                return ActionOutcome::Canceled;
            }
            outcome_from_result(setter(next))
        };

        if is_query {
            desc = desc
                .action("setQuery", move |args| {
                    apply_text(args, &before_primary, &set_primary)
                })
                .action("clear", move |_| {
                    if let Some(ref clear_fn) = clear_cb {
                        outcome_from_result(clear_fn())
                    } else {
                        outcome_from_result(clear_set(""))
                    }
                });
            if config.include_set_value {
                desc = desc.action("setValue", move |args| {
                    apply_text(args, &before_secondary, &set_secondary)
                });
            }
        } else {
            desc = desc
                .action("setValue", move |args| {
                    apply_text(args, &before_primary, &set_primary)
                })
                .action("clear", move |_| {
                    if let Some(ref clear_fn) = clear_cb {
                        outcome_from_result(clear_fn())
                    } else {
                        outcome_from_result(clear_set(""))
                    }
                });
        }

        if let Some(df) = config.disabled_fn {
            desc = desc.disabled_fn(move || df());
        }
        if let Some(hf) = config.hidden_fn {
            desc = desc.hidden_fn(move || hf());
        }
        for (name, runner) in config.actions {
            desc = desc.action(name, move |args| runner(args));
        }

        register_control(desc)
    });

    let parts = InputParts {
        id: part_id.clone(),
        handle,
        state_key: key,
        secret,
        label,
        get: get_ui,
        on_change: set_ui,
        on_clear: clear_ui,
        on_before_set: before_ui,
        disabled_fn: disabled_ui,
        input_ref: Arc::new(Mutex::new(None)),
    };
    register_part_handle(&part_id, parts.clone());
    parts
}

// ============================================================================
// 7. ButtonParts (`use_button_parts`)
// ============================================================================

/// Configuration for [`use_button_parts`].
#[derive(Clone)]
pub struct ButtonPartsConfig {
    pub id: String,
    pub label: String,
    pub component: String,
    pub confirm: Option<String>,
    pub auto_observe: bool,
    section: Option<String>,
    reveal_by: Option<(String, Value)>,
    on_press: Option<Arc<dyn Fn() -> Result<(), String> + Send + Sync>>,
    on_press_args: Option<ContextActionRunner>,
    extra_state_fn: Option<ExtraStateProvider>,
    disabled_fn: Option<BoolPredicate>,
    hidden_fn: Option<BoolPredicate>,
}

impl ButtonPartsConfig {
    /// Creates a button parts config from an infallible/fallible press closure.
    pub fn new<F>(id: impl Into<String>, label: impl Into<String>, on_press: F) -> Self
    where
        F: Fn() -> Result<(), String> + Send + Sync + 'static,
    {
        Self {
            id: id.into(),
            label: label.into(),
            component: "button".to_string(),
            confirm: None,
            auto_observe: true,
            section: None,
            reveal_by: None,
            on_press: Some(Arc::new(on_press)),
            on_press_args: None,
            extra_state_fn: None,
            disabled_fn: None,
            hidden_fn: None,
        }
    }

    /// Creates a button parts config whose Agent `"press"` action accepts optional
    /// arguments and full [`ActionContext`] (e.g. confirm-gated governance actions).
    pub fn with_args<F, O>(id: impl Into<String>, label: impl Into<String>, on_press: F) -> Self
    where
        F: Fn(&ActionContext, &[Value]) -> O + Send + Sync + 'static,
        O: Into<ActionOutcome>,
    {
        Self {
            id: id.into(),
            label: label.into(),
            component: "button".to_string(),
            confirm: None,
            auto_observe: true,
            section: None,
            reveal_by: None,
            on_press: None,
            on_press_args: Some(Arc::new(move |ctx, args| on_press(ctx, args).into())),
            extra_state_fn: None,
            disabled_fn: None,
            hidden_fn: None,
        }
    }

    pub fn component(mut self, component: impl Into<String>) -> Self {
        self.component = component.into();
        self
    }

    pub fn confirm(mut self, prompt: impl Into<String>) -> Self {
        self.confirm = Some(prompt.into());
        self
    }

    pub fn auto_observe(mut self, auto_observe: bool) -> Self {
        self.auto_observe = auto_observe;
        self
    }

    pub fn section(mut self, section: impl Into<String>) -> Self {
        self.section = Some(section.into());
        self
    }

    pub fn reveal_by(mut self, revealer: impl Into<String>, value: impl Into<Value>) -> Self {
        self.reveal_by = Some((revealer.into(), value.into()));
        self
    }

    pub fn on_ui_press<F>(mut self, f: F) -> Self
    where
        F: Fn() -> Result<(), String> + Send + Sync + 'static,
    {
        self.on_press = Some(Arc::new(f));
        self
    }

    pub fn extra_state_fn<F>(mut self, f: F) -> Self
    where
        F: Fn() -> BTreeMap<String, Value> + Send + Sync + 'static,
    {
        self.extra_state_fn = Some(Arc::new(f));
        self
    }

    pub fn disabled_fn<F>(mut self, f: F) -> Self
    where
        F: Fn() -> bool + Send + Sync + 'static,
    {
        self.disabled_fn = Some(Arc::new(f));
        self
    }

    pub fn hidden_fn<F>(mut self, f: F) -> Self
    where
        F: Fn() -> bool + Send + Sync + 'static,
    {
        self.hidden_fn = Some(Arc::new(f));
        self
    }
}

/// Composed headless button controller uniting `AccessibilityRole::Button`,
/// `on_press`, confirmation guardrails, and `AgentRegistry` execution.
#[derive(Clone)]
pub struct ButtonParts {
    id: String,
    handle: Option<AgentControlHandle>,
    label: String,
    on_press: Option<Arc<dyn Fn() -> Result<(), String> + Send + Sync>>,
    disabled_fn: Option<BoolPredicate>,
}

impl ButtonParts {
    pub fn id(&self) -> &str {
        &self.id
    }

    pub fn handle(&self) -> Option<&AgentControlHandle> {
        self.handle.as_ref()
    }

    /// Invokes the button from UI interaction under `ChangeSource::Pointer`.
    pub fn press(&self) -> Result<(), String> {
        with_agent_source(AgentChangeSource::Pointer, || {
            if let Some(ref cb) = self.on_press {
                cb()?;
            }
            if let Some(ref h) = self.handle {
                h.emit_commit();
            }
            Ok(())
        })
    }

    /// Attaches `Button` role, label, disabled state, and `on_press` onto `view`.
    pub fn bind_trigger<V: Accessible + Interactive>(&self, view: V) -> V {
        let disabled_fn = self.disabled_fn.clone();
        let this = self.clone();
        view.accessible(true)
            .role(AccessibilityRole::Button)
            .label(SharedString::from(self.label.clone()))
            .accessibility_state(move || AccessibilityState {
                disabled: disabled_fn.as_ref().is_some_and(|f| f()),
                ..Default::default()
            })
            .on_press(move || {
                let _ = this.press();
            })
    }
}

/// Mounts a [`ButtonParts`] controller on the ambient [`AgentRegistry`] and active `Owner`.
pub fn use_button_parts(config: ButtonPartsConfig) -> ButtonParts {
    let part_id = config.id.clone();
    let scope = scope_for(config.section.as_deref(), config.reveal_by.as_ref());
    let extra_state = config.extra_state_fn.clone();
    let on_press_agent = config.on_press.clone();
    let on_press_args = config.on_press_args.clone();
    let on_press_ui = config.on_press;
    let disabled_ui = config.disabled_fn.clone();
    let label = config.label.clone();

    let handle = with_agent_scope(scope, || {
        let mut desc = ComponentDescriptor::new(config.component)
            .id(config.id)
            .label(config.label)
            .auto_observe(config.auto_observe);

        if let Some(es) = extra_state {
            desc = desc.state_fn(move || es());
        }
        desc = if let Some(args_cb) = on_press_args {
            desc.action_with_context("press", move |ctx, args| args_cb(ctx, args))
        } else if let Some(press_cb) = on_press_agent {
            desc.action_with_context("press", move |ctx, _| {
                let outcome = outcome_from_result(press_cb());
                if matches!(outcome, ActionOutcome::Ok) {
                    ctx.emit_commit();
                }
                outcome
            })
        } else {
            desc.action_with_context("press", |ctx, _| {
                ctx.emit_commit();
                ActionOutcome::Ok
            })
        };

        if let Some(prompt) = config.confirm {
            desc = desc.confirm(prompt);
        }
        if let Some(df) = config.disabled_fn {
            desc = desc.disabled_fn(move || df());
        }
        if let Some(hf) = config.hidden_fn {
            desc = desc.hidden_fn(move || hf());
        }
        register_control(desc)
    });

    let parts = ButtonParts {
        id: part_id.clone(),
        handle,
        label,
        on_press: on_press_ui,
        disabled_fn: disabled_ui,
    };
    register_part_handle(&part_id, parts.clone());
    parts
}

// ============================================================================
// 8. DisclosureParts (`use_disclosure_parts`)
// ============================================================================

/// Configuration for [`use_disclosure_parts`].
#[derive(Clone)]
pub struct DisclosurePartsConfig {
    pub id: String,
    pub label: String,
    pub component: String,
    pub reveals: bool,
    pub controlled: bool,
    section: Option<String>,
    reveal_by: Option<(String, Value)>,
    get: BoolGetter,
    on_set_open: BoolSetter,
    on_before_set: Option<BoolBeforeHook>,
    extra_state_fn: Option<ExtraStateProvider>,
    disabled_fn: Option<BoolPredicate>,
    hidden_fn: Option<BoolPredicate>,
    off_page: Vec<OffPageDescriptor>,
}

impl DisclosurePartsConfig {
    /// Creates a disclosure parts config from open getter/setter closures.
    pub fn new<G, S>(
        id: impl Into<String>,
        label: impl Into<String>,
        get: G,
        on_open_change: S,
    ) -> Self
    where
        G: Fn() -> bool + Send + Sync + 'static,
        S: Fn(bool) -> Result<(), String> + Send + Sync + 'static,
    {
        Self {
            id: id.into(),
            label: label.into(),
            component: "disclosure".to_string(),
            reveals: false,
            controlled: true,
            section: None,
            reveal_by: None,
            get: Arc::new(get),
            on_set_open: Arc::new(on_open_change),
            on_before_set: None,
            extra_state_fn: None,
            disabled_fn: None,
            hidden_fn: None,
            off_page: Vec::new(),
        }
    }

    /// Creates a disclosure parts config bound directly to a `Signal<bool>`.
    pub fn from_signal(
        id: impl Into<String>,
        label: impl Into<String>,
        signal: Signal<bool>,
    ) -> Self {
        Self::new(
            id,
            label,
            move || untracked(|| signal.try_get()).unwrap_or(false),
            move |open| {
                if signal.try_set(open) {
                    Ok(())
                } else {
                    Err("disclosure signal disposed".to_string())
                }
            },
        )
    }

    pub fn component(mut self, component: impl Into<String>) -> Self {
        self.component = component.into();
        self
    }

    pub fn reveals(mut self, reveals: bool) -> Self {
        self.reveals = reveals;
        self
    }

    pub fn controlled(mut self, controlled: bool) -> Self {
        self.controlled = controlled;
        self
    }

    pub fn section(mut self, section: impl Into<String>) -> Self {
        self.section = Some(section.into());
        self
    }

    pub fn reveal_by(mut self, revealer: impl Into<String>, value: impl Into<Value>) -> Self {
        self.reveal_by = Some((revealer.into(), value.into()));
        self
    }

    pub fn on_before_set<F>(mut self, f: F) -> Self
    where
        F: Fn(bool) -> bool + Send + Sync + 'static,
    {
        self.on_before_set = Some(Arc::new(f));
        self
    }

    pub fn extra_state_fn<F>(mut self, f: F) -> Self
    where
        F: Fn() -> BTreeMap<String, Value> + Send + Sync + 'static,
    {
        self.extra_state_fn = Some(Arc::new(f));
        self
    }

    pub fn disabled_fn<F>(mut self, f: F) -> Self
    where
        F: Fn() -> bool + Send + Sync + 'static,
    {
        self.disabled_fn = Some(Arc::new(f));
        self
    }

    pub fn hidden_fn<F>(mut self, f: F) -> Self
    where
        F: Fn() -> bool + Send + Sync + 'static,
    {
        self.hidden_fn = Some(Arc::new(f));
        self
    }

    pub fn off_page(mut self, off_page: Vec<OffPageDescriptor>) -> Self {
        self.off_page = off_page;
        self
    }
}

/// Composed headless collapsible/disclosure controller unifying trigger ARIA
/// (`expanded`), content region linking, `offPage` child declarations, and Agent `setOpen`.
#[derive(Clone)]
pub struct DisclosureParts {
    id: String,
    handle: Option<AgentControlHandle>,
    get: BoolGetter,
    on_set_open: BoolSetter,
    on_before_set: Option<BoolBeforeHook>,
    disabled_fn: Option<BoolPredicate>,
    trigger_ref: Arc<Mutex<Option<ElementRef>>>,
    content_ref: Arc<Mutex<Option<ElementRef>>>,
}

impl DisclosureParts {
    pub fn id(&self) -> &str {
        &self.id
    }

    pub fn handle(&self) -> Option<&AgentControlHandle> {
        self.handle.as_ref()
    }

    pub fn is_open(&self) -> bool {
        (self.get)()
    }

    /// Sets open state from UI interaction under `ChangeSource::Pointer`.
    pub fn set_open(&self, next: bool) -> Result<(), String> {
        if let Some(ref hook) = self.on_before_set
            && !hook(next)
        {
            return Ok(());
        }
        let prev = untracked(|| (self.get)());
        with_agent_source(AgentChangeSource::Pointer, || (self.on_set_open)(next))?;
        let after = untracked(|| (self.get)());
        emit_user_diff(&self.handle, "open", Value::Bool(prev), Value::Bool(after));
        Ok(())
    }

    pub fn open(&self) -> Result<(), String> {
        self.set_open(true)
    }

    pub fn close(&self) -> Result<(), String> {
        self.set_open(false)
    }

    pub fn toggle(&self) -> Result<(), String> {
        self.set_open(!self.is_open())
    }

    pub fn trigger_ref(&self) -> ElementRef {
        lazy_element_ref(&self.trigger_ref)
    }

    pub fn content_ref(&self) -> ElementRef {
        lazy_element_ref(&self.content_ref)
    }

    /// Binds a toggle trigger button with `expanded` ARIA state and `accessibility_controls`.
    pub fn bind_trigger<V: Accessible + Interactive>(
        &self,
        view: V,
        label: impl Into<SharedString>,
    ) -> V {
        let get_state = Arc::clone(&self.get);
        let disabled_fn = self.disabled_fn.clone();
        let trigger_ref = self.trigger_ref();
        let content_ref = self.content_ref();
        let this = self.clone();
        view.accessible(true)
            .role(AccessibilityRole::Button)
            .label(label.into())
            .element_ref(&trigger_ref)
            .accessibility_controls(Some(content_ref))
            .accessibility_state(move || AccessibilityState {
                disabled: disabled_fn.as_ref().is_some_and(|f| f()),
                expanded: Some(get_state()),
                ..Default::default()
            })
            .on_press(move || {
                let _ = this.toggle();
            })
    }

    /// Binds the collapsible content region and attaches `content_ref`.
    pub fn bind_content<V: Accessible>(&self, view: V) -> V {
        let content_ref = self.content_ref();
        view.accessible(true)
            .role(AccessibilityRole::Region)
            .element_ref(&content_ref)
    }
}

/// Mounts a [`DisclosureParts`] controller on the ambient [`AgentRegistry`] and active `Owner`.
pub fn use_disclosure_parts(config: DisclosurePartsConfig) -> DisclosureParts {
    let part_id = config.id.clone();
    let revealer_id = config.id.clone();
    let scope = scope_for(config.section.as_deref(), config.reveal_by.as_ref());
    let get_state = Arc::clone(&config.get);
    let get_ui = Arc::clone(&config.get);
    let set_act = Arc::clone(&config.on_set_open);
    let set_ui = Arc::clone(&config.on_set_open);
    let before_act = config.on_before_set.clone();
    let before_ui = config.on_before_set.clone();
    let extra_state = config.extra_state_fn.clone();
    let disabled_ui = config.disabled_fn.clone();
    let reveals = config.reveals || !config.off_page.is_empty();

    let handle = with_agent_scope(scope, || {
        let mut desc = ComponentDescriptor::new(config.component)
            .id(config.id)
            .label(config.label)
            .reveals(reveals)
            .auto_observe(true)
            .state_fn(move || {
                let mut map = extra_state.as_ref().map_or_else(BTreeMap::new, |f| f());
                map.insert("open".to_string(), Value::Bool(get_state()));
                map
            })
            .action("setOpen", move |args| {
                let Some(open) = args.first().and_then(Value::as_bool) else {
                    return ActionOutcome::Error("expected boolean open state".to_string());
                };
                if let Some(ref hook) = before_act
                    && !hook(open)
                {
                    return ActionOutcome::Canceled;
                }
                outcome_from_result(set_act(open))
            });

        if config.controlled {
            desc = desc.controlled_keys(["open"]);
        }
        if let Some(df) = config.disabled_fn {
            desc = desc.disabled_fn(move || df());
        }
        if let Some(hf) = config.hidden_fn {
            desc = desc.hidden_fn(move || hf());
        }

        let h = register_control(desc);
        for mut stub in config.off_page {
            if stub.scope.reveal.is_none() {
                stub = stub.reveal_by(revealer_id.clone(), true);
            }
            let _ = crate::agent::declare_agent_off_page(stub);
        }
        h
    });

    let parts = DisclosureParts {
        id: part_id.clone(),
        handle,
        get: get_ui,
        on_set_open: set_ui,
        on_before_set: before_ui,
        disabled_fn: disabled_ui,
        trigger_ref: Arc::new(Mutex::new(None)),
        content_ref: Arc::new(Mutex::new(None)),
    };
    register_part_handle(&part_id, parts.clone());
    parts
}

// ============================================================================
// 9. ComboboxParts (`use_combobox_parts`)
// ============================================================================

/// Configuration for [`use_combobox_parts`].
#[derive(Clone)]
pub struct ComboboxPartsConfig {
    pub id: String,
    pub label: String,
    pub closed: bool,
    pub reveals: bool,
    pub confirm: Option<String>,
    section: Option<String>,
    reveal_by: Option<(String, Value)>,
    items: ItemsProvider,
    get: StringOptGetter,
    on_select: StringSetter,
    open_fn: Option<BoolGetter>,
    on_open_change: Option<BoolSetter>,
    query_fn: Option<StringGetter>,
    on_query_change: Option<StringSetter>,
    extra_state_fn: Option<ExtraStateProvider>,
    disabled_fn: Option<BoolPredicate>,
    hidden_fn: Option<BoolPredicate>,
    off_page: Vec<(Value, OffPageDescriptor)>,
    pub roving_options: RovingFocusOptions,
}

impl ComboboxPartsConfig {
    /// Creates a combobox parts config (default `closed: false`).
    pub fn new<G, S>(
        id: impl Into<String>,
        label: impl Into<String>,
        items: Vec<AgentItem>,
        get: G,
        on_select: S,
    ) -> Self
    where
        G: Fn() -> Option<String> + Send + Sync + 'static,
        S: Fn(&str) -> Result<(), String> + Send + Sync + 'static,
    {
        let items = Arc::new(items);
        Self {
            id: id.into(),
            label: label.into(),
            closed: false,
            reveals: false,
            confirm: None,
            section: None,
            reveal_by: None,
            items: Arc::new(move || (*items).clone()),
            get: Arc::new(get),
            on_select: Arc::new(on_select),
            open_fn: None,
            on_open_change: None,
            query_fn: None,
            on_query_change: None,
            extra_state_fn: None,
            disabled_fn: None,
            hidden_fn: None,
            off_page: Vec::new(),
            roving_options: RovingFocusOptions::new()
                .orientation(RovingOrientation::Vertical)
                .looping(true)
                .activation(RovingActivation::Manual),
        }
    }

    pub fn section(mut self, section: impl Into<String>) -> Self {
        self.section = Some(section.into());
        self
    }

    pub fn reveal_by(mut self, revealer: impl Into<String>, value: impl Into<Value>) -> Self {
        self.reveal_by = Some((revealer.into(), value.into()));
        self
    }

    pub fn closed(mut self, closed: bool) -> Self {
        self.closed = closed;
        self
    }

    pub fn reveals(mut self, reveals: bool) -> Self {
        self.reveals = reveals;
        self
    }

    pub fn confirm(mut self, prompt: impl Into<String>) -> Self {
        self.confirm = Some(prompt.into());
        self
    }

    pub fn items_fn<F>(mut self, f: F) -> Self
    where
        F: Fn() -> Vec<AgentItem> + Send + Sync + 'static,
    {
        self.items = Arc::new(f);
        self
    }

    pub fn open_fn<F>(mut self, f: F) -> Self
    where
        F: Fn() -> bool + Send + Sync + 'static,
    {
        self.open_fn = Some(Arc::new(f));
        self
    }

    pub fn on_open_change<F>(mut self, f: F) -> Self
    where
        F: Fn(bool) -> Result<(), String> + Send + Sync + 'static,
    {
        self.on_open_change = Some(Arc::new(f));
        self
    }

    pub fn query_fn<F>(mut self, f: F) -> Self
    where
        F: Fn() -> String + Send + Sync + 'static,
    {
        self.query_fn = Some(Arc::new(f));
        self
    }

    pub fn on_query_change<F>(mut self, f: F) -> Self
    where
        F: Fn(&str) -> Result<(), String> + Send + Sync + 'static,
    {
        self.on_query_change = Some(Arc::new(f));
        self
    }

    pub fn extra_state_fn<F>(mut self, f: F) -> Self
    where
        F: Fn() -> BTreeMap<String, Value> + Send + Sync + 'static,
    {
        self.extra_state_fn = Some(Arc::new(f));
        self
    }

    pub fn disabled_fn<F>(mut self, f: F) -> Self
    where
        F: Fn() -> bool + Send + Sync + 'static,
    {
        self.disabled_fn = Some(Arc::new(f));
        self
    }

    pub fn hidden_fn<F>(mut self, f: F) -> Self
    where
        F: Fn() -> bool + Send + Sync + 'static,
    {
        self.hidden_fn = Some(Arc::new(f));
        self
    }

    pub fn off_page_for(mut self, value: impl Into<Value>, desc: OffPageDescriptor) -> Self {
        self.off_page.push((value.into(), desc));
        self
    }

    pub fn orientation(mut self, orientation: RovingOrientation) -> Self {
        self.roving_options = self.roving_options.orientation(orientation);
        self
    }
}

/// Composed headless combobox controller binding trigger, listbox, and options to
/// `RovingFocus`, accessibility props, optional `open`/`query` states, and `AgentRegistry`.
#[derive(Clone)]
pub struct ComboboxParts {
    id: String,
    handle: Option<AgentControlHandle>,
    roving: RovingFocus,
    orientation: RovingOrientation,
    label: String,
    get: StringOptGetter,
    on_select: StringSetter,
    open_fn: Option<BoolGetter>,
    on_open_change: Option<BoolSetter>,
    trigger_ref: Arc<Mutex<Option<ElementRef>>>,
    list_ref: Arc<Mutex<Option<ElementRef>>>,
}

impl ComboboxParts {
    pub fn id(&self) -> &str {
        &self.id
    }

    pub fn handle(&self) -> Option<&AgentControlHandle> {
        self.handle.as_ref()
    }

    pub fn roving(&self) -> &RovingFocus {
        &self.roving
    }

    pub fn value(&self) -> Option<String> {
        (self.get)()
    }

    pub fn is_open(&self) -> bool {
        self.open_fn.as_ref().is_some_and(|f| f())
    }

    /// Selects a combobox item from UI interaction under `ChangeSource::Pointer`.
    pub fn select(&self, key: &str) -> Result<(), String> {
        let prev = untracked(|| (self.get)()).map_or(Value::Null, Value::String);
        with_agent_source(AgentChangeSource::Pointer, || (self.on_select)(key))?;
        let next = untracked(|| (self.get)()).map_or(Value::Null, Value::String);
        emit_user_diff(&self.handle, "value", prev, next);
        Ok(())
    }

    /// Opens or closes the combobox popup from UI interaction under `ChangeSource::Pointer`.
    pub fn set_open(&self, open: bool) -> Result<(), String> {
        let Some(ref on_open) = self.on_open_change else {
            return Ok(());
        };
        let prev = self.open_fn.as_ref().is_some_and(|f| f());
        with_agent_source(AgentChangeSource::Pointer, || on_open(open))?;
        let next = self.open_fn.as_ref().is_some_and(|f| f());
        emit_user_diff(&self.handle, "open", Value::Bool(prev), Value::Bool(next));
        Ok(())
    }

    pub fn toggle_open(&self) -> Result<(), String> {
        self.set_open(!self.is_open())
    }

    pub fn trigger_ref(&self) -> ElementRef {
        lazy_element_ref(&self.trigger_ref)
    }

    pub fn list_ref(&self) -> ElementRef {
        lazy_element_ref(&self.list_ref)
    }

    /// Binds the combobox trigger (`Combobox` role, `has_popup`, `expanded`, `controls`).
    pub fn bind_trigger<V: Accessible + Interactive>(&self, view: V) -> V {
        let open_fn = self.open_fn.clone();
        let trigger_ref = self.trigger_ref();
        let list_ref = self.list_ref();
        let this = self.clone();
        view.accessible(true)
            .role(AccessibilityRole::Combobox)
            .label(SharedString::from(self.label.clone()))
            .element_ref(&trigger_ref)
            .accessibility_controls(Some(list_ref))
            .accessibility_state(move || AccessibilityState {
                has_popup: true,
                expanded: open_fn.as_ref().map(|f| f()),
                ..Default::default()
            })
            .on_press(move || {
                let _ = this.toggle_open();
            })
    }

    /// Binds the listbox container (`Listbox` role, orientation, `list_ref`).
    pub fn bind_list<V: Accessible>(&self, view: V) -> V {
        let list_ref = self.list_ref();
        view.accessible(true)
            .role(AccessibilityRole::Listbox)
            .element_ref(&list_ref)
            .accessibility_orientation(axis_for_orientation(self.orientation))
    }

    /// Binds an option item inside the combobox listbox.
    pub fn bind_option<V: Accessible + Interactive>(
        &self,
        view: V,
        key: impl Into<String>,
        label: impl Into<SharedString>,
    ) -> V {
        let key = key.into();
        let label = label.into();
        let node = element_ref();
        let get_state = Arc::clone(&self.get);
        let key_state = key.clone();
        let get_current = Arc::clone(&self.get);
        let key_current = key.clone();
        let this_press = self.clone();
        let key_press = key.clone();

        let member = self.roving.register(
            key,
            node,
            RovingItemOptions::new()
                .current(move || get_current().as_deref() == Some(&key_current)),
        );

        let bound = view
            .accessible(true)
            .role(AccessibilityRole::Option)
            .label(label)
            .accessibility_state(move || AccessibilityState {
                selected: get_state().as_deref() == Some(&key_state),
                ..Default::default()
            })
            .on_press(move || {
                let _ = this_press.select(&key_press);
            });

        member.bind(bound)
    }
}

/// Mounts a [`ComboboxParts`] controller on the ambient [`AgentRegistry`] and active `Owner`.
pub fn use_combobox_parts(config: ComboboxPartsConfig) -> ComboboxParts {
    let part_id = config.id.clone();
    let revealer_id = config.id.clone();
    let scope = scope_for(config.section.as_deref(), config.reveal_by.as_ref());
    let items_state = Arc::clone(&config.items);
    let items_act = Arc::clone(&config.items);
    let get_state = Arc::clone(&config.get);
    let get_ui = Arc::clone(&config.get);
    let select_act = Arc::clone(&config.on_select);
    let select_ui = Arc::clone(&config.on_select);
    let open_state = config.open_fn.clone();
    let open_ui = config.open_fn.clone();
    let open_cb_act = config.on_open_change.clone();
    let open_cb_ui = config.on_open_change.clone();
    let query_state = config.query_fn.clone();
    let query_act = config.on_query_change.clone();
    let extra_state = config.extra_state_fn.clone();
    let closed = config.closed;
    let label = config.label.clone();

    let handle = with_agent_scope(scope, || {
        let mut controlled = vec!["value"];
        if open_state.is_some() {
            controlled.push("open");
        }
        if query_state.is_some() {
            controlled.push("query");
        }

        let mut desc = ComponentDescriptor::new("combobox")
            .id(config.id)
            .label(config.label)
            .closed(closed)
            .reveals(config.reveals)
            .auto_observe(true)
            .controlled_keys(controlled)
            .items_fn(move || items_state())
            .state_fn(move || {
                let mut map = extra_state.as_ref().map_or_else(BTreeMap::new, |f| f());
                let val = get_state().map_or_else(|| Value::String(String::new()), Value::String);
                map.insert("value".to_string(), val);
                if let Some(ref of) = open_state {
                    map.insert("open".to_string(), Value::Bool(of()));
                }
                if let Some(ref qf) = query_state {
                    map.insert("query".to_string(), Value::String(qf()));
                }
                map
            })
            .action("setValue", move |args| {
                let Some(raw) = args.first().and_then(Value::as_str) else {
                    return ActionOutcome::Error("expected string combobox value".to_string());
                };
                let resolved = if closed {
                    let live = items_act();
                    match validate_closed_item(&live, raw) {
                        Ok(canonical) => canonical,
                        Err(err) => return err,
                    }
                } else {
                    raw.to_string()
                };
                outcome_from_result(select_act(&resolved))
            });

        if let Some(open_cb) = open_cb_act {
            desc = desc.action("setOpen", move |args| {
                let Some(open) = args.first().and_then(Value::as_bool) else {
                    return ActionOutcome::Error("expected boolean open state".to_string());
                };
                outcome_from_result(open_cb(open))
            });
        }
        if let Some(q_cb) = query_act {
            let q_clear = Arc::clone(&q_cb);
            desc = desc
                .action("setQuery", move |args| {
                    let Some(q) = args.first().and_then(Value::as_str) else {
                        return ActionOutcome::Error("expected string query".to_string());
                    };
                    outcome_from_result(q_cb(q))
                })
                .action("clear", move |_| outcome_from_result(q_clear("")));
        }

        if let Some(prompt) = config.confirm {
            desc = desc.confirm(prompt);
        }
        if let Some(df) = config.disabled_fn {
            desc = desc.disabled_fn(move || df());
        }
        if let Some(hf) = config.hidden_fn {
            desc = desc.hidden_fn(move || hf());
        }

        let h = register_control(desc);
        for (value, stub) in config.off_page {
            with_agent_scope(
                AgentScope::new().reveal_by(revealer_id.clone(), value),
                || {
                    let _ = crate::agent::declare_agent_off_page(stub);
                },
            );
        }
        h
    });

    let roving = RovingFocus::new(config.roving_options);
    provide_roving_focus(roving.clone());

    let parts = ComboboxParts {
        id: part_id.clone(),
        handle,
        roving,
        orientation: config.roving_options.orientation,
        label,
        get: get_ui,
        on_select: select_ui,
        open_fn: open_ui,
        on_open_change: open_cb_ui,
        trigger_ref: Arc::new(Mutex::new(None)),
        list_ref: Arc::new(Mutex::new(None)),
    };
    register_part_handle(&part_id, parts.clone());
    parts
}
