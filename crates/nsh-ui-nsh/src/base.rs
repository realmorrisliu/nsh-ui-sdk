//! Optional `nsh-base 0.7.2` + `nsh-core` zero-bridge component primitives
//! with built-in Semantic Agent Bridge registration and behavior hooks
//! (`feature = "base"`).

use std::collections::BTreeMap;
use std::sync::Arc;

use nsh_base::{
    AccordionElement, ButtonElement, CheckboxElement, ComboboxElement, Input, MenuElement,
    MenuEvent, NumberInputElement, PopoverElement, PopoverEvent, RadioGroupElement, SelectElement,
    SelectItem, SelectValue, SheetElement, SheetEvent, SliderElement, SliderValue, SwitchElement,
    accordion, button, checkbox, combobox, input, menu, menu_item, number_input, popover, radio,
    radio_group, select, sheet, slider, switch,
};
use nsh_core::prelude::*;
use nsh_ui_agent::{ActionOutcome, AgentChoice, AgentItem, ComponentDescriptor, OffPageDescriptor};
use nsh_ui_behaviors::{LayerDismissReason, SelectionMode};
use serde_json::Value;

use crate::{
    AgentScope, FocusScopeOptions, declare_agent_off_page, provide_focus_scope, register_control,
    use_agent_action, use_agent_choice, use_agent_input, use_agent_input_secret, use_agent_switch,
    use_focus_scope, use_layer_stack, use_selection, with_agent_scope,
};

/// Renders an [`nsh_base::Switch`] paired with ambient [`use_agent_switch`] registration.
pub fn agent_switch(label: impl Into<SharedString>, checked: Signal<bool>) -> SwitchElement {
    let label = label.into();
    use_agent_switch(label.to_string(), checked);
    switch()
        .accessibility_label(Some(label))
        .checked(move || checked.get())
        .on_change(move |next: &bool| {
            checked.set(*next);
        })
}

/// Renders an [`nsh_base::Button`] paired with ambient [`use_agent_action`] registration.
pub fn agent_button<F>(label: impl Into<SharedString>, on_press: F) -> ButtonElement
where
    F: Fn() + Send + Sync + 'static,
{
    let label = label.into();
    let on_press_agent = Arc::new(on_press);
    let on_press_ui = Arc::clone(&on_press_agent);
    use_agent_action(label.to_string(), move || {
        on_press_agent();
        ActionOutcome::Ok
    });
    button()
        .accessibility_label(Some(label))
        .on_press(move || on_press_ui())
}

/// Renders an [`nsh_base::Select`] synchronized with any [`AgentChoice`] enum
/// signal and registered automatically via [`use_agent_choice`].
pub fn agent_select<T: AgentChoice>(
    label: impl Into<SharedString>,
    value: Signal<T>,
) -> SelectElement {
    let label = label.into();
    use_agent_choice("select", label.to_string(), value);
    let items: Vec<SelectItem> = T::agent_items()
        .into_iter()
        .map(|item| {
            SelectItem::new(
                SharedString::from(item.value),
                SharedString::from(item.label),
            )
            .disabled(item.disabled.unwrap_or(false))
        })
        .collect();
    select()
        .accessibility_label(Some(label))
        .items(items)
        .value(move || SelectValue::Controlled(Some(SharedString::from(value.get().to_wire()))))
        .on_change(move |next: &Option<SharedString>| {
            if let Some(raw) = next
                && let Some(choice) = T::from_wire(raw)
            {
                value.set(choice);
            }
        })
}

