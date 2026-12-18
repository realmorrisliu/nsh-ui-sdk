//! Reactive Agent Presence store, `ElementRef` coordinate resolution, and
//! automatic idle fade-out for Human-Agent Co-use virtual cursors.

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use nsh_core::prelude::{
    Accessible, ElementRef, Measurement, Signal, cleanup, element_ref, provide_context,
    set_timeout, signal, spawn, try_os, untracked, use_context,
};
use nsh_ui_agent::{AgentActor, AgentPresenceEvent, AgentPresencePhase};
use serde::{Deserialize, Serialize};

use crate::agent::use_agent_root;

/// Default inactivity duration after which an agent cursor fades to [`AgentPresencePhase::Idle`].
pub const DEFAULT_IDLE_TIMEOUT: Duration = Duration::from_millis(3500);

/// Window-relative bounding rectangle of a targeted UI control in logical points.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentCursorBounds {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
}

impl AgentCursorBounds {
    /// Converts a live `nsh-core` [`Measurement`] (`page` origin + `frame.size`)
    /// into [`AgentCursorBounds`], returning `None` for zero-sized or non-finite layouts.
    pub fn from_measurement(measurement: Measurement) -> Option<Self> {
        let x = measurement.page.x.0;
        let y = measurement.page.y.0;
        let width = measurement.frame.size.width.0;
        let height = measurement.frame.size.height.0;
        if !x.is_finite()
            || !y.is_finite()
            || !width.is_finite()
            || !height.is_finite()
            || width <= 0.0
            || height <= 0.0
        {
            return None;
        }
        Some(Self {
            x,
            y,
            width,
            height,
        })
    }
}

/// Reactive visual state for a single agent's virtual cursor in the window.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentCursorState {
    pub actor: AgentActor,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target_ref: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub section: Option<String>,
    pub action: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
    pub phase: AgentPresencePhase,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bounds: Option<AgentCursorBounds>,
    pub active: bool,
    pub seq: u64,
}

struct PresenceStoreInner {
    idle_timeout: Duration,
    last_seq: u64,
    elements: BTreeMap<String, ElementRef>,
    last_target_key_by_actor: BTreeMap<String, String>,
    last_activity_by_actor: BTreeMap<String, (u64, Instant)>,
}

impl Default for PresenceStoreInner {
    fn default() -> Self {
        Self {
            idle_timeout: DEFAULT_IDLE_TIMEOUT,
            last_seq: 0,
            elements: BTreeMap::new(),
            last_target_key_by_actor: BTreeMap::new(),
            last_activity_by_actor: BTreeMap::new(),
        }
    }
}

/// Reactive `Signal`-backed store tracking one or more concurrent agents'
/// virtual cursor states, target element bindings, and idle fade-out timers.
#[derive(Clone)]
pub struct AgentPresenceStore {
    cursors: Signal<Vec<AgentCursorState>>,
    enabled: Signal<bool>,
    inner: Arc<Mutex<PresenceStoreInner>>,
}

impl std::fmt::Debug for AgentPresenceStore {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let count = untracked(|| self.cursors.try_get()).map_or(0, |v| v.len());
        let enabled = untracked(|| self.enabled.try_get()).unwrap_or(false);
        f.debug_struct("AgentPresenceStore")
            .field("cursor_count", &count)
            .field("enabled", &enabled)
            .finish()
    }
}

impl AgentPresenceStore {
    /// Creates a new reactive [`AgentPresenceStore`] on the current NSH owner.
    pub fn new() -> Self {
        Self {
            cursors: signal(Vec::new()),
            enabled: signal(true),
            inner: Arc::new(Mutex::new(PresenceStoreInner::default())),
        }
    }

    /// Returns all tracked agent cursor states (reactive read).
    pub fn cursors(&self) -> Vec<AgentCursorState> {
        self.cursors.try_get().unwrap_or_default()
    }

