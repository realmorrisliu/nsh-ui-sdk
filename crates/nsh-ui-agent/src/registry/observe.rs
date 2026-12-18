#![forbid(unsafe_code)]

use std::collections::BTreeMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use serde_json::Value;

use super::descriptors::with_source;
use super::snapshot::{is_hidden, is_secret, non_empty_opt, read_label, read_raw_state};
use super::{
    ACTIVE_BATCH_CHANGES, AgentRegistry, DELIVERING_TO_OBSERVERS, LiveEntry, ObserveGuard,
    ObserveSubscription,
};
use crate::guard::{is_redacted_field, redact_value};
use crate::types::{ChangeSource, ObserveOptions, ObservedChange, REDACTED};

impl AgentRegistry {
    /// Emits a state transition event for the registered component with `id`.
    ///
    /// Hidden components never emit events; secret components have both `value`
    /// and `previous` replaced with `"[redacted]"`.
    pub fn emit_change(
        &self,
        id: &str,
        key: impl Into<String>,
        value: Value,
        previous: Value,
        reason: impl Into<String>,
        source: ChangeSource,
    ) {
        self.emit_change_internal(id, None, key, value, previous, reason, source, false);
    }

    /// Emits a state transition event ONLY if `id` is still live with the exact registration `token`.
    #[allow(clippy::too_many_arguments)]
    pub fn emit_change_for_registration(
        &self,
        id: &str,
        token: u64,
        key: impl Into<String>,
        value: Value,
        previous: Value,
        reason: impl Into<String>,
        source: ChangeSource,
    ) {
        self.emit_change_internal(id, Some(token), key, value, previous, reason, source, false);
    }

    #[allow(clippy::too_many_arguments)]
    fn emit_change_internal(
        &self,
        id: &str,
        expected_token: Option<u64>,
        key: impl Into<String>,
        value: Value,
        previous: Value,
        reason: impl Into<String>,
        source: ChangeSource,
        force_secret: bool,
    ) {
        let reg_id = self.instance_id();
        let from_observer = DELIVERING_TO_OBSERVERS.with(|c| c.get() > 0);
        let has_batch = !from_observer
            && ACTIVE_BATCH_CHANGES.with(|slot| {
                slot.borrow()
                    .as_ref()
                    .is_some_and(|(col_reg_id, _)| *col_reg_id == reg_id)
            });

        let (entry, subs) = {
            let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            let Some(entry) = inner.entries_by_id.get(id) else {
                return;
            };
            if let Some(tok) = expected_token
                && entry.token != tok
            {
                return;
            }
            inner.change_seq += 1;
            let seq = inner.change_seq;
            if let Some(slot) = inner.last_change_by_id.get_mut(id) {
                *slot = seq;
            } else {
                inner.last_change_by_id.insert(id.to_string(), seq);
            }
            if inner.subscriptions.is_empty() && !has_batch {
                return;
            }
            let Some(entry) = inner.entries_by_id.get(id).cloned() else {
                return;
            };
            (entry, inner.subscriptions.clone())
        };

        if is_hidden(&entry) {
            return;
        }

        let raw_state = read_raw_state(&entry);
        let secret = force_secret || is_secret(&entry, &raw_state);
        let change = ObservedChange {
            r#ref: entry.r#ref.clone(),
            component: entry.component.clone(),
            id: entry.id.clone(),
            label: read_label(&entry),
            section: non_empty_opt(entry.scope.section.as_deref()),
            key: key.into(),
            value: redact_value(value, secret),
            previous: redact_value(previous, secret),
            reason: reason.into(),
            source,
        };
        debug_assert!(
            !secret
                || (change.value == Value::String(REDACTED.to_string())
                    && change.previous == Value::String(REDACTED.to_string())),
            "secret observe events must redact both value and previous"
        );

        if has_batch {
            ACTIVE_BATCH_CHANGES.with(|slot| {
                if let Some((col_reg_id, list)) = slot.borrow_mut().as_mut()
                    && *col_reg_id == reg_id
                {
                    list.push(change.clone());
                }
            });
        }

        if subs.is_empty() {
            return;
        }

        struct ObserverDepthGuard;
        impl Drop for ObserverDepthGuard {
            fn drop(&mut self) {
                DELIVERING_TO_OBSERVERS.with(|c| c.set(c.get().saturating_sub(1)));
            }
        }
        DELIVERING_TO_OBSERVERS.with(|c| c.set(c.get() + 1));
        let _obs_guard = ObserverDepthGuard;
        with_source(ChangeSource::Programmatic, || {
            for sub in subs {
                if matches_observe_options(&change, &sub.options) {
                    (sub.listener)(&change);
                }
            }
        });
    }

