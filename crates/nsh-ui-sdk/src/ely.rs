//! Optional [`ely_nsh_base`] Orthographic Industrial component wrappers with
//! built-in Semantic Agent Bridge (`nsh-agent/0.3`) registration
//! (`feature = "ely"`).
//!
//! All helpers return [`ElyControl<E>`], which supports:
//! - [`.id(...)`](ElyControl::id) for explicit, stable semantic Agent Bridge IDs
//!   (e.g. `"cadio.confirm:cancel"`)
//! - [`.map(...)`](ElyControl::map) for customizing the underlying `ely_nsh_base`
//!   element (`.variant(...)`, `.size(...)`, `.units(...)`, etc.)
//! - [`.disabled(...)`](ElyControl::disabled) on disableable controls,
//!   synchronizing disabled state across both the native `ely_nsh_base` element
//!   and [`AgentRegistry`](crate::AgentRegistry).

use std::collections::BTreeMap;
use std::sync::{Arc, RwLock};

use ely_nsh_base::{
    ButtonElement, DialogElement, InspectorElement, InspectorEvent, NumberFieldElement,
    NumberRange, SelectElement, SelectItem, SliderElement, SwitchElement, TabsElement,
    TextFieldElement, button, dialog, inspector, number_field, select, slider, switch, tabs,
    text_field,
};
use nsh_core::prelude::*;
use nsh_ui_agent::{ActionOutcome, AgentChoice, AgentItem, ComponentDescriptor};
use serde_json::Value;

use crate::{AgentControlHandle, IntoBoolGetter, agent::register_control_raw, clamp_and_snap};

type SharedDisabled = Arc<RwLock<Arc<dyn Fn() -> bool + Send + Sync>>>;
type OnRegister = Box<dyn FnOnce(AgentControlHandle)>;

fn new_shared_disabled() -> SharedDisabled {
    Arc::new(RwLock::new(Arc::new(|| false)))
}

fn eval_disabled(slot: &SharedDisabled) -> bool {
    let getter = slot
        .read()
        .map(|guard| Arc::clone(&*guard))
        .unwrap_or_else(|poisoned| Arc::clone(&*poisoned.into_inner()));
    getter()
}

/// Sealed helper trait for `ely_nsh_base` elements that accept a reactive
/// `disabled` prop.
pub trait ElyDisableable: IntoElement + Sized {
    /// Applies a reactive disabled getter to the underlying element.
    fn apply_disabled(self, disabled: impl Fn() -> bool + Send + Sync + 'static) -> Self;
}

impl ElyDisableable for ButtonElement {
    fn apply_disabled(self, disabled: impl Fn() -> bool + Send + Sync + 'static) -> Self {
        self.disabled(disabled)
    }
}

impl ElyDisableable for SwitchElement {
    fn apply_disabled(self, disabled: impl Fn() -> bool + Send + Sync + 'static) -> Self {
        self.disabled(disabled)
    }
}

impl ElyDisableable for TextFieldElement {
    fn apply_disabled(self, disabled: impl Fn() -> bool + Send + Sync + 'static) -> Self {
        self.disabled(disabled)
    }
}

impl ElyDisableable for NumberFieldElement {
    fn apply_disabled(self, disabled: impl Fn() -> bool + Send + Sync + 'static) -> Self {
        self.disabled(disabled)
    }
}

impl ElyDisableable for SliderElement {
    fn apply_disabled(self, disabled: impl Fn() -> bool + Send + Sync + 'static) -> Self {
        self.disabled(disabled)
    }
}

impl ElyDisableable for SelectElement {
    fn apply_disabled(self, disabled: impl Fn() -> bool + Send + Sync + 'static) -> Self {
        self.disabled(disabled)
    }
}

/// Wraps an `ely_nsh_base` element with deferred semantic [`AgentRegistry`](crate::AgentRegistry)
/// registration so callers can chain [`.id(...)`](Self::id),
/// [`.disabled(...)`](Self::disabled) (on disableable elements), and
/// [`.map(...)`](Self::map) before mounting.
pub struct ElyControl<E: IntoElement> {
    element: E,
    descriptor: ComponentDescriptor,
    on_register: Option<OnRegister>,
    disabled: Option<SharedDisabled>,
}

impl<E: IntoElement> ElyControl<E> {
    fn new(
        element: E,
        mut descriptor: ComponentDescriptor,
        on_register: Option<OnRegister>,
    ) -> Self {
        let captured = crate::current_agent_scope();
        descriptor.scope = captured.merge(&descriptor.scope);
        Self {
            element,
            descriptor,
            on_register,
            disabled: None,
        }
    }