/// Renders a searchable [`nsh_base::Select`] (NSH 0.8+) synchronized with an
/// [`AgentChoice`] enum `value` and filter `query` (`value`, `query`, `setValue`,
/// `setQuery`).
pub fn agent_searchable_select<T: AgentChoice>(
    label: impl Into<SharedString>,
    value: Signal<T>,
    query: Signal<String>,
) -> SelectElement {
    let label = label.into();
    let choices = T::agent_items();
    register_control(
        ComponentDescriptor::new("select")
            .label(label.to_string())
            .closed(true)
            .items(choices)
            .controlled_keys(["value", "query"])
            .state_fn(move || {
                let mut map = BTreeMap::new();
                if let Some(v) = untracked(|| value.try_get()) {
                    map.insert("value".to_string(), Value::String(v.to_wire().to_string()));
                }
                if let Some(q) = untracked(|| query.try_get()) {
                    map.insert("query".to_string(), Value::String(q));
                }
                map
            })
            .action("setValue", move |args| {
                let Some(raw) = args.first().and_then(Value::as_str) else {
                    return ActionOutcome::Error("expected option string".to_string());
                };
                let Some(choice) = T::from_wire(raw) else {
                    return ActionOutcome::Error(format!("unknown option: {raw}"));
                };
                value.set(choice);
                ActionOutcome::Ok
            })
            .action("setQuery", move |args| {
                let Some(next) = args.first().and_then(Value::as_str) else {
                    return ActionOutcome::Error("expected query string".to_string());
                };
                query.set(next.to_string());
                ActionOutcome::Ok
            }),
    );

    let items: Vec<SelectItem> = T::agent_items()
        .into_iter()
        .map(|item| {
            SelectItem::new(
                SharedString::from(item.value),
                SharedString::from(item.label),
            )
            .disabled(item.disabled.unwrap_or(false))
        })
        .collect();
    select()
        .accessibility_label(Some(label))
        .searchable(true)
        .query(move || Some(SharedString::from(query.get())))
        .on_query_change(move |q: &SharedString| {
            query.set(q.to_string());
        })
        .items(items)
        .value(move || SelectValue::Controlled(Some(SharedString::from(value.get().to_wire()))))
        .on_change(move |next: &Option<SharedString>| {
            if let Some(raw) = next
                && let Some(choice) = T::from_wire(raw)
            {
                value.set(choice);
            }
        })
}

/// Renders an [`nsh_base::Input`] paired with ambient [`use_agent_input`] registration.
pub fn agent_input(label: impl Into<SharedString>, value: Signal<String>) -> Input {
    let label = label.into();
    use_agent_input(label.to_string(), value);
    input()
        .label(label)
        .value(value)
        .on_change(move |next: &str| {
            value.set(next.to_string());
        })
}

/// Renders a masked [`nsh_base::Input`] paired with secret-redacted
/// [`use_agent_input_secret`] registration.
pub fn agent_secret_input(label: impl Into<SharedString>, value: Signal<String>) -> Input {
    let label = label.into();
    use_agent_input_secret(label.to_string(), value);
    input()
        .label(label)
        .masked(true)
        .value(value)
        .on_change(move |next: &str| {
            value.set(next.to_string());
        })
}

/// Renders an [`nsh_base::Combobox`] synchronized with a multi-select
/// [`SelectionHandle`](crate::SelectionHandle) and reactive query signal,
/// registering a single unified semantic `"combobox"` control.
pub fn agent_combobox(
    label: impl Into<SharedString>,
    items: Vec<AgentItem>,
    selected: Signal<Vec<String>>,
    query: Signal<String>,
) -> ComboboxElement {
    let label = label.into();
    let label_str = label.to_string();
    let selection = use_selection::<String>(SelectionMode::Multiple);
    selection.set_selected(selected.get_untracked());

    let sel_sync = selection.clone();
    effect(move || {
        sel_sync.set_selected(selected.get());
    });

    let allowed: Vec<String> = items.iter().map(|i| i.value.clone()).collect();
    let handle = register_control(
        ComponentDescriptor::new("combobox")
            .label(label_str)
            .items(items.clone())
            .controlled_keys(["query", "values"])
            .state_fn(move || {
                let mut map = BTreeMap::new();
                if let Some(q) = untracked(|| query.try_get()) {
                    map.insert("query".to_string(), Value::String(q));
                }
                if let Some(vals) = untracked(|| selected.try_get()) {
                    map.insert("values".to_string(), Value::from(vals));
                }
                map
            })
            .action("setQuery", move |args| {
                let Some(next) = args.first().and_then(Value::as_str) else {
                    return ActionOutcome::Error("expected query string".to_string());
                };
                query.set(next.to_string());
                ActionOutcome::Ok
            })
            .action("select", {
                let sel_agent = selection.clone();
                move |args| {
                    let Some(val) = args.first().and_then(Value::as_str) else {
                        return ActionOutcome::Error("expected option string".to_string());
                    };
                    if !allowed.iter().any(|v| v == val) {
                        return ActionOutcome::Error(format!("unknown option: {val}"));
                    }
                    sel_agent.toggle(val.to_string());
                    selected.set(sel_agent.selected());
                    ActionOutcome::Ok
                }
            })
            .action("clear", {
                let sel_clear = selection.clone();
                move |_| {
                    sel_clear.clear();
                    selected.set(Vec::new());
                    query.set(String::new());
                    ActionOutcome::Ok
                }
            }),
    );

    if let Some(handle) = handle {
        let h_q = handle.clone();
        let prev_q = stored(untracked(|| query.try_get()));
        effect(move || {
            let next = query.try_get();
            if let Some(prev) = prev_q.replace(next.clone())
                && let Some(curr) = next
                && prev != curr
            {
                h_q.emit_change_auto(
                    "query",
                    Value::String(curr),
                    Value::String(prev),
                    "signal-change",
                    nsh_ui_agent::ChangeSource::Pointer,
                );
            }
        });

        let prev_sel = stored(untracked(|| selected.try_get()));
        effect(move || {
            let next = selected.try_get();
            if let Some(prev) = prev_sel.replace(next.clone())
                && let Some(curr) = next
                && prev != curr
            {
                handle.emit_change_auto(
                    "values",
                    Value::from(curr),
                    Value::from(prev),
                    "signal-change",
                    nsh_ui_agent::ChangeSource::Pointer,
                );
            }
        });
    }

    let base_items: Vec<SelectItem> = items
        .into_iter()
        .map(|item| {
            SelectItem::new(
                SharedString::from(item.value),
                SharedString::from(item.label),
            )
            .disabled(item.disabled.unwrap_or(false))
        })
        .collect();
    let sel_ui = selection;
    combobox()
        .accessibility_label(Some(label))
        .multiple(true)
        .items(base_items)
        .value(move || Some(selected.get().into_iter().map(SharedString::from).collect()))
        .query(move || Some(SharedString::from(query.get())))
        .on_change(move |next: &Vec<SharedString>| {
            let vals: Vec<String> = next.iter().map(ToString::to_string).collect();
            sel_ui.set_selected(vals.clone());
            selected.set(vals);
        })
        .on_query_change(move |next: &SharedString| {
            query.set(next.to_string());
        })
}

