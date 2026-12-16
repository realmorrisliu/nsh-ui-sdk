//! Ambient [`AgentRegistry`], nested [`AgentScope`], and `Owner`-bound control
//! registration helpers for `nsh-core 0.7.2` applications.

use std::collections::BTreeMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use nsh_core::element::create_root;
use nsh_core::prelude::{Signal, cleanup, effect, provide_context, untracked, use_context};
use nsh_ui_agent::{
    ActionContext, ActionOutcome, AgentChoice, AgentItem, AgentRegistry, AgentRevealBinding,
    AgentScopeMeta, ChangeSource, ComponentDescriptor, ObserveOptions, OffPageDescriptor, REDACTED,
    current_change_source,
};
use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::Value;

/// Ergonomic builder for [`AgentScopeMeta`].
///
/// Pass either `AgentScope` or `AgentScopeMeta` directly to
/// [`with_agent_scope`] or [`provide_agent_scope`].
#[derive(Debug, Clone, Default, PartialEq)]
pub struct AgentScope {
    meta: AgentScopeMeta,
}

impl AgentScope {
    /// Creates an empty scope metadata builder.
    pub fn new() -> Self {
        Self::default()
    }

    /// Creates a scope with a hierarchical `section` label.
    pub fn section(section: impl Into<String>) -> Self {
        Self::new().with_section(section)
    }

    /// Sets the `section` label (nested scopes join with `" > "`).
    pub fn with_section(mut self, section: impl Into<String>) -> Self {
        self.meta.section = Some(section.into());
        self
    }

    /// Sets optional `row` metadata for disambiguating repeated controls across rows.
    pub fn row(mut self, row: impl Into<String>) -> Self {
        self.meta.row = Some(row.into());
        self
    }

    /// Marks descendants as `secret` (redacted as `"[redacted]"`).
    pub fn secret(mut self, secret: bool) -> Self {
        self.meta.secret = Some(secret);
        self
    }

    /// Marks descendants as `hidden` (omitted from snapshot/query/act/observe).
    pub fn hidden(mut self, hidden: bool) -> Self {
        self.meta.hidden = Some(hidden);
        self
    }

    /// Marks descendants as requiring explicit confirmation in `act()`.
    pub fn confirm(mut self, prompt: impl Into<String>) -> Self {
        self.meta.confirm = Some(prompt.into());
        self
    }

    /// Appends a revealer link so unmounted descendants are retained as `offPage: true`.
    pub fn reveal_by(mut self, revealer: impl Into<String>, value: impl Into<Value>) -> Self {
        let binding = AgentRevealBinding::new(revealer, value);
        self.meta = self.meta.merge(&AgentScopeMeta {
            reveal: Some(binding),
            ..Default::default()
        });
        self
    }

    /// Appends a revealer link with an explicit action override (e.g. `"setOpen"`).
    pub fn reveal_by_with_action(
        mut self,
        revealer: impl Into<String>,
        value: impl Into<Value>,
        action: impl Into<String>,
    ) -> Self {
        let binding = AgentRevealBinding::new(revealer, value).with_action(action);
        self.meta = self.meta.merge(&AgentScopeMeta {
            reveal: Some(binding),
            ..Default::default()
        });
        self
    }

    /// Converts this builder into [`AgentScopeMeta`].
    pub fn into_meta(self) -> AgentScopeMeta {
        self.meta
    }
}

impl From<AgentScope> for AgentScopeMeta {
    fn from(scope: AgentScope) -> Self {
        scope.meta
    }
}

/// Provides an [`AgentRegistry`] in `nsh-core`'s ambient context for the current
/// owner and its descendants.
pub fn provide_agent_registry(registry: AgentRegistry) {
    provide_context(registry);
}

/// Looks up the nearest [`AgentRegistry`] provided above the current owner.
pub fn use_agent_registry() -> Option<AgentRegistry> {
    use_context::<AgentRegistry>()
}

/// Ensures an ambient [`AgentRegistry`] and [`crate::AgentLayerStack`] exist on
/// the current root owner, reusing an already-provided registry (e.g. inside
/// [`AgentCoreHarness`](crate::AgentCoreHarness)) or creating and providing a
/// fresh [`AgentRegistry::new()`].
pub fn use_agent_root() -> AgentRegistry {
    let registry = use_agent_registry().unwrap_or_else(|| {
        let fresh = AgentRegistry::new();
        provide_agent_registry(fresh.clone());
        fresh
    });
    let _ = crate::behaviors::provide_layer_stack();
    registry
}

/// Returns the effective [`AgentScopeMeta`] inherited at the current owner.
pub fn current_agent_scope() -> AgentScopeMeta {
    use_context::<AgentScopeMeta>().unwrap_or_default()
}

/// Merges `meta` with the enclosing [`current_agent_scope`] and provides the
/// resulting [`AgentScopeMeta`] on the current owner for its descendants.
///
/// Use this at the top of a `#[component]` when the entire component forms a
/// semantic section or reveal boundary. For inline lexical boundaries inside a
/// single component, prefer [`with_agent_scope`].
pub fn provide_agent_scope(meta: impl Into<AgentScopeMeta>) -> AgentScopeMeta {
    let merged = current_agent_scope().merge(&meta.into());
    provide_context(merged.clone());
    merged
}