    /// Returns only currently active (non-idle) agent cursor states (reactive read).
    pub fn active_cursors(&self) -> Vec<AgentCursorState> {
        self.cursors()
            .into_iter()
            .filter(|c| c.active && c.phase != AgentPresencePhase::Idle)
            .collect()
    }

    /// Returns the current cursor state for `actor_id`, if present (reactive read).
    pub fn cursor_for(&self, actor_id: &str) -> Option<AgentCursorState> {
        self.cursors().into_iter().find(|c| c.actor.id == actor_id)
    }

    /// Returns whether the presence overlay is enabled (reactive read).
    pub fn is_enabled(&self) -> bool {
        self.enabled.try_get().unwrap_or(false)
    }

    /// Enables or disables agent presence rendering.
    pub fn set_enabled(&self, enabled: bool) {
        let _ = self.enabled.try_set(enabled);
    }

    /// Returns the configured inactivity timeout before cursors transition to `Idle`.
    pub fn idle_timeout(&self) -> Duration {
        self.inner
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .idle_timeout
    }

    /// Updates the inactivity timeout before cursors transition to `Idle`.
    pub fn set_idle_timeout(&self, timeout: Duration) {
        self.inner
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .idle_timeout = timeout;
    }

    /// Clears all tracked agent cursor states immediately.
    pub fn clear(&self) {
        {
            let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            inner.last_target_key_by_actor.clear();
            inner.last_activity_by_actor.clear();
        }
        let _ = self.cursors.try_set(Vec::new());
    }

    /// Removes the cursor state for a single `actor_id`.
    pub fn clear_actor(&self, actor_id: &str) {
        {
            let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            inner.last_target_key_by_actor.remove(actor_id);
            inner.last_activity_by_actor.remove(actor_id);
        }
        let mut next = untracked(|| self.cursors.try_get()).unwrap_or_default();
        next.retain(|c| c.actor.id != actor_id);
        let _ = self.cursors.try_set(next);
    }

    /// Associates a control `id` or runtime `ref` with its mounted [`ElementRef`]
    /// so presence events can asynchronously resolve layout bounds.
    pub fn bind_element(&self, control_id_or_ref: impl Into<String>, element: ElementRef) {
        let key = control_id_or_ref.into();
        if key.is_empty() {
            return;
        }
        self.inner
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .elements
            .insert(key, element);
    }

    /// Removes a previously bound [`ElementRef`] (typically called from `cleanup`).
    pub fn unbind_element(&self, control_id_or_ref: &str) {
        self.inner
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .elements
            .remove(control_id_or_ref);
    }

    /// Reports a non-widget domain action (e.g. 3D camera orbit, background save)
    /// that renders in the fallback corner status pill (`bounds: None`).
    pub fn report_domain_action(
        &self,
        actor: AgentActor,
        action: impl Into<String>,
        label: Option<String>,
        detail: Option<String>,
    ) {
        let event = AgentPresenceEvent {
            actor,
            target_ref: None,
            control_id: None,
            label,
            section: None,
            action: action.into(),
            detail,
            phase: AgentPresencePhase::Acting,
            secret: false,
            seq: 0,
        };
        self.handle_event(event);
    }

