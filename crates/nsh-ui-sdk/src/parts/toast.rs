use std::time::{SystemTime, UNIX_EPOCH};

use nsh_core::prelude::signal;
use nsh_ui_behaviors::{
    DEFAULT_MAX_TOASTS, ToastEnqueueOutcome, ToastItem, ToastQueue, ToastSeverity,
};

use super::*;

type ToastActionHook = Arc<dyn Fn(u64, &str) + Send + Sync>;

fn now_epoch_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

/// Configuration for [`use_toast_parts`].
#[derive(Clone)]
pub struct ToastPartsConfig {
    pub id: String,
    pub label: String,
    pub max_visible: usize,
    on_action: Option<ToastActionHook>,
    section: Option<String>,
    reveal_by: Option<(String, Value)>,
}

impl ToastPartsConfig {
    pub fn new(id: impl Into<String>, label: impl Into<String>) -> Self {
        Self {
            id: id.into(),
            label: label.into(),
            max_visible: DEFAULT_MAX_TOASTS,
            on_action: None,
            section: None,
            reveal_by: None,
        }
    }

    pub fn max_visible(mut self, max_visible: usize) -> Self {
        self.max_visible = max_visible;
        self
    }

    pub fn on_action<F>(mut self, f: F) -> Self
    where
        F: Fn(u64, &str) + Send + Sync + 'static,
    {
        self.on_action = Some(Arc::new(f));
        self
    }

    pub fn section(mut self, section: impl Into<String>) -> Self {
        self.section = Some(section.into());
        self
    }

    pub fn reveal_by(mut self, revealer: impl Into<String>, value: impl Into<Value>) -> Self {
        self.reveal_by = Some((revealer.into(), value.into()));
        self
    }
}

/// Composable headless notification/toast stack controller wrapping
/// [`nsh_ui_behaviors::ToastQueue`].
#[derive(Clone)]
pub struct ToastParts {
    id: String,
    label: String,
    handle: Option<AgentControlHandle>,
    queue: Arc<Mutex<ToastQueue>>,
    items_signal: Signal<Vec<ToastItem>>,
    on_action: Option<ToastActionHook>,
}

impl ToastParts {
    pub fn id(&self) -> &str {
        &self.id
    }

    pub fn handle(&self) -> Option<&AgentControlHandle> {
        self.handle.as_ref()
    }

    fn sync_signal(&self) {
        let snapshot = self
            .queue
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .items()
            .to_vec();
        let _ = self.items_signal.try_set(snapshot);
    }

    /// Returns all active toasts in oldest-to-newest order (reactive read).
    pub fn items(&self) -> Vec<ToastItem> {
        self.items_signal.try_get().unwrap_or_default()
    }

    pub fn len(&self) -> usize {
        self.items().len()
    }

    pub fn is_empty(&self) -> bool {
        self.items().is_empty()
    }

    /// Enqueues a toast with an explicit `now_ms` timestamp.
    pub fn push(&self, item: ToastItem, now_ms: u64) -> ToastEnqueueOutcome {
        let outcome = self
            .queue
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .push(item, now_ms);
        self.sync_signal();
        outcome
    }

    /// Enqueues a toast using the current wall-clock timestamp.
    pub fn push_now(&self, item: ToastItem) -> ToastEnqueueOutcome {
        self.push(item, now_epoch_ms())
    }

    /// Updates an active progress toast in place without creating a duplicate.
    pub fn update_progress(&self, id: u64, percent: u8, message: Option<String>) -> bool {
        let found = self
            .queue
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .update_progress(id, percent, message);
        if found {
            self.sync_signal();
        }
        found
    }

    /// Transitions an active progress toast in place into its final result at `now_ms`.
    pub fn resolve_in_place(
        &self,
        id: u64,
        title: impl Into<String>,
        message: Option<String>,
        severity: ToastSeverity,
        now_ms: u64,
    ) -> bool {
        let found = self
            .queue
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .resolve_in_place(id, title, message, severity, now_ms);
        if found {
            self.sync_signal();
        }
        found
    }

    /// Transitions an active progress toast in place using the current wall-clock timestamp.
    pub fn resolve_in_place_now(
        &self,
        id: u64,
        title: impl Into<String>,
        message: Option<String>,
        severity: ToastSeverity,
    ) -> bool {
        self.resolve_in_place(id, title, message, severity, now_epoch_ms())
    }

    /// Transitions an active progress toast matched by `dedupe_key` into its final result.
    pub fn resolve_by_dedupe_key_in_place(
        &self,
        key: &str,
        title: impl Into<String>,
        message: Option<String>,
        severity: ToastSeverity,
        now_ms: u64,
    ) -> bool {
        let found = self
            .queue
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .resolve_by_dedupe_key_in_place(key, title, message, severity, now_ms);
        if found {
            self.sync_signal();
        }
        found
    }

    pub fn acknowledge(&self, id: u64) -> bool {
        let found = self
            .queue
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .acknowledge(id);
        if found {
            self.sync_signal();
        }
        found
    }

