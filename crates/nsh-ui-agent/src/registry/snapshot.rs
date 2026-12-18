#![forbid(unsafe_code)]

use std::collections::{BTreeMap, HashMap};

use serde_json::Value;

use super::descriptors::{ActionHandler, ContextActionHandler};
use super::off_page::{TargetMatch, resolve_live_target, resolve_off_page_target};
use super::{AgentRegistry, EntryAction, LiveEntry};
use crate::guard::{is_redacted_field, redact_value};
use crate::types::{
    AgentComponent, AgentErrorCode, AgentItem, AgentQueryOptions, AgentQueryResult,
    AgentSnapshotOptions, AgentStep, AgentStepResult, MAX_SNAPSHOT_COMPONENTS, MAX_SNAPSHOT_ITEMS,
    REDACTED,
};
use crate::wire::SnapshotResult;

impl AgentRegistry {
    /// Returns a semantic snapshot of visible live (and optionally `offPage`) controls,
    /// capped at `options.limit` (default `MAX_SNAPSHOT_COMPONENTS = 100`; `0` = unlimited)
    /// along with an optional `more` remainder count.
    pub fn snapshot_page(&self, options: &AgentSnapshotOptions) -> SnapshotResult {
        let include_off_page = options.include_off_page_or_default();
        let (live_entries, off_page_entries) = {
            let inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            (
                inner.snapshot_live_entries(),
                if include_off_page {
                    inner.snapshot_off_page_entries()
                } else {
                    Vec::new()
                },
            )
        };

        let sec_needle = options
            .section
            .as_deref()
            .filter(|s| !s.is_empty())
            .map(str::to_lowercase);

        let mut list = Vec::new();
        for entry in live_entries {
            if is_hidden(&entry) {
                continue;
            }
            if let Some(needle) = &sec_needle {
                let matches = entry
                    .scope
                    .section
                    .as_deref()
                    .is_some_and(|s| s.to_lowercase().contains(needle));
                if !matches {
                    continue;
                }
            }
            list.push(serialize_entry(&entry));
        }

        for off in off_page_entries {
            if let Some(needle) = &sec_needle {
                let matches = off
                    .section
                    .as_deref()
                    .is_some_and(|s| s.to_lowercase().contains(needle));
                if !matches {
                    continue;
                }
            }
            list.push(off.snapshot);
        }

        let limit = options.limit.unwrap_or(MAX_SNAPSHOT_COMPONENTS);
        let more = if limit > 0 && list.len() > limit {
            let omitted = list.len() - limit;
            list.truncate(limit);
            Some(omitted)
        } else {
            None
        };

        debug_assert!(
            limit == 0 || list.len() <= limit,
            "snapshot_page must honor non-zero component limit"
        );

        SnapshotResult {
            components: list,
            more,
        }
    }

    /// Returns a semantic snapshot of all visible live (and optionally `offPage`) controls,
    /// capped by `options.limit` (default `MAX_SNAPSHOT_COMPONENTS = 100`).
    pub fn snapshot(&self, options: &AgentSnapshotOptions) -> Vec<AgentComponent> {
        self.snapshot_page(options).components
    }