    /// Processes an incoming [`AgentPresenceEvent`] synchronously without blocking `act()`,
    /// scheduling asynchronous `ElementRef::measure()` resolution and idle fade-out when
    /// running inside a live `nsh-core` engine.
    pub fn handle_event(&self, event: AgentPresenceEvent) {
        if event.is_clear_all() {
            self.clear();
            return;
        }

        let actor_id = event.actor.id.clone();
        let target_key = event
            .control_id
            .clone()
            .or_else(|| event.target_ref.clone());

        let (seq, idle_timeout, bound_el, same_target) = {
            let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            let next_seq = inner.last_seq.saturating_add(1).max(event.seq);
            inner.last_seq = next_seq;
            let same_target = target_key.as_ref().is_some_and(|k| {
                inner
                    .last_target_key_by_actor
                    .get(&actor_id)
                    .is_some_and(|prev| prev == k)
            });
            match &target_key {
                Some(k) => {
                    inner
                        .last_target_key_by_actor
                        .insert(actor_id.clone(), k.clone());
                }
                None => {
                    inner.last_target_key_by_actor.remove(&actor_id);
                }
            }
            if event.phase == AgentPresencePhase::Idle {
                inner.last_activity_by_actor.remove(&actor_id);
            } else {
                inner
                    .last_activity_by_actor
                    .insert(actor_id.clone(), (next_seq, Instant::now()));
            }
            let bound_el = event
                .control_id
                .as_deref()
                .and_then(|id| inner.elements.get(id).copied())
                .or_else(|| {
                    event
                        .target_ref
                        .as_deref()
                        .and_then(|r| inner.elements.get(r).copied())
                });
            (next_seq, inner.idle_timeout, bound_el, same_target)
        };

        let detail = if event.secret { None } else { event.detail };
        let active = event.phase != AgentPresencePhase::Idle;

        let mut next_list = untracked(|| self.cursors.try_get()).unwrap_or_default();
        let existing_bounds = next_list
            .iter()
            .find(|c| c.actor.id == actor_id)
            .and_then(|c| if same_target { c.bounds } else { None });

        let next_state = AgentCursorState {
            actor: event.actor,
            target_ref: event.target_ref,
            label: event.label,
            section: event.section,
            action: event.action,
            detail,
            phase: event.phase,
            bounds: existing_bounds,
            active,
            seq,
        };

        if let Some(slot) = next_list.iter_mut().find(|c| c.actor.id == actor_id) {
            *slot = next_state;
        } else {
            next_list.push(next_state);
        }
        let _ = self.cursors.try_set(next_list);

        if try_os().is_some() {
            if active && let Some(el) = bound_el {
                let answer = el.measure();
                let store = self.clone();
                let actor_for_measure = actor_id.clone();
                let target_for_measure = target_key.clone();
                drop(spawn(async move {
                    if let Some(measurement) = answer.await {
                        store.apply_measurement_for_target(
                            &actor_for_measure,
                            seq,
                            target_for_measure.as_deref(),
                            measurement,
                        );
                    }
                }));
            }

            if active && !idle_timeout.is_zero() {
                let store = self.clone();
                let actor_for_timer = actor_id;
                drop(set_timeout(idle_timeout, move || {
                    store.mark_idle_if_seq(&actor_for_timer, seq);
                }));
            }
        }
    }

    /// Applies an asynchronous [`Measurement`] to `actor_id` if no newer target
    /// event has superseded `expected_seq`.
    pub fn apply_measurement(&self, actor_id: &str, expected_seq: u64, measurement: Measurement) {
        self.apply_measurement_for_target(actor_id, expected_seq, None, measurement);
    }

    fn apply_measurement_for_target(
        &self,
        actor_id: &str,
        expected_seq: u64,
        expected_target_key: Option<&str>,
        measurement: Measurement,
    ) {
        let Some(bounds) = AgentCursorBounds::from_measurement(measurement) else {
            return;
        };
        if let Some(expected_key) = expected_target_key {
            let current_matches = self
                .inner
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .last_target_key_by_actor
                .get(actor_id)
                .is_some_and(|k| k == expected_key);
            if !current_matches {
                return;
            }
        }
        self.apply_bounds(actor_id, expected_seq, bounds);
    }

    /// Applies resolved [`AgentCursorBounds`] to `actor_id` if its current `seq`
    /// matches `expected_seq` (or is still on the same target from a subsequent
    /// `Settled` event).
    pub fn apply_bounds(&self, actor_id: &str, expected_seq: u64, bounds: AgentCursorBounds) {
        let mut next = untracked(|| self.cursors.try_get()).unwrap_or_default();
        let Some(slot) = next.iter_mut().find(|c| c.actor.id == actor_id) else {
            return;
        };
        if slot.seq < expected_seq {
            return;
        }
        if slot.seq != expected_seq && slot.bounds.is_some() {
            return;
        }
        slot.bounds = Some(bounds);
        let _ = self.cursors.try_set(next);
    }