/// Executes `f` inside a nested child reactive owner carrying `meta` merged onto
/// the enclosing [`current_agent_scope`].
///
/// - `section` strings are joined with `" > "`.
/// - `secret`, `hidden`, and `confirm` inherit from parent scopes unless
///   overridden.
/// - `reveal` / `reveals` chains append from outermost to innermost.
/// - Sibling code outside `f` keeps the parent scope untouched.
/// - The child owner is automatically disposed when the enclosing owner
///   disposes, so any controls registered inside `f` tear down cleanly.
pub fn with_agent_scope<R>(meta: impl Into<AgentScopeMeta>, f: impl FnOnce() -> R) -> R {
    let merged = current_agent_scope().merge(&meta.into());
    let (child_owner, result) = create_root(move || {
        provide_context(merged);
        f()
    });
    cleanup(move || child_owner.dispose());
    result
}

/// Lightweight, clonable handle to a control registered on the current reactive
/// owner.
///
/// Unlike [`nsh_ui_agent::RegistrationGuard`], cloning this handle into event
/// listeners never extends the registration's lifetime: teardown is owned
/// strictly by `nsh_core::element::cleanup` on the registering owner.
#[derive(Clone, Debug)]
pub struct AgentControlHandle {
    registry: AgentRegistry,
    ref_id: String,
    id: String,
    token: u64,
}

impl AgentControlHandle {
    /// Returns the component's stable runtime `ref` (e.g. `"c1"`).
    pub fn ref_id(&self) -> &str {
        &self.ref_id
    }

    /// Returns the component's internal instance `id`.
    pub fn id(&self) -> &str {
        &self.id
    }

    /// Returns the underlying [`AgentRegistry`].
    pub fn registry(&self) -> &AgentRegistry {
        &self.registry
    }

    /// Returns `true` if this handle's original registration is still live (not unmounted or replaced).
    pub(crate) fn is_live(&self) -> bool {
        self.registry.is_registration_live(&self.id, self.token)
    }

    /// Emits a state transition event ONLY if this handle's original registration is still live.
    pub(crate) fn emit_change_if_live(
        &self,
        key: impl Into<String>,
        value: Value,
        previous: Value,
        reason: impl Into<String>,
        source: ChangeSource,
    ) {
        self.registry.emit_change_for_registration(
            &self.id, self.token, key, value, previous, reason, source,
        );
    }

    /// Emits a state transition event for this control to `observe()` listeners.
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

    /// Emits a state transition event using [`current_change_source`] if inside
    /// `act()`, falling back to `default_source` otherwise.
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

    /// Records a commit event on this control for post-action settle verification.
    pub fn emit_commit(&self) {
        self.registry.emit_commit(&self.id);
    }
}

/// Registers a [`ComponentDescriptor`] with the ambient [`AgentRegistry`],
/// automatically inheriting [`current_agent_scope`] and binding its
/// [`nsh_ui_agent::RegistrationGuard`] to the current owner's `cleanup`.
///
/// Returns `None` if no [`AgentRegistry`] has been provided in context.
pub fn register_control(descriptor: ComponentDescriptor) -> Option<AgentControlHandle> {
    let registry = use_agent_registry()?;
    Some(register_control_in(&registry, descriptor))
}

#[cfg(feature = "ely")]
pub(crate) fn register_control_raw(descriptor: ComponentDescriptor) -> Option<AgentControlHandle> {
    let registry = use_agent_registry()?;
    let guard = registry.register(descriptor);
    let handle = AgentControlHandle {
        registry,
        ref_id: guard.ref_id().to_string(),
        id: guard.id().to_string(),
        token: guard.registration_token(),
    };
    cleanup(move || drop(guard));
    Some(handle)
}

/// Registers a [`ComponentDescriptor`] with an explicit `registry`, inheriting
/// [`current_agent_scope`] and binding its [`nsh_ui_agent::RegistrationGuard`]
/// to the current owner's `cleanup`.
pub fn register_control_in(
    registry: &AgentRegistry,
    mut descriptor: ComponentDescriptor,
) -> AgentControlHandle {
    let ambient = current_agent_scope();
    descriptor.scope = ambient.merge(&descriptor.scope);
    let guard = registry.register(descriptor);
    let handle = AgentControlHandle {
        registry: registry.clone(),
        ref_id: guard.ref_id().to_string(),
        id: guard.id().to_string(),
        token: guard.registration_token(),
    };
    cleanup(move || drop(guard));
    handle
}

/// Computes the canonical `nsh-agent/0.2` setter action name for a state key
/// (e.g. `"value"` -> `"setValue"`, `"checked"` -> `"setChecked"`,
/// `"open"` -> `"setOpen"`).
pub fn setter_name_for_key(key: &str) -> String {
    let mut chars = key.chars();
    match chars.next() {
        Some(first) => {
            let mut out = String::with_capacity(3 + key.len());
            out.push_str("set");
            out.push(first.to_ascii_uppercase());
            out.push_str(chars.as_str());
            out
        }
        None => "setValue".to_string(),
    }
}

type BeforeSetFn<T> = Arc<dyn Fn(&T) -> bool + Send + Sync>;
type OnSetFn<T> = Arc<dyn Fn(T) -> ActionOutcome + Send + Sync>;
type ToJsonFn<T> = Arc<dyn Fn(T) -> Value + Send + Sync>;
type FromJsonFn<T> = Arc<dyn Fn(&Value) -> Result<T, String> + Send + Sync>;
type ExtraStateFn = Arc<dyn Fn() -> BTreeMap<String, Value> + Send + Sync>;