/// Renders an [`nsh_base::Sheet`] dialog paired with:
/// - A `reveals: true` disclosure control (`id`, `label`, `open` / `setOpen`)
/// - Optional cold-start `offPage: true` stubs registered immediately under `reveal_by(id, true)`
/// - Optional ambient [`AgentLayerStack`](crate::AgentLayerStack) registration for LIFO Escape handling
/// - Scoped child mounting under [`AgentScope::reveal_by`] so unmounted children retain `offPage: true`
pub fn agent_dialog<F, V>(
    id: impl Into<String>,
    label: impl Into<SharedString>,
    open: Signal<bool>,
    off_page: Vec<OffPageDescriptor>,
    render: F,
) -> SheetElement
where
    F: Fn() -> V + 'static,
    V: IntoElement,
{
    let id = id.into();
    let label = label.into();

    register_control(
        ComponentDescriptor::new("disclosure")
            .id(id.clone())
            .label(label.to_string())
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
                open.set(next);
                ActionOutcome::Ok
            }),
    );

    with_agent_scope(AgentScope::new().reveal_by(id.clone(), true), || {
        for desc in off_page {
            declare_agent_off_page(desc);
        }
    });

    if let Some(layers) = use_layer_stack() {
        layers.register_layer(id.clone(), open, move |_: LayerDismissReason| {
            open.set(false);
        });
    }

    let focus_binding = if try_os().is_some() {
        let container = element_ref();
        let focus_scope = use_focus_scope(
            open,
            container,
            None,
            FocusScopeOptions::new().layer_id(id.clone()),
        );
        provide_focus_scope(focus_scope.clone());
        Some((container, focus_scope))
    } else {
        None
    };

    let id_for_child = id;
    sheet()
        .open(move || Some(open.get()))
        .accessibility_label(Some(label))
        .on_open_change(move |ev: &SheetEvent| {
            if let SheetEvent::OpenChange(next, _) = ev {
                open.set(*next);
            }
        })
        .child(when(
            move || open.get(),
            move || {
                let focus_binding = focus_binding.clone();
                with_agent_scope(
                    AgentScope::new().reveal_by(id_for_child.clone(), true),
                    || {
                        let content = view().child(render());
                        if let Some((container, focus_scope)) = focus_binding {
                            provide_focus_scope(focus_scope);
                            content.element_ref(&container)
                        } else {
                            content
                        }
                    },
                )
            },
        ))
}

/// Conditionally renders a tab panel under an [`AgentScope::reveal_by`] boundary so
/// unmounted tab controls automatically retain `offPage: true` snapshots and expand
/// on demand when an agent acts on them.
pub fn agent_tabs_panel<T, F, V>(
    revealer_id: impl Into<String>,
    active: Signal<T>,
    tab: T,
    render: F,
) -> impl IntoElement
where
    T: AgentChoice,
    F: Fn() -> V + 'static,
    V: IntoElement,
{
    let revealer_id = revealer_id.into();
    let wire = tab.to_wire();
    when(
        move || active.get() == tab,
        move || {
            with_agent_scope(
                AgentScope::new().reveal_by(revealer_id.clone(), wire),
                &render,
            )
        },
    )
}

