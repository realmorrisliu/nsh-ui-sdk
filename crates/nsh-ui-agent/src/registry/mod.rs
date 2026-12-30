#![forbid(unsafe_code)]

mod approval;
mod descriptors;
mod dispatch;
mod observe;
mod off_page;
mod snapshot;

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
#[cfg(not(target_arch = "wasm32"))]
use std::time::{SystemTime, UNIX_EPOCH};

use serde_json::Value;

use crate::guard::{
    AgentActionRequest, AllowDecision, DEFAULT_CONFIRM_TOKEN_TTL, try_generate_confirm_key,
};
use crate::presence::{AgentPresenceEvent, PresenceSink};
use crate::types::{
    AgentComponent, AgentItem, AgentScopeMeta, ChangeSource, ObserveOptions, ObservedChange,
};
use descriptors::PendingApprovalRecord;
use off_page::{
    TargetMatch, find_matching_off_page, resolve_live_target, resolve_off_page_target,
    snapshot_reveal_chain,
};
use snapshot::{merge_descriptor_actions, non_empty_opt};

pub use descriptors::{
    ActionContext, ActionHandler, ActionOutcome, ApprovalStatus, BoolFn, ClosedProbeHook,
    ComponentDescriptor, ConfirmRequestHook, ContextActionHandler, HostApprovalHook, ItemsFn,
    LabelFn, ObserveListener, OffPageDescriptor, PendingApprovalInfo, SettleHook, StateFn, TextFn,
    VersionFn, current_change_source, with_source,
};

static NEXT_REGISTRY_ID: AtomicU64 = AtomicU64::new(1);

const MAX_PENDING_HOST_APPROVALS: usize = 64;
const MAX_APPROVAL_ARGS_BYTES: usize = 64 * 1024;

thread_local! {
    static ACTIVE_SOURCE: Cell<Option<ChangeSource>> = const { Cell::new(None) };
    // Thread-local nesting depth while delivering events to `observe()` subscribers
    // so observer-triggered writes are never captured into `ActResult.changes`.
    static DELIVERING_TO_OBSERVERS: Cell<usize> = const { Cell::new(0) };
    // Per-thread active batch change collector keyed by registry instance_id.
    static ACTIVE_BATCH_CHANGES: RefCell<Option<(u64, Vec<ObservedChange>)>> = const { RefCell::new(None) };
}

/// Options for [`AgentRegistry::act_with_options`] and [`AgentRegistry::act_batch`].
#[derive(Default)]
pub struct ActOptions<'a> {
    pub allow: Option<&'a dyn Fn(&AgentActionRequest) -> bool>,
    pub allow_decision: Option<&'a dyn Fn(&AgentActionRequest) -> AllowDecision>,
    pub settle: Option<&'a dyn Fn()>,
    /// Optional cooperative cancellation flag checked before each step and reveal hop.
    pub cancel: Option<&'a AtomicBool>,
    pub continue_on_error: bool,
}

pub(super) fn is_cancelled(options: &ActOptions<'_>) -> bool {
    options.cancel.is_some_and(|c| c.load(Ordering::Acquire))
}

#[derive(Clone)]
pub(super) enum EntryAction {
    Plain(ActionHandler),
    WithContext(ContextActionHandler),
}

impl EntryAction {
    fn invoke(&self, ctx: &ActionContext, args: &[Value]) -> ActionOutcome {
        match self {
            Self::Plain(handler) => handler(args),
            Self::WithContext(handler) => handler(ctx, args),
        }
    }
}

pub(super) struct LiveEntry {
    token: u64,
    r#ref: String,
    id: String,
    explicit_id: bool,
    component: String,
    scope: AgentScopeMeta,
    label: Option<LabelFn>,
    test_id: Option<LabelFn>,
    state: StateFn,
    actions: Vec<(String, EntryAction)>,
    items: Option<ItemsFn>,
    text: Option<TextFn>,
    disabled: Option<BoolFn>,
    hidden: Option<BoolFn>,
    pending: Option<BoolFn>,
    error: Option<LabelFn>,
    secret: bool,
    closed: bool,
    reveals: bool,
    auto_observe: bool,
    confirm: Option<String>,
    version: Option<VersionFn>,
    controlled_keys: Vec<String>,
}

