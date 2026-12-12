//! Optional lightweight semantic history for undoing `ChangeSource::Agent` mutations by batch.
//!
//! [`AgentHistory`] subscribes to an [`AgentRegistry`]'s `observe()` stream, records
//! reversible `ChangeSource::Agent` transitions (strictly ignoring non-agent changes and
//! `[redacted]` secrets), and replays inverse setter actions in reverse order on demand.

use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::ThreadId;

static NEXT_HISTORY_GROUP_ID: AtomicU64 = AtomicU64::new(1);

use serde_json::Value;

use crate::registry::{ActOptions, AgentRegistry, ObserveGuard, SecretUnmountGuard, with_source};
use crate::types::{
    AgentStep, AgentStepResult, ChangeSource, ObserveOptions, ObservedChange, REDACTED,
};

/// Default maximum number of recorded agent batches retained by [`AgentHistory`].
pub const DEFAULT_HISTORY_MAX_BATCHES: usize = 50;

/// One recorded batch of reversible `ChangeSource::Agent` changes.
#[derive(Debug, Clone, PartialEq)]
pub struct AgentHistoryBatch {
    pub changes: Vec<ObservedChange>,
}

/// Summary returned by [`AgentHistory::undo_last_batch`].
#[derive(Debug, Clone, PartialEq)]
pub struct UndoBatchResult {
    pub ok: bool,
    pub applied: usize,
    pub skipped: usize,
    /// Number of keys skipped because the live value changed after the agent batch
    /// (preserving subsequent user or application edits).
    pub conflicts: usize,
    pub results: Vec<AgentStepResult>,
}

type SequencedChange = (ObservedChange, u64, Option<u64>);

struct StoredHistoryBatch {
    changes: Vec<SequencedChange>,
}

struct HistoryState {
    max_batches: usize,
    event_seq: u64,
    /// Last observed non-agent (user / programmatic) reversible transition sequence per
    /// `(ref, key)` so undo detects later edits even when they end back at the agent's value.
    last_non_agent_seq_by_key: HashMap<(String, String), u64>,
    batches: VecDeque<StoredHistoryBatch>,
    /// Per-thread active `record_batch` buffers (`depth`, `group_id`, `changes`) so
    /// concurrent threads never coalesce unrelated operations into one undo batch.
    active_batches: HashMap<ThreadId, (usize, u64, Vec<SequencedChange>)>,
    /// Closed `record_batch` groups awaiting deferred observer drain from a nested batch.
    deferred_groups: HashMap<u64, Vec<SequencedChange>>,
}