/// Renders an [`nsh_base::Checkbox`] synchronized with reactive `Signal<bool>`
/// and registered as semantic `"checkbox"` (`checked`, `setChecked`, `toggle`).
pub fn agent_checkbox(label: impl Into<SharedString>, checked: Signal<bool>) -> CheckboxElement {
    let label = label.into();
    register_control(
        ComponentDescriptor::new("checkbox")
            .label(label.to_string())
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
                checked.set(next);
                ActionOutcome::Ok
            })
            .action("toggle", move |_| {
                let next = !untracked(|| checked.try_get()).unwrap_or(false);
                checked.set(next);
                ActionOutcome::Ok
            }),
    );

    checkbox()
        .accessibility_label(Some(label))
        .checked(move || checked.get())
        .on_change(move |next: &bool| {
            checked.set(*next);
        })
}

/// Renders an [`nsh_base::RadioGroup`] of [`nsh_base::Radio`] items backed by
/// reactive `Signal<String>`, registered as a closed semantic `"radio-group"`.
pub fn agent_radio_group(
    label: impl Into<SharedString>,
    options: Vec<AgentItem>,
    value: Signal<String>,
) -> RadioGroupElement {
    let label = label.into();
    let allowed = options.clone();
    register_control(
        ComponentDescriptor::new("radio-group")
            .label(label.to_string())
            .closed(true)
            .items(options.clone())
            .controlled_keys(["value"])
            .state_fn(move || {
                let mut map = BTreeMap::new();
                if let Some(val) = untracked(|| value.try_get()) {
                    map.insert("value".to_string(), Value::String(val));
                }
                map
            })
            .action("setValue", move |args| {
                let Some(next) = args.first().and_then(Value::as_str) else {
                    return ActionOutcome::Error("expected string option value".to_string());
                };
                let Some(entry) = allowed.iter().find(|opt| opt.value == next) else {
                    return ActionOutcome::Error(format!("unknown option: {next}"));
                };
                if entry.disabled == Some(true) {
                    return ActionOutcome::Error(format!("option disabled: {next}"));
                }
                value.set(next.to_string());
                ActionOutcome::Ok
            }),
    );

    let mut group = radio_group().accessibility_label(Some(label));
    for opt in options {
        let opt_value = opt.value;
        let opt_label = SharedString::from(opt.label);
        let opt_disabled = opt.disabled.unwrap_or(false);
        let checked_val = opt_value.clone();
        let on_pick = opt_value.clone();
        group = group.child(
            radio()
                .accessibility_label(Some(opt_label.clone()))
                .disabled(opt_disabled)
                .checked(move || value.get() == checked_val)
                .on_change(move |next: &bool| {
                    if *next {
                        value.set(on_pick.clone());
                    }
                })
                .child(text(opt_label)),
        );
    }
    group
}

fn normalize_slider_value(raw: f64, min: f64, max: f64, step: f64) -> f64 {
    let lo = min.min(max);
    let hi = max.max(min);
    let clamped = raw.clamp(lo, hi);
    if step > 0.0 && step.is_finite() {
        let steps = ((clamped - lo) / step).round();
        (lo + steps * step).clamp(lo, hi)
    } else {
        clamped
    }
}