    /// Records a commit event on component `id` for settle verification.
    pub fn emit_commit(&self, id: &str) {
        let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        if inner.entries_by_id.contains_key(id) {
            inner.commit_seq += 1;
            let seq = inner.commit_seq;
            inner.last_commit_by_id.insert(id.to_string(), seq);
        }
    }

    /// Subscribes to [`ObservedChange`] transitions matching `options`.
    ///
    /// Dropping the returned [`ObserveGuard`] automatically unsubscribes.
    pub fn observe<F>(&self, listener: F, options: ObserveOptions) -> ObserveGuard
    where
        F: Fn(&ObservedChange) + Send + Sync + 'static,
    {
        let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        let sub_id = inner.next_sub_id;
        inner.next_sub_id += 1;
        inner.subscriptions.push(ObserveSubscription {
            id: sub_id,
            options,
            listener: Arc::new(listener),
        });
        ObserveGuard {
            registry: self.clone(),
            sub_id,
            active: true,
        }
    }

    pub(super) fn remove_subscription(&self, sub_id: u64) {
        let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        inner.subscriptions.retain(|sub| sub.id != sub_id);
    }

    pub(super) fn emit_auto_observe_diff(
        &self,
        entry: &LiveEntry,
        before_state: &BTreeMap<String, Value>,
        before_change: u64,
        mutated_key: Option<&str>,
    ) {
        if !entry.auto_observe || is_hidden(entry) {
            return;
        }
        let after_change = {
            let inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            inner.last_change_by_id.get(&entry.id).copied().unwrap_or(0)
        };
        if after_change != before_change {
            return;
        }
        let after_state = read_raw_state(entry);
        let secret_event = is_secret(entry, before_state) || is_secret(entry, &after_state);
        let mut keys: Vec<String> = before_state
            .keys()
            .chain(after_state.keys())
            .cloned()
            .collect();
        if let Some(mk) = mutated_key {
            keys.push(mk.to_string());
        }
        keys.sort();
        keys.dedup();
        let normalize = |k: &str, v: Option<&Value>| -> Value {
            match k {
                "pending" | "disabled" => Value::Bool(v == Some(&Value::Bool(true))),
                "error" => match v.and_then(Value::as_str).filter(|s| !s.is_empty()) {
                    Some(msg) => Value::String(msg.to_string()),
                    None => Value::Null,
                },
                _ => v.cloned().unwrap_or(Value::Null),
            }
        };
        for key in keys {
            // For `secret` controls, never compare raw before/after values on redacted
            // fields (which would leak an equality oracle). Emit a uniform redacted event
            // unconditionally for the targeted redacted key and skip other redacted keys.
            if secret_event && is_redacted_field(&key) {
                if mutated_key == Some(key.as_str()) {
                    self.emit_change_internal(
                        &entry.id,
                        Some(entry.token),
                        key,
                        Value::String(REDACTED.to_string()),
                        Value::String(REDACTED.to_string()),
                        "agent-action",
                        ChangeSource::Agent,
                        true,
                    );
                }
                continue;
            }
            let prev = normalize(&key, before_state.get(&key));
            let next = normalize(&key, after_state.get(&key));
            if prev != next {
                self.emit_change_internal(
                    &entry.id,
                    Some(entry.token),
                    key,
                    next,
                    prev,
                    "agent-action",
                    ChangeSource::Agent,
                    secret_event,
                );
            }
        }
    }
}

fn matches_observe_options(change: &ObservedChange, opts: &ObserveOptions) -> bool {
    if let Some(ref_filter) = opts.r#ref.as_deref().filter(|s| !s.is_empty())
        && change.r#ref != ref_filter
    {
        return false;
    }
    if let Some(comp_filter) = opts.component.as_deref().filter(|s| !s.is_empty())
        && change.component.to_lowercase() != comp_filter.trim().to_lowercase()
    {
        return false;
    }
    if let Some(sec_filter) = opts.section.as_deref().filter(|s| !s.is_empty()) {
        let needle = sec_filter.trim().to_lowercase();
        let matches = change
            .section
            .as_deref()
            .is_some_and(|s| s.to_lowercase().contains(&needle));
        if !matches {
            return false;
        }
    }
    true
}

static MONOTONIC_WALL_SECS: AtomicU64 = AtomicU64::new(0);

pub(super) fn now_unix_secs() -> u64 {
    let wall = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    MONOTONIC_WALL_SECS
        .fetch_max(wall, Ordering::Relaxed)
        .max(wall)
}