/// Builder for registering an `nsh-core` [`Signal<T>`] as a semantic agent
/// control with automatic live state snapshots, a typed setter action, optional
/// custom domain setter callback, reactive `observe()` notifications, and
/// `Owner`-bound cleanup.
pub struct SignalControl<T: 'static> {
    state_key: String,
    action_name: String,
    signal: Signal<T>,
    descriptor: ComponentDescriptor,
    extra_state: Option<ExtraStateFn>,
    on_before_set: Option<BeforeSetFn<T>>,
    on_set: Option<OnSetFn<T>>,
    observe_changes: bool,
}

impl<T: Clone + PartialEq + Serialize + DeserializeOwned + 'static> SignalControl<T> {
    /// Creates a signal-backed control descriptor for `component` exposing
    /// `signal` under `state_key` (e.g. `"value"`, `"checked"`, `"open"`,
    /// `"query"`).
    ///
    /// By default, this wires:
    /// - Live state serialization of `state_key` (via `untracked(|| signal.try_get())`)
    /// - A typed setter action named [`setter_name_for_key(state_key)`]
    /// - Reactive `observe()` change emissions whenever `signal` updates
    pub fn new(
        component: impl Into<String>,
        state_key: impl Into<String>,
        signal: Signal<T>,
    ) -> Self {
        let component = component.into();
        let state_key = state_key.into();
        let action_name = setter_name_for_key(&state_key);
        let descriptor = ComponentDescriptor::new(component);
        Self {
            state_key,
            action_name,
            signal,
            descriptor,
            extra_state: None,
            on_before_set: None,
            on_set: None,
            observe_changes: true,
        }
    }

    /// Sets an explicit instance `id`.
    pub fn id(mut self, id: impl Into<String>) -> Self {
        self.descriptor = self.descriptor.id(id);
        self
    }

    /// Sets a static accessible `label`.
    pub fn label(mut self, label: impl Into<String>) -> Self {
        self.descriptor = self.descriptor.label(label);
        self
    }

    /// Sets a dynamic accessible `label` callback.
    pub fn label_fn<F>(mut self, f: F) -> Self
    where
        F: Fn() -> Option<String> + Send + Sync + 'static,
    {
        self.descriptor = self.descriptor.label_fn(f);
        self
    }

    /// Overrides the generated setter action name (default: [`setter_name_for_key`]).
    pub fn action_name(mut self, name: impl Into<String>) -> Self {
        self.action_name = name.into();
        self
    }

    /// Sets static collection items.
    pub fn items(mut self, items: Vec<AgentItem>) -> Self {
        self.descriptor = self.descriptor.items(items);
        self
    }

    /// Sets a dynamic collection items callback.
    pub fn items_fn<F>(mut self, f: F) -> Self
    where
        F: Fn() -> Vec<AgentItem> + Send + Sync + 'static,
    {
        self.descriptor = self.descriptor.items_fn(f);
        self
    }

    /// Sets static readable text lines.
    pub fn text(mut self, lines: Vec<String>) -> Self {
        self.descriptor = self.descriptor.text(lines);
        self
    }

    /// Sets a dynamic readable text lines callback.
    pub fn text_fn<F>(mut self, f: F) -> Self
    where
        F: Fn() -> Vec<String> + Send + Sync + 'static,
    {
        self.descriptor = self.descriptor.text_fn(f);
        self
    }

    /// Sets a static `disabled` flag.
    pub fn disabled(mut self, disabled: bool) -> Self {
        self.descriptor = self.descriptor.disabled(disabled);
        self
    }

    /// Binds `disabled` to a reactive `Signal<bool>`.
    pub fn disabled_signal(mut self, disabled: Signal<bool>) -> Self {
        self.descriptor = self
            .descriptor
            .disabled_fn(move || untracked(|| disabled.try_get()).unwrap_or(true));
        self
    }

    /// Sets a dynamic `disabled` callback.
    pub fn disabled_fn<F>(mut self, f: F) -> Self
    where
        F: Fn() -> bool + Send + Sync + 'static,
    {
        self.descriptor = self.descriptor.disabled_fn(f);
        self
    }

    /// Sets a static `hidden` flag.
    pub fn hidden(mut self, hidden: bool) -> Self {
        self.descriptor = self.descriptor.hidden(hidden);
        self
    }

    /// Binds `hidden` to a reactive `Signal<bool>`.
    pub fn hidden_signal(mut self, hidden: Signal<bool>) -> Self {
        self.descriptor = self
            .descriptor
            .hidden_fn(move || untracked(|| hidden.try_get()).unwrap_or(true));
        self
    }

    /// Sets a dynamic `hidden` callback.
    pub fn hidden_fn<F>(mut self, f: F) -> Self
    where
        F: Fn() -> bool + Send + Sync + 'static,
    {
        self.descriptor = self.descriptor.hidden_fn(f);
        self
    }

    /// Marks this control as `secret` (redacted as `"[redacted]"`).
    pub fn secret(mut self, secret: bool) -> Self {
        self.descriptor = self.descriptor.secret(secret);
        self
    }

    /// Marks this control as `closed` (only listed `items` are valid in `act()`).
    pub fn closed(mut self, closed: bool) -> Self {
        self.descriptor = self.descriptor.closed(closed);
        self
    }

    /// Marks this control as a revealer (`reveals: true`, e.g. `tabs`).
    pub fn reveals(mut self, reveals: bool) -> Self {
        self.descriptor = self.descriptor.reveals(reveals);
        self
    }

    /// Requires explicit confirmation in `act()` with the given prompt.
    pub fn confirm(mut self, prompt: impl Into<String>) -> Self {
        self.descriptor = self.descriptor.confirm(prompt);
        self
    }

    /// Attaches additional local scope metadata (merged onto the ambient scope).
    pub fn scope(mut self, scope: impl Into<AgentScopeMeta>) -> Self {
        self.descriptor = self.descriptor.scope(scope.into());
        self
    }

    /// Links this control to an enclosing revealer for `offPage` retention.
    pub fn reveal_by(mut self, revealer: impl Into<String>, value: impl Into<Value>) -> Self {
        self.descriptor = self.descriptor.reveal_by(revealer, value);
        self
    }

    /// Links this control to an enclosing revealer with an explicit reveal action.
    pub fn reveal_by_with_action(
        mut self,
        revealer: impl Into<String>,
        value: impl Into<Value>,
        action: impl Into<String>,
    ) -> Self {
        self.descriptor = self
            .descriptor
            .reveal_by_with_action(revealer, value, action);
        self
    }

    /// Adds extra top-level state properties alongside the primary signal key
    /// (for example `placeholder`, `min`, `max`, `step`, or `multiple`).
    pub fn extra_state_fn<F>(mut self, f: F) -> Self
    where
        F: Fn() -> BTreeMap<String, Value> + Send + Sync + 'static,
    {
        self.extra_state = Some(Arc::new(f));
        self
    }

    /// Adds an extra custom action handler (for example `"clear"` or `"reset"`).
    pub fn action<F, O>(mut self, name: impl Into<String>, handler: F) -> Self
    where
        F: Fn(&[Value]) -> O + Send + Sync + 'static,
        O: Into<ActionOutcome>,
    {
        self.descriptor = self.descriptor.action(name, handler);
        self
    }

    /// Adds an extra custom action handler receiving an [`ActionContext`].
    pub fn action_with_context<F, O>(mut self, name: impl Into<String>, handler: F) -> Self
    where
        F: Fn(&ActionContext, &[Value]) -> O + Send + Sync + 'static,
        O: Into<ActionOutcome>,
    {
        self.descriptor = self.descriptor.action_with_context(name, handler);
        self
    }

    /// Registers a guard invoked before the setter writes `signal`.
    /// Returning `false` cancels the action (`AgentErrorCode::Canceled`).
    pub fn on_before_set<F>(mut self, f: F) -> Self
    where
        F: Fn(&T) -> bool + Send + Sync + 'static,
    {
        self.on_before_set = Some(Arc::new(f));
        self
    }

    /// Overrides the default `signal.try_set(next)` write with a custom domain callback
    /// (for example calling a store method with side effects like animations or persistence).
    pub fn on_set<F, O>(mut self, f: F) -> Self
    where
        F: Fn(T) -> O + Send + Sync + 'static,
        O: Into<ActionOutcome>,
    {
        self.on_set = Some(Arc::new(move |val| f(val).into()));
        self
    }

    /// Controls whether reactive changes to `signal` automatically emit
    /// `ObservedChange` events (defaults to `true`).
    pub fn observe_changes(mut self, enabled: bool) -> Self {
        self.observe_changes = enabled;
        self
    }

    fn into_parts(self) -> SignalControlParts<T> {
        let Self {
            state_key,
            action_name,
            signal,
            descriptor,
            extra_state,
            on_before_set,
            on_set,
            observe_changes,
        } = self;

        let to_json: TryToJsonFn<T> = Arc::new(|val| serde_json::to_value(val).ok());
        let from_json: FromJsonFn<T> =
            Arc::new(|raw| serde_json::from_value::<T>(raw.clone()).map_err(|err| err.to_string()));

        build_signal_control_parts(
            descriptor,
            signal,
            state_key,
            action_name,
            to_json,
            from_json,
            extra_state,
            on_before_set,
            on_set,
            observe_changes,
        )
    }
}