/// Renders an [`nsh_base::Slider`] bound to reactive `Signal<f64>` with domain
/// clamping/stepping and semantic `"slider"` registration (`setValue`, `increment`,
/// `decrement`).
pub fn agent_slider(
    label: impl Into<SharedString>,
    value: Signal<f64>,
    min: f64,
    max: f64,
    step: f64,
) -> SliderElement {
    let label = label.into();
    let step_delta = if step > 0.0 && step.is_finite() {
        step
    } else {
        1.0
    };
    register_control(
        ComponentDescriptor::new("slider")
            .label(label.to_string())
            .controlled_keys(["value"])
            .state_fn(move || {
                let mut map = BTreeMap::new();
                if let Some(v) = untracked(|| value.try_get())
                    && let Some(num) = serde_json::Number::from_f64(v)
                {
                    map.insert("value".to_string(), Value::Number(num));
                }
                if let Some(num) = serde_json::Number::from_f64(min) {
                    map.insert("min".to_string(), Value::Number(num));
                }
                if let Some(num) = serde_json::Number::from_f64(max) {
                    map.insert("max".to_string(), Value::Number(num));
                }
                if let Some(num) = serde_json::Number::from_f64(step) {
                    map.insert("step".to_string(), Value::Number(num));
                }
                map
            })
            .action("setValue", move |args| {
                let Some(raw) = args.first().and_then(Value::as_f64) else {
                    return ActionOutcome::Error("expected finite numeric value".to_string());
                };
                if !raw.is_finite() {
                    return ActionOutcome::Error("expected finite numeric value".to_string());
                }
                value.set(normalize_slider_value(raw, min, max, step));
                ActionOutcome::Ok
            })
            .action("increment", move |_| {
                let cur = untracked(|| value.try_get()).unwrap_or(min);
                value.set(normalize_slider_value(cur + step_delta, min, max, step));
                ActionOutcome::Ok
            })
            .action("decrement", move |_| {
                let cur = untracked(|| value.try_get()).unwrap_or(min);
                value.set(normalize_slider_value(cur - step_delta, min, max, step));
                ActionOutcome::Ok
            }),
    );

    slider()
        .accessibility_label(Some(label))
        .min(min)
        .max(max)
        .step(step)
        .value(move || Some(SliderValue::Single(value.get())))
        .on_change(move |next: &SliderValue| {
            let scalar = match *next {
                SliderValue::Single(v) | SliderValue::Range(_, v) => v,
            };
            if scalar.is_finite() {
                value.set(normalize_slider_value(scalar, min, max, step));
            }
        })
}

fn clamp_optional_number(raw: f64, min: Option<f64>, max: Option<f64>) -> f64 {
    let after_min = min.map_or(raw, |lo| raw.max(lo));
    max.map_or(after_min, |hi| after_min.min(hi))
}

/// Renders an [`nsh_base::NumberInput`] bound to `Signal<Option<f64>>` and
/// registered as semantic `"number-input"` (`setValue` accepting `number` or
/// `null`, plus `increment` / `decrement`).
pub fn agent_number_input(
    label: impl Into<SharedString>,
    value: Signal<Option<f64>>,
    min: Option<f64>,
    max: Option<f64>,
    step: f64,
) -> NumberInputElement {
    let label = label.into();
    let step_delta = if step > 0.0 && step.is_finite() {
        step
    } else {
        1.0
    };
    register_control(
        ComponentDescriptor::new("number-input")
            .label(label.to_string())
            .controlled_keys(["value"])
            .state_fn(move || {
                let mut map = BTreeMap::new();
                if let Some(current) = untracked(|| value.try_get()) {
                    let wire = current
                        .and_then(serde_json::Number::from_f64)
                        .map_or(Value::Null, Value::Number);
                    map.insert("value".to_string(), wire);
                }
                if let Some(lo) = min.and_then(serde_json::Number::from_f64) {
                    map.insert("min".to_string(), Value::Number(lo));
                }
                if let Some(hi) = max.and_then(serde_json::Number::from_f64) {
                    map.insert("max".to_string(), Value::Number(hi));
                }
                if let Some(s) = serde_json::Number::from_f64(step) {
                    map.insert("step".to_string(), Value::Number(s));
                }
                map
            })
            .action("setValue", move |args| match args.first() {
                Some(Value::Null) => {
                    value.set(None);
                    ActionOutcome::Ok
                }
                Some(v) => match v.as_f64() {
                    Some(raw) if raw.is_finite() => {
                        value.set(Some(clamp_optional_number(raw, min, max)));
                        ActionOutcome::Ok
                    }
                    _ => ActionOutcome::Error("expected finite numeric value or null".to_string()),
                },
                None => ActionOutcome::Error("expected numeric value or null".to_string()),
            })
            .action("increment", move |_| {
                let cur = untracked(|| value.try_get())
                    .flatten()
                    .unwrap_or_else(|| min.unwrap_or(0.0));
                value.set(Some(clamp_optional_number(cur + step_delta, min, max)));
                ActionOutcome::Ok
            })
            .action("decrement", move |_| {
                let cur = untracked(|| value.try_get())
                    .flatten()
                    .unwrap_or_else(|| min.unwrap_or(0.0));
                value.set(Some(clamp_optional_number(cur - step_delta, min, max)));
                ActionOutcome::Ok
            }),
    );

    number_input()
        .accessibility_label(Some(label))
        .min(min)
        .max(max)
        .step(step)
        .value(value)
        .on_change(move |next: &Option<f64>| {
            value.set(next.map(|v| clamp_optional_number(v, min, max)));
        })
}