    pub fn dismiss(&self, id: u64) -> Option<ToastItem> {
        let removed = self
            .queue
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .dismiss(id);
        if removed.is_some() {
            self.sync_signal();
        }
        removed
    }

    pub fn dismiss_by_dedupe_key(&self, key: &str) -> Option<ToastItem> {
        let removed = self
            .queue
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .dismiss_by_dedupe_key(key);
        if removed.is_some() {
            self.sync_signal();
        }
        removed
    }

    pub fn dismiss_all(&self) {
        self.queue
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .dismiss_all();
        self.sync_signal();
    }

    /// Expires any timed toasts whose deadline `<= now_ms`, returning the expired items.
    pub fn tick(&self, now_ms: u64) -> Vec<ToastItem> {
        let expired = self
            .queue
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .tick(now_ms);
        if !expired.is_empty() {
            self.sync_signal();
        }
        expired
    }

    pub fn next_expiry_ms(&self) -> Option<u64> {
        self.queue
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .next_expiry_ms()
    }

    /// Invokes the configured `on_action` hook for `toast_id` if it has an `action_label`.
    pub fn trigger_action(&self, toast_id: u64) -> bool {
        let label = self
            .queue
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(toast_id)
            .and_then(|t| t.action_label.clone());
        let Some(action_label) = label else {
            return false;
        };
        if let Some(ref cb) = self.on_action {
            with_agent_source(AgentChangeSource::Pointer, || cb(toast_id, &action_label));
        }
        true
    }

    /// Binds the toast container region (`AccessibilityRole::Alert`).
    pub fn bind_region<V: Accessible>(&self, view: V) -> V {
        view.accessible(true)
            .role(AccessibilityRole::Alert)
            .label(SharedString::from(self.label.clone()))
    }

    /// Binds a dismiss button for a specific toast `id`.
    pub fn bind_dismiss<V: Accessible + Interactive>(
        &self,
        view: V,
        toast_id: u64,
        label: impl Into<SharedString>,
    ) -> V {
        let this = self.clone();
        view.accessible(true)
            .role(AccessibilityRole::Button)
            .label(label.into())
            .on_press(move || {
                this.dismiss(toast_id);
            })
    }

    /// Binds an action button (e.g. `"Undo"` / `"Retry"`) for a specific toast `id`.
    pub fn bind_action<V: Accessible + Interactive>(
        &self,
        view: V,
        toast_id: u64,
        label: impl Into<SharedString>,
    ) -> V {
        let this = self.clone();
        view.accessible(true)
            .role(AccessibilityRole::Button)
            .label(label.into())
            .on_press(move || {
                this.trigger_action(toast_id);
            })
    }
}

/// Mounts a [`ToastParts`] controller on the ambient `AgentRegistry` and `PartsStore`.
pub fn use_toast_parts(config: ToastPartsConfig) -> ToastParts {
    let queue = Arc::new(Mutex::new(ToastQueue::new(config.max_visible)));
    let items_signal = signal(Vec::<ToastItem>::new());
    let on_action = config.on_action.clone();

    let state_q = Arc::clone(&queue);
    let text_q = Arc::clone(&queue);
    let dismiss_q = Arc::clone(&queue);
    let ack_q = Arc::clone(&queue);
    let clear_q = Arc::clone(&queue);

    let desc = ComponentDescriptor::new("toast")
        .id(config.id.clone())
        .label(config.label.clone())
        .auto_observe(true)
        .text_fn(move || {
            text_q
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .items()
                .iter()
                .map(|t| t.title.clone())
                .collect()
        })
        .state_fn(move || {
            let guard = state_q.lock().unwrap_or_else(|e| e.into_inner());
            let mut map = BTreeMap::new();
            map.insert("count".to_string(), serde_json::json!(guard.len()));
            let summaries: Vec<Value> = guard
                .items()
                .iter()
                .map(|t| {
                    serde_json::json!({
                        "id": t.id,
                        "title": t.title,
                        "severity": t.severity.as_str(),
                        "acknowledged": t.acknowledged,
                        "count": t.count,
                    })
                })
                .collect();
            map.insert("items".to_string(), Value::Array(summaries));
            map
        })
        .action("dismiss", move |args| {
            let Some(id) = args.first().and_then(Value::as_u64) else {
                return ActionOutcome::Error("expected numeric toast id".to_string());
            };
            let removed = dismiss_q
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .dismiss(id);
            if removed.is_none() {
                return ActionOutcome::Error(format!("invalid-toast:{id}"));
            }
            let snap = dismiss_q
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .items()
                .to_vec();
            let _ = items_signal.try_set(snap);
            ActionOutcome::Ok
        })
        .action("acknowledge", move |args| {
            let Some(id) = args.first().and_then(Value::as_u64) else {
                return ActionOutcome::Error("expected numeric toast id".to_string());
            };
            let found = ack_q
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .acknowledge(id);
            if !found {
                return ActionOutcome::Error(format!("invalid-toast:{id}"));
            }
            let snap = ack_q
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .items()
                .to_vec();
            let _ = items_signal.try_set(snap);
            ActionOutcome::Ok
        })
        .action("dismissAll", move |_| {
            clear_q
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .dismiss_all();
            let _ = items_signal.try_set(Vec::new());
            ActionOutcome::Ok
        });

    let scope = scope_for(config.section.as_deref(), config.reveal_by.as_ref());
    let handle = with_agent_scope(scope, || register_control(desc));

    let parts = ToastParts {
        id: config.id.clone(),
        label: config.label,
        handle,
        queue,
        items_signal,
        on_action,
    };
    register_part_handle(&config.id, parts.clone());
    parts
}

