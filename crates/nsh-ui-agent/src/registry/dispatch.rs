#![forbid(unsafe_code)]

use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::Arc;

use serde_json::Value;

use super::descriptors::{ActionContext, ActionOutcome, SettleHook, with_source};
use super::off_page::{
    TargetMatch, resolve_live_target, resolve_off_page_target, same_reveal_chain,
    snapshot_reveal_chain,
};
use super::snapshot::{
    effective_confirm, evaluate_expect_step, is_disabled, is_hidden, is_reserved_component_field,
    is_secret, list_actions, non_empty_opt, read_items, read_label, read_raw_state,
    serialize_entry,
};
use super::{
    ACTIVE_BATCH_CHANGES, ActOptions, AgentRegistry, DELIVERING_TO_OBSERVERS, LiveEntry,
    is_cancelled,
};
use crate::guard::{
    AgentActionRequest, is_redacted_field, redact_value, resolve_action_synonym,
    resolve_closed_item_value, validate_closed_item,
};
use crate::presence::{
    AgentPresenceEvent, AgentPresencePhase, current_agent_actor, format_presence_detail,
};
use crate::types::{AgentErrorCode, AgentStep, AgentStepResult, ChangeSource, ObservedChange};
use crate::wire::ActResult;

impl AgentRegistry {
    /// Executes semantic action steps sequentially with guardrails, synonyms,
    /// `expect` assertions, automatic `offPage`/`reveals` expansion, and fail-fast semantics.
    pub fn act(
        &self,
        steps: &[AgentStep],
        allow: Option<&dyn Fn(&AgentActionRequest) -> bool>,
    ) -> Vec<AgentStepResult> {
        self.act_with_options(
            steps,
            ActOptions {
                allow,
                allow_decision: None,
                settle: None,
                cancel: None,
                continue_on_error: false,
            },
        )
    }

    /// Executes semantic action steps sequentially with custom [`ActOptions`] (including
    /// optional `allow_decision`, `settle` hook, and `continue_on_error`).
    pub fn act_with_options(
        &self,
        steps: &[AgentStep],
        options: ActOptions<'_>,
    ) -> Vec<AgentStepResult> {
        self.act_batch(steps, options).results
    }