type TryToJsonFn<T> = Arc<dyn Fn(T) -> Option<Value> + Send + Sync>;

struct SignalControlParts<T: 'static> {
    descriptor: ComponentDescriptor,
    signal: Signal<T>,
    state_key: String,
    to_json: TryToJsonFn<T>,
    observe_changes: bool,
    last_observed: Arc<Mutex<Option<Value>>>,
    in_managed_emit: Arc<AtomicBool>,
}

struct ManagedEmitReset<'a>(&'a AtomicBool);
impl Drop for ManagedEmitReset<'_> {
    fn drop(&mut self) {
        self.0.store(false, Ordering::Release);
    }
}

#[allow(clippy::too_many_arguments)]
fn build_signal_control_parts<T: Clone + 'static>(
    mut descriptor: ComponentDescriptor,
    signal: Signal<T>,
    state_key: String,
    action_name: String,
    to_json: TryToJsonFn<T>,
    from_json: FromJsonFn<T>,
    extra_state: Option<ExtraStateFn>,
    on_before_set: Option<BeforeSetFn<T>>,
    on_set: Option<OnSetFn<T>>,
    observe_changes: bool,
) -> SignalControlParts<T> {
    let initial_value = untracked(|| signal.try_get()).and_then(|v| to_json(v));
    let last_observed = Arc::new(Mutex::new(initial_value));
    let in_managed_emit = Arc::new(AtomicBool::new(false));

    let read_key = state_key.clone();
    let read_to_json = Arc::clone(&to_json);
    descriptor = descriptor.state_fn(move || {
        let mut map = extra_state
            .as_ref()
            .map(|extra| extra())
            .unwrap_or_default();
        if let Some(val) = untracked(|| signal.try_get())
            && let Some(json) = read_to_json(val)
        {
            map.insert(read_key.clone(), json);
        }
        map
    });

    let setter_key = state_key.clone();
    let setter_last = Arc::clone(&last_observed);
    let setter_to_json = Arc::clone(&to_json);
    let setter_managed = Arc::clone(&in_managed_emit);
    descriptor = descriptor.action_with_context(action_name, move |ctx, args: &[Value]| {
        let Some(raw) = args.first() else {
            return ActionOutcome::Error(format!("missing argument for {setter_key}"));
        };
        let next = match from_json(raw) {
            Ok(v) => v,
            Err(err) => {
                return ActionOutcome::Error(format!("invalid argument for {setter_key}: {err}"));
            }
        };
        if let Some(guard) = &on_before_set
            && !guard(&next)
        {
            return ActionOutcome::Canceled;
        }

        let next_val = if let Some(custom_set) = &on_set {
            let outcome = custom_set(next);
            if !matches!(outcome, ActionOutcome::Ok) {
                return outcome;
            }
            untracked(|| signal.try_get()).and_then(|v| setter_to_json(v))
        } else {
            let next_json = setter_to_json(next.clone());
            if !signal.try_set(next) {
                return ActionOutcome::Error("control signal has been disposed".to_string());
            }
            untracked(|| signal.try_get())
                .and_then(|v| setter_to_json(v))
                .or(next_json)
        };

        if observe_changes && let Some(next_val) = next_val {
            let prior = {
                let mut slot = setter_last.lock().unwrap_or_else(|e| e.into_inner());
                if slot.as_ref() == Some(&next_val) {
                    None
                } else {
                    slot.replace(next_val.clone())
                }
            };
            if let Some(previous) = prior {
                setter_managed.store(true, Ordering::Release);
                let _reset = ManagedEmitReset(&setter_managed);
                ctx.emit_change(setter_key.clone(), next_val, previous, "agent-action");
            }
        }
        ActionOutcome::Ok
    });

    SignalControlParts {
        descriptor,
        signal,
        state_key,
        to_json,
        observe_changes,
        last_observed,
        in_managed_emit,
    }
}

