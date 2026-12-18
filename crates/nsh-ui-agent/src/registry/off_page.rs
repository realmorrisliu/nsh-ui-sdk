#![forbid(unsafe_code)]

use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;

use serde_json::Value;

use super::descriptors::{
    ActionContext, ActionOutcome, OffPageDescriptor, default_actions_for_component, with_source,
};
use super::snapshot::{
    effective_confirm, is_disabled, is_hidden, is_secret, list_actions, non_empty_opt, read_items,
    read_label, read_raw_state, serialize_entry,
};
use super::{
    ActOptions, AgentRegistry, LiveEntry, OffPageEntry, RegistrationGuard, ResolvedRevealLink,
    is_cancelled,
};
use crate::guard::{
    AgentActionRequest, AllowDecision, authorize_action, resolve_action_synonym,
    resolve_closed_item_value, validate_closed_item,
};
use crate::types::{
    AgentComponent, AgentScopeMeta, ChangeSource, MAX_SNAPSHOT_ITEMS, REDACTED, RefId,
};

impl AgentRegistry {
    /// Declares a cold-start `offPage: true` stub for a conditional subtree that has
    /// not mounted yet.
    ///
    /// If a matching live control or matching `offPage` entry is already present,
    /// returns a passive guard preserving the existing `ref`. When the real control
    /// later mounts under a matching reveal chain, it reclaims the declared `ref`.
    pub fn declare_off_page(&self, descriptor: OffPageDescriptor) -> RegistrationGuard {
        let initial_label = descriptor.label.clone().filter(|s| !s.is_empty());

        let (live_snapshot, off_page_snapshot) = {
            let inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            (
                inner.snapshot_live_entries(),
                inner.snapshot_off_page_entries(),
            )
        };

        let reveal_chain =
            snapshot_reveal_chain(&descriptor.scope, &live_snapshot, &off_page_snapshot);

        // If a live entry already matches, do not shadow or overwrite it.
        if let Some(explicit) = descriptor.id.as_deref()
            && let Some(live) = live_snapshot
                .iter()
                .find(|e| e.explicit_id && e.id == explicit)
        {
            return RegistrationGuard {
                registry: self.clone(),
                token: 0,
                r#ref: live.r#ref.clone(),
                id: live.id.clone(),
                is_declaration: true,
                active: false,
            };
        }
        if !reveal_chain.is_empty()
            && descriptor.id.is_none()
            && let Some(live) = live_snapshot.iter().find(|e| {
                !e.explicit_id
                    && e.component == descriptor.component
                    && read_label(e) == initial_label
                    && non_empty_opt(e.scope.section.as_deref())
                        == non_empty_opt(descriptor.scope.section.as_deref())
                    && same_reveal_chain(
                        &snapshot_reveal_chain(&e.scope, &live_snapshot, &off_page_snapshot),
                        &reveal_chain,
                    )
            })
        {
            return RegistrationGuard {
                registry: self.clone(),
                token: 0,
                r#ref: live.r#ref.clone(),
                id: live.id.clone(),
                is_declaration: true,
                active: false,
            };
        }

        let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        let explicit_id = descriptor.id.is_some();
        let probe_id = descriptor.id.clone().unwrap_or_default();
        if let Some(existing_ref) = find_matching_off_page(
            &inner.off_page_order,
            &inner.off_page_by_ref,
            &descriptor.component,
            &probe_id,
            explicit_id,
            initial_label.as_deref(),
            descriptor.scope.section.as_deref(),
            &reveal_chain,
        ) {
            let existing_id = inner
                .off_page_by_ref
                .get(&existing_ref)
                .map(|o| o.id.clone())
                .unwrap_or(probe_id);
            return RegistrationGuard {
                registry: self.clone(),
                token: 0,
                r#ref: existing_ref,
                id: existing_id,
                is_declaration: true,
                active: false,
            };
        }

        let token = inner.next_token;
        inner.next_token += 1;

        let id = descriptor.id.unwrap_or_else(|| {
            let n = inner.next_auto_id;
            inner.next_auto_id += 1;
            format!("{}-{n}", descriptor.component)
        });
        let n = inner.next_ref_num;
        inner.next_ref_num += 1;
        let r#ref = RefId::from_seq(n).into_inner();

        let section = non_empty_opt(descriptor.scope.section.as_deref());
        let row = non_empty_opt(descriptor.scope.row.as_deref());
        let secret = descriptor.secret || descriptor.scope.secret == Some(true);
        let confirm = descriptor
            .confirm
            .filter(|s| !s.is_empty())
            .or_else(|| descriptor.scope.confirm.clone());
        let raw_items = if descriptor.items.is_empty() {
            None
        } else {
            Some(descriptor.items)
        };
        let (items_snap, more) = match &raw_items {
            Some(list) if !list.is_empty() => {
                if list.len() > MAX_SNAPSHOT_ITEMS {
                    (
                        Some(list[..MAX_SNAPSHOT_ITEMS].to_vec()),
                        Some(list.len() - MAX_SNAPSHOT_ITEMS),
                    )
                } else {
                    (Some(list.clone()), None)
                }
            }
            _ => (None, None),
        };
        let actions = if descriptor.actions.is_empty() {
            default_actions_for_component(&descriptor.component)
        } else {
            descriptor.actions
        };
        let mut state = BTreeMap::new();
        if secret {
            state.insert("value".to_string(), Value::String(REDACTED.to_string()));
        }

        let snapshot = AgentComponent {
            r#ref: r#ref.clone(),
            component: descriptor.component.clone(),
            label: initial_label.clone(),
            test_id: None,
            section: section.clone(),
            row: row.clone(),
            confirm: confirm.clone(),
            off_page: Some(true),
            reveals: descriptor.reveals.then_some(true),
            items: items_snap,
            more,
            text: None,
            actions,
            state,
        };

        let off_entry = OffPageEntry {
            declared_token: Some(token),
            r#ref: r#ref.clone(),
            id: id.clone(),
            explicit_id,
            component: descriptor.component,
            label: initial_label,
            section,
            row,
            closed: descriptor.closed,
            confirm,
            disabled: false,
            items: raw_items,
            reveal_chain,
            snapshot,
        };
        inner.insert_off_page(off_entry);

        RegistrationGuard {
            registry: self.clone(),
            token,
            r#ref,
            id,
            is_declaration: true,
            active: true,
        }
    }