    /// Executes semantic action steps sequentially and returns the full [`ActResult`]
    /// summary (`ok`, `stopped_at`, `appeared`, `changes`, and `results`).
    pub fn act_batch(&self, steps: &[AgentStep], options: ActOptions<'_>) -> ActResult {
        #[cfg(feature = "tracing")]
        let started = std::time::Instant::now();

        let initial_refs: HashSet<String> = {
            let inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            inner.live_order.iter().cloned().collect()
        };

        struct BatchChangesGuard {
            prev: Option<(u64, Vec<ObservedChange>)>,
            prev_obs_depth: usize,
            finished: bool,
        }
        impl BatchChangesGuard {
            fn enter(reg_id: u64) -> Self {
                let prev_obs_depth = DELIVERING_TO_OBSERVERS.with(|c| c.replace(0));
                let prev = ACTIVE_BATCH_CHANGES
                    .with(|slot| slot.borrow_mut().replace((reg_id, Vec::new())));
                Self {
                    prev,
                    prev_obs_depth,
                    finished: false,
                }
            }
            fn finish(mut self) -> Vec<ObservedChange> {
                self.finished = true;
                let taken = ACTIVE_BATCH_CHANGES
                    .with(|slot| std::mem::replace(&mut *slot.borrow_mut(), self.prev.take()));
                DELIVERING_TO_OBSERVERS.with(|c| c.set(self.prev_obs_depth));
                taken.map(|(_, ch)| ch).unwrap_or_default()
            }
        }
        impl Drop for BatchChangesGuard {
            fn drop(&mut self) {
                if self.finished {
                    return;
                }
                let prev = self.prev.take();
                ACTIVE_BATCH_CHANGES.with(|slot| {
                    *slot.borrow_mut() = prev;
                });
                DELIVERING_TO_OBSERVERS.with(|c| c.set(self.prev_obs_depth));
            }
        }

        type VisibleRawMap = HashMap<String, (Arc<LiveEntry>, BTreeMap<String, Value>, bool)>;
        let snapshot_visible_raw = || -> VisibleRawMap {
            let entries = {
                let inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
                inner.snapshot_live_entries()
            };
            let mut out = HashMap::with_capacity(entries.len());
            for e in entries {
                if is_hidden(&e) {
                    continue;
                }
                let raw = read_raw_state(&e);
                let sec = is_secret(&e, &raw);
                out.insert(e.r#ref.clone(), (e, raw, sec));
            }
            out
        };

        let collector = BatchChangesGuard::enter(self.instance_id());
        let mut results = Vec::with_capacity(steps.len());
        let mut stopped_at = None;

        for (idx, step) in steps.iter().enumerate() {
            if is_cancelled(&options) {
                results.push(
                    AgentStepResult::failure(&step.r#ref, &step.action, AgentErrorCode::Canceled)
                        .with_detail("Canceled"),
                );
                stopped_at = Some(idx);
                break;
            }
            // Read-only `expect` assertions never mutate state; skip full-registry
            // before/after diff snapshots so periodic `nsh_wait` checks stay O(1).
            if step.action == "expect" {
                let result = self.execute_step(step, &options);
                let failed = !result.ok;
                results.push(result);
                if failed && !options.continue_on_error {
                    stopped_at = Some(idx);
                    break;
                }
                continue;
            }
            let before_visible = snapshot_visible_raw();
            let step_change_start = ACTIVE_BATCH_CHANGES.with(|slot| {
                slot.borrow()
                    .as_ref()
                    .map(|(_, list)| list.len())
                    .unwrap_or(0)
            });
            let result = self.execute_step(step, &options);
            let failed = !result.ok;
            results.push(result);

            // Synthesize redacted deltas for any visible sibling control whose state changed
            // silently during this step without emitting an explicit observe event.
            let after_visible = snapshot_visible_raw();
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
            let reg_id = self.instance_id();
            ACTIVE_BATCH_CHANGES.with(|slot| {
                let mut guard = slot.borrow_mut();
                let Some((col_reg_id, list)) = guard.as_mut() else {
                    return;
                };
                if *col_reg_id != reg_id {
                    return;
                }
                for (ref_id, (entry, after_raw, after_sec)) in &after_visible {
                    let Some((_, before_raw, before_sec)) = before_visible.get(ref_id) else {
                        continue;
                    };
                    let secret_event = *before_sec || *after_sec;
                    let mut keys: Vec<&String> =
                        before_raw.keys().chain(after_raw.keys()).collect();
                    keys.sort();
                    keys.dedup();
                    for key in keys {
                        if is_reserved_component_field(key) {
                            continue;
                        }
                        // Never compare raw secret values in silent diff synthesis so a
                        // guessed write cannot use `ActResult.changes` as an equality oracle.
                        if secret_event && is_redacted_field(key) {
                            continue;
                        }
                        if list[step_change_start..]
                            .iter()
                            .any(|ev| ev.r#ref == *ref_id && ev.key == *key)
                        {
                            continue;
                        }
                        let prev = normalize(key, before_raw.get(key));
                        let next = normalize(key, after_raw.get(key));
                        if prev == next {
                            continue;
                        }
                        list.push(ObservedChange {
                            r#ref: entry.r#ref.clone(),
                            component: entry.component.clone(),
                            id: entry.id.clone(),
                            label: read_label(entry),
                            section: non_empty_opt(entry.scope.section.as_deref()),
                            key: key.clone(),
                            value: redact_value(next, secret_event),
                            previous: redact_value(prev, secret_event),
                            reason: "agent-action".to_string(),
                            source: ChangeSource::Agent,
                        });
                    }
                }
            });

            if failed && !options.continue_on_error {
                stopped_at = Some(idx);
                break;
            }
        }

        let changes = collector.finish();
        let appeared: Vec<String> = {
            let inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            inner
                .live_order
                .iter()
                .filter(|r| !initial_refs.contains(*r))
                .cloned()
                .collect()
        };

        let ok = results.iter().all(|r| r.ok);
        #[cfg(feature = "tracing")]
        tracing::debug!(
            target: "nsh_ui_agent::registry",
            steps = steps.len(),
            executed = results.len(),
            ok,
            elapsed_us = started.elapsed().as_micros() as u64,
            "completed act batch"
        );
        ActResult {
            ok,
            stopped_at,
            appeared,
            changes,
            changes_truncated: None,
            results,
        }
    }

    pub(super) fn run_settle(&self, options: &ActOptions<'_>) {
        #[cfg(feature = "tracing")]
        let started = std::time::Instant::now();

        if let Some(settle) = options.settle {
            settle();
        }
        let (registry_hook, listeners): (Option<SettleHook>, Vec<SettleHook>) = {
            let inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            (
                inner.settle_hook.clone(),
                inner
                    .settle_listeners
                    .iter()
                    .map(|(_, hook)| Arc::clone(hook))
                    .collect(),
            )
        };
        #[cfg(feature = "tracing")]
        let listener_count = listeners.len();
        if let Some(hook) = registry_hook {
            hook();
        }
        for listener in listeners {
            listener();
        }

        #[cfg(feature = "tracing")]
        tracing::trace!(
            target: "nsh_ui_agent::registry",
            listener_count,
            elapsed_us = started.elapsed().as_micros() as u64,
            "settled reactive updates"
        );
    }

    fn execute_step(&self, step: &AgentStep, options: &ActOptions<'_>) -> AgentStepResult {
        let row_filter = non_empty_opt(step.row.as_deref());
        let (
            live_entries,
            off_page_entries,
            two_phase_enabled,
            confirm_ttl,
            confirm_hook,
            host_approval_hook,
        ) = {
            let inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            (
                inner.snapshot_live_entries(),
                inner.snapshot_off_page_entries(),
                inner.two_phase_confirm,
                inner.confirm_token_ttl,
                inner.confirm_request_hook.clone(),
                inner.host_approval_hook.clone(),
            )
        };

        let mut live_entry =
            match resolve_live_target(&live_entries, &step.r#ref, row_filter.as_deref()) {
                TargetMatch::Found(e) => Some(e),
                TargetMatch::Ambiguous(detail) => {
                    return AgentStepResult::failure(
                        &step.r#ref,
                        &step.action,
                        AgentErrorCode::Ambiguous,
                    )
                    .with_detail(detail);
                }
                TargetMatch::NotFound => None,
            };

        let off_page_entry = if live_entry.is_none() {
            match resolve_off_page_target(&off_page_entries, &step.r#ref, row_filter.as_deref()) {
                TargetMatch::Found(e) => Some(e.clone()),
                TargetMatch::Ambiguous(detail) => {
                    return AgentStepResult::failure(
                        &step.r#ref,
                        &step.action,
                        AgentErrorCode::Ambiguous,
                    )
                    .with_detail(detail);
                }
                TargetMatch::NotFound => None,
            }
        } else {
            None
        };

        if step.action == "expect" {
            let target_comp = if let Some(entry) = &live_entry {
                Some(serialize_entry(entry))
            } else {
                off_page_entry.as_ref().map(|off| off.snapshot.clone())
            };
            return evaluate_expect_step(step, target_comp.as_ref());
        }

        // Stage 2: Extract target metadata and check disabled.
        let (
            target_ref,
            target_component,
            target_label,
            target_section,
            target_row,
            target_confirm,
            target_disabled,
            available_actions,
            current_state,
            target_items,
            target_closed,
        ) = if let Some(entry) = &live_entry {
            let raw_state = read_raw_state(entry);
            let disabled = is_disabled(entry, &raw_state);
            let actions = if disabled {
                Vec::new()
            } else {
                list_actions(entry)
            };
            (
                entry.r#ref.clone(),
                entry.component.clone(),
                read_label(entry),
                non_empty_opt(entry.scope.section.as_deref()),
                non_empty_opt(entry.scope.row.as_deref()),
                effective_confirm(entry),
                disabled,
                actions,
                raw_state,
                read_items(entry),
                entry.closed,
            )
        } else if let Some(off) = off_page_entry.as_ref() {
            (
                off.r#ref.clone(),
                off.component.clone(),
                off.label.clone(),
                off.section.clone(),
                off.row.clone(),
                off.confirm.clone(),
                off.disabled,
                off.snapshot.actions.clone(),
                off.snapshot.state.clone(),
                off.items.clone(),
                off.closed,
            )
        } else {
            return AgentStepResult::failure(&step.r#ref, &step.action, AgentErrorCode::NotFound);
        };

        if target_disabled {
            return AgentStepResult::failure(&target_ref, &step.action, AgentErrorCode::Disabled);
        }

        // Stage 3: Action & synonym resolution.
        let mut resolved = match resolve_action_synonym(
            &step.action,
            &step.args,
            &available_actions,
            &current_state,
        ) {
            Some(r) => r,
            None => {
                return AgentStepResult::failure(
                    &target_ref,
                    &step.action,
                    AgentErrorCode::UnsupportedAction,
                );
            }
        };

        // Stage 4: Closed-option validation.
        if let Some(err) = validate_closed_item(
            target_closed,
            target_items.as_deref(),
            &resolved.action,
            &resolved.args,
        ) {
            return AgentStepResult::failure(&target_ref, &step.action, err);
        }

        let mut auth_args = resolved.args.clone();
        if target_closed
            && (resolved.action == "setValue" || resolved.action == "select")
            && let Some(canonical) =
                resolve_closed_item_value(target_items.as_deref(), auth_args.first())
            && !auth_args.is_empty()
        {
            auth_args[0] = Value::String(canonical);
        }

        // Stage 5: Authorization, single-use confirmToken, & host out-of-band approval
        // (BEFORE expanding revealers!).
        let auth_req = AgentActionRequest {
            r#ref: target_ref.clone(),
            component: target_component,
            label: target_label,
            section: target_section,
            action: resolved.action.clone(),
            args: auth_args,
            confirm: target_confirm,
        };

        let approval_bound = match self.authorize_step_request(
            &target_ref,
            target_row.as_deref(),
            step,
            &auth_req,
            options,
            two_phase_enabled,
            confirm_ttl,
            &confirm_hook,
            &host_approval_hook,
        ) {
            Ok(bound) => bound,
            Err(res) => return res,
        };

        // Stage 6: Auto-expand offPage revealer chain outermost -> innermost.
        if live_entry.is_none()
            && let Some(off) = &off_page_entry
        {
            if !self.expand_reveal_chain(&off.reveal_chain, options) {
                if is_cancelled(options) {
                    return AgentStepResult::failure(
                        &off.r#ref,
                        &step.action,
                        AgentErrorCode::Canceled,
                    )
                    .with_detail("Canceled");
                }
                return AgentStepResult::failure(
                    &off.r#ref,
                    &step.action,
                    AgentErrorCode::NotFound,
                );
            }

            // Re-resolve live entry (reclaimed ref first, then identity + reveal chain fallback).
            let (fresh_live, fresh_off) = {
                let inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
                (
                    inner.snapshot_live_entries(),
                    inner.snapshot_off_page_entries(),
                )
            };

            let mut re_resolved = fresh_live
                .iter()
                .find(|e| e.r#ref == off.r#ref && !is_hidden(e))
                .cloned();

            if re_resolved.is_none() {
                for candidate in &fresh_live {
                    if is_hidden(candidate) || candidate.component != off.component {
                        continue;
                    }
                    let cand_label = read_label(candidate);
                    let cand_section = non_empty_opt(candidate.scope.section.as_deref());
                    if cand_label == off.label && cand_section == off.section {
                        let cand_chain =
                            snapshot_reveal_chain(&candidate.scope, &fresh_live, &fresh_off);
                        if same_reveal_chain(&cand_chain, &off.reveal_chain) {
                            let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
                            inner.remove_off_page(&off.r#ref);
                            re_resolved = Some(Arc::clone(candidate));
                            break;
                        }
                    }
                }
            }

            let Some(mounted) = re_resolved else {
                return AgentStepResult::failure(
                    &off.r#ref,
                    &step.action,
                    AgentErrorCode::NotFound,
                );
            };

            let live_state = read_raw_state(&mounted);
            if is_disabled(&mounted, &live_state) {
                return AgentStepResult::failure(
                    &mounted.r#ref,
                    &step.action,
                    AgentErrorCode::Disabled,
                );
            }

            // Re-resolve against live state (e.g. `toggle` flips actual live boolean state).
            let live_actions = list_actions(&mounted);
            resolved = match resolve_action_synonym(
                &step.action,
                &step.args,
                &live_actions,
                &live_state,
            ) {
                Some(r) => r,
                None => {
                    return AgentStepResult::failure(
                        &mounted.r#ref,
                        &step.action,
                        AgentErrorCode::UnsupportedAction,
                    );
                }
            };

            live_entry = Some(mounted);
        }

        let Some(entry) = live_entry else {
            return AgentStepResult::failure(&target_ref, &step.action, AgentErrorCode::NotFound);
        };
        let live_items = read_items(&entry);
        let mut final_args = resolved.args.clone();
        if let Some(err) = validate_closed_item(
            entry.closed,
            live_items.as_deref(),
            &resolved.action,
            &final_args,
        ) {
            return AgentStepResult::failure(&entry.r#ref, &step.action, err);
        }
        if entry.closed
            && (resolved.action == "setValue" || resolved.action == "select")
            && let Some(canonical) =
                resolve_closed_item_value(live_items.as_deref(), final_args.first())
            && !final_args.is_empty()
        {
            final_args[0] = Value::String(canonical);
        }

        // Revalidate live target identity & confirm requirement after offPage reveal so
        // an approved request cannot drift to a different action, args, label, or confirm prompt.
        let live_confirm = effective_confirm(&entry);
        if approval_bound {
            let live_label = read_label(&entry);
            let live_section = non_empty_opt(entry.scope.section.as_deref());
            let live_row = non_empty_opt(entry.scope.row.as_deref());
            if entry.r#ref != auth_req.r#ref
                || entry.component != auth_req.component
                || live_label != auth_req.label
                || live_section != auth_req.section
                || live_row != target_row
                || resolved.action != auth_req.action
                || serde_json::to_vec(&final_args).ok() != serde_json::to_vec(&auth_req.args).ok()
                || live_confirm != auth_req.confirm
            {
                return AgentStepResult::failure(
                    &entry.r#ref,
                    &step.action,
                    AgentErrorCode::ConfirmationDenied,
                )
                .with_detail(
                    "Live control state changed after approval; fresh confirmation required",
                );
            }
        } else if live_confirm.is_some() && live_confirm != auth_req.confirm {
            return AgentStepResult::failure(
                &entry.r#ref,
                &step.action,
                AgentErrorCode::ConfirmationDenied,
            )
            .with_detail("Control gained or changed confirmation requirement after reveal");
        }

        // Stage 7: Capture pre-action state and invoke under source = "agent".
        let before_state = read_raw_state(&entry);
        let before_version = entry.version.as_ref().map(|f| f());
        let (before_commit, before_change) = {
            let inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            (
                inner.last_commit_by_id.get(&entry.id).copied().unwrap_or(0),
                inner.last_change_by_id.get(&entry.id).copied().unwrap_or(0),
            )
        };

        let mutation = infer_state_mutation(&resolved.action, &final_args, &before_state, &entry);

        let handler = entry
            .actions
            .iter()
            .find(|(name, _)| name == &resolved.action)
            .map(|(_, h)| h.clone());

        let Some(handler) = handler else {
            return AgentStepResult::failure(
                &entry.r#ref,
                &step.action,
                AgentErrorCode::UnsupportedAction,
            );
        };

        let ctx = ActionContext {
            registry: self.clone(),
            r#ref: entry.r#ref.clone(),
            id: entry.id.clone(),
        };
        let presence_template = if !is_hidden(&entry) && self.has_presence_sinks() {
            let secret_ctrl = is_secret(&entry, &before_state);
            let detail = format_presence_detail(&resolved.action, &final_args, secret_ctrl);
            let event = AgentPresenceEvent {
                actor: current_agent_actor().unwrap_or_default(),
                target_ref: Some(entry.r#ref.clone()),
                control_id: Some(entry.id.clone()),
                label: read_label(&entry),
                section: non_empty_opt(entry.scope.section.as_deref()),
                action: resolved.action.clone(),
                detail,
                phase: AgentPresencePhase::Acting,
                secret: secret_ctrl,
                seq: 0,
            };
            self.emit_presence(event.clone());
            Some(event)
        } else {
            None
        };
        let outcome = with_source(ChangeSource::Agent, || handler.invoke(&ctx, &final_args));

        let mut ok = true;
        let mut is_pending = false;
        let mut error = None;
        match outcome {
            ActionOutcome::Ok => {}
            ActionOutcome::Pending => {
                is_pending = true;
            }
            ActionOutcome::Canceled => {
                ok = false;
                error = Some(AgentErrorCode::Canceled);
            }
            ActionOutcome::Error(msg) => {
                ok = false;
                error = Some(AgentErrorCode::Other(msg));
            }
        }

        // Stage 8: Settle, verify & auto-observe.
        if ok {
            self.run_settle(options);

            let (still_mounted, after_commit, after_change) = {
                let inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
                let mounted = inner
                    .entries_by_id
                    .get(&entry.id)
                    .is_some_and(|e| e.token == entry.token);
                let commit = inner.last_commit_by_id.get(&entry.id).copied().unwrap_or(0);
                let change = inner.last_change_by_id.get(&entry.id).copied().unwrap_or(0);
                (mounted, commit, change)
            };

            if !is_pending
                && mutation.verifiable
                && (!mutation.is_idempotent || mutation.expect_cleared)
                && still_mounted
            {
                let after_state = read_raw_state(&entry);
                let took = if mutation.expect_cleared {
                    after_state.get("value").is_none_or(Value::is_null)
                } else {
                    let after_version = entry.version.as_ref().map(|f| f());
                    let state_changed = match mutation.key.as_deref() {
                        Some(key) => after_state.get(key) != before_state.get(key),
                        None => after_state != before_state || after_version != before_version,
                    };
                    let is_controlled = mutation
                        .key
                        .as_deref()
                        .is_some_and(|k| entry.controlled_keys.iter().any(|ck| ck == k));
                    if is_controlled {
                        state_changed
                    } else {
                        state_changed
                            || after_commit != before_commit
                            || after_change != before_change
                    }
                };
                if !took {
                    ok = false;
                    error = Some(AgentErrorCode::DidNotTake);
                }
            }

            if ok && !is_pending && still_mounted {
                self.emit_auto_observe_diff(
                    &entry,
                    &before_state,
                    before_change,
                    mutation.key.as_deref(),
                );
            }
        }

        let step_state = if ok {
            let mounted = {
                let inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
                inner
                    .entries_by_id
                    .get(&entry.id)
                    .is_some_and(|e| e.token == entry.token)
            };
            if mounted {
                let comp = serialize_entry(&entry);
                if comp.state.is_empty() {
                    None
                } else {
                    Some(comp.state)
                }
            } else {
                None
            }
        } else {
            None
        };

        if let Some(mut settled) = presence_template {
            settled.phase = AgentPresencePhase::Settled;
            settled.seq = 0;
            self.emit_presence(settled);
        }

        AgentStepResult {
            ok,
            r#ref: entry.r#ref.clone(),
            action: step.action.clone(),
            error,
            detail: None,
            confirm_token: None,
            approval_id: None,
            state: step_state,
        }
    }
}

struct MutationCheck {
    verifiable: bool,
    key: Option<String>,
    is_idempotent: bool,
    expect_cleared: bool,
}

fn extract_setter_key(action: &str) -> Option<String> {
    let rest = action.strip_prefix("set")?;
    let mut chars = rest.chars();
    let first = chars.next()?;
    if !first.is_ascii_uppercase() {
        return None;
    }
    let mut key = String::with_capacity(rest.len());
    key.push(first.to_ascii_lowercase());
    key.push_str(chars.as_str());
    Some(key)
}

fn infer_state_mutation(
    resolved_action: &str,
    final_args: &[Value],
    before_state: &BTreeMap<String, Value>,
    entry: &LiveEntry,
) -> MutationCheck {
    let check = infer_state_mutation_inner(resolved_action, final_args, before_state, entry);
    // Never compare caller arguments against a `secret` control's raw value (`is_idempotent`
    // or `did-not-take` would act as a brute-force value-guessing oracle).
    if is_secret(entry, before_state) && check.key.as_deref().is_some_and(is_redacted_field) {
        return MutationCheck {
            verifiable: false,
            key: check.key,
            is_idempotent: false,
            expect_cleared: false,
        };
    }
    check
}

fn infer_state_mutation_inner(
    resolved_action: &str,
    final_args: &[Value],
    before_state: &BTreeMap<String, Value>,
    entry: &LiveEntry,
) -> MutationCheck {
    if let Some(key) = extract_setter_key(resolved_action) {
        let is_tracked =
            before_state.contains_key(&key) || entry.controlled_keys.iter().any(|ck| ck == &key);
        if is_tracked {
            let is_idempotent =
                before_state.contains_key(&key) && before_state.get(&key) == final_args.first();
            return MutationCheck {
                verifiable: true,
                key: Some(key),
                is_idempotent,
                expect_cleared: false,
            };
        }
    }

    if resolved_action == "select" && before_state.contains_key("value") {
        return MutationCheck {
            verifiable: true,
            key: Some("value".to_string()),
            is_idempotent: before_state.get("value") == final_args.first(),
            expect_cleared: false,
        };
    }

    if resolved_action == "clearSelection"
        && (before_state.contains_key("value")
            || entry.controlled_keys.iter().any(|ck| ck == "value"))
    {
        return MutationCheck {
            verifiable: true,
            key: Some("value".to_string()),
            is_idempotent: before_state.get("value").is_none_or(Value::is_null),
            expect_cleared: true,
        };
    }

    if matches!(resolved_action, "open" | "show") && before_state.contains_key("open") {
        return MutationCheck {
            verifiable: true,
            key: Some("open".to_string()),
            is_idempotent: before_state.get("open") == Some(&Value::Bool(true)),
            expect_cleared: false,
        };
    }

    if matches!(resolved_action, "close" | "hide") && before_state.contains_key("open") {
        return MutationCheck {
            verifiable: true,
            key: Some("open".to_string()),
            is_idempotent: before_state.get("open") == Some(&Value::Bool(false)),
            expect_cleared: false,
        };
    }

    if resolved_action == "toggle" {
        let key = if before_state.contains_key("open") {
            Some("open")
        } else if before_state.contains_key("checked") {
            Some("checked")
        } else if before_state.contains_key("pressed") {
            Some("pressed")
        } else {
            None
        };
        if let Some(k) = key {
            return MutationCheck {
                verifiable: true,
                key: Some(k.to_string()),
                is_idempotent: false,
                expect_cleared: false,
            };
        }
    }

    if resolved_action == "clear" {
        let key = if before_state.contains_key("value") {
            Some("value")
        } else if before_state.contains_key("query") {
            Some("query")
        } else if before_state.contains_key("values") {
            Some("values")
        } else {
            None
        };
        if let Some(k) = key {
            let is_idempotent = match before_state.get(k) {
                Some(Value::String(s)) => s.is_empty(),
                Some(Value::Null) => true,
                Some(Value::Array(arr)) => arr.is_empty(),
                _ => false,
            };
            return MutationCheck {
                verifiable: true,
                key: Some(k.to_string()),
                is_idempotent,
                expect_cleared: false,
            };
        }
    }

    if resolved_action == "reorder" && before_state.contains_key("order") {
        return MutationCheck {
            verifiable: true,
            key: Some("order".to_string()),
            is_idempotent: before_state.get("order") == final_args.first(),
            expect_cleared: false,
        };
    }

    if matches!(resolved_action, "move" | "moveUp" | "moveDown")
        && let Some(Value::Array(order)) = before_state.get("order")
    {
        let idx = final_args
            .first()
            .and_then(|target| order.iter().position(|item| item == target));
        let is_idempotent = match (resolved_action, idx) {
            ("move", Some(i)) => final_args
                .get(1)
                .and_then(Value::as_u64)
                .is_some_and(|dest| dest as usize == i),
            ("moveUp", Some(0)) => true,
            ("moveDown", Some(i)) => i + 1 == order.len(),
            _ => false,
        };
        return MutationCheck {
            verifiable: true,
            key: Some("order".to_string()),
            is_idempotent,
            expect_cleared: false,
        };
    }

    MutationCheck {
        verifiable: false,
        key: None,
        is_idempotent: false,
        expect_cleared: false,
    }
}