fn register_signal_parts_in<T: Clone + 'static>(
    registry: &AgentRegistry,
    parts: SignalControlParts<T>,
) -> AgentControlHandle {
    let SignalControlParts {
        descriptor,
        signal,
        state_key,
        to_json,
        observe_changes,
        last_observed,
        in_managed_emit,
    } = parts;

    let handle = register_control_in(registry, descriptor);

    if observe_changes {
        // Deduplicate manual / custom-action `emit_change` calls for this key so
        // reactive `signal` flushes never double-emit for the same transition.
        let external_redacted_emits = Arc::new(AtomicBool::new(false));
        let obs_managed = Arc::clone(&in_managed_emit);
        let obs_last = Arc::clone(&last_observed);
        let obs_redacted = Arc::clone(&external_redacted_emits);
        let obs_key = state_key.clone();
        let obs_id = handle.id().to_string();
        let obs_guard = registry.observe(
            move |change| {
                if obs_managed.load(Ordering::Acquire) {
                    return;
                }
                if change.id != obs_id || change.key != obs_key {
                    return;
                }
                if change.value.as_str() == Some(REDACTED) {
                    obs_redacted.store(true, Ordering::Release);
                    return;
                }
                let mut slot = obs_last.lock().unwrap_or_else(|e| e.into_inner());
                *slot = Some(change.value.clone());
            },
            ObserveOptions {
                r#ref: Some(handle.ref_id().to_string()),
                ..Default::default()
            },
        );
        cleanup(move || drop(obs_guard));

        let observe_handle = handle.clone();
        effect(move || {
            let Some(current) = signal.try_get() else {
                return;
            };
            let Some(next_json) = to_json(current) else {
                return;
            };
            let prior = {
                let mut slot = last_observed.lock().unwrap_or_else(|e| e.into_inner());
                match slot.as_ref() {
                    None => {
                        *slot = Some(next_json);
                        return;
                    }
                    Some(existing) if *existing == next_json => {
                        external_redacted_emits.store(false, Ordering::Release);
                        return;
                    }
                    Some(_) => slot.replace(next_json.clone()),
                }
            };
            if external_redacted_emits.swap(false, Ordering::AcqRel) {
                return;
            }
            if let Some(previous) = prior {
                let source = current_change_source().unwrap_or(ChangeSource::Programmatic);
                let reason = if source == ChangeSource::Agent {
                    "agent-action"
                } else {
                    "signal-change"
                };
                in_managed_emit.store(true, Ordering::Release);
                let _reset = ManagedEmitReset(&in_managed_emit);
                observe_handle.emit_change(state_key.clone(), next_json, previous, reason, source);
            }
        });
    }

    handle
}