/// Renders an [`nsh_base::Popover`] paired with `reveals: true` control
/// registration, cold-start `offPage: true` stubs, ambient
/// [`AgentLayerStack`](crate::AgentLayerStack) registration, and scoped content
/// mounting under [`AgentScope::reveal_by`].
pub fn agent_popover<T, F, V>(
    id: impl Into<String>,
    label: impl Into<SharedString>,
    open: Signal<bool>,
    trigger: T,
    off_page: Vec<OffPageDescriptor>,
    render: F,
) -> PopoverElement
where
    T: IntoElement + 'static,
    F: Fn() -> V + 'static,
    V: IntoElement,
{
    let id = id.into();
    let label = label.into();

    register_control(
        ComponentDescriptor::new("popover")
            .id(id.clone())
            .label(label.to_string())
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
                open.set(next);
                ActionOutcome::Ok
            })
            .action("open", move |_| {
                open.set(true);
                ActionOutcome::Ok
            })
            .action("close", move |_| {
                open.set(false);
                ActionOutcome::Ok
            })
            .action("toggle", move |_| {
                let next = !untracked(|| open.try_get()).unwrap_or(false);
                open.set(next);
                ActionOutcome::Ok
            }),
    );

    if !off_page.is_empty() {
        with_agent_scope(AgentScope::new().reveal_by(id.clone(), true), || {
            for desc in off_page {
                declare_agent_off_page(desc);
            }
        });
    }

    if let Some(layers) = use_layer_stack() {
        layers.register_layer(id.clone(), open, move |_: LayerDismissReason| {
            open.set(false);
        });
    }

    let id_for_child = id;
    popover()
        .open(move || Some(open.get()))
        .trigger(trigger)
        .on_open_change(move |ev: &PopoverEvent| {
            if let PopoverEvent::OpenChange(next, _) = ev {
                open.set(*next);
            }
        })
        .child(when(
            move || open.get(),
            move || {
                with_agent_scope(
                    AgentScope::new().reveal_by(id_for_child.clone(), true),
                    || render().into_element(),
                )
            },
        ))
}

/// Renders an [`nsh_base::Accordion`] paired with a `reveals: true` semantic
/// `"accordion"` control (`values`, `setValue`, `toggle`, `expand`, `collapse`)
/// and cold-start `(section_value, OffPageDescriptor)` stubs under
/// [`AgentScope::reveal_by`].
pub fn agent_accordion<F, V>(
    id: impl Into<String>,
    label: impl Into<SharedString>,
    value: Signal<Vec<String>>,
    multiple: bool,
    items: Vec<AgentItem>,
    off_page: Vec<(String, OffPageDescriptor)>,
    render: F,
) -> AccordionElement
where
    F: Fn() -> V + 'static,
    V: IntoElement,
{
    let id = id.into();
    let label = label.into();
    let allowed: Vec<String> = items.iter().map(|i| i.value.clone()).collect();

    let allowed_set = allowed.clone();
    let allowed_toggle = allowed.clone();
    let allowed_expand = allowed.clone();
    register_control(
        ComponentDescriptor::new("accordion")
            .id(id.clone())
            .label(label.to_string())
            .reveals(true)
            .items(items)
            .controlled_keys(["values"])
            .state_fn(move || {
                let mut map = BTreeMap::new();
                if let Some(vals) = untracked(|| value.try_get()) {
                    map.insert("values".to_string(), Value::from(vals));
                }
                map
            })
            .action("setValue", move |args| {
                let Some(first) = args.first() else {
                    return ActionOutcome::Error(
                        "expected string or array of section values".to_string(),
                    );
                };
                let mut next = if let Some(s) = first.as_str() {
                    vec![s.to_string()]
                } else if let Some(arr) = first.as_array() {
                    let mut collected = Vec::with_capacity(arr.len());
                    for entry in arr {
                        let Some(s) = entry.as_str() else {
                            return ActionOutcome::Error(
                                "accordion values must be strings".to_string(),
                            );
                        };
                        collected.push(s.to_string());
                    }
                    collected
                } else {
                    return ActionOutcome::Error(
                        "expected string or array of section values".to_string(),
                    );
                };

                for item in &next {
                    if !allowed_set.iter().any(|a| a == item) {
                        return ActionOutcome::Error(format!("unknown accordion item: {item}"));
                    }
                }
                if !multiple && next.len() > 1 {
                    next.truncate(1);
                }
                value.set(next);
                ActionOutcome::Ok
            })
            .action("toggle", move |args| {
                let Some(item) = args.first().and_then(Value::as_str) else {
                    return ActionOutcome::Error("expected accordion item string".to_string());
                };
                if !allowed_toggle.iter().any(|a| a == item) {
                    return ActionOutcome::Error(format!("unknown accordion item: {item}"));
                }
                let mut next = untracked(|| value.try_get()).unwrap_or_default();
                if let Some(pos) = next.iter().position(|v| v == item) {
                    next.remove(pos);
                } else if multiple {
                    next.push(item.to_string());
                } else {
                    next = vec![item.to_string()];
                }
                value.set(next);
                ActionOutcome::Ok
            })
            .action("expand", move |args| {
                let Some(item) = args.first().and_then(Value::as_str) else {
                    return ActionOutcome::Error("expected accordion item string".to_string());
                };
                if !allowed_expand.iter().any(|a| a == item) {
                    return ActionOutcome::Error(format!("unknown accordion item: {item}"));
                }
                let mut next = untracked(|| value.try_get()).unwrap_or_default();
                if !next.iter().any(|v| v == item) {
                    if multiple {
                        next.push(item.to_string());
                    } else {
                        next = vec![item.to_string()];
                    }
                    value.set(next);
                }
                ActionOutcome::Ok
            })
            .action("collapse", move |args| {
                let Some(item) = args.first().and_then(Value::as_str) else {
                    return ActionOutcome::Error("expected accordion item string".to_string());
                };
                let mut next = untracked(|| value.try_get()).unwrap_or_default();
                next.retain(|v| v != item);
                value.set(next);
                ActionOutcome::Ok
            }),
    );

    for (section_key, desc) in off_page {
        with_agent_scope(
            AgentScope::new().reveal_by(id.clone(), Value::String(section_key)),
            || {
                declare_agent_off_page(desc);
            },
        );
    }

    let _ = label;
    accordion()
        .multiple(multiple)
        .value(move || {
            value
                .get()
                .into_iter()
                .map(SharedString::from)
                .collect::<Vec<_>>()
        })
        .on_change(move |next: &Vec<SharedString>| {
            value.set(next.iter().map(ToString::to_string).collect());
        })
        .child(render())
}