#[derive(Debug, Clone)]
pub(super) struct ResolvedRevealLink {
    revealer_ref: Option<String>,
    revealer_id: Option<String>,
    revealer_target: Option<String>,
    value: Value,
    action: Option<String>,
}

#[derive(Debug, Clone)]
pub(super) struct OffPageEntry {
    declared_token: Option<u64>,
    r#ref: String,
    id: String,
    explicit_id: bool,
    component: String,
    label: Option<String>,
    section: Option<String>,
    row: Option<String>,
    closed: bool,
    confirm: Option<String>,
    disabled: bool,
    items: Option<Vec<AgentItem>>,
    reveal_chain: Vec<ResolvedRevealLink>,
    snapshot: AgentComponent,
}

#[derive(Clone)]
pub(super) struct ObserveSubscription {
    id: u64,
    options: ObserveOptions,
    listener: ObserveListener,
}

pub(super) struct RegistryInner {
    instance_id: u64,
    wire_instance_id: String,
    app_name: Option<String>,
    windows: Vec<String>,
    next_ref_num: u64,
    next_auto_id: u64,
    next_token: u64,
    next_sub_id: u64,
    next_settle_id: u64,
    next_presence_id: u64,
    presence_seq: u64,
    commit_seq: u64,
    change_seq: u64,
    live_order: Vec<String>,
    entries_by_ref: HashMap<String, Arc<LiveEntry>>,
    entries_by_id: HashMap<String, Arc<LiveEntry>>,
    off_page_order: Vec<String>,
    off_page_by_ref: HashMap<String, OffPageEntry>,
    off_page_ref_by_id: HashMap<String, String>,
    subscriptions: Vec<ObserveSubscription>,
    presence_sinks: Vec<(u64, PresenceSink)>,
    last_commit_by_id: HashMap<String, u64>,
    last_change_by_id: HashMap<String, u64>,
    settle_hook: Option<SettleHook>,
    settle_listeners: Vec<(u64, SettleHook)>,
    closed_probe_hook: Option<ClosedProbeHook>,
    two_phase_confirm: bool,
    confirm_token_ttl: Duration,
    confirm_request_hook: Option<ConfirmRequestHook>,
    confirm_hmac_key: Option<[u8; 32]>,
    used_confirm_nonces: HashMap<String, u64>,
    host_approvals: HashMap<String, PendingApprovalRecord>,
    host_approval_hook: Option<HostApprovalHook>,
}