/// Registers a [`SignalControl<T>`] with the ambient [`AgentRegistry`],
/// inheriting [`current_agent_scope`] and tying both registration and reactive
/// change observation to the current owner.
///
/// Returns `None` if no [`AgentRegistry`] has been provided in context.
pub fn register_signal_control<T>(control: SignalControl<T>) -> Option<AgentControlHandle>
where
    T: Clone + PartialEq + Serialize + DeserializeOwned + 'static,
{
    let registry = use_agent_registry()?;
    Some(register_signal_control_in(&registry, control))
}

/// Registers a [`SignalControl<T>`] with an explicit `registry`, inheriting
/// [`current_agent_scope`] and tying registration + observation to the current
/// owner.
pub fn register_signal_control_in<T>(
    registry: &AgentRegistry,
    control: SignalControl<T>,
) -> AgentControlHandle
where
    T: Clone + PartialEq + Serialize + DeserializeOwned + 'static,
{
    register_signal_parts_in(registry, control.into_parts())
}

/// Builder for registering ANY `nsh-core` [`Signal<T>`] — including non-serde
/// domain enums and custom store models — as a semantic agent control using
/// explicit `to_json` / `from_json` mappers and an optional custom `on_set`
/// domain callback.
///
/// Cuts boilerplate when wrapping store signals like `Signal<WorkspaceTab>` or
/// `Signal<AlanStageMode>` that do not derive `Serialize`/`Deserialize` or need
/// side-effecting store methods (`store.open_tab(...)`).
pub struct MappedSignalControl<T: 'static> {
    state_key: String,
    action_name: String,
    signal: Signal<T>,
    to_json: ToJsonFn<T>,
    from_json: FromJsonFn<T>,
    descriptor: ComponentDescriptor,
    extra_state: Option<ExtraStateFn>,
    on_before_set: Option<BeforeSetFn<T>>,
    on_set: Option<OnSetFn<T>>,
    observe_changes: bool,
}