    /// Queries registered components or performs uncapped item search when `options.within` is set.
    pub fn query(&self, options: &AgentQueryOptions) -> AgentQueryResult {
        if options.closed == Some(true) {
            let hook = {
                let inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
                inner.closed_probe_hook.clone()
            };
            if let Some(probe) = hook {
                probe();
            }
        }
        if let Some(within) = options.within.as_deref().filter(|s| !s.is_empty()) {
            let include_off_page = options.include_off_page_or_default();
            let (live_entries, off_page_entries) = {
                let inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
                (
                    inner.snapshot_live_entries(),
                    if include_off_page {
                        inner.snapshot_off_page_entries()
                    } else {
                        Vec::new()
                    },
                )
            };

            let needle = options
                .text
                .as_deref()
                .map(|s| s.trim().to_lowercase())
                .filter(|s| !s.is_empty());

            if let TargetMatch::Found(live) = resolve_live_target(&live_entries, within, None) {
                let items = read_items(&live).unwrap_or_default();
                let filtered = filter_items(items, needle.as_deref());
                return AgentQueryResult {
                    components: vec![serialize_entry(&live)],
                    items: Some(filtered),
                };
            }

            if include_off_page
                && let TargetMatch::Found(off) =
                    resolve_off_page_target(&off_page_entries, within, None)
            {
                let items = off.items.clone().unwrap_or_default();
                let filtered = filter_items(items, needle.as_deref());
                return AgentQueryResult {
                    components: vec![off.snapshot.clone()],
                    items: Some(filtered),
                };
            }

            return AgentQueryResult {
                components: Vec::new(),
                items: Some(Vec::new()),
            };
        }

        let text = options
            .text
            .as_deref()
            .map(|s| s.trim().to_lowercase())
            .filter(|s| !s.is_empty());
        let comp = options
            .component
            .as_deref()
            .map(|s| s.trim().to_lowercase())
            .filter(|s| !s.is_empty());
        let sec = options
            .section
            .as_deref()
            .map(|s| s.trim().to_lowercase())
            .filter(|s| !s.is_empty());

        let components = self
            .snapshot(&AgentSnapshotOptions {
                section: None,
                include_off_page: options.include_off_page,
                limit: Some(0),
            })
            .into_iter()
            .filter(|c| {
                if let Some(comp_needle) = &comp
                    && c.component.to_lowercase() != *comp_needle
                {
                    return false;
                }
                if let Some(sec_needle) = &sec {
                    let matches = c
                        .section
                        .as_deref()
                        .is_some_and(|s| s.to_lowercase().contains(sec_needle));
                    if !matches {
                        return false;
                    }
                }
                if let Some(text_needle) = &text {
                    let mut parts: Vec<&str> = vec![
                        &c.r#ref,
                        &c.component,
                        c.label.as_deref().unwrap_or(""),
                        c.section.as_deref().unwrap_or(""),
                        c.row.as_deref().unwrap_or(""),
                    ];
                    if let Some(lines) = &c.text {
                        for line in lines {
                            parts.push(line.as_str());
                        }
                    }
                    let hay = parts.join(" ").to_lowercase();
                    if !hay.contains(text_needle) {
                        return false;
                    }
                }
                true
            })
            .collect();

        AgentQueryResult {
            components,
            items: None,
        }
    }
}

pub(super) fn merge_descriptor_actions(
    actions: Vec<(String, ActionHandler)>,
    context_actions: Vec<(String, ContextActionHandler)>,
    action_order: Vec<String>,
) -> Vec<(String, EntryAction)> {
    let mut plain_map: HashMap<String, ActionHandler> = actions.into_iter().collect();
    let mut ctx_map: HashMap<String, ContextActionHandler> = context_actions.into_iter().collect();
    let mut merged = Vec::with_capacity(plain_map.len() + ctx_map.len());

    for name in action_order {
        if let Some(handler) = ctx_map.remove(&name) {
            plain_map.remove(&name);
            merged.push((name, EntryAction::WithContext(handler)));
        } else if let Some(handler) = plain_map.remove(&name) {
            merged.push((name, EntryAction::Plain(handler)));
        }
    }

    // Preserve any handlers pushed directly onto `descriptor.actions`.
    for (name, handler) in plain_map {
        merged.push((name, EntryAction::Plain(handler)));
    }
    for (name, handler) in ctx_map {
        merged.push((name, EntryAction::WithContext(handler)));
    }

    merged
}

pub(super) fn non_empty_opt(s: Option<&str>) -> Option<String> {
    s.filter(|v| !v.is_empty()).map(str::to_string)
}

pub(super) fn read_label(entry: &LiveEntry) -> Option<String> {
    entry
        .label
        .as_ref()
        .and_then(|f| f())
        .filter(|s| !s.is_empty())
}

pub(super) fn read_test_id(entry: &LiveEntry) -> Option<String> {
    entry
        .test_id
        .as_ref()
        .and_then(|f| f())
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
}