    /// Transitions `actor_id` to [`AgentPresencePhase::Idle`] (`active = false`) if
    /// no newer event has arrived since `expected_seq`.
    pub fn mark_idle_if_seq(&self, actor_id: &str, expected_seq: u64) {
        let mut next = untracked(|| self.cursors.try_get()).unwrap_or_default();
        let Some(slot) = next.iter_mut().find(|c| c.actor.id == actor_id) else {
            return;
        };
        if slot.seq != expected_seq {
            return;
        }
        slot.phase = AgentPresencePhase::Idle;
        slot.active = false;
        let _ = self.cursors.try_set(next);
        self.inner
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .last_activity_by_actor
            .remove(actor_id);
    }

    /// Deterministic idle expiration helper for tests: marks any actor whose last
    /// activity is at least `idle_timeout` before `now` as `Idle` (`active = false`).
    pub fn expire_idle_at(&self, now: Instant) {
        let expired: Vec<(String, u64)> = {
            let inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            inner
                .last_activity_by_actor
                .iter()
                .filter_map(|(actor_id, (seq, at))| {
                    if now.saturating_duration_since(*at) >= inner.idle_timeout {
                        Some((actor_id.clone(), *seq))
                    } else {
                        None
                    }
                })
                .collect()
        };
        for (actor_id, seq) in expired {
            self.mark_idle_if_seq(&actor_id, seq);
        }
    }
}

impl Default for AgentPresenceStore {
    fn default() -> Self {
        Self::new()
    }
}

/// Looks up an already-provided [`AgentPresenceStore`] from ambient `nsh-core` context.
pub fn use_agent_presence_store() -> Option<AgentPresenceStore> {
    use_context::<AgentPresenceStore>()
}

/// Creates (or reuses) an ambient [`AgentPresenceStore`] hooked into [`use_agent_root`],
/// subscribing to [`AgentPresenceEvent`] updates and automatically unsubscribing and
/// clearing state on owner `cleanup`.
pub fn use_agent_presence() -> AgentPresenceStore {
    if let Some(existing) = use_agent_presence_store() {
        return existing;
    }
    let registry = use_agent_root();
    let store = AgentPresenceStore::new();
    provide_context(store.clone());

    let sink_store = store.clone();
    let guard = registry.subscribe_presence(Arc::new(move |event| {
        sink_store.handle_event(event);
    }));

    let cleanup_store = store.clone();
    cleanup(move || {
        cleanup_store.clear();
        drop(guard);
    });

    store
}

/// Binds a mounted [`ElementRef`] to the ambient [`AgentPresenceStore`] (if present)
/// under `control_id_or_ref`, automatically unbinding on owner `cleanup`.
pub fn bind_presence_element(control_id_or_ref: impl Into<String>, element: ElementRef) {
    let Some(store) = use_agent_presence_store() else {
        return;
    };
    let key = control_id_or_ref.into();
    if key.is_empty() {
        return;
    }
    store.bind_element(key.clone(), element);
    cleanup(move || store.unbind_element(&key));
}

/// Attaches an [`ElementRef`] to `view` and binds it to the ambient
/// [`AgentPresenceStore`] only when a presence store is active in context.
pub(crate) fn maybe_bind_presence_element<V: Accessible>(view: V, control_id_or_ref: &str) -> V {
    let Some(store) = use_agent_presence_store() else {
        return view;
    };
    if control_id_or_ref.is_empty() {
        return view;
    }
    let el = element_ref();
    let key = control_id_or_ref.to_string();
    store.bind_element(key.clone(), el);
    cleanup(move || store.unbind_element(&key));
    view.element_ref(&el)
}