impl<T: Clone + 'static> MappedSignalControl<T> {
    /// Creates a mapped signal control for `component` exposing `signal` under
    /// `state_key` using `to_json` and `from_json`.
    pub fn new<To, From>(
        component: impl Into<String>,
        state_key: impl Into<String>,
        signal: Signal<T>,
        to_json: To,
        from_json: From,
    ) -> Self
    where
        To: Fn(T) -> Value + Send + Sync + 'static,
        From: Fn(&Value) -> Result<T, String> + Send + Sync + 'static,
    {
        let component = component.into();
        let state_key = state_key.into();
        let action_name = setter_name_for_key(&state_key);
        let descriptor = ComponentDescriptor::new(component);
        Self {
            state_key,
            action_name,
            signal,
            to_json: Arc::new(to_json),
            from_json: Arc::new(from_json),
            descriptor,
            extra_state: None,
            on_before_set: None,
            on_set: None,
            observe_changes: true,
        }
    }

    /// Sets an explicit instance `id`.
    pub fn id(mut self, id: impl Into<String>) -> Self {
        self.descriptor = self.descriptor.id(id);
        self
    }

    /// Sets a static accessible `label`.
    pub fn label(mut self, label: impl Into<String>) -> Self {
        self.descriptor = self.descriptor.label(label);
        self
    }

    /// Sets a dynamic accessible `label` callback.
    pub fn label_fn<F>(mut self, f: F) -> Self
    where
        F: Fn() -> Option<String> + Send + Sync + 'static,
    {
        self.descriptor = self.descriptor.label_fn(f);
        self
    }

    /// Overrides the generated setter action name (default: [`setter_name_for_key`]).
    pub fn action_name(mut self, name: impl Into<String>) -> Self {
        self.action_name = name.into();
        self
    }

    /// Sets static collection items.
    pub fn items(mut self, items: Vec<AgentItem>) -> Self {
        self.descriptor = self.descriptor.items(items);
        self
    }

    /// Sets a dynamic collection items callback.
    pub fn items_fn<F>(mut self, f: F) -> Self
    where
        F: Fn() -> Vec<AgentItem> + Send + Sync + 'static,
    {
        self.descriptor = self.descriptor.items_fn(f);
        self
    }

    /// Sets static readable text lines.
    pub fn text(mut self, lines: Vec<String>) -> Self {
        self.descriptor = self.descriptor.text(lines);
        self
    }

    /// Sets a dynamic readable text lines callback.
    pub fn text_fn<F>(mut self, f: F) -> Self
    where
        F: Fn() -> Vec<String> + Send + Sync + 'static,
    {
        self.descriptor = self.descriptor.text_fn(f);
        self
    }

    /// Sets a static `disabled` flag.
    pub fn disabled(mut self, disabled: bool) -> Self {
        self.descriptor = self.descriptor.disabled(disabled);
        self
    }

    /// Binds `disabled` to a reactive `Signal<bool>`.
    pub fn disabled_signal(mut self, disabled: Signal<bool>) -> Self {
        self.descriptor = self
            .descriptor
            .disabled_fn(move || untracked(|| disabled.try_get()).unwrap_or(true));
        self
    }

    /// Sets a dynamic `disabled` callback.
    pub fn disabled_fn<F>(mut self, f: F) -> Self
    where
        F: Fn() -> bool + Send + Sync + 'static,
    {
        self.descriptor = self.descriptor.disabled_fn(f);
        self
    }

    /// Sets a static `hidden` flag.
    pub fn hidden(mut self, hidden: bool) -> Self {
        self.descriptor = self.descriptor.hidden(hidden);
        self
    }

    /// Binds `hidden` to a reactive `Signal<bool>`.
    pub fn hidden_signal(mut self, hidden: Signal<bool>) -> Self {
        self.descriptor = self
            .descriptor
            .hidden_fn(move || untracked(|| hidden.try_get()).unwrap_or(true));
        self
    }

    /// Sets a dynamic `hidden` callback.
    pub fn hidden_fn<F>(mut self, f: F) -> Self
    where
        F: Fn() -> bool + Send + Sync + 'static,
    {
        self.descriptor = self.descriptor.hidden_fn(f);
        self
    }

    /// Marks this control as `secret` (redacted as `"[redacted]"`).
    pub fn secret(mut self, secret: bool) -> Self {
        self.descriptor = self.descriptor.secret(secret);
        self
    }

    /// Marks this control as `closed` (only listed `items` are valid in `act()`).
    pub fn closed(mut self, closed: bool) -> Self {
        self.descriptor = self.descriptor.closed(closed);
        self
    }

    /// Marks this control as a revealer (`reveals: true`, e.g. `tabs`).
    pub fn reveals(mut self, reveals: bool) -> Self {
        self.descriptor = self.descriptor.reveals(reveals);
        self
    }

    /// Requires explicit confirmation in `act()` with the given prompt.
    pub fn confirm(mut self, prompt: impl Into<String>) -> Self {
        self.descriptor = self.descriptor.confirm(prompt);
        self
    }

    /// Attaches additional local scope metadata (merged onto the ambient scope).
    pub fn scope(mut self, scope: impl Into<AgentScopeMeta>) -> Self {
        self.descriptor = self.descriptor.scope(scope.into());
        self
    }

    /// Links this control to an enclosing revealer for `offPage` retention.
    pub fn reveal_by(mut self, revealer: impl Into<String>, value: impl Into<Value>) -> Self {
        self.descriptor = self.descriptor.reveal_by(revealer, value);
        self
    }

    /// Links this control to an enclosing revealer with an explicit reveal action.
    pub fn reveal_by_with_action(
        mut self,
        revealer: impl Into<String>,
        value: impl Into<Value>,
        action: impl Into<String>,
    ) -> Self {
        self.descriptor = self
            .descriptor
            .reveal_by_with_action(revealer, value, action);
        self
    }

    /// Adds extra top-level state properties alongside the primary signal key.
    pub fn extra_state_fn<F>(mut self, f: F) -> Self
    where
        F: Fn() -> BTreeMap<String, Value> + Send + Sync + 'static,
    {
        self.extra_state = Some(Arc::new(f));
        self
    }

    /// Adds an extra custom action handler.
    pub fn action<F, O>(mut self, name: impl Into<String>, handler: F) -> Self
    where
        F: Fn(&[Value]) -> O + Send + Sync + 'static,
        O: Into<ActionOutcome>,
    {
        self.descriptor = self.descriptor.action(name, handler);
        self
    }

    /// Adds an extra custom action handler receiving an [`ActionContext`].
    pub fn action_with_context<F, O>(mut self, name: impl Into<String>, handler: F) -> Self
    where
        F: Fn(&ActionContext, &[Value]) -> O + Send + Sync + 'static,
        O: Into<ActionOutcome>,
    {
        self.descriptor = self.descriptor.action_with_context(name, handler);
        self
    }

    /// Registers a guard invoked before the setter runs.
    /// Returning `false` cancels the action (`AgentErrorCode::Canceled`).
    pub fn on_before_set<F>(mut self, f: F) -> Self
    where
        F: Fn(&T) -> bool + Send + Sync + 'static,
    {
        self.on_before_set = Some(Arc::new(f));
        self
    }

    /// Overrides the default `signal.try_set(next)` write with a custom domain callback
    /// (for example `store.open_tab(tab)` or `store.set_alan_stage_mode(mode)`).
    pub fn on_set<F, O>(mut self, f: F) -> Self
    where
        F: Fn(T) -> O + Send + Sync + 'static,
        O: Into<ActionOutcome>,
    {
        self.on_set = Some(Arc::new(move |val| f(val).into()));
        self
    }

    /// Controls whether reactive changes to `signal` automatically emit
    /// `ObservedChange` events (defaults to `true`).
    pub fn observe_changes(mut self, enabled: bool) -> Self {
        self.observe_changes = enabled;
        self
    }

    fn into_parts(self) -> SignalControlParts<T> {
        let Self {
            state_key,
            action_name,
            signal,
            to_json,
            from_json,
            descriptor,
            extra_state,
            on_before_set,
            on_set,
            observe_changes,
        } = self;

        let try_to_json: TryToJsonFn<T> = Arc::new(move |val| Some(to_json(val)));
        build_signal_control_parts(
            descriptor,
            signal,
            state_key,
            action_name,
            try_to_json,
            from_json,
            extra_state,
            on_before_set,
            on_set,
            observe_changes,
        )
    }
}