pub(super) fn read_raw_state(entry: &LiveEntry) -> BTreeMap<String, Value> {
    let mut map = (entry.state)();
    if let Some(pf) = &entry.pending {
        map.insert("pending".to_string(), Value::Bool(pf()));
    }
    if let Some(ef) = &entry.error {
        let val = ef()
            .filter(|s| !s.is_empty())
            .map(Value::String)
            .unwrap_or(Value::Null);
        map.insert("error".to_string(), val);
    }
    map
}

pub(super) fn read_items(entry: &LiveEntry) -> Option<Vec<AgentItem>> {
    entry.items.as_ref().map(|f| f())
}

pub(super) fn is_hidden(entry: &LiveEntry) -> bool {
    if entry.scope.hidden.unwrap_or(false) {
        return true;
    }
    if entry.hidden.as_ref().is_some_and(|f| f()) {
        return true;
    }
    false
}

pub(super) fn is_secret(entry: &LiveEntry, raw_state: &BTreeMap<String, Value>) -> bool {
    entry.secret
        || entry.scope.secret.unwrap_or(false)
        || raw_state.get("masked") == Some(&Value::Bool(true))
}

pub(super) fn is_disabled(entry: &LiveEntry, raw_state: &BTreeMap<String, Value>) -> bool {
    if let Some(f) = &entry.disabled {
        return f();
    }
    raw_state.get("disabled") == Some(&Value::Bool(true))
}

pub(super) fn effective_confirm(entry: &LiveEntry) -> Option<String> {
    non_empty_opt(entry.confirm.as_deref())
        .or_else(|| non_empty_opt(entry.scope.confirm.as_deref()))
}

pub(super) fn list_actions(entry: &LiveEntry) -> Vec<String> {
    entry.actions.iter().map(|(name, _)| name.clone()).collect()
}

pub(super) fn is_reserved_component_field(key: &str) -> bool {
    matches!(
        key,
        "ref"
            | "component"
            | "label"
            | "testId"
            | "section"
            | "row"
            | "confirm"
            | "offPage"
            | "reveals"
            | "items"
            | "more"
            | "text"
            | "actions"
    )
}

pub(super) fn serialize_entry(entry: &LiveEntry) -> AgentComponent {
    let raw_state = read_raw_state(entry);
    let secret = is_secret(entry, &raw_state);
    let disabled = is_disabled(entry, &raw_state);
    let label = read_label(entry);
    let raw_items = read_items(entry);

    let actions = if disabled {
        Vec::new()
    } else {
        list_actions(entry)
    };

    let mut state_out = BTreeMap::new();
    let mut state_text: Option<Vec<String>> = None;

    for (k, v) in raw_state {
        if k == "text" {
            if let Value::Array(arr) = v {
                let lines: Vec<String> = arr
                    .into_iter()
                    .filter_map(|item| item.as_str().map(str::to_string))
                    .collect();
                if !lines.is_empty() {
                    state_text = Some(lines);
                }
            }
            continue;
        }
        if is_reserved_component_field(&k) {
            continue;
        }
        if k == "pending" {
            if v == Value::Bool(true) {
                state_out.insert(k, Value::Bool(true));
            }
            continue;
        }
        if k == "error" {
            if let Some(msg) = v.as_str().filter(|s| !s.is_empty()) {
                let err_val = if secret {
                    Value::String(REDACTED.to_string())
                } else {
                    Value::String(msg.to_string())
                };
                state_out.insert(k, err_val);
            }
            continue;
        }
        if k == "disabled" {
            continue;
        }
        let val = if is_redacted_field(&k) {
            redact_value(v, secret)
        } else {
            v
        };
        state_out.insert(k, val);
    }

    if disabled {
        state_out.insert("disabled".to_string(), Value::Bool(true));
    }

    let raw_text = entry
        .text
        .as_ref()
        .map(|f| f())
        .filter(|lines| !lines.is_empty())
        .or(state_text);

    let text = raw_text.map(|lines| {
        if secret {
            vec![REDACTED.to_string()]
        } else {
            lines
        }
    });

    let (items, more) = match raw_items {
        Some(list) if !list.is_empty() => {
            if list.len() > MAX_SNAPSHOT_ITEMS {
                let extra = list.len() - MAX_SNAPSHOT_ITEMS;
                (
                    Some(list.into_iter().take(MAX_SNAPSHOT_ITEMS).collect()),
                    Some(extra),
                )
            } else {
                (Some(list), None)
            }
        }
        _ => (None, None),
    };

    debug_assert!(
        !disabled || actions.is_empty(),
        "disabled components must expose no executable actions"
    );
    debug_assert!(
        !secret
            || state_out
                .iter()
                .filter(|(k, _)| is_redacted_field(k))
                .all(|(_, v)| v == &Value::String(REDACTED.to_string())),
        "secret components must redact all sensitive state fields"
    );
    debug_assert!(
        items
            .as_ref()
            .is_none_or(|list| list.len() <= MAX_SNAPSHOT_ITEMS),
        "snapshot items must never exceed MAX_SNAPSHOT_ITEMS"
    );

    AgentComponent {
        r#ref: entry.r#ref.clone(),
        component: entry.component.clone(),
        label,
        test_id: read_test_id(entry),
        section: non_empty_opt(entry.scope.section.as_deref()),
        row: non_empty_opt(entry.scope.row.as_deref()),
        confirm: effective_confirm(entry),
        off_page: None,
        reveals: if entry.reveals { Some(true) } else { None },
        items,
        more,
        text,
        actions,
        state: state_out,
    }
}