impl RegistryInner {
    fn new() -> Self {
        let instance_id = NEXT_REGISTRY_ID.fetch_add(1, Ordering::Relaxed);
        #[cfg(not(target_arch = "wasm32"))]
        let (pid, boot_nanos) = (
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0),
        );
        #[cfg(target_arch = "wasm32")]
        let (pid, boot_nanos) = (0_u32, 0_u128);
        Self {
            instance_id,
            wire_instance_id: format!("reg-{pid}-{instance_id}-{boot_nanos:x}"),
            app_name: None,
            windows: Vec::new(),
            next_ref_num: 1,
            next_auto_id: 1,
            next_token: 1,
            next_sub_id: 1,
            next_settle_id: 1,
            next_presence_id: 1,
            presence_seq: 0,
            commit_seq: 0,
            change_seq: 0,
            live_order: Vec::new(),
            entries_by_ref: HashMap::new(),
            entries_by_id: HashMap::new(),
            off_page_order: Vec::new(),
            off_page_by_ref: HashMap::new(),
            off_page_ref_by_id: HashMap::new(),
            subscriptions: Vec::new(),
            presence_sinks: Vec::new(),
            last_commit_by_id: HashMap::new(),
            last_change_by_id: HashMap::new(),
            settle_hook: None,
            settle_listeners: Vec::new(),
            closed_probe_hook: None,
            two_phase_confirm: false,
            confirm_token_ttl: DEFAULT_CONFIRM_TOKEN_TTL,
            confirm_request_hook: None,
            confirm_hmac_key: None,
            used_confirm_nonces: HashMap::new(),
            host_approvals: HashMap::new(),
            host_approval_hook: None,
        }
    }

    fn ensure_confirm_hmac_key(&mut self) -> Result<[u8; 32], &'static str> {
        if let Some(key) = self.confirm_hmac_key {
            return Ok(key);
        }
        let key = try_generate_confirm_key()?;
        self.confirm_hmac_key = Some(key);
        Ok(key)
    }

    fn prune_expired_approvals(&mut self, now_secs: u64) {
        self.host_approvals
            .retain(|_, rec| rec.info.expires_at_secs >= now_secs);
    }

    fn prune_expired_nonces(&mut self, now_secs: u64) {
        self.used_confirm_nonces
            .retain(|_, exp_secs| *exp_secs >= now_secs);
    }

    fn snapshot_live_entries(&self) -> Vec<Arc<LiveEntry>> {
        self.live_order
            .iter()
            .filter_map(|r| self.entries_by_ref.get(r).cloned())
            .collect()
    }

    fn snapshot_off_page_entries(&self) -> Vec<OffPageEntry> {
        self.off_page_order
            .iter()
            .filter_map(|r| self.off_page_by_ref.get(r).cloned())
            .collect()
    }

    pub(super) fn debug_assert_invariants(&self) {
        debug_assert_eq!(
            self.live_order.len(),
            self.entries_by_ref.len(),
            "live_order and entries_by_ref must stay in 1:1 sync"
        );
        debug_assert_eq!(
            self.off_page_order.len(),
            self.off_page_by_ref.len(),
            "off_page_order and off_page_by_ref must stay in 1:1 sync"
        );
        debug_assert!(
            self.live_order
                .iter()
                .all(|r| self.entries_by_ref.contains_key(r)),
            "every ref in live_order must exist in entries_by_ref"
        );
        debug_assert!(
            self.off_page_order
                .iter()
                .all(|r| self.off_page_by_ref.contains_key(r)),
            "every ref in off_page_order must exist in off_page_by_ref"
        );
        debug_assert!(
            self.entries_by_ref
                .keys()
                .all(|r| !self.off_page_by_ref.contains_key(r)),
            "live and offPage ref maps must be strictly disjoint"
        );
    }

    fn remove_off_page(&mut self, ref_id: &str) -> Option<OffPageEntry> {
        let removed = self.off_page_by_ref.remove(ref_id);
        if let Some(entry) = &removed {
            self.off_page_order.retain(|r| r != ref_id);
            if self
                .off_page_ref_by_id
                .get(&entry.id)
                .is_some_and(|r| r == ref_id)
            {
                self.off_page_ref_by_id.remove(&entry.id);
            }
        }
        self.debug_assert_invariants();
        removed
    }

    fn insert_off_page(&mut self, entry: OffPageEntry) {
        let ref_id = entry.r#ref.clone();
        let control_id = entry.id.clone();
        if !self.off_page_by_ref.contains_key(&ref_id) {
            self.off_page_order.push(ref_id.clone());
        }
        if let Some(prev) = self.off_page_by_ref.insert(ref_id.clone(), entry)
            && self
                .off_page_ref_by_id
                .get(&prev.id)
                .is_some_and(|r| r == &prev.r#ref)
        {
            self.off_page_ref_by_id.remove(&prev.id);
        }
        self.off_page_ref_by_id.insert(control_id, ref_id);
        self.debug_assert_invariants();
    }

    fn purge_off_page_depending_on(
        &mut self,
        revealer_id: &str,
        revealer_ref: &str,
        revealer_label: Option<&str>,
    ) {
        let label_needle = revealer_label
            .map(|l| l.trim().to_lowercase())
            .filter(|l| !l.is_empty());
        let to_purge: Vec<(String, String, Option<String>)> = self
            .off_page_by_ref
            .values()
            .filter(|off| {
                off.reveal_chain.iter().any(|link| {
                    link.revealer_id.as_deref() == Some(revealer_id)
                        || link.revealer_ref.as_deref() == Some(revealer_ref)
                        || link.revealer_target.as_deref().is_some_and(|t| {
                            t == revealer_id
                                || t == revealer_ref
                                || label_needle
                                    .as_deref()
                                    .is_some_and(|l| l == t.trim().to_lowercase())
                        })
                })
            })
            .map(|off| (off.id.clone(), off.r#ref.clone(), off.label.clone()))
            .collect();

        for (child_id, child_ref, child_label) in to_purge {
            self.remove_off_page(&child_ref);
            self.purge_off_page_depending_on(&child_id, &child_ref, child_label.as_deref());
        }
    }
}

/// Thread-safe, clonable `Arc`-backed registry implementing the `nsh-agent/0.2` protocol.
#[derive(Clone)]
pub struct AgentRegistry {
    inner: Arc<Mutex<RegistryInner>>,
}

impl Default for AgentRegistry {
    fn default() -> Self {
        Self::new()
    }
}

impl std::fmt::Debug for AgentRegistry {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let guard = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        f.debug_struct("AgentRegistry")
            .field("live_count", &guard.entries_by_ref.len())
            .field("off_page_count", &guard.off_page_by_ref.len())
            .field("subscriptions", &guard.subscriptions.len())
            .finish()
    }
}

/// RAII guard returned by [`AgentRegistry::register`].
///
/// Dropping the guard unmounts the component, either retaining an `offPage: true`
/// entry if its immediate revealer is still alive or cascade-purging dependent
/// `offPage` entries when a revealer tears down.
pub struct RegistrationGuard {
    registry: AgentRegistry,
    token: u64,
    r#ref: String,
    id: String,
    is_declaration: bool,
    active: bool,
}

impl RegistrationGuard {
    /// Returns the component's stable runtime `ref` (e.g. `"c1"`).
    pub fn ref_id(&self) -> &str {
        &self.r#ref
    }

    /// Returns the component's internal instance `id`.
    pub fn id(&self) -> &str {
        &self.id
    }

    /// Returns the monotonic registration token uniquely identifying this mount instance.
    pub fn registration_token(&self) -> u64 {
        self.token
    }

    /// Emits a state transition event for this component.
    pub fn emit_change(
        &self,
        key: impl Into<String>,
        value: Value,
        previous: Value,
        reason: impl Into<String>,
        source: ChangeSource,
    ) {
        self.registry
            .emit_change(&self.id, key, value, previous, reason, source);
    }

    /// Emits a state transition event using [`current_change_source`] if inside `act()`,
    /// falling back to `default_source` otherwise.
    pub fn emit_change_auto(
        &self,
        key: impl Into<String>,
        value: Value,
        previous: Value,
        reason: impl Into<String>,
        default_source: ChangeSource,
    ) {
        let source = current_change_source().unwrap_or(default_source);
        self.registry
            .emit_change(&self.id, key, value, previous, reason, source);
    }

    /// Records a commit event on this component for post-action settle verification.
    pub fn emit_commit(&self) {
        self.registry.emit_commit(&self.id);
    }

    /// Explicitly unregisters this component immediately.
    pub fn unregister(mut self) {
        if self.active {
            self.active = false;
            if self.is_declaration {
                self.registry
                    .remove_declared_off_page(self.token, &self.r#ref);
            } else {
                self.registry
                    .unregister_entry(self.token, &self.id, &self.r#ref);
            }
        }
    }
}

impl Drop for RegistrationGuard {
    fn drop(&mut self) {
        if self.active {
            self.active = false;
            if self.is_declaration {
                self.registry
                    .remove_declared_off_page(self.token, &self.r#ref);
            } else {
                self.registry
                    .unregister_entry(self.token, &self.id, &self.r#ref);
            }
        }
    }
}

/// RAII guard returned by [`AgentRegistry::observe`].
pub struct ObserveGuard {
    registry: AgentRegistry,
    sub_id: u64,
    active: bool,
}

impl ObserveGuard {
    /// Explicitly removes the subscription immediately.
    pub fn unsubscribe(mut self) {
        if self.active {
            self.active = false;
            self.registry.remove_subscription(self.sub_id);
        }
    }
}

impl Drop for ObserveGuard {
    fn drop(&mut self) {
        if self.active {
            self.active = false;
            self.registry.remove_subscription(self.sub_id);
        }
    }
}

/// RAII guard returned by [`AgentRegistry::on_settle`].
pub struct SettleGuard {
    registry: AgentRegistry,
    id: u64,
    active: bool,
}

impl SettleGuard {
    /// Explicitly removes this settle listener immediately.
    pub fn unsubscribe(mut self) {
        if self.active {
            self.active = false;
            self.registry.remove_settle_listener(self.id);
        }
    }
}

impl Drop for SettleGuard {
    fn drop(&mut self) {
        if self.active {
            self.active = false;
            self.registry.remove_settle_listener(self.id);
        }
    }
}

/// RAII guard returned by [`AgentRegistry::subscribe_presence`].
pub struct PresenceGuard {
    registry: AgentRegistry,
    id: u64,
    active: bool,
}

impl PresenceGuard {
    /// Explicitly removes this presence subscription immediately.
    pub fn unsubscribe(mut self) {
        if self.active {
            self.active = false;
            self.registry.remove_presence_sink(self.id);
        }
    }
}

impl Drop for PresenceGuard {
    fn drop(&mut self) {
        if self.active {
            self.active = false;
            self.registry.remove_presence_sink(self.id);
        }
    }
}

impl AgentRegistry {
    /// Creates an empty `AgentRegistry`.
    pub fn new() -> Self {
        Self {
            inner: Arc::new(Mutex::new(RegistryInner::new())),
        }
    }

    /// Returns the process-unique identifier for this registry instance.
    pub fn instance_id(&self) -> u64 {
        self.inner
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .instance_id
    }

    /// Returns a stable wire-level instance identifier advertised in `ping.instanceId`
    /// so reconnect logic can verify stream identity even across PID reuse.
    pub fn wire_instance_id(&self) -> String {
        self.inner
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .wire_instance_id
            .clone()
    }

    /// Sets the advertised application name reported in `ping.app` for generic socket discovery.
    pub fn set_app_name(&self, name: impl Into<String>) {
        let trimmed = name.into().trim().to_string();
        let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        inner.app_name = (!trimmed.is_empty()).then_some(trimmed);
    }

    /// Returns the advertised application name, if configured.
    pub fn app_name(&self) -> Option<String> {
        self.inner
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .app_name
            .clone()
    }

    /// Sets the advertised window titles reported in `ping.windows`.
    pub fn set_windows(&self, windows: Vec<String>) {
        let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        inner.windows = windows;
    }

    /// Returns the advertised window titles.
    pub fn windows(&self) -> Vec<String> {
        self.inner
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .windows
            .clone()
    }

    /// Registers an RAII settle listener invoked after revealer expansion and after
    /// each action step inside `act()` / `act_batch()`.
    pub fn on_settle<F>(&self, hook: F) -> SettleGuard
    where
        F: Fn() + Send + Sync + 'static,
    {
        let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        let id = inner.next_settle_id;
        inner.next_settle_id += 1;
        inner.settle_listeners.push((id, Arc::new(hook)));
        SettleGuard {
            registry: self.clone(),
            id,
            active: true,
        }
    }

    fn remove_settle_listener(&self, id: u64) {
        let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        inner
            .settle_listeners
            .retain(|(entry_id, _)| *entry_id != id);
    }

    /// Subscribes a non-blocking [`PresenceSink`] to [`AgentPresenceEvent`] updates.
    ///
    /// Dropping the returned [`PresenceGuard`] unsubscribes automatically.
    pub fn subscribe_presence(&self, sink: PresenceSink) -> PresenceGuard {
        let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        let id = inner.next_presence_id;
        inner.next_presence_id += 1;
        inner.presence_sinks.push((id, sink));
        PresenceGuard {
            registry: self.clone(),
            id,
            active: true,
        }
    }

    fn remove_presence_sink(&self, id: u64) {
        let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        inner.presence_sinks.retain(|(entry_id, _)| *entry_id != id);
    }

    /// Emits a non-blocking [`AgentPresenceEvent`] to all active presence subscribers.
    ///
    /// If `event.secret` is `true`, `event.detail` is unconditionally cleared so
    /// sensitive values can never leak to UI overlays.
    pub fn emit_presence(&self, mut event: AgentPresenceEvent) {
        if event.secret {
            event.detail = None;
        }
        let sinks: Vec<PresenceSink> = {
            let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            inner.presence_seq += 1;
            if event.seq == 0 {
                event.seq = inner.presence_seq;
            }
            if inner.presence_sinks.is_empty() {
                return;
            }
            inner
                .presence_sinks
                .iter()
                .map(|(_, sink)| Arc::clone(sink))
                .collect()
        };
        for sink in sinks {
            sink(event.clone());
        }
    }

    /// Emits a global presence clear sentinel to all active presence subscribers.
    pub fn clear_presence(&self) {
        self.emit_presence(AgentPresenceEvent::clear_all());
    }

    pub(super) fn has_presence_sinks(&self) -> bool {
        !self
            .inner
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .presence_sinks
            .is_empty()
    }

    /// Configures a registry-wide settle hook invoked after revealer expansion and after
    /// each action in `act()` (e.g. to flush reactive effects or host layout updates).
    pub fn set_settle_hook<F>(&self, hook: F)
    where
        F: Fn() + Send + Sync + 'static,
    {
        let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        inner.settle_hook = Some(Arc::new(hook));
    }

    /// Clears any previously installed registry-wide settle hook.
    pub fn clear_settle_hook(&self) {
        let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        inner.settle_hook = None;
    }

    /// Registers a semantic control and returns an RAII [`RegistrationGuard`].
    ///
    /// If the component mounts inside a reveal chain matching a retained `offPage` entry,
    /// it automatically reclaims that entry's prior `ref`.
    pub fn register(&self, descriptor: ComponentDescriptor) -> RegistrationGuard {
        let initial_label = descriptor
            .label
            .as_ref()
            .and_then(|f| f())
            .filter(|s| !s.is_empty());

        let (live_snapshot, off_page_snapshot) = {
            let inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            (
                inner.snapshot_live_entries(),
                inner.snapshot_off_page_entries(),
            )
        };

        let reveal_chain =
            snapshot_reveal_chain(&descriptor.scope, &live_snapshot, &off_page_snapshot);

        let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        let token = inner.next_token;
        inner.next_token += 1;

        let explicit_id = descriptor.id.is_some();
        let id = descriptor.id.unwrap_or_else(|| {
            let n = inner.next_auto_id;
            inner.next_auto_id += 1;
            format!("{}-{n}", descriptor.component)
        });

        let matched_ref = find_matching_off_page(
            &inner.off_page_order,
            &inner.off_page_by_ref,
            &descriptor.component,
            &id,
            explicit_id,
            initial_label.as_deref(),
            descriptor.scope.section.as_deref(),
            &reveal_chain,
        );

        let r#ref = if let Some(reclaimed) = matched_ref {
            inner.remove_off_page(&reclaimed);
            if !inner.entries_by_ref.contains_key(&reclaimed) {
                reclaimed
            } else {
                let n = inner.next_ref_num;
                inner.next_ref_num += 1;
                format!("c{n}")
            }
        } else {
            let n = inner.next_ref_num;
            inner.next_ref_num += 1;
            format!("c{n}")
        };

        let merged_actions = merge_descriptor_actions(
            descriptor.actions,
            descriptor.context_actions,
            descriptor.action_order,
        );

        let entry = Arc::new(LiveEntry {
            token,
            r#ref: r#ref.clone(),
            id: id.clone(),
            explicit_id,
            component: descriptor.component,
            scope: descriptor.scope,
            label: descriptor.label,
            test_id: descriptor.test_id,
            state: descriptor.state,
            actions: merged_actions,
            items: descriptor.items,
            text: descriptor.text,
            disabled: descriptor.disabled,
            hidden: descriptor.hidden,
            pending: descriptor.pending,
            error: descriptor.error,
            secret: descriptor.secret,
            closed: descriptor.closed,
            reveals: descriptor.reveals,
            auto_observe: descriptor.auto_observe,
            confirm: descriptor.confirm,
            version: descriptor.version,
            controlled_keys: descriptor.controlled_keys,
        });

        if explicit_id
            && let Some(prev) = inner.entries_by_id.get(&id).cloned()
            && prev.r#ref != r#ref
        {
            inner.entries_by_ref.remove(&prev.r#ref);
            inner.live_order.retain(|r| r != &prev.r#ref);
        }

        if !inner.entries_by_ref.contains_key(&r#ref) {
            inner.live_order.push(r#ref.clone());
        }
        inner
            .entries_by_ref
            .insert(r#ref.clone(), Arc::clone(&entry));
        inner.entries_by_id.insert(id.clone(), entry);
        inner.debug_assert_invariants();

        RegistrationGuard {
            registry: self.clone(),
            token,
            r#ref,
            id,
            is_declaration: false,
            active: true,
        }
    }

    /// Returns `true` if `id` is still live with the exact `token` from its registration.
    pub fn is_registration_live(&self, id: &str, token: u64) -> bool {
        let inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        inner
            .entries_by_id
            .get(id)
            .is_some_and(|entry| entry.token == token)
    }

    /// Returns the registered control `id` for a runtime `ref_id` (e.g. `"c1"`) in O(1),
    /// checking live entries first and retained/declared `offPage` entries second.
    pub fn control_id_by_ref(&self, ref_id: &str) -> Option<String> {
        let inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        inner
            .entries_by_ref
            .get(ref_id)
            .map(|e| e.id.clone())
            .or_else(|| inner.off_page_by_ref.get(ref_id).map(|o| o.id.clone()))
    }

    /// Returns the runtime `ref` (e.g. `"c1"`) currently assigned to `control_id` in O(1),
    /// checking live entries first and retained/declared `offPage` entries second.
    pub fn ref_id_by_control(&self, control_id: &str) -> Option<String> {
        let inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        inner
            .entries_by_id
            .get(control_id)
            .map(|e| e.r#ref.clone())
            .or_else(|| inner.off_page_ref_by_id.get(control_id).cloned())
    }

    /// Resolves an `nsh-agent/0.3` target (`ref`, `"Section > Label"`, `label`, or explicit `id`)
    /// with an optional `row` filter to its canonical control `id`.
    ///
    /// Returns `None` if no control matches or the target is ambiguous.
    pub fn resolve_target_control_id(&self, target: &str, row: Option<&str>) -> Option<String> {
        let row_filter = non_empty_opt(row);
        let (live_entries, off_page_entries) = {
            let inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            (
                inner.snapshot_live_entries(),
                inner.snapshot_off_page_entries(),
            )
        };
        match resolve_live_target(&live_entries, target, row_filter.as_deref()) {
            TargetMatch::Found(e) => return Some(e.id.clone()),
            TargetMatch::Ambiguous(_) => return None,
            TargetMatch::NotFound => {}
        }
        match resolve_off_page_target(&off_page_entries, target, row_filter.as_deref()) {
            TargetMatch::Found(e) => Some(e.id.clone()),
            TargetMatch::Ambiguous(_) | TargetMatch::NotFound => None,
        }
    }

    #[cfg(all(feature = "ipc-unix", unix))]
    pub(crate) fn two_phase_confirm_enabled(&self) -> bool {
        self.inner
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .two_phase_confirm
    }
}