/// Registers a [`MappedSignalControl<T>`] with the ambient [`AgentRegistry`],
/// inheriting [`current_agent_scope`] and tying both registration and reactive
/// change observation to the current owner.
///
/// Returns `None` if no [`AgentRegistry`] has been provided in context.
pub fn register_mapped_signal_control<T>(
    control: MappedSignalControl<T>,
) -> Option<AgentControlHandle>
where
    T: Clone + 'static,
{
    let registry = use_agent_registry()?;
    Some(register_mapped_signal_control_in(&registry, control))
}

/// Registers a [`MappedSignalControl<T>`] with an explicit `registry`, inheriting
/// [`current_agent_scope`] and tying registration + observation to the current
/// owner.
pub fn register_mapped_signal_control_in<T>(
    registry: &AgentRegistry,
    control: MappedSignalControl<T>,
) -> AgentControlHandle
where
    T: Clone + 'static,
{
    register_signal_parts_in(registry, control.into_parts())
}

impl<T: AgentChoice> MappedSignalControl<T> {
    /// Builds a closed-option [`MappedSignalControl`] directly from any enum
    /// implementing [`AgentChoice`].
    pub fn from_choice(
        component: impl Into<String>,
        state_key: impl Into<String>,
        signal: Signal<T>,
    ) -> Self {
        Self::new(
            component,
            state_key,
            signal,
            |val| Value::String(val.to_wire().to_string()),
            |raw| {
                let wire = raw
                    .as_str()
                    .ok_or_else(|| "expected option string".to_string())?;
                T::from_wire(wire).ok_or_else(|| format!("unknown option: {wire}"))
            },
        )
        .closed(true)
        .items(T::agent_items())
    }
}

/// Registers an [`AgentChoice`] selection signal (e.g. `tabs`, `select`, `combobox`)
/// on the ambient [`AgentRegistry`] and active NSH `Owner`.
pub fn use_agent_choice<T: AgentChoice>(
    component: impl Into<String>,
    label: impl Into<String>,
    signal: Signal<T>,
) -> Option<AgentControlHandle> {
    register_mapped_signal_control(
        MappedSignalControl::from_choice(component, "value", signal).label(label),
    )
}

/// Registers a boolean toggle signal (`component: "switch"`, `checked` / `setChecked`)
/// on the ambient [`AgentRegistry`] and active NSH `Owner`.
pub fn use_agent_switch(
    label: impl Into<String>,
    signal: Signal<bool>,
) -> Option<AgentControlHandle> {
    register_signal_control(SignalControl::new("switch", "checked", signal).label(label))
}

/// Registers a text input signal (`component: "input"`, `value` / `setValue`)
/// on the ambient [`AgentRegistry`] and active NSH `Owner`.
pub fn use_agent_input(
    label: impl Into<String>,
    signal: Signal<String>,
) -> Option<AgentControlHandle> {
    register_signal_control(SignalControl::new("input", "value", signal).label(label))
}

/// Registers a stateless trigger control (`component: "button"`, `press` action)
/// on the ambient [`AgentRegistry`] and active NSH `Owner`.
pub fn use_agent_action<F, O>(label: impl Into<String>, on_press: F) -> Option<AgentControlHandle>
where
    F: Fn() -> O + Send + Sync + 'static,
    O: Into<ActionOutcome>,
{
    register_control(
        ComponentDescriptor::new("button")
            .label(label)
            .action("press", move |_| on_press().into()),
    )
}

/// Registers a secret text input (`component: "input"`, `secret: true`) on the
/// ambient [`AgentRegistry`] and active NSH `Owner`.
pub fn use_agent_input_secret(
    label: impl Into<String>,
    signal: Signal<String>,
) -> Option<AgentControlHandle> {
    register_signal_control(
        SignalControl::new("input", "value", signal)
            .label(label)
            .secret(true),
    )
}

/// Declares a cold-start `offPage: true` stub in the ambient [`AgentRegistry`]
/// inheriting [`current_agent_scope`] and binding its guard to `Owner::cleanup`.
///
/// Use this inside parent views/containers before a conditional modal, sheet,
/// or inactive tab child has mounted for the first time.
pub fn declare_agent_off_page(descriptor: OffPageDescriptor) -> Option<AgentControlHandle> {
    let registry = use_agent_registry()?;
    Some(declare_agent_off_page_in(&registry, descriptor))
}

/// Declares a cold-start `offPage: true` stub in an explicit `registry`,
/// inheriting [`current_agent_scope`] and binding its guard to `Owner::cleanup`.
pub fn declare_agent_off_page_in(
    registry: &AgentRegistry,
    mut descriptor: OffPageDescriptor,
) -> AgentControlHandle {
    let ambient = current_agent_scope();
    descriptor.scope = ambient.merge(&descriptor.scope);
    let guard = registry.declare_off_page(descriptor);
    let handle = AgentControlHandle {
        registry: registry.clone(),
        ref_id: guard.ref_id().to_string(),
        id: guard.id().to_string(),
        token: guard.registration_token(),
    };
    cleanup(move || drop(guard));
    handle
}

/// One-line cold-start declaration for any closed-option [`AgentChoice`] enum
/// inside the active [`AgentScope`].
pub fn declare_agent_choice_off_page<T: AgentChoice>(
    component: impl Into<String>,
    id: impl Into<String>,
    label: impl Into<String>,
) -> Option<AgentControlHandle> {
    declare_agent_off_page(
        OffPageDescriptor::new(component)
            .id(id)
            .label(label)
            .closed(true)
            .items(T::agent_items()),
    )
}
