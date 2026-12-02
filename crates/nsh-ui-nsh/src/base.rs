//! Optional `nsh-base 0.7.2` + `nsh-core` zero-bridge component primitives
//! with built-in Semantic Agent Bridge registration and behavior hooks
//! (`feature = "base"`).

use std::collections::BTreeMap;
use std::sync::Arc;

use nsh_base::{
    ButtonElement, ComboboxElement, Input, SelectElement, SelectItem, SelectValue, SheetElement,
    SheetEvent, SwitchElement, button, combobox, input, select, sheet, switch,
};
use nsh_core::prelude::*;
use nsh_ui_agent::{ActionOutcome, AgentChoice, AgentItem, ComponentDescriptor, OffPageDescriptor};
use nsh_ui_behaviors::{LayerDismissReason, SelectionMode};
use serde_json::Value;

use crate::{
    AgentScope, declare_agent_off_page, register_control, use_agent_action, use_agent_choice,
    use_agent_input, use_agent_input_secret, use_agent_switch, use_layer_stack, use_selection,
    with_agent_scope,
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
                with_agent_scope(
                    AgentScope::new().reveal_by(id_for_child.clone(), true),
                    &render,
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