/// Semantic item definition for [`agent_menu`], carrying optional disabled,
/// `destructive`, and `confirm` guardrail metadata alongside its selection callback.
#[derive(Clone)]
pub struct AgentMenuItem {
    /// Stable item identifier sent over the Agent Bridge.
    pub value: String,
    /// Human-readable menu item label.
    pub label: String,
    /// Disables pointer, keyboard, and agent selection for this item.
    pub disabled: bool,
    /// Marks the menu item as destructive in NSH (`data-destructive` attribute).
    pub destructive: bool,
    /// Optional confirmation prompt triggering two-phase `confirmToken` protection.
    pub confirm: Option<String>,
    /// Callback invoked when the menu item is selected (UI or agent).
    pub on_select: Arc<dyn Fn() + Send + Sync>,
}

impl AgentMenuItem {
    /// Creates an enabled menu item without a confirmation guardrail.
    pub fn new(
        value: impl Into<String>,
        label: impl Into<String>,
        on_select: impl Fn() + Send + Sync + 'static,
    ) -> Self {
        Self {
            value: value.into(),
            label: label.into(),
            disabled: false,
            destructive: false,
            confirm: None,
            on_select: Arc::new(on_select),
        }
    }

    /// Marks this item as disabled.
    pub fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }

    /// Marks this item as visually destructive (`MenuItemProps::destructive`).
    pub fn destructive(mut self, destructive: bool) -> Self {
        self.destructive = destructive;
        self
    }

    /// Attaches a mandatory confirmation prompt enforced via `confirmToken` and
    /// defaults [`Self::destructive`] to `true` (can be overridden afterward).
    pub fn confirm(mut self, prompt: impl Into<String>) -> Self {
        self.confirm = Some(prompt.into());
        self.destructive = true;
        self
    }
}