    /// Assigns an explicit, stable semantic ID in [`AgentRegistry`](crate::AgentRegistry)
    /// (for example `"cadio.confirm:cancel"`).
    pub fn id(mut self, id: impl Into<String>) -> Self {
        self.descriptor = self.descriptor.id(id);
        self
    }

    /// Customizes the underlying `ely_nsh_base` element (for example
    /// `.variant(...)`, `.size(...)`, `.units(...)`, `.placeholder(...)`).
    pub fn map(mut self, f: impl FnOnce(E) -> E) -> Self {
        self.element = f(self.element);
        self
    }
}

impl<E: ElyDisableable> ElyControl<E> {
    fn disableable(
        element: E,
        mut descriptor: ComponentDescriptor,
        on_register: Option<OnRegister>,
        disabled: SharedDisabled,
    ) -> Self {
        let captured = crate::current_agent_scope();
        descriptor.scope = captured.merge(&descriptor.scope);
        let disabled_for_ui = Arc::clone(&disabled);
        Self {
            element: element.apply_disabled(move || eval_disabled(&disabled_for_ui)),
            descriptor,
            on_register,
            disabled: Some(disabled),
        }
    }

    /// Synchronizes disabled state across both the rendered `ely_nsh_base`
    /// element and the semantic Agent Bridge control.
    pub fn disabled(self, disabled: impl IntoBoolGetter) -> Self {
        let (_sig, getter) = disabled.into_bool_getter();
        if let Some(slot) = &self.disabled
            && let Ok(mut guard) = slot.write()
        {
            *guard = getter;
        }
        self
    }
}

impl<E: IntoElement> IntoElement for ElyControl<E> {
    fn into_element(self) -> AnyElement {
        if let Some(handle) = register_control_raw(self.descriptor)
            && let Some(on_register) = self.on_register
        {
            on_register(handle);
        }
        self.element.into_element()
    }
}

/// Renders an [`ely_nsh_base::Button`] paired with semantic `"button"`
/// registration (`press`), optional [`.id(...)`](ElyControl::id), and
/// synchronized [`.disabled(...)`](ElyControl::disabled) state.
pub fn ely_button<F>(label: impl Into<SharedString>, on_press: F) -> ElyControl<ButtonElement>
where
    F: Fn() + Send + Sync + 'static,
{
    let label = label.into();
    let disabled = new_shared_disabled();
    let disabled_for_agent = Arc::clone(&disabled);
    let on_press_agent = Arc::new(on_press);
    let on_press_ui = Arc::clone(&on_press_agent);
    let descriptor = ComponentDescriptor::new("button")
        .label(label.to_string())
        .disabled_fn(move || eval_disabled(&disabled_for_agent))
        .action("press", move |_| {
            on_press_agent();
            ActionOutcome::Ok
        });
    ElyControl::disableable(
        button().label(label).on_press(move || on_press_ui()),
        descriptor,
        None,
        disabled,
    )
}

/// Renders an [`ely_nsh_base::Switch`] paired with semantic `"switch"`
/// registration (`toggle`, `setChecked`), optional [`.id(...)`](ElyControl::id),
/// and synchronized [`.disabled(...)`](ElyControl::disabled) state.
pub fn ely_switch(
    label: impl Into<SharedString>,
    checked: Signal<bool>,
) -> ElyControl<SwitchElement> {
    let label = label.into();
    let disabled = new_shared_disabled();
    let disabled_for_agent = Arc::clone(&disabled);
    let descriptor = ComponentDescriptor::new("switch")
        .label(label.to_string())
        .controlled_keys(["checked"])
        .disabled_fn(move || eval_disabled(&disabled_for_agent))
        .state_fn(move || {
            let mut map = BTreeMap::new();
            if let Some(v) = untracked(|| checked.try_get()) {
                map.insert("checked".to_string(), Value::Bool(v));
            }
            map
        })
        .action("toggle", move |_| {
            let next = !untracked(|| checked.try_get()).unwrap_or(false);
            checked.set(next);
            ActionOutcome::Ok
        })
        .action("setChecked", move |args| {
            let Some(next) = args.first().and_then(Value::as_bool) else {
                return ActionOutcome::Error("expected boolean".to_string());
            };
            checked.set(next);
            ActionOutcome::Ok
        });

    let on_register: OnRegister = Box::new(move |handle| {
        let prev = stored(untracked(|| checked.try_get()));
        effect(move || {
            let next = checked.try_get();
            if let Some(old) = prev.replace(next)
                && let Some(curr) = next
                && old != curr
            {
                handle.emit_change_auto(
                    "checked",
                    Value::Bool(curr),
                    Value::Bool(old),
                    "signal-change",
                    nsh_ui_agent::ChangeSource::Pointer,
                );
            }
        });
    });

    ElyControl::disableable(
        switch()
            .label(label)
            .checked(move || checked.get())
            .on_change(move |next: &bool| {
                checked.set(*next);
            }),
        descriptor,
        Some(on_register),
        disabled,
    )
}

/// Renders an [`ely_nsh_base::TextField`] paired with semantic `"input"`
/// registration (`setValue`, `clear`), optional [`.id(...)`](ElyControl::id),
/// and synchronized [`.disabled(...)`](ElyControl::disabled) state.
pub fn ely_text_field(
    label: impl Into<SharedString>,
    value: Signal<String>,
) -> ElyControl<TextFieldElement> {
    let label = label.into();
    let disabled = new_shared_disabled();
    let disabled_for_agent = Arc::clone(&disabled);
    let descriptor = ComponentDescriptor::new("input")
        .label(label.to_string())
        .controlled_keys(["value"])
        .disabled_fn(move || eval_disabled(&disabled_for_agent))
        .state_fn(move || {
            let mut map = BTreeMap::new();
            if let Some(v) = untracked(|| value.try_get()) {
                map.insert("value".to_string(), Value::String(v));
            }
            map
        })
        .action("setValue", move |args| {
            let Some(next) = args.first().and_then(Value::as_str) else {
                return ActionOutcome::Error("expected string".to_string());
            };
            value.set(next.to_string());
            ActionOutcome::Ok
        })
        .action("clear", move |_| {
            value.set(String::new());
            ActionOutcome::Ok
        });

    let on_register: OnRegister = Box::new(move |handle| {
        let prev = stored(untracked(|| value.try_get()));
        effect(move || {
            let next = value.try_get();
            if let Some(old) = prev.replace(next.clone())
                && let Some(curr) = next
                && old != curr
            {
                handle.emit_change_auto(
                    "value",
                    Value::String(curr),
                    Value::String(old),
                    "signal-change",
                    nsh_ui_agent::ChangeSource::Pointer,
                );
            }
        });
    });

    ElyControl::disableable(
        text_field()
            .label(label)
            .value(move || SharedString::from(value.get()))
            .on_change(move |next: &String| {
                value.set(next.clone());
            }),
        descriptor,
        Some(on_register),
        disabled,
    )
}

fn build_numeric_registration(
    kind: &'static str,
    label: String,
    value: Signal<f64>,
    range: NumberRange,
    disabled: SharedDisabled,
) -> (ComponentDescriptor, OnRegister) {
    let step = if range.step > 0.0 { range.step } else { 1.0 };
    let min = range.min;
    let max = range.max;
    let descriptor = ComponentDescriptor::new(kind)
        .label(label)
        .controlled_keys(["value"])
        .disabled_fn(move || eval_disabled(&disabled))
        .state_fn(move || {
            let mut map = BTreeMap::new();
            if let Some(v) = untracked(|| value.try_get()) {
                map.insert("value".to_string(), Value::from(v));
            }
            map.insert("min".to_string(), Value::from(min));
            map.insert("max".to_string(), Value::from(max));
            map.insert("step".to_string(), Value::from(step));
            map
        })
        .action("setValue", move |args| {
            let Some(raw) = args.first().and_then(Value::as_f64) else {
                return ActionOutcome::Error("expected numeric value".to_string());
            };
            if !raw.is_finite() {
                return ActionOutcome::Error("expected finite numeric value".to_string());
            }
            let next = clamp_and_snap(
                raw,
                min,
                max,
                if range.step > 0.0 { range.step } else { 0.0 },
            );
            value.set(next);
            ActionOutcome::Ok
        })
        .action("increment", move |_| {
            let current = untracked(|| value.try_get()).unwrap_or(min);
            let next = clamp_and_snap(
                current + step,
                min,
                max,
                if range.step > 0.0 { range.step } else { 0.0 },
            );
            value.set(next);
            ActionOutcome::Ok
        })
        .action("decrement", move |_| {
            let current = untracked(|| value.try_get()).unwrap_or(min);
            let next = clamp_and_snap(
                current - step,
                min,
                max,
                if range.step > 0.0 { range.step } else { 0.0 },
            );
            value.set(next);
            ActionOutcome::Ok
        });

    let on_register: OnRegister = Box::new(move |handle| {
        let prev = stored(untracked(|| value.try_get()));
        effect(move || {
            let next = value.try_get();
            if let Some(old) = prev.replace(next)
                && let Some(curr) = next
                && (old - curr).abs() > f64::EPSILON
            {
                handle.emit_change_auto(
                    "value",
                    Value::from(curr),
                    Value::from(old),
                    "signal-change",
                    nsh_ui_agent::ChangeSource::Pointer,
                );
            }
        });
    });

    (descriptor, on_register)
}

/// Renders an [`ely_nsh_base::NumberField`] synchronized with `value` and
/// registered as a semantic `"number-field"` control (`setValue`, `increment`,
/// `decrement`) with optional [`.id(...)`](ElyControl::id) and synchronized
/// [`.disabled(...)`](ElyControl::disabled) state.
pub fn ely_number_field(
    label: impl Into<SharedString>,
    value: Signal<f64>,
    range: NumberRange,
) -> ElyControl<NumberFieldElement> {
    let label = label.into();
    let disabled = new_shared_disabled();
    let (descriptor, on_register) = build_numeric_registration(
        "number-field",
        label.to_string(),
        value,
        range.clone(),
        Arc::clone(&disabled),
    );
    ElyControl::disableable(
        number_field()
            .label(label)
            .range(range)
            .value(move || value.get())
            .on_change(move |next: &f64| {
                value.set(*next);
            }),
        descriptor,
        Some(on_register),
        disabled,
    )
}

/// Renders a single-thumb [`ely_nsh_base::Slider`] synchronized with `value`
/// and registered as a semantic `"slider"` control (`setValue`, `increment`,
/// `decrement`) with optional [`.id(...)`](ElyControl::id) and synchronized
/// [`.disabled(...)`](ElyControl::disabled) state.
pub fn ely_slider(
    label: impl Into<SharedString>,
    value: Signal<f64>,
    range: NumberRange,
) -> ElyControl<SliderElement> {
    let label = label.into();
    let disabled = new_shared_disabled();
    let (descriptor, on_register) = build_numeric_registration(
        "slider",
        label.to_string(),
        value,
        range.clone(),
        Arc::clone(&disabled),
    );
    ElyControl::disableable(
        slider()
            .label(label)
            .range(range)
            .value(move || vec![value.get()])
            .on_change(move |vals: &Vec<f64>| {
                if let Some(&v) = vals.first() {
                    value.set(v);
                }
            }),
        descriptor,
        Some(on_register),
        disabled,
    )
}

/// Renders an [`ely_nsh_base::Select`] synchronized with any [`AgentChoice`]
/// enum signal and registered as a semantic `"select"` control with optional
/// [`.id(...)`](ElyControl::id) and synchronized
/// [`.disabled(...)`](ElyControl::disabled) state.
pub fn ely_select<T: AgentChoice>(
    label: impl Into<SharedString>,
    value: Signal<T>,
) -> ElyControl<SelectElement> {
    let label = label.into();
    let disabled = new_shared_disabled();
    let disabled_for_agent = Arc::clone(&disabled);
    let choices = T::agent_items();
    let descriptor = ComponentDescriptor::new("select")
        .label(label.to_string())
        .closed(true)
        .items(choices.clone())
        .controlled_keys(["value"])
        .disabled_fn(move || eval_disabled(&disabled_for_agent))
        .state_fn(move || {
            let mut map = BTreeMap::new();
            if let Some(v) = untracked(|| value.try_get()) {
                map.insert("value".to_string(), Value::String(v.to_wire().to_string()));
            }
            map
        })
        .action("select", move |args| {
            let Some(raw) = args.first().and_then(Value::as_str) else {
                return ActionOutcome::Error("expected option string".to_string());
            };
            let Some(choice) = T::from_wire(raw) else {
                return ActionOutcome::Error(format!("unknown option: {raw}"));
            };
            value.set(choice);
            ActionOutcome::Ok
        });

    let on_register: OnRegister = Box::new(move |handle| {
        let prev = stored(untracked(|| {
            value.try_get().map(|v| v.to_wire().to_string())
        }));
        effect(move || {
            let next = value.try_get().map(|v| v.to_wire().to_string());
            if let Some(old) = prev.replace(next.clone())
                && let Some(curr) = next
                && old != curr
            {
                handle.emit_change_auto(
                    "value",
                    Value::String(curr),
                    Value::String(old),
                    "signal-change",
                    nsh_ui_agent::ChangeSource::Pointer,
                );
            }
        });
    });

    let items: Vec<SelectItem> = choices
        .into_iter()
        .map(|item| {
            SelectItem::new(
                SharedString::from(item.value),
                SharedString::from(item.label),
            )
            .disabled(item.disabled.unwrap_or(false))
        })
        .collect();
    ElyControl::disableable(
        select()
            .label(label)
            .items(items)
            .value(move || Some(SharedString::from(value.get().to_wire())))
            .on_change(move |raw: &String| {
                if let Some(choice) = T::from_wire(raw) {
                    value.set(choice);
                }
            }),
        descriptor,
        Some(on_register),
        disabled,
    )
}

/// Renders [`ely_nsh_base::Tabs`] synchronized with a zero-based `active` tab
/// index signal and registered as a semantic `"tabs"` control (`select` by
/// index or tab label) with optional [`.id(...)`](ElyControl::id).
pub fn ely_tabs(
    label: impl Into<SharedString>,
    tab_labels: Vec<SharedString>,
    active: Signal<u32>,
) -> ElyControl<TabsElement> {
    let label = label.into();
    let items: Vec<AgentItem> = tab_labels
        .iter()
        .enumerate()
        .map(|(i, title)| AgentItem::new(i.to_string(), title.to_string()))
        .collect();
    let names: Vec<String> = tab_labels.iter().map(ToString::to_string).collect();
    let descriptor = ComponentDescriptor::new("tabs")
        .label(label.to_string())
        .items(items)
        .controlled_keys(["value"])
        .state_fn(move || {
            let mut map = BTreeMap::new();
            if let Some(idx) = untracked(|| active.try_get()) {
                map.insert("value".to_string(), Value::String(idx.to_string()));
            }
            map
        })
        .action("select", move |args| {
            let Some(arg) = args.first() else {
                return ActionOutcome::Error("expected tab index or label".to_string());
            };
            let target = if let Some(idx) = arg.as_u64() {
                Some(idx as usize)
            } else if let Some(s) = arg.as_str() {
                s.parse::<usize>()
                    .ok()
                    .or_else(|| names.iter().position(|n| n.eq_ignore_ascii_case(s)))
            } else {
                None
            };
            let Some(idx) = target.filter(|&i| i < names.len()) else {
                return ActionOutcome::Error(format!("unknown tab: {arg}"));
            };
            active.set(idx as u32);
            ActionOutcome::Ok
        });

    let on_register: OnRegister = Box::new(move |handle| {
        let prev = stored(untracked(|| active.try_get()));
        effect(move || {
            let next = active.try_get();
            if let Some(old) = prev.replace(next)
                && let Some(curr) = next
                && old != curr
            {
                handle.emit_change_auto(
                    "value",
                    Value::String(curr.to_string()),
                    Value::String(old.to_string()),
                    "signal-change",
                    nsh_ui_agent::ChangeSource::Pointer,
                );
            }
        });
    });

    ElyControl::new(
        tabs()
            .label(label)
            .tabs(tab_labels)
            .current(move || active.get())
            .on_change(move |idx: &u32| {
                active.set(*idx);
            }),
        descriptor,
        Some(on_register),
    )
}

/// Renders an [`ely_nsh_base::Dialog`] synchronized with `open` and registered
/// as a semantic `"dialog"` control (`open`, `close`, `setOpen`) with optional
/// [`.id(...)`](ElyControl::id).
pub fn ely_dialog(
    title: impl Into<SharedString>,
    open: Signal<bool>,
    content: impl IntoElement,
) -> ElyControl<DialogElement> {
    let title = title.into();
    let descriptor = ComponentDescriptor::new("dialog")
        .label(title.to_string())
        .controlled_keys(["open"])
        .state_fn(move || {
            let mut map = BTreeMap::new();
            if let Some(is_open) = untracked(|| open.try_get()) {
                map.insert("open".to_string(), Value::Bool(is_open));
            }
            map
        })
        .action("open", move |_| {
            open.set(true);
            ActionOutcome::Ok
        })
        .action("close", move |_| {
            open.set(false);
            ActionOutcome::Ok
        })
        .action("setOpen", move |args| {
            let Some(next) = args.first().and_then(Value::as_bool) else {
                return ActionOutcome::Error("expected boolean".to_string());
            };
            open.set(next);
            ActionOutcome::Ok
        });

    let on_register: OnRegister = Box::new(move |handle| {
        let prev = stored(untracked(|| open.try_get()));
        effect(move || {
            let next = open.try_get();
            if let Some(old) = prev.replace(next)
                && let Some(curr) = next
                && old != curr
            {
                handle.emit_change_auto(
                    "open",
                    Value::Bool(curr),
                    Value::Bool(old),
                    "signal-change",
                    nsh_ui_agent::ChangeSource::Pointer,
                );
            }
        });
    });

    ElyControl::new(
        dialog()
            .title(title)
            .open(move || open.get())
            .on_close(move || open.set(false))
            .child(content),
        descriptor,
        Some(on_register),
    )
}

fn inspector_values_object(field_names: &[String], vals: &[String]) -> Value {
    let mut fields_map = serde_json::Map::new();
    for (idx, name) in field_names.iter().enumerate() {
        if let Some(v) = vals.get(idx) {
            fields_map.insert(name.clone(), Value::String(v.clone()));
        }
    }
    Value::Object(fields_map)
}

/// Renders an [`ely_nsh_base::Inspector`] synchronized with `values` and
/// registered as a semantic `"inspector"` control (`setField(field_or_index, value)`)
/// with optional [`.id(...)`](ElyControl::id).
pub fn ely_inspector(
    label: impl Into<SharedString>,
    sections: Vec<SharedString>,
    counts: Vec<u32>,
    fields: Vec<SharedString>,
    values: Signal<Vec<String>>,
) -> ElyControl<InspectorElement> {
    let label = label.into();
    let field_names: Vec<String> = fields.iter().map(ToString::to_string).collect();
    let names_for_state = field_names.clone();
    let names_for_observe = field_names.clone();
    let items: Vec<AgentItem> = field_names
        .iter()
        .enumerate()
        .map(|(i, name)| AgentItem::new(i.to_string(), name.clone()))
        .collect();

    let descriptor = ComponentDescriptor::new("inspector")
        .label(label.to_string())
        .items(items)
        .controlled_keys(["values"])
        .state_fn(move || {
            let mut map = BTreeMap::new();
            if let Some(vals) = untracked(|| values.try_get()) {
                map.insert(
                    "values".to_string(),
                    inspector_values_object(&names_for_state, &vals),
                );
            }
            map
        })
        .action("setField", move |args| {
            let Some(key) = args.first() else {
                return ActionOutcome::Error("expected field name or index".to_string());
            };
            let Some(next) = args.get(1).and_then(Value::as_str) else {
                return ActionOutcome::Error("expected string value".to_string());
            };
            let target = if let Some(idx) = key.as_u64() {
                Some(idx as usize)
            } else if let Some(name) = key.as_str() {
                name.parse::<usize>().ok().or_else(|| {
                    field_names
                        .iter()
                        .position(|n| n.eq_ignore_ascii_case(name))
                })
            } else {
                None
            };
            let Some(idx) = target.filter(|&i| i < field_names.len()) else {
                return ActionOutcome::Error(format!("unknown inspector field: {key}"));
            };
            values.update(|v| {
                if idx >= v.len() {
                    v.resize(idx + 1, String::new());
                }
                v[idx] = next.to_string();
            });
            ActionOutcome::Ok
        });

    let on_register: OnRegister = Box::new(move |handle| {
        let prev = stored(untracked(|| values.try_get()));
        effect(move || {
            let next = values.try_get();
            if let Some(old) = prev.replace(next.clone())
                && let Some(curr) = next
                && old != curr
            {
                handle.emit_change_auto(
                    "values",
                    inspector_values_object(&names_for_observe, &curr),
                    inspector_values_object(&names_for_observe, &old),
                    "signal-change",
                    nsh_ui_agent::ChangeSource::Pointer,
                );
            }
        });
    });

    ElyControl::new(
        inspector()
            .label(label)
            .sections(sections)
            .counts(counts)
            .fields(fields)
            .values(move || {
                values
                    .get()
                    .into_iter()
                    .map(SharedString::from)
                    .collect::<Vec<_>>()
            })
            .on_change(move |event: &InspectorEvent| {
                let InspectorEvent::Change(idx, next) = event;
                let idx = *idx as usize;
                values.update(|v| {
                    if idx >= v.len() {
                        v.resize(idx + 1, String::new());
                    }
                    v[idx] = next.to_string();
                });
            }),
        descriptor,
        Some(on_register),
    )
}