impl HistoryState {
    fn contains_tracked_key(&self, pair: &(String, String)) -> bool {
        self.batches.iter().any(|b| {
            b.changes
                .iter()
                .any(|(ch, _, _)| ch.r#ref == pair.0 && ch.key == pair.1)
        }) || self.active_batches.values().any(|(_, _, active)| {
            active
                .iter()
                .any(|(ch, _, _)| ch.r#ref == pair.0 && ch.key == pair.1)
        }) || self.deferred_groups.values().any(|deferred| {
            deferred
                .iter()
                .any(|(ch, _, _)| ch.r#ref == pair.0 && ch.key == pair.1)
        })
    }

    fn prune_non_agent_seqs(&mut self) {
        if self.last_non_agent_seq_by_key.is_empty() {
            return;
        }
        let mut live_keys: HashSet<(String, String)> = HashSet::new();
        for batch in &self.batches {
            for (ch, _, _) in &batch.changes {
                live_keys.insert((ch.r#ref.clone(), ch.key.clone()));
            }
        }
        for (_, _, active) in self.active_batches.values() {
            for (ch, _, _) in active {
                live_keys.insert((ch.r#ref.clone(), ch.key.clone()));
            }
        }
        for deferred in self.deferred_groups.values() {
            for (ch, _, _) in deferred {
                live_keys.insert((ch.r#ref.clone(), ch.key.clone()));
            }
        }
        self.last_non_agent_seq_by_key
            .retain(|k, _| live_keys.contains(k));
    }

    fn push_batch(&mut self, changes: Vec<SequencedChange>) {
        if changes.is_empty() {
            return;
        }
        self.batches.push_back(StoredHistoryBatch { changes });
        if self.max_batches > 0 {
            let mut evicted = false;
            while self.batches.len() > self.max_batches {
                self.batches.pop_front();
                evicted = true;
            }
            if evicted {
                self.prune_non_agent_seqs();
            }
        }
    }
}

/// Optional source-attributed undo history attached to an [`AgentRegistry`].
///
/// Only records transitions whose `source == ChangeSource::Agent` and whose
/// `value` / `previous` are not `[redacted]`. Dropping [`AgentHistory`] automatically
/// unsubscribes its internal `observe()` listener.
pub struct AgentHistory {
    registry: AgentRegistry,
    state: Arc<Mutex<HistoryState>>,
    undoing_threads: Arc<Mutex<HashSet<ThreadId>>>,
    _guard: ObserveGuard,
    _secret_unmount_guard: SecretUnmountGuard,
}

impl AgentHistory {
    /// Attaches a new [`AgentHistory`] observer to `registry`.
    ///
    /// Pass `max_batches = 0` for unbounded history, or e.g. [`DEFAULT_HISTORY_MAX_BATCHES`].
    pub fn attach(registry: &AgentRegistry, max_batches: usize) -> Self {
        let state = Arc::new(Mutex::new(HistoryState {
            max_batches,
            event_seq: 0,
            last_non_agent_seq_by_key: HashMap::new(),
            batches: VecDeque::new(),
            active_batches: HashMap::new(),
            deferred_groups: HashMap::new(),
        }));
        let undoing_threads = Arc::new(Mutex::new(HashSet::<ThreadId>::new()));

        let state_cb = Arc::clone(&state);
        let undoing_cb = Arc::clone(&undoing_threads);
        let reg_cb = registry.clone();
        let guard = registry.observe(
            move |change| {
                if !is_reversible_key(&change.key) {
                    return;
                }
                let tid = std::thread::current().id();
                let is_undoing_thread = undoing_cb
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .contains(&tid);
                if change.source != ChangeSource::Agent {
                    let is_own_undo_write = is_undoing_thread
                        && change.source == ChangeSource::Programmatic
                        && reg_cb.is_capturing_invoke_on_current_thread();
                    if !is_own_undo_write {
                        let mut st = state_cb.lock().unwrap_or_else(|e| e.into_inner());
                        let pair = (change.r#ref.clone(), change.key.clone());
                        if st.contains_tracked_key(&pair) {
                            st.event_seq = st.event_seq.saturating_add(1);
                            let seq = st.event_seq;
                            st.last_non_agent_seq_by_key.insert(pair, seq);
                        }
                    }
                    return;
                }
                if is_undoing_thread {
                    return;
                }
                if is_redacted_value(&change.value) || is_redacted_value(&change.previous) {
                    return;
                }
                let reg_tok = reg_cb
                    .current_observer_event_token()
                    .or_else(|| reg_cb.live_registration_token_for_ref(&change.r#ref));
                let mut st = state_cb.lock().unwrap_or_else(|e| e.into_inner());
                st.event_seq = st.event_seq.saturating_add(1);
                let seq = st.event_seq;
                let matched_deferred = crate::registry::current_history_groups()
                    .into_iter()
                    .rev()
                    .find(|gid| st.deferred_groups.contains_key(gid));
                if let Some(gid) = matched_deferred
                    && let Some(deferred) = st.deferred_groups.get_mut(&gid)
                {
                    deferred.push((change.clone(), seq, reg_tok));
                } else if let Some((_, _, active)) = st.active_batches.get_mut(&tid) {
                    active.push((change.clone(), seq, reg_tok));
                } else {
                    st.push_batch(vec![(change.clone(), seq, reg_tok)]);
                }
            },
            ObserveOptions::default(),
        );

        let state_unmount = Arc::clone(&state);
        let secret_unmount_guard = registry.on_secret_unmount(move |unmounted_ref| {
            let mut st = state_unmount.lock().unwrap_or_else(|e| e.into_inner());
            st.batches.retain_mut(|batch| {
                batch.changes.retain(|(ch, _, _)| ch.r#ref != unmounted_ref);
                !batch.changes.is_empty()
            });
            for (_, _, active) in st.active_batches.values_mut() {
                active.retain(|(ch, _, _)| ch.r#ref != unmounted_ref);
            }
            for deferred in st.deferred_groups.values_mut() {
                deferred.retain(|(ch, _, _)| ch.r#ref != unmounted_ref);
            }
            st.prune_non_agent_seqs();
        });

        Self {
            registry: registry.clone(),
            state,
            undoing_threads,
            _guard: guard,
            _secret_unmount_guard: secret_unmount_guard,
        }
    }

    /// Groups all `ChangeSource::Agent` changes emitted on the current thread during `f`
    /// into a single undoable batch.
    ///
    /// Nested calls on the same thread coalesce into the outermost batch; concurrent
    /// threads keep independent batches.
    pub fn record_batch<R>(&self, f: impl FnOnce() -> R) -> R {
        let tid = std::thread::current().id();
        let (group_id, pushed_group) = {
            let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
            let mut is_new = false;
            let entry = st.active_batches.entry(tid).or_insert_with(|| {
                is_new = true;
                // Always allocate a distinct group ID per history instance so two histories
                // observing the same registry never merge each other's separate batches.
                let gid = NEXT_HISTORY_GROUP_ID.fetch_add(1, Ordering::Relaxed);
                (0, gid, Vec::new())
            });
            entry.0 += 1;
            let gid = entry.1;
            if is_new {
                crate::registry::push_history_group(gid);
            }
            (gid, is_new)
        };
        struct BatchFlush<'a> {
            state: &'a Arc<Mutex<HistoryState>>,
            registry_id: u64,
            tid: ThreadId,
            group_id: u64,
            pushed_group: bool,
        }
        impl Drop for BatchFlush<'_> {
            fn drop(&mut self) {
                if self.pushed_group {
                    crate::registry::remove_history_group(self.group_id);
                }
                let moved_to_deferred = {
                    let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
                    let should_remove =
                        if let Some((depth, _, _)) = st.active_batches.get_mut(&self.tid) {
                            *depth = depth.saturating_sub(1);
                            *depth == 0
                        } else {
                            false
                        };
                    if should_remove
                        && let Some((_, _, changes)) = st.active_batches.remove(&self.tid)
                    {
                        // Move atomically under the same lock acquisition so a concurrent
                        // `on_secret_unmount` callback can never miss this batch in transit.
                        st.deferred_groups.insert(self.group_id, changes);
                        true
                    } else {
                        false
                    }
                };
                if moved_to_deferred {
                    let state_for_close = Arc::clone(self.state);
                    let gid = self.group_id;
                    let close_fn: Box<dyn FnOnce()> = Box::new(move || {
                        let mut st = state_for_close.lock().unwrap_or_else(|e| e.into_inner());
                        if let Some(buffered) = st.deferred_groups.remove(&gid) {
                            st.push_batch(buffered);
                        }
                    });
                    if let Err(immediate_close) = crate::registry::defer_history_group_close(
                        self.registry_id,
                        self.group_id,
                        close_fn,
                    ) {
                        immediate_close();
                    }
                }
            }
        }
        let _flush = BatchFlush {
            state: &self.state,
            registry_id: self.registry.instance_id(),
            tid,
            group_id,
            pushed_group,
        };
        f()
    }

    fn prune_masked_batches(&self) {
        let candidate_refs: HashSet<String> = {
            let st = self.state.lock().unwrap_or_else(|e| e.into_inner());
            st.batches
                .iter()
                .flat_map(|b| b.changes.iter().map(|(c, _, _)| c.r#ref.clone()))
                .collect()
        };
        let secret_refs: HashSet<String> = candidate_refs
            .into_iter()
            .filter(|r| self.registry.is_control_secret(r))
            .collect();
        if secret_refs.is_empty() {
            return;
        }
        let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
        for batch in &mut st.batches {
            batch
                .changes
                .retain(|(c, _, _)| !secret_refs.contains(&c.r#ref));
        }
        st.batches.retain(|b| !b.changes.is_empty());
        st.prune_non_agent_seqs();
    }

    /// Returns the number of recorded agent batches available to undo.
    pub fn len(&self) -> usize {
        self.prune_masked_batches();
        self.state
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .batches
            .len()
    }

    /// Returns `true` if no undoable agent batches are recorded.
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Returns a snapshot of recorded batches from oldest to newest (excluding any
    /// entries whose control was subsequently masked/marked secret).
    pub fn batches(&self) -> Vec<AgentHistoryBatch> {
        self.prune_masked_batches();
        self.state
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .batches
            .iter()
            .map(|b| AgentHistoryBatch {
                changes: b.changes.iter().map(|(c, _, _)| c.clone()).collect(),
            })
            .collect()
    }

    /// Clears all recorded batches.
    pub fn clear(&self) {
        let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
        st.batches.clear();
        st.prune_non_agent_seqs();
    }

    /// Pops the most recent agent batch and restores each reversible control key to its
    /// pre-batch value in reverse order.
    ///
    /// Returns `None` if history is empty. Undo execution runs with an internal guard so
    /// undo transitions are never re-recorded as new agent batches.
    pub fn undo_last_batch(&self) -> Option<UndoBatchResult> {
        self.prune_masked_batches();
        let (batch, popped_non_agent_seq) = {
            let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
            let b = st.batches.pop_back()?;
            let seqs = st.last_non_agent_seq_by_key.clone();
            st.prune_non_agent_seqs();
            (b, seqs)
        };

        // For each (ref, key), record the earliest `previous` value, the final agent-written
        // `value`, whether any intervening non-agent edit broke the chain (`ch.previous != prior_val`),
        // the index of its LAST mutation (for true last-mutation reverse order), the monotonic
        // event sequence of its last agent write (so later non-agent edits that end back at the
        // same value are still treated as conflicts), and the original registration token so
        // undo never mutates a replacement control that reclaimed the same `ref`.
        #[allow(clippy::type_complexity)]
        let mut earliest_prev: Vec<(
            String,
            String,
            Value,
            Value,
            bool,
            usize,
            u64,
            Option<u64>,
        )> = Vec::new();
        let mut index_by_pair: std::collections::HashMap<(String, String), usize> =
            std::collections::HashMap::new();
        for (pos, (ch, seq, reg_tok)) in batch.changes.iter().enumerate() {
            let pair = (ch.r#ref.clone(), ch.key.clone());
            if let Some(&idx) = index_by_pair.get(&pair) {
                if ch.previous != earliest_prev[idx].3 || earliest_prev[idx].7 != *reg_tok {
                    earliest_prev[idx].4 = true;
                }
                earliest_prev[idx].3 = ch.value.clone();
                earliest_prev[idx].5 = pos;
                earliest_prev[idx].6 = *seq;
                earliest_prev[idx].7 = *reg_tok;
            } else {
                let idx = earliest_prev.len();
                index_by_pair.insert(pair, idx);
                earliest_prev.push((
                    ch.r#ref.clone(),
                    ch.key.clone(),
                    ch.previous.clone(),
                    ch.value.clone(),
                    false,
                    pos,
                    *seq,
                    *reg_tok,
                ));
            }
        }
        earliest_prev.sort_by_key(|a| std::cmp::Reverse(a.5));

        // Install the external-edit observer BEFORE taking the initial planning snapshot so
        // any user or independent programmatic edit arriving during planning, settle, or step
        // execution is guaranteed to be seen (distinguishing our own inverse-step invocations
        // from independent `ChangeSource::Programmatic` writes), with monotonic sequencing so
        // older events never overwrite newer silent pre-clobber values.
        type ExternalEditLog = (u64, HashMap<(String, String), (u64, Value)>);
        let external_edited_during_undo: Arc<Mutex<ExternalEditLog>> =
            Arc::new(Mutex::new((0, HashMap::new())));
        let ext_writer = Arc::clone(&external_edited_during_undo);
        let reg_for_ext = self.registry.clone();
        let undo_thread_id = std::thread::current().id();
        let _ext_guard = self.registry.observe(
            move |change| {
                if !is_reversible_key(&change.key) {
                    return;
                }
                let is_undo_invocation = std::thread::current().id() == undo_thread_id
                    && change.source == ChangeSource::Programmatic
                    && reg_for_ext.is_capturing_invoke_on_current_thread();
                if !is_undo_invocation {
                    let mut st = ext_writer.lock().unwrap_or_else(|e| e.into_inner());
                    st.0 += 1;
                    let seq = st.0;
                    st.1.insert(
                        (change.r#ref.clone(), change.key.clone()),
                        (seq, change.value.clone()),
                    );
                }
            },
            ObserveOptions::default(),
        );
        let mut applied_ext_seq: HashMap<(String, String), u64> = HashMap::new();
        let last_non_agent_seq = {
            let mut merged = popped_non_agent_seq;
            let st = self.state.lock().unwrap_or_else(|e| e.into_inner());
            for (k, &v) in &st.last_non_agent_seq_by_key {
                merged
                    .entry(k.clone())
                    .and_modify(|cur| *cur = (*cur).max(v))
                    .or_insert(v);
            }
            merged
        };

        let live_snapshot = self.registry.snapshot(&crate::types::AgentSnapshotOptions {
            include_off_page: Some(true),
            limit: Some(0),
            ..Default::default()
        });
        let live_by_ref: std::collections::HashMap<&str, &crate::types::AgentComponent> =
            live_snapshot
                .iter()
                .map(|c| (c.r#ref.as_str(), c))
                .collect();

        let mut planned: Vec<(String, String, Value, Value, Option<u64>)> = Vec::new();
        // Conflicted keys whose live user-edited values must be protected if a cascading
        // inverse setter clobbers them during undo, along with the originating registration
        // token for each protected `(ref, key)` so repairs never overwrite remounted replacements.
        let mut protected_conflicts: Vec<(String, String, Value, Option<AgentStep>)> = Vec::new();
        let mut protected_tokens: HashMap<(String, String), Option<u64>> = HashMap::new();
        let mut skipped = 0usize;
        let mut conflicts = 0usize;
        for (ref_id, key, prev, expected_current, broken_chain, _, last_agent_seq, recorded_tok) in
            earliest_prev
        {
            let Some(comp) = live_by_ref.get(ref_id.as_str()) else {
                if broken_chain {
                    conflicts += 1;
                } else {
                    skipped += 1;
                }
                continue;
            };
            // If the original registration unmounted and a replacement reclaimed the same
            // runtime ref, skip undo rather than overwriting the replacement's state.
            let live_tok = self.registry.live_registration_token_for_ref(&ref_id);
            if recorded_tok.is_some() && live_tok != recorded_tok {
                skipped += 1;
                continue;
            }
            let current_val = comp.state.get(&key).cloned().unwrap_or(Value::Null);
            let edited_after_agent = last_non_agent_seq
                .get(&(ref_id.clone(), key.clone()))
                .copied()
                .unwrap_or(0)
                > last_agent_seq;
            if broken_chain || edited_after_agent || current_val != expected_current {
                conflicts += 1;
                let restore_user_step =
                    resolve_inverse_step(&self.registry, &ref_id, &key, current_val.clone(), comp);
                protected_tokens.insert((ref_id.clone(), key.clone()), live_tok);
                protected_conflicts.push((ref_id, key, current_val, restore_user_step));
                continue;
            }
            if prev == expected_current {
                // Intact net-zero transition (e.g. A -> B -> A): value is already back at its
                // pre-batch state, so skip scheduling a redundant setter call.
                continue;
            }
            // Defer inverse-setter resolution until this key's turn so an earlier inverse
            // step that unlocks/re-enables this control exposes its actions before execution.
            planned.push((ref_id, key, prev, expected_current, recorded_tok));
        }

        // Also protect reversible keys on ALL other visible non-planned controls so a
        // cascading inverse setter (e.g. switching workspace back) cannot silently clobber
        // a sibling control edited by the user after the batch.
        let planned_pairs: HashSet<(String, String)> = planned
            .iter()
            .map(|(r, k, _, _, _)| (r.clone(), k.clone()))
            .collect();
        let conflict_pairs: HashSet<(String, String)> = protected_conflicts
            .iter()
            .map(|(r, k, _, _)| (r.clone(), k.clone()))
            .collect();
        for comp in &live_snapshot {
            if comp.off_page == Some(true) {
                continue;
            }
            let comp_tok = self.registry.live_registration_token_for_ref(&comp.r#ref);
            for (k, v) in &comp.state {
                if !is_reversible_key(k) || is_redacted_value(v) {
                    continue;
                }
                let pair = (comp.r#ref.clone(), k.clone());
                if planned_pairs.contains(&pair) || conflict_pairs.contains(&pair) {
                    continue;
                }
                let restore_step =
                    resolve_inverse_step(&self.registry, &comp.r#ref, k, v.clone(), comp);
                protected_tokens.insert(pair, comp_tok);
                protected_conflicts.push((comp.r#ref.clone(), k.clone(), v.clone(), restore_step));
            }
            // Also protect absent-but-restorable cleared selections (`value` omitted when empty)
            // if the control is not secret and exposes a clearing inverse (`clearSelection`/`clear`).
            if !comp.state.contains_key("value") && !self.registry.is_control_secret(&comp.r#ref) {
                let pair = (comp.r#ref.clone(), "value".to_string());
                if !planned_pairs.contains(&pair)
                    && !conflict_pairs.contains(&pair)
                    && let Some(restore_step) = resolve_inverse_step(
                        &self.registry,
                        &comp.r#ref,
                        "value",
                        Value::Null,
                        comp,
                    )
                {
                    protected_tokens.insert(pair, comp_tok);
                    protected_conflicts.push((
                        comp.r#ref.clone(),
                        "value".to_string(),
                        Value::Null,
                        Some(restore_step),
                    ));
                }
            }
        }

        if planned.is_empty() {
            return Some(UndoBatchResult {
                ok: true,
                applied: 0,
                skipped,
                conflicts,
                results: Vec::new(),
            });
        }

        struct UndoReset<'a> {
            threads: &'a Mutex<HashSet<ThreadId>>,
            tid: ThreadId,
        }
        impl Drop for UndoReset<'_> {
            fn drop(&mut self) {
                self.threads
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .remove(&self.tid);
            }
        }
        let tid = std::thread::current().id();
        self.undoing_threads
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(tid);
        let _reset = UndoReset {
            threads: &self.undoing_threads,
            tid,
        };

        let allow_all = |_: &crate::guard::AgentActionRequest| true;
        let run_single_undo_step = |step: &AgentStep, expected_token: Option<u64>| {
            with_source(ChangeSource::Programmatic, || {
                self.registry.act_batch_for_undo(
                    std::slice::from_ref(step),
                    ActOptions {
                        allow: Some(&allow_all),
                        continue_on_error: true,
                        source: Some(ChangeSource::Programmatic),
                        ..Default::default()
                    },
                    expected_token,
                )
            })
        };

        let snapshot_all_live_values = || -> HashMap<(String, String), Value> {
            self.registry
                .snapshot(&crate::types::AgentSnapshotOptions {
                    include_off_page: Some(true),
                    limit: Some(0),
                    ..Default::default()
                })
                .into_iter()
                .flat_map(|c| {
                    let r = c.r#ref;
                    c.state.into_iter().map(move |(k, v)| ((r.clone(), k), v))
                })
                .collect()
        };

        // Seed `expected_live` directly from the planning snapshot (`live_snapshot`) so any
        // edit made between planning and step execution is caught as a conflict instead of
        // silently adopted as baseline, while advancing only for keys attributable to our
        // own inverse steps.
        let mut expected_live: HashMap<(String, String), Value> = live_snapshot
            .iter()
            .flat_map(|c| {
                let r = c.r#ref.clone();
                c.state
                    .iter()
                    .map(move |(k, v)| ((r.clone(), k.clone()), v.clone()))
            })
            .collect();

        // Execute planned inverse steps one by one, rechecking each target immediately
        // before invocation so a user edit made while an earlier step settled is never overwritten,
        // and resolving each setter lazily against the fresh live snapshot (so controls re-enabled
        // by earlier inverse steps are restored cleanly).
        let mut results: Vec<AgentStepResult> = Vec::with_capacity(planned.len());
        let mut result_idx_by_planned: HashMap<usize, usize> = HashMap::new();
        let mut skipped_due_to_conflict: HashSet<usize> = HashSet::new();
        let mut skipped_no_setter: HashSet<usize> = HashSet::new();
        let mut restored_ok_indices: HashSet<usize> = HashSet::new();
        // Tracks already-restored planned indices that were subsequently mutated by a LATER
        // inverse step's invocation (excluding independent settle edits).
        let mut clobbered_after_restore: HashSet<usize> = HashSet::new();
        // Tracks keys actually written by one of our inverse steps along with the value
        // written by that inverse step (so silent cascades are caught while independent
        // settle edits arriving afterward are preserved rather than overwritten).
        let mut touched_by_undo_steps: HashMap<(String, String), Value> = HashMap::new();
        for (idx, (ref_id, key, expected_prev, _, recorded_tok)) in planned.iter().enumerate() {
            let pair = (ref_id.clone(), key.clone());
            let ext_touched = external_edited_during_undo
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .1
                .contains_key(&pair);
            let Some((comp_now, expected_tok)) = self.registry.live_component_with_token(ref_id)
            else {
                // Control is absent or still retained `offPage` (e.g. user closed its
                // enclosing dialog); skip rather than comparing against a stale offPage
                // snapshot and reopening the dialog over a newer backing value.
                skipped_no_setter.insert(idx);
                skipped += 1;
                continue;
            };
            if recorded_tok.is_some_and(|orig| orig != expected_tok) {
                skipped_no_setter.insert(idx);
                skipped += 1;
                continue;
            }
            let live_val = comp_now.state.get(key).cloned().unwrap_or(Value::Null);
            let expected_val = expected_live.get(&pair).cloned().unwrap_or(Value::Null);
            if ext_touched || live_val != expected_val {
                skipped_due_to_conflict.insert(idx);
                continue;
            }
            let Some(step) = resolve_inverse_step(
                &self.registry,
                ref_id,
                key,
                expected_prev.clone(),
                &comp_now,
            ) else {
                skipped_no_setter.insert(idx);
                skipped += 1;
                continue;
            };
            // Snapshot pre-step live values of untouched protected controls so if THIS
            // inverse step clobbers a sibling that was silently updated between earlier undo
            // steps, repair restores that newer pre-clobber value rather than a stale snapshot.
            let pre_step_ext_seq = external_edited_during_undo
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .0;
            let snap_now = self.registry.snapshot(&crate::types::AgentSnapshotOptions {
                include_off_page: Some(true),
                limit: Some(0),
                ..Default::default()
            });
            let pre_step_by_ref: HashMap<&str, &crate::types::AgentComponent> =
                snap_now.iter().map(|c| (c.r#ref.as_str(), c)).collect();
            let (step_res, sync_touched) = run_single_undo_step(&step, Some(expected_tok));
            let step_ok = step_res.ok;
            let step_changes = step_res.changes;
            if let Some(first) = step_res.results.into_iter().next() {
                if !first.ok && first.error == Some(crate::types::AgentErrorCode::NotFound) {
                    // Registration closed or unmounted right before dispatch; skip cleanly.
                    skipped_no_setter.insert(idx);
                    skipped += 1;
                    continue;
                }
                result_idx_by_planned.insert(idx, results.len());
                results.push(first);
            }
            let mut step_touched: HashSet<(String, String)> = HashSet::new();
            step_touched.insert(pair.clone());
            let mut newly_clobbered_keys: HashSet<(String, String)> = HashSet::new();
            for ev in &step_changes {
                newly_clobbered_keys.insert((ev.r#ref.clone(), ev.key.clone()));
            }
            for k_pair in sync_touched.keys() {
                newly_clobbered_keys.insert(k_pair.clone());
            }
            let mut promoted_silent_planned: HashSet<(String, String)> = HashSet::new();
            for k_pair in &newly_clobbered_keys {
                if let Some(comp_before) = pre_step_by_ref.get(k_pair.0.as_str()) {
                    let live_before = comp_before
                        .state
                        .get(&k_pair.1)
                        .cloned()
                        .unwrap_or(Value::Null);
                    if let Some(slot) = protected_conflicts
                        .iter_mut()
                        .find(|(r, k, _, _)| r == &k_pair.0 && k == &k_pair.1)
                    {
                        let changed_externally = match touched_by_undo_steps.get(k_pair) {
                            None => live_before != slot.2,
                            Some(last_undo_val) => live_before != *last_undo_val,
                        };
                        if changed_externally {
                            slot.2 = live_before.clone();
                            slot.3 = resolve_inverse_step(
                                &self.registry,
                                &k_pair.0,
                                &k_pair.1,
                                live_before,
                                comp_before,
                            );
                            applied_ext_seq.insert(k_pair.clone(), pre_step_ext_seq);
                        }
                    } else if k_pair != &pair {
                        // If ANY other planned key (either already restored earlier in this
                        // undo OR still queued) was silently edited before THIS inverse step
                        // clobbered it as a side effect, promote its pre-clobber live value
                        // into `protected_conflicts` and mark that planned step conflicted
                        // so the newer edit is preserved and repaired.
                        if let Some((other_idx, _)) = planned
                            .iter()
                            .enumerate()
                            .filter(|(other_idx, _)| *other_idx != idx)
                            .find(|(_, (r, k, _, _, _))| r == &k_pair.0 && k == &k_pair.1)
                        {
                            let expected_before =
                                expected_live.get(k_pair).cloned().unwrap_or(Value::Null);
                            if live_before != expected_before {
                                skipped_due_to_conflict.insert(other_idx);
                                promoted_silent_planned.insert(k_pair.clone());
                                applied_ext_seq.insert(k_pair.clone(), pre_step_ext_seq);
                                let restore_step = resolve_inverse_step(
                                    &self.registry,
                                    &k_pair.0,
                                    &k_pair.1,
                                    live_before.clone(),
                                    comp_before,
                                );
                                protected_conflicts.push((
                                    k_pair.0.clone(),
                                    k_pair.1.clone(),
                                    live_before,
                                    restore_step,
                                ));
                            }
                        }
                    }
                }
            }
            // Advance `expected_live` ONLY for keys attributable to this inverse step
            // (its own target + any sibling changes emitted or mutated synchronously inside
            // this step's handler invocation, never attributing independent settle updates).
            let after_step = snapshot_all_live_values();
            if let Some(v) = after_step.get(&pair) {
                expected_live.insert(pair.clone(), v.clone());
                touched_by_undo_steps.insert(pair.clone(), v.clone());
            } else {
                expected_live.remove(&pair);
                touched_by_undo_steps.insert(pair.clone(), Value::Null);
            }
            let ext_keys: HashSet<(String, String)> = external_edited_during_undo
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .1
                .keys()
                .cloned()
                .collect();
            for ev in step_changes {
                let ev_pair = (ev.r#ref, ev.key);
                step_touched.insert(ev_pair.clone());
                touched_by_undo_steps.insert(ev_pair.clone(), ev.value.clone());
                if ext_keys.contains(&ev_pair) || promoted_silent_planned.contains(&ev_pair) {
                    continue;
                }
                if let Some(v) = after_step.get(&ev_pair) {
                    expected_live.insert(ev_pair, v.clone());
                } else {
                    expected_live.remove(&ev_pair);
                }
            }
            for (k_pair, sync_val) in sync_touched {
                // Always record silent inverse writes in `touched_by_undo_steps` /
                // `step_touched` (even when `k_pair` was previously edited mid-undo!) so
                // the repair pass detects and repairs overwrites of mid-undo user edits;
                // only advance `expected_live` when the key has not had an external edit.
                step_touched.insert(k_pair.clone());
                touched_by_undo_steps.insert(k_pair.clone(), sync_val.clone());
                if !ext_keys.contains(&k_pair) && !promoted_silent_planned.contains(&k_pair) {
                    expected_live.insert(k_pair, sync_val);
                }
            }
            for &prev_idx in &restored_ok_indices {
                if prev_idx != idx {
                    let prev_pair = (planned[prev_idx].0.clone(), planned[prev_idx].1.clone());
                    if step_touched.contains(&prev_pair) {
                        clobbered_after_restore.insert(prev_idx);
                    }
                }
            }
            if step_ok && after_step.get(&pair).unwrap_or(&Value::Null) == expected_prev {
                restored_ok_indices.insert(idx);
            }
        }

        // Refresh `protected_conflicts` with any newer external user edits observed mid-undo
        // (including planned keys edited by a user mid-undo!) while ignoring older events
        // already superseded by a newer pre-clobber silent value.
        let sync_protected_with_external =
            |protected: &mut Vec<(String, String, Value, Option<AgentStep>)>,
             applied_seq: &mut HashMap<(String, String), u64>| {
                let ext_map = external_edited_during_undo
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .1
                    .clone();
                if ext_map.is_empty() {
                    return;
                }
                let snap = self.registry.snapshot(&crate::types::AgentSnapshotOptions {
                    include_off_page: Some(true),
                    limit: Some(0),
                    ..Default::default()
                });
                let by_ref: HashMap<&str, &crate::types::AgentComponent> =
                    snap.iter().map(|c| (c.r#ref.as_str(), c)).collect();
                for ((ref_id, key), (ev_seq, user_val)) in ext_map {
                    let pair = (ref_id.clone(), key.clone());
                    if applied_seq.get(&pair).copied().unwrap_or(0) >= ev_seq {
                        continue;
                    }
                    applied_seq.insert(pair, ev_seq);
                    let restore_step = by_ref.get(ref_id.as_str()).and_then(|comp| {
                        resolve_inverse_step(&self.registry, &ref_id, &key, user_val.clone(), comp)
                    });
                    if let Some(slot) = protected
                        .iter_mut()
                        .find(|(r, k, _, _)| r == &ref_id && k == &key)
                    {
                        slot.2 = user_val;
                        slot.3 = restore_step;
                    } else {
                        protected.push((ref_id, key, user_val, restore_step));
                    }
                }
            };

        let find_unrestored = |skipped_conflicts: &HashSet<usize>,
                               clobbered_set: &HashSet<usize>|
         -> (Vec<usize>, usize) {
            let after_snap = self.registry.snapshot(&crate::types::AgentSnapshotOptions {
                include_off_page: Some(true),
                limit: Some(0),
                ..Default::default()
            });
            let after_by_ref: HashMap<&str, &crate::types::AgentComponent> =
                after_snap.iter().map(|c| (c.r#ref.as_str(), c)).collect();
            let external_edits = &external_edited_during_undo
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .1;
            let mut unrestored = Vec::new();
            let mut settle_conflicts = 0usize;
            for (idx, (ref_id, key, expected_prev, _, _)) in planned.iter().enumerate() {
                if skipped_no_setter.contains(&idx) {
                    continue;
                }
                if skipped_conflicts.contains(&idx)
                    || external_edits.contains_key(&(ref_id.clone(), key.clone()))
                {
                    settle_conflicts += 1;
                    continue;
                }
                let comp_after = after_by_ref.get(ref_id.as_str());
                // A child that undo already restored and then closed into retained `offPage`
                // (e.g. closing a dialog) must not be treated as unrestored or retried,
                // which would auto-reveal and reopen the dialog.
                if restored_ok_indices.contains(&idx)
                    && comp_after.is_none_or(|c| c.off_page == Some(true))
                {
                    continue;
                }
                let current = comp_after
                    .and_then(|c| c.state.get(key))
                    .cloned()
                    .unwrap_or(Value::Null);
                if &current != expected_prev {
                    if restored_ok_indices.contains(&idx) && !clobbered_set.contains(&idx) {
                        // Already restored, then changed silently outside any later inverse
                        // invocation (e.g. an independent settle hook edit) -> preserve it.
                        settle_conflicts += 1;
                    } else {
                        unrestored.push(idx);
                    }
                }
            }
            (unrestored, settle_conflicts)
        };

        let find_clobbered_conflicts =
            |protected: &[(String, String, Value, Option<AgentStep>)],
             tokens: &HashMap<(String, String), Option<u64>>,
             touched: &HashMap<(String, String), Value>|
             -> Vec<usize> {
                let after_snap = self.registry.snapshot(&crate::types::AgentSnapshotOptions {
                    include_off_page: Some(true),
                    limit: Some(0),
                    ..Default::default()
                });
                let after_by_ref: HashMap<&str, &crate::types::AgentComponent> =
                    after_snap.iter().map(|c| (c.r#ref.as_str(), c)).collect();
                protected
                    .iter()
                    .enumerate()
                    .filter_map(|(idx, (ref_id, key, preserved_val, _))| {
                        // Never touch a control that has become secret/masked, and never
                        // treat `[redacted]` endpoints as a clobbered public value.
                        if self.registry.is_control_secret(ref_id) {
                            return None;
                        }
                        // Never repair a remounted replacement control that reclaimed `ref_id`.
                        if let Some(Some(orig_tok)) = tokens.get(&(ref_id.clone(), key.clone()))
                            && self.registry.live_registration_token_for_ref(ref_id)
                                != Some(*orig_tok)
                        {
                            return None;
                        }
                        // Only treat a protected key as clobbered if an inverse step actually
                        // wrote to it AND the current value still matches what undo wrote
                        // (if a settle-time/external write superseded undo's value, it was
                        // intentionally preserved and is NOT an undo clobber).
                        let last_undo_val = touched.get(&(ref_id.clone(), key.clone()))?;
                        if is_redacted_value(last_undo_val) {
                            return None;
                        }
                        // A control legitimately unmounted or retained `offPage` by undo
                        // (e.g. closing a dialog retains its children off-page) must not
                        // trigger repair, which would auto-reveal and reopen the dialog.
                        let comp = after_by_ref.get(ref_id.as_str())?;
                        if comp.off_page == Some(true) {
                            return None;
                        }
                        let current = comp.state.get(key).cloned().unwrap_or(Value::Null);
                        if is_redacted_value(&current) {
                            return None;
                        }
                        if &current == last_undo_val && &current != preserved_val {
                            Some(idx)
                        } else {
                            None
                        }
                    })
                    .collect()
            };

        sync_protected_with_external(&mut protected_conflicts, &mut applied_ext_seq);
        let (clobbered, _) = find_unrestored(&skipped_due_to_conflict, &clobbered_after_restore);
        // Only repair planned keys that previously succeeded in restoring AND were
        // subsequently clobbered by a later inverse invocation (never overwriting independent
        // settle edits or re-running failed/canceled setters).
        let repairable: Vec<usize> = clobbered
            .into_iter()
            .filter(|idx| {
                restored_ok_indices.contains(idx) && clobbered_after_restore.contains(idx)
            })
            .collect();
        if !repairable.is_empty() && repairable.len() < planned.len() {
            for &idx in &repairable {
                let (ref_id, key, expected_prev, _, recorded_tok) = &planned[idx];
                let ext_touched = external_edited_during_undo
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .1
                    .contains_key(&(ref_id.clone(), key.clone()));
                if ext_touched {
                    skipped_due_to_conflict.insert(idx);
                    continue;
                }
                let Some((comp_now, retry_tok)) = self.registry.live_component_with_token(ref_id)
                else {
                    continue;
                };
                if recorded_tok.is_some_and(|orig| orig != retry_tok) {
                    continue;
                }
                let live_val = comp_now.state.get(key).cloned().unwrap_or(Value::Null);
                let expected_val = expected_live
                    .get(&(ref_id.clone(), key.clone()))
                    .cloned()
                    .unwrap_or(Value::Null);
                if live_val != expected_val {
                    // A settle callback or external actor silently modified this key after
                    // the clobbering inverse setter returned; preserve the newer value.
                    skipped_due_to_conflict.insert(idx);
                    continue;
                }
                let Some(step) = resolve_inverse_step(
                    &self.registry,
                    ref_id,
                    key,
                    expected_prev.clone(),
                    &comp_now,
                ) else {
                    continue;
                };
                let pre_retry_ext_seq = external_edited_during_undo
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .0;
                let snap_now = self.registry.snapshot(&crate::types::AgentSnapshotOptions {
                    include_off_page: Some(true),
                    limit: Some(0),
                    ..Default::default()
                });
                let pre_retry_by_ref: HashMap<&str, &crate::types::AgentComponent> =
                    snap_now.iter().map(|c| (c.r#ref.as_str(), c)).collect();
                let (retry_res, sync_touched) = run_single_undo_step(&step, Some(retry_tok));
                let mut retry_cascades: HashSet<(String, String)> = HashSet::new();
                for ev in &retry_res.changes {
                    retry_cascades.insert((ev.r#ref.clone(), ev.key.clone()));
                }
                for k_pair in sync_touched.keys() {
                    retry_cascades.insert(k_pair.clone());
                }
                for k_pair in &retry_cascades {
                    if let Some(comp_before) = pre_retry_by_ref.get(k_pair.0.as_str()) {
                        let live_before = comp_before
                            .state
                            .get(&k_pair.1)
                            .cloned()
                            .unwrap_or(Value::Null);
                        if let Some(slot) = protected_conflicts
                            .iter_mut()
                            .find(|(r, k, _, _)| r == &k_pair.0 && k == &k_pair.1)
                        {
                            let changed_externally = match touched_by_undo_steps.get(k_pair) {
                                None => live_before != slot.2,
                                Some(last_undo_val) => live_before != *last_undo_val,
                            };
                            if changed_externally {
                                slot.2 = live_before.clone();
                                slot.3 = resolve_inverse_step(
                                    &self.registry,
                                    &k_pair.0,
                                    &k_pair.1,
                                    live_before,
                                    comp_before,
                                );
                                applied_ext_seq.insert(k_pair.clone(), pre_retry_ext_seq);
                            }
                        } else if k_pair != &(ref_id.clone(), key.clone())
                            && let Some((other_idx, _)) = planned
                                .iter()
                                .enumerate()
                                .filter(|(other_idx, _)| *other_idx != idx)
                                .find(|(_, (r, k, _, _, _))| r == &k_pair.0 && k == &k_pair.1)
                        {
                            let expected_before =
                                expected_live.get(k_pair).cloned().unwrap_or(Value::Null);
                            if live_before != expected_before {
                                skipped_due_to_conflict.insert(other_idx);
                                applied_ext_seq.insert(k_pair.clone(), pre_retry_ext_seq);
                                let restore_step = resolve_inverse_step(
                                    &self.registry,
                                    &k_pair.0,
                                    &k_pair.1,
                                    live_before.clone(),
                                    comp_before,
                                );
                                protected_conflicts.push((
                                    k_pair.0.clone(),
                                    k_pair.1.clone(),
                                    live_before,
                                    restore_step,
                                ));
                            }
                        }
                    }
                }
                let after_retry = snapshot_all_live_values();
                touched_by_undo_steps.insert(
                    (ref_id.clone(), key.clone()),
                    after_retry
                        .get(&(ref_id.clone(), key.clone()))
                        .cloned()
                        .unwrap_or(Value::Null),
                );
                for ev in retry_res.changes {
                    touched_by_undo_steps.insert((ev.r#ref, ev.key), ev.value);
                }
                for (k_pair, sync_val) in sync_touched {
                    touched_by_undo_steps.insert(k_pair, sync_val);
                }
                if let Some(r) = retry_res.results.into_iter().next() {
                    if let Some(&res_idx) = result_idx_by_planned.get(&idx) {
                        results[res_idx] = r;
                    } else {
                        result_idx_by_planned.insert(idx, results.len());
                        results.push(r);
                    }
                }
            }
        }
        // Bounded multi-pass repair covering BOTH clobbered protected siblings AND
        // previously-restored planned keys clobbered by a sibling repair (bounded by
        // `max_repair_passes` to prevent cycling between mutually dependent setters).
        let mut repaired_conflict_indices: HashSet<usize> = HashSet::new();
        let max_repair_passes = (protected_conflicts.len() + planned.len()).clamp(1, 8);
        for _pass in 0..max_repair_passes {
            sync_protected_with_external(&mut protected_conflicts, &mut applied_ext_seq);
            let clobbered_conflicts: Vec<usize> = find_clobbered_conflicts(
                &protected_conflicts,
                &protected_tokens,
                &touched_by_undo_steps,
            )
            .into_iter()
            .filter(|idx| !repaired_conflict_indices.contains(idx))
            .collect();
            let mut made_progress = false;
            for c_idx in clobbered_conflicts {
                // Re-sync observed external edits and re-read live value before each repair so a
                // newer edit made while an earlier repair settled is never overwritten with a stale value.
                sync_protected_with_external(&mut protected_conflicts, &mut applied_ext_seq);
                let (ref_id, key, preserved_val, restore_opt) = protected_conflicts[c_idx].clone();
                let Some((comp_now, repair_tok)) = self.registry.live_component_with_token(&ref_id)
                else {
                    continue;
                };
                if let Some(Some(orig_tok)) = protected_tokens.get(&(ref_id.clone(), key.clone()))
                    && *orig_tok != repair_tok
                {
                    continue;
                }
                if self.registry.is_control_secret(&ref_id) {
                    continue;
                }
                let current_val = comp_now.state.get(&key).cloned().unwrap_or(Value::Null);
                if is_redacted_value(&current_val) || current_val == preserved_val {
                    continue;
                }
                // If a settle callback silently updated this sibling AFTER the clobbering inverse
                // setter returned, `current_val` no longer matches what undo wrote — preserve the
                // newer value instead of overwriting it with `preserved_val`.
                if touched_by_undo_steps.get(&(ref_id.clone(), key.clone())) != Some(&current_val) {
                    continue;
                }
                // Always use the freshly validated inverse step against `comp_now` (never
                // falling back to a stale pre-undo setter whose closed option may have been
                // removed and could now accidentally match an unrelated option by label).
                let _ = restore_opt;
                let restore_step =
                    resolve_inverse_step(&self.registry, &ref_id, &key, preserved_val, &comp_now);
                if let Some(step) = restore_step {
                    repaired_conflict_indices.insert(c_idx);
                    made_progress = true;
                    let pre_repair_ext_seq = external_edited_during_undo
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .0;
                    let live_snap = self.registry.snapshot(&crate::types::AgentSnapshotOptions {
                        include_off_page: Some(true),
                        limit: Some(0),
                        ..Default::default()
                    });
                    let pre_repair_by_ref: HashMap<&str, &crate::types::AgentComponent> =
                        live_snap.iter().map(|c| (c.r#ref.as_str(), c)).collect();
                    let (restore_res, sync_touched) = run_single_undo_step(&step, Some(repair_tok));
                    let mut repair_cascades: HashSet<(String, String)> = HashSet::new();
                    for ev in &restore_res.changes {
                        repair_cascades.insert((ev.r#ref.clone(), ev.key.clone()));
                    }
                    for k_pair in sync_touched.keys() {
                        repair_cascades.insert(k_pair.clone());
                    }
                    let mut promoted_during_repair: HashSet<(String, String)> = HashSet::new();
                    for k_pair in &repair_cascades {
                        if let Some((other_c_idx, _)) =
                            protected_conflicts
                                .iter()
                                .enumerate()
                                .find(|(i, (r, k, _, _))| {
                                    *i != c_idx && r == &k_pair.0 && k == &k_pair.1
                                })
                        {
                            // A later repair overwrote an earlier-repaired sibling; make it
                            // eligible again within the bounded pass limit.
                            repaired_conflict_indices.remove(&other_c_idx);
                        }
                        if let Some(comp_before) = pre_repair_by_ref.get(k_pair.0.as_str()) {
                            let live_before = comp_before
                                .state
                                .get(&k_pair.1)
                                .cloned()
                                .unwrap_or(Value::Null);
                            if let Some(slot) = protected_conflicts
                                .iter_mut()
                                .find(|(r, k, _, _)| r == &k_pair.0 && k == &k_pair.1)
                            {
                                let changed_externally = match touched_by_undo_steps.get(k_pair) {
                                    None => live_before != slot.2,
                                    Some(last_undo_val) => live_before != *last_undo_val,
                                };
                                if changed_externally {
                                    slot.2 = live_before.clone();
                                    slot.3 = resolve_inverse_step(
                                        &self.registry,
                                        &k_pair.0,
                                        &k_pair.1,
                                        live_before,
                                        comp_before,
                                    );
                                    applied_ext_seq.insert(k_pair.clone(), pre_repair_ext_seq);
                                }
                            } else if k_pair != &(ref_id.clone(), key.clone())
                                && let Some((planned_idx, _)) = planned
                                    .iter()
                                    .enumerate()
                                    .find(|(_, (r, k, _, _, _))| r == &k_pair.0 && k == &k_pair.1)
                            {
                                let expected_before =
                                    expected_live.get(k_pair).cloned().unwrap_or(Value::Null);
                                if live_before != expected_before {
                                    skipped_due_to_conflict.insert(planned_idx);
                                    promoted_during_repair.insert(k_pair.clone());
                                    applied_ext_seq.insert(k_pair.clone(), pre_repair_ext_seq);
                                    let restore_step = resolve_inverse_step(
                                        &self.registry,
                                        &k_pair.0,
                                        &k_pair.1,
                                        live_before.clone(),
                                        comp_before,
                                    );
                                    protected_conflicts.push((
                                        k_pair.0.clone(),
                                        k_pair.1.clone(),
                                        live_before,
                                        restore_step,
                                    ));
                                } else if restored_ok_indices.contains(&planned_idx) {
                                    clobbered_after_restore.insert(planned_idx);
                                }
                            }
                        }
                    }
                    let after_restore = snapshot_all_live_values();
                    touched_by_undo_steps.insert(
                        (ref_id.clone(), key.clone()),
                        after_restore
                            .get(&(ref_id, key))
                            .cloned()
                            .unwrap_or(Value::Null),
                    );
                    for ev in restore_res.changes {
                        let ev_pair = (ev.r#ref, ev.key);
                        touched_by_undo_steps.insert(ev_pair.clone(), ev.value.clone());
                        if !promoted_during_repair.contains(&ev_pair) {
                            expected_live.insert(ev_pair, ev.value);
                        }
                    }
                    for (k_pair, sync_val) in sync_touched {
                        touched_by_undo_steps.insert(k_pair.clone(), sync_val.clone());
                        if !promoted_during_repair.contains(&k_pair) {
                            expected_live.insert(k_pair, sync_val);
                        }
                    }
                }
            }
            // Retry any previously-restored planned keys that a sibling repair just clobbered.
            let (reclobbered_planned, _) =
                find_unrestored(&skipped_due_to_conflict, &clobbered_after_restore);
            for idx in reclobbered_planned {
                if !restored_ok_indices.contains(&idx) || !clobbered_after_restore.contains(&idx) {
                    continue;
                }
                let (ref_id, key, expected_prev, _, recorded_tok) = &planned[idx];
                let ext_touched = external_edited_during_undo
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .1
                    .contains_key(&(ref_id.clone(), key.clone()));
                if ext_touched {
                    skipped_due_to_conflict.insert(idx);
                    continue;
                }
                let Some((comp_now, retry_tok)) = self.registry.live_component_with_token(ref_id)
                else {
                    continue;
                };
                if recorded_tok.is_some_and(|orig| orig != retry_tok) {
                    continue;
                }
                let live_val = comp_now.state.get(key).cloned().unwrap_or(Value::Null);
                let expected_val = expected_live
                    .get(&(ref_id.clone(), key.clone()))
                    .cloned()
                    .unwrap_or(Value::Null);
                if live_val != expected_val {
                    skipped_due_to_conflict.insert(idx);
                    continue;
                }
                let Some(step) = resolve_inverse_step(
                    &self.registry,
                    ref_id,
                    key,
                    expected_prev.clone(),
                    &comp_now,
                ) else {
                    continue;
                };
                made_progress = true;
                let pre_retry_ext_seq = external_edited_during_undo
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .0;
                let snap_now = self.registry.snapshot(&crate::types::AgentSnapshotOptions {
                    include_off_page: Some(true),
                    limit: Some(0),
                    ..Default::default()
                });
                let pre_retry_by_ref: HashMap<&str, &crate::types::AgentComponent> =
                    snap_now.iter().map(|c| (c.r#ref.as_str(), c)).collect();
                let (retry_res, sync_touched) = run_single_undo_step(&step, Some(retry_tok));
                let mut retry_cascades: HashSet<(String, String)> = HashSet::new();
                for ev in &retry_res.changes {
                    retry_cascades.insert((ev.r#ref.clone(), ev.key.clone()));
                }
                for k_pair in sync_touched.keys() {
                    retry_cascades.insert(k_pair.clone());
                }
                let target_pair = (ref_id.clone(), key.clone());
                let mut promoted_during_retry: HashSet<(String, String)> = HashSet::new();
                for k_pair in &retry_cascades {
                    if let Some((other_c_idx, _)) = protected_conflicts
                        .iter()
                        .enumerate()
                        .find(|(_, (r, k, _, _))| r == &k_pair.0 && k == &k_pair.1)
                    {
                        repaired_conflict_indices.remove(&other_c_idx);
                    }
                    if let Some(comp_before) = pre_retry_by_ref.get(k_pair.0.as_str()) {
                        let live_before = comp_before
                            .state
                            .get(&k_pair.1)
                            .cloned()
                            .unwrap_or(Value::Null);
                        if let Some(slot) = protected_conflicts
                            .iter_mut()
                            .find(|(r, k, _, _)| r == &k_pair.0 && k == &k_pair.1)
                        {
                            let changed_externally = match touched_by_undo_steps.get(k_pair) {
                                None => live_before != slot.2,
                                Some(last_undo_val) => live_before != *last_undo_val,
                            };
                            if changed_externally {
                                slot.2 = live_before.clone();
                                slot.3 = resolve_inverse_step(
                                    &self.registry,
                                    &k_pair.0,
                                    &k_pair.1,
                                    live_before,
                                    comp_before,
                                );
                                applied_ext_seq.insert(k_pair.clone(), pre_retry_ext_seq);
                            }
                        } else if k_pair != &target_pair
                            && let Some((planned_idx, _)) = planned
                                .iter()
                                .enumerate()
                                .find(|(_, (r, k, _, _, _))| r == &k_pair.0 && k == &k_pair.1)
                        {
                            let expected_before =
                                expected_live.get(k_pair).cloned().unwrap_or(Value::Null);
                            if live_before != expected_before {
                                skipped_due_to_conflict.insert(planned_idx);
                                promoted_during_retry.insert(k_pair.clone());
                                applied_ext_seq.insert(k_pair.clone(), pre_retry_ext_seq);
                                let restore_step = resolve_inverse_step(
                                    &self.registry,
                                    &k_pair.0,
                                    &k_pair.1,
                                    live_before.clone(),
                                    comp_before,
                                );
                                protected_conflicts.push((
                                    k_pair.0.clone(),
                                    k_pair.1.clone(),
                                    live_before,
                                    restore_step,
                                ));
                            } else if restored_ok_indices.contains(&planned_idx) {
                                clobbered_after_restore.insert(planned_idx);
                            }
                        }
                    }
                }
                let after_retry = snapshot_all_live_values();
                let after_target_val = after_retry
                    .get(&target_pair)
                    .cloned()
                    .unwrap_or(Value::Null);
                expected_live.insert(target_pair.clone(), after_target_val.clone());
                touched_by_undo_steps.insert(target_pair, after_target_val);
                for ev in retry_res.changes {
                    let ev_pair = (ev.r#ref, ev.key);
                    touched_by_undo_steps.insert(ev_pair.clone(), ev.value.clone());
                    if !promoted_during_retry.contains(&ev_pair) {
                        expected_live.insert(ev_pair, ev.value);
                    }
                }
                for (k_pair, sync_val) in sync_touched {
                    touched_by_undo_steps.insert(k_pair.clone(), sync_val.clone());
                    if !promoted_during_retry.contains(&k_pair) {
                        expected_live.insert(k_pair, sync_val);
                    }
                }
                if let Some(r) = retry_res.results.into_iter().next() {
                    if let Some(&res_idx) = result_idx_by_planned.get(&idx) {
                        results[res_idx] = r;
                    } else {
                        result_idx_by_planned.insert(idx, results.len());
                        results.push(r);
                    }
                }
            }
            if !made_progress {
                break;
            }
        }

        sync_protected_with_external(&mut protected_conflicts, &mut applied_ext_seq);
        let (still_unrestored, settle_conflicts) =
            find_unrestored(&skipped_due_to_conflict, &clobbered_after_restore);
        let still_clobbered_conflicts = find_clobbered_conflicts(
            &protected_conflicts,
            &protected_tokens,
            &touched_by_undo_steps,
        );
        conflicts += settle_conflicts + still_clobbered_conflicts.len();
        let applied = planned
            .len()
            .saturating_sub(skipped_no_setter.len() + still_unrestored.len() + settle_conflicts);
        let ok = results.iter().all(|r| r.ok)
            && still_unrestored.is_empty()
            && settle_conflicts == 0
            && still_clobbered_conflicts.is_empty();
        Some(UndoBatchResult {
            ok,
            applied,
            skipped,
            conflicts,
            results,
        })
    }
}

fn is_redacted_value(v: &Value) -> bool {
    matches!(v, Value::String(s) if s == REDACTED)
}

fn is_reversible_key(key: &str) -> bool {
    matches!(
        key,
        "value" | "checked" | "open" | "pressed" | "query" | "order"
    )
}

fn resolve_inverse_step(
    registry: &AgentRegistry,
    ref_id: &str,
    key: &str,
    prev: Value,
    comp: &crate::types::AgentComponent,
) -> Option<AgentStep> {
    // Never invoke an inverse or repair setter on a control that is currently secret/masked
    // or with a redacted endpoint value.
    if registry.is_control_secret(ref_id) || is_redacted_value(&prev) {
        return None;
    }
    let has = |name: &str| comp.actions.iter().any(|a| a == name);
    match key {
        "value" => {
            if prev.is_null() {
                if has("clearSelection") {
                    Some(AgentStep::new(ref_id, "clearSelection"))
                } else if has("clear") && comp.component != "combobox" {
                    Some(AgentStep::new(ref_id, "clear"))
                } else {
                    None
                }
            } else {
                // On `closed: true` controls with an item provider, verify exact enabled
                // option value availability directly against the uncapped option list:
                // - Never allow `setValue` to silently match an unrelated option by label
                //   when the previous option value has been removed.
                // - When `prev == ""` and no enabled `""` option exists (including when the
                //   closed option list became empty), use `clearSelection` if available.
                let closed_items = registry.closed_control_items(ref_id);
                let prev_str = prev.as_str();
                if let Some((true, Some(items))) = closed_items {
                    let exact_enabled_exists = prev_str.is_some_and(|target| {
                        items
                            .iter()
                            .any(|item| !item.is_disabled() && item.value == target)
                    });
                    // On `closed: true` controls with an item provider, require the exact
                    // recorded option value to still exist and be enabled (never falling back
                    // to `clearSelection` or label matching when a previous option — including
                    // `""` — was removed or disabled). Unselected state is represented as `null`
                    // and handled by the `prev.is_null()` branch above.
                    if !exact_enabled_exists {
                        return None;
                    }
                }
                if has("setValue") {
                    Some(AgentStep::new(ref_id, "setValue").with_arg(prev))
                } else if has("select") {
                    Some(AgentStep::new(ref_id, "select").with_arg(prev))
                } else {
                    None
                }
            }
        }
        "checked" if has("setChecked") && prev.is_boolean() => {
            Some(AgentStep::new(ref_id, "setChecked").with_arg(prev))
        }
        "open" if has("setOpen") && prev.is_boolean() => {
            Some(AgentStep::new(ref_id, "setOpen").with_arg(prev))
        }
        "pressed" if has("setPressed") && prev.is_boolean() => {
            Some(AgentStep::new(ref_id, "setPressed").with_arg(prev))
        }
        "query" => {
            if prev.is_null() {
                if has("clear") {
                    Some(AgentStep::new(ref_id, "clear"))
                } else {
                    None
                }
            } else if has("setQuery") && prev.is_string() {
                Some(AgentStep::new(ref_id, "setQuery").with_arg(prev))
            } else {
                None
            }
        }
        "order" if has("reorder") && prev.is_array() => {
            Some(AgentStep::new(ref_id, "reorder").with_arg(prev))
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use serde_json::json;

    use super::*;
    use crate::registry::{ActionOutcome, ComponentDescriptor};

    #[test]
    fn agent_history_records_batches_skips_secrets_and_non_agent_and_undoes() {
        let registry = AgentRegistry::new();
        let theme = Arc::new(Mutex::new("light".to_string()));
        let sync = Arc::new(Mutex::new(false));
        let token = Arc::new(Mutex::new("s0".to_string()));

        let t_r = Arc::clone(&theme);
        let t_w = Arc::clone(&theme);
        let _g1 = registry.register(
            ComponentDescriptor::new("select")
                .id("theme")
                .label("Theme")
                .auto_observe(true)
                .state_fn(move || {
                    let mut m = BTreeMap::new();
                    m.insert("value".to_string(), json!(t_r.lock().unwrap().clone()));
                    m
                })
                .action("setValue", move |args| {
                    *t_w.lock().unwrap() = args[0].as_str().unwrap().to_string();
                    ActionOutcome::Ok
                }),
        );

        let s_r = Arc::clone(&sync);
        let s_w = Arc::clone(&sync);
        let _g2 = registry.register(
            ComponentDescriptor::new("switch")
                .id("sync")
                .label("Sync")
                .auto_observe(true)
                .state_fn(move || {
                    let mut m = BTreeMap::new();
                    m.insert("checked".to_string(), json!(*s_r.lock().unwrap()));
                    m
                })
                .action("setChecked", move |args| {
                    *s_w.lock().unwrap() = args[0].as_bool().unwrap();
                    ActionOutcome::Ok
                }),
        );

        let k_r = Arc::clone(&token);
        let k_w = Arc::clone(&token);
        let _g3 = registry.register(
            ComponentDescriptor::new("input")
                .id("api-key")
                .label("API Key")
                .secret(true)
                .auto_observe(true)
                .state_fn(move || {
                    let mut m = BTreeMap::new();
                    m.insert("value".to_string(), json!(k_r.lock().unwrap().clone()));
                    m
                })
                .action("setValue", move |args| {
                    *k_w.lock().unwrap() = args[0].as_str().unwrap().to_string();
                    ActionOutcome::Ok
                }),
        );

        let history = AgentHistory::attach(&registry, 2);

        // 1. Pointer change is ignored by AgentHistory.
        registry.emit_change(
            "theme",
            "value",
            json!("sepia"),
            json!("light"),
            "pointer-click",
            ChangeSource::Pointer,
        );
        assert!(history.is_empty());

        // 2. Agent batch modifying theme twice + sync + secret token.
        history.record_batch(|| {
            let res = registry.act_batch(
                &[
                    AgentStep::new("theme", "setValue").with_arg(json!("dark")),
                    AgentStep::new("theme", "setValue").with_arg(json!("midnight")),
                    AgentStep::new("sync", "setChecked").with_arg(json!(true)),
                    AgentStep::new("api-key", "setValue").with_arg(json!("s1")),
                ],
                ActOptions::default(),
            );
            assert!(res.ok);
        });

        assert_eq!(history.len(), 1);
        // Secret change must NOT be recorded in history.
        assert!(
            !history.batches()[0]
                .changes
                .iter()
                .any(|c| c.id == "api-key")
        );
        assert_eq!(*theme.lock().unwrap(), "midnight");
        assert!(*sync.lock().unwrap());
        assert_eq!(*token.lock().unwrap(), "s1");

        // 3. Undo last batch restores theme to earliest previous ("light") and sync to false,
        // leaves secret untouched, and does NOT push a new history entry.
        let undone = history.undo_last_batch().expect("batch to undo");
        assert!(undone.ok);
        assert_eq!(undone.applied, 2);
        assert_eq!(undone.skipped, 0);
        assert_eq!(undone.conflicts, 0);
        assert_eq!(*theme.lock().unwrap(), "light");
        assert!(!*sync.lock().unwrap());
        assert_eq!(*token.lock().unwrap(), "s1");
        assert!(history.is_empty());

        // 3b. Conflict preservation: if the user edits a control after the agent mutated it,
        // `undo_last_batch` preserves the user's edit and reports `conflicts == 1`.
        history.record_batch(|| {
            let res = registry.act_batch(
                &[
                    AgentStep::new("theme", "setValue").with_arg(json!("ocean")),
                    AgentStep::new("sync", "setChecked").with_arg(json!(true)),
                ],
                ActOptions::default(),
            );
            assert!(res.ok);
        });
        // User manually overrides `theme` to "solarized" afterward.
        *theme.lock().unwrap() = "solarized".to_string();
        let conflict_undo = history.undo_last_batch().expect("conflict batch");
        assert!(conflict_undo.ok);
        assert_eq!(conflict_undo.applied, 1); // `sync` restored
        assert_eq!(conflict_undo.conflicts, 1); // `theme` preserved
        assert_eq!(*theme.lock().unwrap(), "solarized");
        assert!(!*sync.lock().unwrap());

        // 4. Bounded max_batches=2 evicts oldest batch.
        registry.act(
            &[AgentStep::new("theme", "setValue").with_arg(json!("a"))],
            None,
        );
        registry.act(
            &[AgentStep::new("theme", "setValue").with_arg(json!("b"))],
            None,
        );
        registry.act(
            &[AgentStep::new("theme", "setValue").with_arg(json!("c"))],
            None,
        );
        assert_eq!(history.len(), 2);
        assert_eq!(history.batches()[0].changes[0].value, json!("b"));
        assert_eq!(history.batches()[1].changes[0].value, json!("c"));

        // 5. Nested record_batch coalesces into a single outer batch until outer exit.
        history.clear();
        history.record_batch(|| {
            registry.act(
                &[AgentStep::new("theme", "setValue").with_arg(json!("d"))],
                None,
            );
            history.record_batch(|| {
                registry.act(
                    &[AgentStep::new("sync", "setChecked").with_arg(json!(true))],
                    None,
                );
            });
            // Still inside outer record_batch -> must not have flushed yet!
            assert_eq!(history.len(), 0);
            registry.act(
                &[AgentStep::new("theme", "setValue").with_arg(json!("e"))],
                None,
            );
        });
        assert_eq!(history.len(), 1);
        assert_eq!(history.batches()[0].changes.len(), 3);

        // 6. Undoing propagates ChangeSource::Programmatic so a second attached AgentHistory
        // does NOT record the undo as a new agent edit.
        let observer_history = AgentHistory::attach(&registry, 10);
        let u_nested = history.undo_last_batch().expect("undo nested batch");
        assert!(u_nested.ok);
        assert!(observer_history.is_empty());

        // 7. List-style control exposing only `select` (no `setValue`) resolves inverse cleanly.
        let list_sel = Arc::new(Mutex::new("item-1".to_string()));
        let ls_r = Arc::clone(&list_sel);
        let ls_w = Arc::clone(&list_sel);
        let _g_list = registry.register(
            ComponentDescriptor::new("list")
                .id("items")
                .label("Items")
                .auto_observe(true)
                .state_fn(move || {
                    let mut m = BTreeMap::new();
                    m.insert("value".to_string(), json!(ls_r.lock().unwrap().clone()));
                    m
                })
                .action("select", move |args| {
                    *ls_w.lock().unwrap() = args[0].as_str().unwrap().to_string();
                    ActionOutcome::Ok
                }),
        );
        history.record_batch(|| {
            let res = registry.act_batch(
                &[AgentStep::new("items", "select").with_arg(json!("item-2"))],
                ActOptions::default(),
            );
            assert!(res.ok);
        });
        assert_eq!(*list_sel.lock().unwrap(), "item-2");
        let u_list = history.undo_last_batch().expect("undo select-only list");
        assert!(u_list.ok);
        assert_eq!(u_list.applied, 1);
        assert_eq!(*list_sel.lock().unwrap(), "item-1");
    }
}