/// Renders an [`nsh_base::Menu`] paired with:
/// - A `reveals: true` closed `"menu"` control (`open`, `setOpen`, `close`, `toggle`, `select`)
/// - Ambient [`AgentLayerStack`](crate::AgentLayerStack) LIFO layer coordination
/// - Cold-start `offPage: true` stubs and lazy mounted `"menu-item"` controls supporting
///   `"press"` / `"click"` / `"select"` and per-item `confirmToken` guardrails.
pub fn agent_menu<T>(
    id: impl Into<String>,
    label: impl Into<SharedString>,
    open: Signal<bool>,
    trigger: T,
    items: Vec<AgentMenuItem>,
) -> MenuElement
where
    T: IntoElement + 'static,
{
    let id = id.into();
    let label = label.into();
    let agent_items: Vec<AgentItem> = items
        .iter()
        .map(|item| {
            let mut ai = AgentItem::new(item.value.clone(), item.label.clone());
            if item.disabled {
                ai.disabled = Some(true);
            }
            ai
        })
        .collect();

    let items_for_select = items.clone();
    register_control(
        ComponentDescriptor::new("menu")
            .id(id.clone())
            .label(label.to_string())
            .reveals(true)
            .closed(true)
            .items(agent_items)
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
                open.set(next);
                ActionOutcome::Ok
            })
            .action("open", move |_| {
                open.set(true);
                ActionOutcome::Ok
            })
            .action("close", move |_| {
                open.set(false);
                ActionOutcome::Ok
            })
            .action("toggle", move |_| {
                let next = !untracked(|| open.try_get()).unwrap_or(false);
                open.set(next);
                ActionOutcome::Ok
            })
            .action("select", move |args| {
                let Some(target) = args.first().and_then(Value::as_str) else {
                    return ActionOutcome::Error("expected item value string".to_string());
                };
                let Some(item) = items_for_select.iter().find(|it| it.value == target) else {
                    return ActionOutcome::Error(format!("unknown menu item: {target}"));
                };
                if item.disabled {
                    return ActionOutcome::Error(format!("menu item disabled: {target}"));
                }
                if item.confirm.is_some() {
                    return ActionOutcome::Error(
                        "confirmed menu items must be invoked through the menu-item control"
                            .to_string(),
                    );
                }
                (item.on_select)();
                open.set(false);
                ActionOutcome::Ok
            }),
    );

    with_agent_scope(AgentScope::new().reveal_by(id.clone(), true), || {
        for item in &items {
            let mut stub = OffPageDescriptor::new("menu-item")
                .id(format!("{id}.item.{}", item.value))
                .label(item.label.clone());
            if let Some(ref prompt) = item.confirm {
                stub = stub.confirm(prompt.clone());
            }
            declare_agent_off_page(stub);
        }
    });

    if let Some(layers) = use_layer_stack() {
        layers.register_layer(id.clone(), open, move |_: LayerDismissReason| {
            open.set(false);
        });
    }

    let id_for_children = id;
    menu()
        .open(move || Some(open.get()))
        .trigger(trigger)
        .on_open_change(move |ev: &MenuEvent| {
            if let MenuEvent::OpenChange(next, _) = ev {
                open.set(*next);
            }
        })
        .child(when(
            move || open.get(),
            move || {
                let id_scope = id_for_children.clone();
                let items = items.clone();
                with_agent_scope(AgentScope::new().reveal_by(id_scope.clone(), true), || {
                    let mut children = Vec::with_capacity(items.len());
                    for item in items {
                        let item_id = format!("{id_scope}.item.{}", item.value);
                        let item_label = item.label.clone();
                        let on_select_press = Arc::clone(&item.on_select);
                        let on_select_action = Arc::clone(&item.on_select);
                        let on_select_ui = Arc::clone(&item.on_select);
                        let item_disabled = item.disabled;
                        let item_destructive = item.destructive;
                        let mut desc = ComponentDescriptor::new("menu-item")
                            .id(item_id)
                            .label(item_label.clone())
                            .action("press", move |_| {
                                if item_disabled {
                                    return ActionOutcome::Error("menu item disabled".to_string());
                                }
                                on_select_press();
                                open.set(false);
                                ActionOutcome::Ok
                            })
                            .action("select", move |_| {
                                if item_disabled {
                                    return ActionOutcome::Error("menu item disabled".to_string());
                                }
                                on_select_action();
                                open.set(false);
                                ActionOutcome::Ok
                            });
                        if let Some(prompt) = item.confirm {
                            desc = desc.confirm(prompt);
                        }
                        register_control(desc);

                        children.push(
                            menu_item()
                                .accessibility_label(Some(SharedString::from(item_label.clone())))
                                .disabled(item_disabled)
                                .destructive(item_destructive)
                                .on_select(move || {
                                    on_select_ui();
                                    open.set(false);
                                })
                                .child(text(SharedString::from(item_label))),
                        );
                    }
                    children
                })
            },
        ))
}