pub(super) fn evaluate_expect_step(
    step: &AgentStep,
    target_comp: Option<&AgentComponent>,
) -> AgentStepResult {
    let pairs: Vec<(String, Value)> = if step.args.len() == 1
        && let Some(obj) = step.args[0].as_object()
        && !obj.is_empty()
    {
        obj.iter().map(|(k, v)| (k.clone(), v.clone())).collect()
    } else if step.args.len() == 2
        && let Some(key) = step.args[0].as_str()
    {
        vec![(key.to_string(), step.args[1].clone())]
    } else {
        return AgentStepResult::failure(
            &step.r#ref,
            &step.action,
            AgentErrorCode::Other("invalid-expect-args".to_string()),
        )
        .with_detail("expect requires { key: expected } or [key, expected]");
    };

    let Some(comp) = target_comp else {
        if pairs.len() == 1 && pairs[0].0 == "visible" && pairs[0].1 == Value::Bool(false) {
            return AgentStepResult::success(&step.r#ref, &step.action);
        }
        return AgentStepResult::failure(&step.r#ref, &step.action, AgentErrorCode::NotFound);
    };

    let comp_val = serde_json::to_value(comp).unwrap_or(Value::Null);
    let obj = comp_val.as_object();
    for (key, expected) in &pairs {
        let actual = match key.as_str() {
            "visible" => Value::Bool(comp.off_page != Some(true)),
            "disabled" => obj
                .and_then(|m| m.get("disabled"))
                .cloned()
                .unwrap_or(Value::Bool(false)),
            "pending" => obj
                .and_then(|m| m.get("pending"))
                .cloned()
                .unwrap_or(Value::Bool(false)),
            "offPage" => Value::Bool(comp.off_page == Some(true)),
            other => obj
                .and_then(|m| m.get(other))
                .cloned()
                .unwrap_or(Value::Null),
        };
        if actual != *expected {
            return AgentStepResult::failure(
                &comp.r#ref,
                &step.action,
                AgentErrorCode::ExpectationFailed,
            )
            .with_detail(format!("Expected {key}={expected}, got {actual}"));
        }
    }

    AgentStepResult::success(&comp.r#ref, &step.action)
}

fn filter_items(items: Vec<AgentItem>, needle: Option<&str>) -> Vec<AgentItem> {
    match needle {
        Some(n) => items
            .into_iter()
            .filter(|item| {
                item.label.to_lowercase().contains(n) || item.value.to_lowercase().contains(n)
            })
            .collect(),
        None => items,
    }
}