/// Configuration for [`use_banner_parts`].
#[derive(Clone)]
pub struct BannerPartsConfig {
    pub id: String,
    pub label: String,
    on_action: Option<ToastActionHook>,
    section: Option<String>,
    reveal_by: Option<(String, Value)>,
}

impl BannerPartsConfig {
    pub fn new(id: impl Into<String>, label: impl Into<String>) -> Self {
        Self {
            id: id.into(),
            label: label.into(),
            on_action: None,
            section: None,
            reveal_by: None,
        }
    }

    pub fn on_action<F>(mut self, f: F) -> Self
    where
        F: Fn(u64, &str) + Send + Sync + 'static,
    {
        self.on_action = Some(Arc::new(f));
        self
    }

    pub fn section(mut self, section: impl Into<String>) -> Self {
        self.section = Some(section.into());
        self
    }

    pub fn reveal_by(mut self, revealer: impl Into<String>, value: impl Into<Value>) -> Self {
        self.reveal_by = Some((revealer.into(), value.into()));
        self
    }
}

/// Composable single-slot status/alert banner controller built on [`ToastQueue`].
#[derive(Clone)]
pub struct BannerParts {
    toasts: ToastParts,
}

impl BannerParts {
    pub fn id(&self) -> &str {
        self.toasts.id()
    }

    pub fn handle(&self) -> Option<&AgentControlHandle> {
        self.toasts.handle()
    }

    /// Shows `item` in the banner (replacing any previous banner entry).
    pub fn show(&self, item: ToastItem, now_ms: u64) -> ToastEnqueueOutcome {
        self.toasts.push(item, now_ms)
    }

    /// Shows `item` in the banner using the current wall-clock timestamp.
    pub fn show_now(&self, item: ToastItem) -> ToastEnqueueOutcome {
        self.toasts.push_now(item)
    }

    /// Returns the currently displayed banner item, if any (reactive read).
    pub fn current(&self) -> Option<ToastItem> {
        self.toasts.items().into_iter().last()
    }

    pub fn is_visible(&self) -> bool {
        self.current().is_some()
    }

    pub fn acknowledge(&self) -> bool {
        let Some(cur) = self.current() else {
            return false;
        };
        self.toasts.acknowledge(cur.id)
    }

    pub fn dismiss(&self) {
        self.toasts.dismiss_all();
    }

    /// Expires a timed banner whose deadline `<= now_ms`, returning any expired items.
    pub fn tick(&self, now_ms: u64) -> Vec<ToastItem> {
        self.toasts.tick(now_ms)
    }

    /// Returns the next expiry timestamp in milliseconds, if the active banner is timed.
    pub fn next_expiry_ms(&self) -> Option<u64> {
        self.toasts.next_expiry_ms()
    }

    pub fn trigger_action(&self) -> bool {
        let Some(cur) = self.current() else {
            return false;
        };
        self.toasts.trigger_action(cur.id)
    }

    pub fn bind_banner<V: Accessible>(&self, view: V) -> V {
        self.toasts.bind_region(view)
    }

    pub fn bind_dismiss<V: Accessible + Interactive>(
        &self,
        view: V,
        label: impl Into<SharedString>,
    ) -> V {
        let this = self.clone();
        view.accessible(true)
            .role(AccessibilityRole::Button)
            .label(label.into())
            .on_press(move || {
                this.dismiss();
            })
    }

    pub fn bind_action<V: Accessible + Interactive>(
        &self,
        view: V,
        label: impl Into<SharedString>,
    ) -> V {
        let this = self.clone();
        view.accessible(true)
            .role(AccessibilityRole::Button)
            .label(label.into())
            .on_press(move || {
                this.trigger_action();
            })
    }
}

/// Mounts a [`BannerParts`] controller on the ambient `AgentRegistry` and `PartsStore`.
pub fn use_banner_parts(config: BannerPartsConfig) -> BannerParts {
    let id = config.id.clone();
    let mut toast_cfg = ToastPartsConfig::new(config.id, config.label).max_visible(1);
    if let Some(sec) = config.section {
        toast_cfg = toast_cfg.section(sec);
    }
    if let Some((rev, val)) = config.reveal_by {
        toast_cfg = toast_cfg.reveal_by(rev, val);
    }
    toast_cfg.on_action = config.on_action;
    let toasts = use_toast_parts(toast_cfg);
    let parts = BannerParts { toasts };
    register_part_handle(&id, parts.clone());
    parts
}