    pub(super) fn remove_declared_off_page(&self, token: u64, ref_id: &str) {
        let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        let matches = inner
            .off_page_by_ref
            .get(ref_id)
            .is_some_and(|off| off.declared_token == Some(token));
        if matches {
            inner.remove_off_page(ref_id);
        }
    }

    pub(super) fn unregister_entry(&self, token: u64, id: &str, ref_id: &str) {
        let (entry, live_snapshot, off_page_snapshot) = {
            let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            let Some(existing) = inner.entries_by_ref.get(ref_id) else {
                return;
            };
            if existing.token != token {
                return;
            }
            let Some(entry) = inner.entries_by_ref.remove(ref_id) else {
                return;
            };
            inner.live_order.retain(|r| r != ref_id);
            if inner
                .entries_by_id
                .get(id)
                .is_some_and(|e| e.token == token)
            {
                inner.entries_by_id.remove(id);
            }
            inner.last_commit_by_id.remove(id);
            inner.last_change_by_id.remove(id);
            inner.debug_assert_invariants();

            (
                entry,
                inner.snapshot_live_entries(),
                inner.snapshot_off_page_entries(),
            )
        };

        // Evaluate callbacks strictly outside the lock.
        let hidden = is_hidden(&entry);
        let entry_label = read_label(&entry);
        let reveal_chain = snapshot_reveal_chain(&entry.scope, &live_snapshot, &off_page_snapshot);
        let immediate_revealer = reveal_chain.last();
        // Check static secret flags before reading reactive state so full app/runtime
        // teardown never evaluates signal getters when there is no live revealer.
        let static_secret = entry.secret || entry.scope.secret.unwrap_or(false);
        let should_retain = !hidden
            && !static_secret
            && immediate_revealer
                .is_some_and(|link| revealer_exists(link, &live_snapshot, &off_page_snapshot));

        if should_retain {
            let raw_state = read_raw_state(&entry);
            // Also skip `offPage` retention if runtime state marks the control `masked: true`.
            if is_secret(&entry, &raw_state) {
                let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
                inner.purge_off_page_depending_on(&entry.id, &entry.r#ref, entry_label.as_deref());
                return;
            }
            let mut snap = serialize_entry(&entry);
            snap.off_page = Some(true);
            snap.test_id = None;
            let off_entry = OffPageEntry {
                declared_token: None,
                r#ref: entry.r#ref.clone(),
                id: entry.id.clone(),
                explicit_id: entry.explicit_id,
                component: entry.component.clone(),
                label: entry_label.clone(),
                section: non_empty_opt(entry.scope.section.as_deref()),
                row: non_empty_opt(entry.scope.row.as_deref()),
                closed: entry.closed,
                confirm: effective_confirm(&entry),
                disabled: is_disabled(&entry, &raw_state),
                items: read_items(&entry),
                reveal_chain,
                snapshot: snap,
            };

            let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            let revealer_still_alive = off_entry.reveal_chain.last().is_some_and(|link| {
                let id_or_ref_present = link.revealer_id.as_deref().is_some_and(|rid| {
                    inner.entries_by_id.contains_key(rid)
                        || inner.off_page_by_ref.values().any(|o| o.id == rid)
                }) || link.revealer_ref.as_deref().is_some_and(|rref| {
                    inner.entries_by_ref.contains_key(rref)
                        || inner.off_page_by_ref.contains_key(rref)
                });
                if link.revealer_id.is_some() || link.revealer_ref.is_some() {
                    id_or_ref_present
                } else {
                    !inner.entries_by_ref.is_empty() || !inner.off_page_by_ref.is_empty()
                }
            });
            if revealer_still_alive && !inner.entries_by_ref.contains_key(&off_entry.r#ref) {
                inner.insert_off_page(off_entry);
            } else {
                inner.purge_off_page_depending_on(&entry.id, &entry.r#ref, entry_label.as_deref());
            }
        } else {
            let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            inner.purge_off_page_depending_on(&entry.id, &entry.r#ref, entry_label.as_deref());
        }
    }

    pub(super) fn expand_reveal_chain(
        &self,
        chain: &[ResolvedRevealLink],
        options: &ActOptions<'_>,
    ) -> bool {
        for link in chain {
            if is_cancelled(options) {
                return false;
            }
            let live_entries = {
                let inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
                inner.snapshot_live_entries()
            };

            let Some(revealer) = resolve_revealer_live(
                &live_entries,
                link.revealer_target.as_deref(),
                link.revealer_id.as_deref(),
                link.revealer_ref.as_deref(),
            ) else {
                return false;
            };

            let current_state = read_raw_state(&revealer);
            if is_disabled(&revealer, &current_state) {
                return false;
            }

            let reveal_action = link
                .action
                .as_deref()
                .unwrap_or(if link.value.is_boolean() {
                    "setOpen"
                } else {
                    "setValue"
                });

            let available = list_actions(&revealer);
            let Some(mut resolved) = resolve_action_synonym(
                reveal_action,
                std::slice::from_ref(&link.value),
                &available,
                &current_state,
            ) else {
                return false;
            };

            let revealer_items = read_items(&revealer);
            if validate_closed_item(
                revealer.closed,
                revealer_items.as_deref(),
                &resolved.action,
                &resolved.args,
            )
            .is_some()
            {
                return false;
            }
            if revealer.closed
                && (resolved.action == "setValue" || resolved.action == "select")
                && let Some(canonical) =
                    resolve_closed_item_value(revealer_items.as_deref(), resolved.args.first())
                && !resolved.args.is_empty()
            {
                resolved.args[0] = Value::String(canonical);
            }

            let state_key = match resolved.action.as_str() {
                "setOpen" => Some("open"),
                "setValue" => Some("value"),
                _ => None,
            };
            let already_revealed = state_key.is_some_and(|k| {
                current_state.contains_key(k) && current_state.get(k) == resolved.args.first()
            });

            if !already_revealed {
                // Independently authorize every automatic revealer mutation so child
                // credentials never bypass a confirm-gated or policy-restricted revealer.
                let rev_confirm = effective_confirm(&revealer);
                let rev_req = AgentActionRequest {
                    r#ref: revealer.r#ref.clone(),
                    component: revealer.component.clone(),
                    label: read_label(&revealer),
                    section: non_empty_opt(revealer.scope.section.as_deref()),
                    action: resolved.action.clone(),
                    args: resolved.args.clone(),
                    confirm: rev_confirm,
                };
                if let Some(decider) = options.allow_decision {
                    if decider(&rev_req) != AllowDecision::Allow {
                        return false;
                    }
                } else if authorize_action(&rev_req, options.allow).is_err() {
                    return false;
                }

                let Some(handler) = revealer
                    .actions
                    .iter()
                    .find(|(name, _)| name == &resolved.action)
                    .map(|(_, h)| h.clone())
                else {
                    return false;
                };

                let before_change = {
                    let inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
                    inner
                        .last_change_by_id
                        .get(&revealer.id)
                        .copied()
                        .unwrap_or(0)
                };
                let ctx = ActionContext {
                    registry: self.clone(),
                    r#ref: revealer.r#ref.clone(),
                    id: revealer.id.clone(),
                };
                let outcome =
                    with_source(ChangeSource::Agent, || handler.invoke(&ctx, &resolved.args));
                if !matches!(outcome, ActionOutcome::Ok) {
                    return false;
                }
                self.run_settle(options);
                self.emit_auto_observe_diff(&revealer, &current_state, before_change, state_key);
            }
        }
        true
    }
}

pub(super) enum TargetMatch<T> {
    Found(T),
    Ambiguous(String),
    NotFound,
}

fn row_matches(entry_row: Option<&str>, row_filter: Option<&str>) -> bool {
    let Some(filter) = row_filter.map(str::trim).filter(|s| !s.is_empty()) else {
        return true;
    };
    entry_row.is_some_and(|r| r.trim().eq_ignore_ascii_case(filter))
}

fn section_matches_exact(entry_section: Option<&str>, sec_needle: &str) -> bool {
    entry_section.is_some_and(|s| s.trim().eq_ignore_ascii_case(sec_needle))
}

fn section_matches_fuzzy(entry_section: Option<&str>, sec_needle: &str) -> bool {
    let needle = sec_needle.trim().to_lowercase();
    entry_section.is_some_and(|s| {
        let lower = s.trim().to_lowercase();
        lower == needle || lower.ends_with(&format!("> {needle}")) || lower.contains(&needle)
    })
}

fn format_ambiguous_candidates(
    target: &str,
    candidates: impl Iterator<Item = (String, Option<String>, Option<String>)>,
) -> String {
    let desc: Vec<String> = candidates
        .map(|(r, sec, row)| {
            let mut tags = Vec::new();
            if let Some(s) = sec.filter(|s| !s.is_empty()) {
                tags.push(s);
            }
            if let Some(rw) = row.filter(|s| !s.is_empty()) {
                tags.push(format!("row={rw}"));
            }
            if tags.is_empty() {
                r
            } else {
                format!("{r} ({})", tags.join(", "))
            }
        })
        .collect();
    format!("Multiple matches for \"{target}\": {}", desc.join(", "))
}

pub(super) fn resolve_live_target(
    live_entries: &[Arc<LiveEntry>],
    target: &str,
    row_filter: Option<&str>,
) -> TargetMatch<Arc<LiveEntry>> {
    // 1. Exact runtime `ref` match.
    if let Some(by_ref) = live_entries
        .iter()
        .find(|e| e.r#ref == target && !is_hidden(e))
    {
        return TargetMatch::Found(Arc::clone(by_ref));
    }

    // 2. "Section > Label" path targeting.
    if let Some((sec_part, lbl_part)) = target.rsplit_once(" > ") {
        let sec_needle = sec_part.trim().to_lowercase();
        let lbl_needle = lbl_part.trim().to_lowercase();
        if !sec_needle.is_empty() && !lbl_needle.is_empty() {
            let mut matches: Vec<Arc<LiveEntry>> = live_entries
                .iter()
                .filter(|e| {
                    !is_hidden(e)
                        && row_matches(e.scope.row.as_deref(), row_filter)
                        && read_label(e).is_some_and(|l| l.trim().to_lowercase() == lbl_needle)
                        && section_matches_exact(e.scope.section.as_deref(), &sec_needle)
                })
                .cloned()
                .collect();
            if matches.is_empty() {
                matches = live_entries
                    .iter()
                    .filter(|e| {
                        !is_hidden(e)
                            && row_matches(e.scope.row.as_deref(), row_filter)
                            && read_label(e).is_some_and(|l| l.trim().to_lowercase() == lbl_needle)
                            && section_matches_fuzzy(e.scope.section.as_deref(), &sec_needle)
                    })
                    .cloned()
                    .collect();
            }
            if matches.len() > 1 {
                let detail = format_ambiguous_candidates(
                    target,
                    matches.iter().map(|e| {
                        (
                            e.r#ref.clone(),
                            e.scope.section.clone(),
                            e.scope.row.clone(),
                        )
                    }),
                );
                return TargetMatch::Ambiguous(detail);
            }
            if let Some(found) = matches.into_iter().next() {
                return TargetMatch::Found(found);
            }
        }
    }

    // 3. Case-insensitive trimmed `label` match (with ambiguity check & optional row filter).
    let needle = target.trim().to_lowercase();
    let label_matches: Vec<Arc<LiveEntry>> = live_entries
        .iter()
        .filter(|e| {
            !is_hidden(e)
                && row_matches(e.scope.row.as_deref(), row_filter)
                && read_label(e).is_some_and(|l| l.trim().to_lowercase() == needle)
        })
        .cloned()
        .collect();
    if label_matches.len() > 1 {
        let detail = format_ambiguous_candidates(
            target,
            label_matches.iter().map(|e| {
                (
                    e.r#ref.clone(),
                    e.scope.section.clone(),
                    e.scope.row.clone(),
                )
            }),
        );
        return TargetMatch::Ambiguous(detail);
    }
    if let Some(found) = label_matches.into_iter().next() {
        return TargetMatch::Found(found);
    }

    // 4. Exact instance `id` fallback.
    if let Some(by_id) = live_entries.iter().find(|e| {
        e.id == target && !is_hidden(e) && row_matches(e.scope.row.as_deref(), row_filter)
    }) {
        return TargetMatch::Found(Arc::clone(by_id));
    }

    TargetMatch::NotFound
}

pub(super) fn resolve_off_page_target<'a>(
    off_page_entries: &'a [OffPageEntry],
    target: &str,
    row_filter: Option<&str>,
) -> TargetMatch<&'a OffPageEntry> {
    // 1. Exact runtime `ref` match.
    if let Some(by_ref) = off_page_entries.iter().find(|e| e.r#ref == target) {
        return TargetMatch::Found(by_ref);
    }

    // 2. "Section > Label" path targeting.
    if let Some((sec_part, lbl_part)) = target.rsplit_once(" > ") {
        let sec_needle = sec_part.trim().to_lowercase();
        let lbl_needle = lbl_part.trim().to_lowercase();
        if !sec_needle.is_empty() && !lbl_needle.is_empty() {
            let mut matches: Vec<&'a OffPageEntry> = off_page_entries
                .iter()
                .filter(|e| {
                    row_matches(e.row.as_deref(), row_filter)
                        && e.label
                            .as_deref()
                            .is_some_and(|l| l.trim().to_lowercase() == lbl_needle)
                        && section_matches_exact(e.section.as_deref(), &sec_needle)
                })
                .collect();
            if matches.is_empty() {
                matches = off_page_entries
                    .iter()
                    .filter(|e| {
                        row_matches(e.row.as_deref(), row_filter)
                            && e.label
                                .as_deref()
                                .is_some_and(|l| l.trim().to_lowercase() == lbl_needle)
                            && section_matches_fuzzy(e.section.as_deref(), &sec_needle)
                    })
                    .collect();
            }
            if matches.len() == 1 {
                return TargetMatch::Found(matches[0]);
            }
            if matches.len() > 1 {
                let detail = format_ambiguous_candidates(
                    target,
                    matches
                        .iter()
                        .map(|e| (e.r#ref.clone(), e.section.clone(), e.row.clone())),
                );
                return TargetMatch::Ambiguous(detail);
            }
        }
    }

    // 3. Case-insensitive trimmed `label` match.
    let needle = target.trim().to_lowercase();
    let label_matches: Vec<&'a OffPageEntry> = off_page_entries
        .iter()
        .filter(|e| {
            row_matches(e.row.as_deref(), row_filter)
                && e.label
                    .as_deref()
                    .is_some_and(|l| l.trim().to_lowercase() == needle)
        })
        .collect();
    if label_matches.len() == 1 {
        return TargetMatch::Found(label_matches[0]);
    }
    if label_matches.len() > 1 {
        let detail = format_ambiguous_candidates(
            target,
            label_matches
                .iter()
                .map(|e| (e.r#ref.clone(), e.section.clone(), e.row.clone())),
        );
        return TargetMatch::Ambiguous(detail);
    }

    // 4. Exact instance `id` fallback.
    if let Some(by_id) = off_page_entries
        .iter()
        .find(|e| e.id == target && row_matches(e.row.as_deref(), row_filter))
    {
        return TargetMatch::Found(by_id);
    }

    TargetMatch::NotFound
}

pub(super) fn resolve_revealer_live(
    live_entries: &[Arc<LiveEntry>],
    target: Option<&str>,
    revealer_id: Option<&str>,
    revealer_ref: Option<&str>,
) -> Option<Arc<LiveEntry>> {
    if let Some(id) = revealer_id
        && let Some(e) = live_entries.iter().find(|e| e.id == id && !is_hidden(e))
    {
        return Some(Arc::clone(e));
    }
    if let Some(r) = revealer_ref
        && let Some(e) = live_entries.iter().find(|e| e.r#ref == r && !is_hidden(e))
    {
        return Some(Arc::clone(e));
    }
    if let Some(t) = target {
        if let Some(e) = live_entries.iter().find(|e| e.r#ref == t && !is_hidden(e)) {
            return Some(Arc::clone(e));
        }
        if let Some(e) = live_entries.iter().find(|e| e.id == t && !is_hidden(e)) {
            return Some(Arc::clone(e));
        }
        let needle = t.trim().to_lowercase();
        for e in live_entries {
            if is_hidden(e) {
                continue;
            }
            if let Some(label) = read_label(e)
                && label.trim().to_lowercase() == needle
            {
                return Some(Arc::clone(e));
            }
        }
    }
    None
}

pub(super) fn revealer_exists(
    link: &ResolvedRevealLink,
    live_entries: &[Arc<LiveEntry>],
    off_page_entries: &[OffPageEntry],
) -> bool {
    if resolve_revealer_live(
        live_entries,
        link.revealer_target.as_deref(),
        link.revealer_id.as_deref(),
        link.revealer_ref.as_deref(),
    )
    .is_some()
    {
        return true;
    }

    for off in off_page_entries {
        if link.revealer_ref.as_deref() == Some(off.r#ref.as_str()) {
            return true;
        }
        if link.revealer_id.as_deref() == Some(off.id.as_str()) {
            return true;
        }
        if let Some(target) = link.revealer_target.as_deref() {
            if off.r#ref == target || off.id == target {
                return true;
            }
            if off
                .label
                .as_deref()
                .is_some_and(|l| l.trim().to_lowercase() == target.trim().to_lowercase())
            {
                return true;
            }
        }
    }

    false
}

pub(super) fn snapshot_reveal_chain(
    scope: &AgentScopeMeta,
    live_entries: &[Arc<LiveEntry>],
    off_page_entries: &[OffPageEntry],
) -> Vec<ResolvedRevealLink> {
    scope
        .normalized_reveals()
        .into_iter()
        .map(|binding| {
            if let Some(live) =
                resolve_revealer_live(live_entries, Some(&binding.revealer), None, None)
            {
                return ResolvedRevealLink {
                    revealer_ref: Some(live.r#ref.clone()),
                    revealer_id: Some(live.id.clone()),
                    revealer_target: Some(binding.revealer),
                    value: binding.value,
                    action: binding.action,
                };
            }
            let target_lower = binding.revealer.trim().to_lowercase();
            if let Some(off) = off_page_entries.iter().find(|off| {
                off.r#ref == binding.revealer
                    || off.id == binding.revealer
                    || off
                        .label
                        .as_deref()
                        .is_some_and(|l| l.trim().to_lowercase() == target_lower)
            }) {
                return ResolvedRevealLink {
                    revealer_ref: Some(off.r#ref.clone()),
                    revealer_id: Some(off.id.clone()),
                    revealer_target: Some(binding.revealer),
                    value: binding.value,
                    action: binding.action,
                };
            }
            ResolvedRevealLink {
                revealer_ref: None,
                revealer_id: None,
                revealer_target: Some(binding.revealer),
                value: binding.value,
                action: binding.action,
            }
        })
        .collect()
}

pub(super) fn same_reveal_link(a: &ResolvedRevealLink, b: &ResolvedRevealLink) -> bool {
    if a.value != b.value {
        return false;
    }
    if let (Some(ar), Some(br)) = (&a.revealer_ref, &b.revealer_ref) {
        return ar == br;
    }
    if let (Some(ai), Some(bi)) = (&a.revealer_id, &b.revealer_id) {
        return ai == bi;
    }
    if let (Some(at), Some(bt)) = (&a.revealer_target, &b.revealer_target) {
        return at.trim().to_lowercase() == bt.trim().to_lowercase();
    }
    false
}

pub(super) fn same_reveal_chain(a: &[ResolvedRevealLink], b: &[ResolvedRevealLink]) -> bool {
    if a.is_empty() || a.len() != b.len() {
        return false;
    }
    a.iter().zip(b.iter()).all(|(x, y)| same_reveal_link(x, y))
}

#[allow(clippy::too_many_arguments)]
pub(super) fn find_matching_off_page(
    off_page_order: &[String],
    off_page_by_ref: &HashMap<String, OffPageEntry>,
    component: &str,
    id: &str,
    explicit_id: bool,
    label: Option<&str>,
    section: Option<&str>,
    reveal_chain: &[ResolvedRevealLink],
) -> Option<String> {
    if reveal_chain.is_empty() || off_page_by_ref.is_empty() {
        return None;
    }

    for r in off_page_order {
        let Some(off) = off_page_by_ref.get(r) else {
            continue;
        };
        if off.component != component {
            continue;
        }
        if !same_reveal_chain(&off.reveal_chain, reveal_chain) {
            continue;
        }
        if explicit_id || off.explicit_id {
            if explicit_id && off.explicit_id && off.id == id {
                return Some(off.r#ref.clone());
            }
            continue;
        }
        if off.label.as_deref().unwrap_or("") == label.unwrap_or("")
            && off.section.as_deref().unwrap_or("") == section.unwrap_or("")
        {
            return Some(off.r#ref.clone());
        }
    }
    None
}
