use nsh_core::prelude::signal;
use nsh_ui_behaviors::{
    AutocompleteAccept, AutocompleteItem, ListboxMove, TriggerAutocomplete, TriggerConfig,
    TriggerSpan,
};

use super::*;

type AutocompleteAcceptHook = Arc<dyn Fn(&AutocompleteAccept<String>) + Send + Sync>;

/// Configuration for [`use_autocomplete_parts`].
#[derive(Clone)]
pub struct AutocompletePartsConfig {
    pub id: String,
    pub label: String,
    triggers: Vec<TriggerConfig>,
    initial_items: Vec<(Option<char>, Vec<AutocompleteItem<String>>)>,
    on_accept: Option<AutocompleteAcceptHook>,
    section: Option<String>,
    reveal_by: Option<(String, Value)>,
}

impl AutocompletePartsConfig {
    /// Creates an inline autocomplete config for a single trigger character (e.g. `'/'` or `'@'`).
    pub fn new(id: impl Into<String>, label: impl Into<String>, trigger: TriggerConfig) -> Self {
        Self::with_triggers(id, label, vec![trigger])
    }

    /// Creates an inline autocomplete config supporting multiple trigger characters.
    pub fn with_triggers(
        id: impl Into<String>,
        label: impl Into<String>,
        triggers: Vec<TriggerConfig>,
    ) -> Self {
        Self {
            id: id.into(),
            label: label.into(),
            triggers,
            initial_items: Vec::new(),
            on_accept: None,
            section: None,
            reveal_by: None,
        }
    }

    /// Sets candidate items for the first configured trigger.
    pub fn items(mut self, items: Vec<AutocompleteItem<String>>) -> Self {
        self.initial_items.push((None, items));
        self
    }

    /// Sets candidate items for a specific `trigger` character.
    pub fn items_for_trigger(
        mut self,
        trigger: char,
        items: Vec<AutocompleteItem<String>>,
    ) -> Self {
        self.initial_items.push((Some(trigger), items));
        self
    }

    /// Registers a callback invoked whenever an autocomplete candidate is accepted.
    pub fn on_accept<F>(mut self, f: F) -> Self
    where
        F: Fn(&AutocompleteAccept<String>) + Send + Sync + 'static,
    {
        self.on_accept = Some(Arc::new(f));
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

/// Composable headless inline trigger-character autocomplete controller wrapping
/// [`nsh_ui_behaviors::TriggerAutocomplete`].
#[derive(Clone)]
pub struct AutocompleteParts {
    id: String,
    label: String,
    handle: Option<AgentControlHandle>,
    engine: Arc<Mutex<TriggerAutocomplete<String>>>,
    on_accept: Option<AutocompleteAcceptHook>,
    revision: Signal<u64>,
    test_id_bindings: TestIdBindingSlot,
}

impl AutocompleteParts {
    pub fn id(&self) -> &str {
        &self.id
    }

    pub fn handle(&self) -> Option<&AgentControlHandle> {
        self.handle.as_ref()
    }

    pub fn with_test_id(self, test_id: impl Into<String>) -> Self {
        set_custom_test_id(&self.test_id_bindings, &test_id.into());
        self
    }

    fn effective_test_id(&self) -> String {
        effective_test_id_for(&self.test_id_bindings, &self.id)
    }

    fn bump(&self) {
        let next = untracked(|| self.revision.try_get()).unwrap_or(0) + 1;
        let _ = self.revision.try_set(next);
    }

    /// Returns `true` when an autocomplete popup is currently active (reactive read).
    pub fn is_open(&self) -> bool {
        let _ = self.revision.try_get();
        self.engine
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .is_open()
    }

    /// Returns the active trigger span, if open (reactive read).
    pub fn active_span(&self) -> Option<TriggerSpan> {
        let _ = self.revision.try_get();
        self.engine
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .active_span()
            .cloned()
    }

    /// Returns the active query text following the trigger character (reactive read).
    pub fn query(&self) -> Option<String> {
        self.active_span().map(|s| s.query)
    }

    /// Returns the currently highlighted candidate key (reactive read).
    pub fn highlighted(&self) -> Option<String> {
        let _ = self.revision.try_get();
        self.engine
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .highlighted()
            .cloned()
    }

    /// Returns filtered candidate items ranked by `fuzzy_score` (reactive read).
    pub fn filtered_items(&self) -> Vec<AutocompleteItem<String>> {
        let _ = self.revision.try_get();
        self.engine
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .filtered_items()
            .into_iter()
            .cloned()
            .collect()
    }

    pub fn set_items(&self, items: Vec<AutocompleteItem<String>>) {
        self.engine
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .set_items(items);
        self.bump();
    }

    pub fn set_items_for_trigger(&self, trigger: char, items: Vec<AutocompleteItem<String>>) {
        self.engine
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .set_items_for_trigger(trigger, items);
        self.bump();
    }

    /// Evaluates `text` at UTF-8 byte `cursor_byte` to detect or update an active trigger span.
    pub fn update_text(&self, text: &str, cursor_byte: usize) -> Option<TriggerSpan> {
        let span = self
            .engine
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .update_text(text, cursor_byte)
            .cloned();
        self.bump();
        span
    }

    pub fn move_highlight(&self, cmd: ListboxMove) -> Option<String> {
        let hi = self
            .engine
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .navigate(cmd)
            .cloned();
        self.bump();
        hi
    }

    /// Accepts the currently highlighted candidate and invokes `on_accept`.
    pub fn accept(&self) -> Option<AutocompleteAccept<String>> {
        let accepted = self
            .engine
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .accept();
        if let Some(ref acc) = accepted {
            self.bump();
            if let Some(ref cb) = self.on_accept {
                with_agent_source(AgentChangeSource::Pointer, || cb(acc));
            }
            if let Some(ref h) = self.handle {
                h.emit_commit();
            }
        }
        accepted
    }

    /// Accepts a specific candidate by `key` and invokes `on_accept`.
    pub fn accept_key(&self, key: &str) -> Option<AutocompleteAccept<String>> {
        let key_owned = key.to_string();
        let accepted = self
            .engine
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .accept_key(&key_owned);
        if let Some(ref acc) = accepted {
            self.bump();
            if let Some(ref cb) = self.on_accept {
                with_agent_source(AgentChangeSource::Pointer, || cb(acc));
            }
            if let Some(ref h) = self.handle {
                h.emit_commit();
            }
        }
        accepted
    }

    /// Dismisses the active popup without accepting until the cursor leaves this trigger anchor.
    pub fn dismiss(&self) {
        self.engine
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .dismiss();
        self.bump();
    }

    pub fn reset(&self) {
        self.engine
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .reset();
        self.bump();
    }

    /// Handles navigation/accept/dismiss keys when the popup is open.
    ///
    /// Returns `None` when closed or unhandled; returns `Some(accept_opt)` when consumed.
    pub fn handle_key(&self, key: &str) -> Option<Option<AutocompleteAccept<String>>> {
        if !untracked(|| self.is_open()) {
            return None;
        }
        match key {
            "ArrowDown" | "down" => {
                self.move_highlight(ListboxMove::Next);
                Some(None)
            }
            "ArrowUp" | "up" => {
                self.move_highlight(ListboxMove::Prev);
                Some(None)
            }
            "Enter" | "Return" | "enter" | "Tab" | "tab" => Some(self.accept()),
            "Escape" | "escape" => {
                self.dismiss();
                Some(None)
            }
            _ => None,
        }
    }

    /// Binds the autocomplete popup container (`AccessibilityRole::Listbox`).
    pub fn bind_menu<V: Accessible>(&self, view: V) -> V {
        view.accessible(true)
            .role(AccessibilityRole::Listbox)
            .label(SharedString::from(self.label.clone()))
            .accessibility_orientation(Some(Axis::Vertical))
    }

    /// Binds an autocomplete candidate item (`Option` role, highlighted state, `on_press` accept).
    pub fn bind_item<V: Accessible + Interactive>(
        &self,
        view: V,
        key: impl Into<String>,
        label: impl Into<SharedString>,
    ) -> V {
        let key = key.into();
        let state_this = self.clone();
        let state_key = key.clone();
        let press_this = self.clone();
        let press_key = key;
        view.accessible(true)
            .role(AccessibilityRole::Option)
            .label(label.into())
            .accessibility_state(move || AccessibilityState {
                selected: state_this.highlighted().as_deref() == Some(state_key.as_str()),
                ..Default::default()
            })
            .on_press(move || {
                let _ = press_this.accept_key(&press_key);
            })
    }

    pub fn bind_item_with_test_id<V: Accessible + Interactive>(
        &self,
        view: V,
        key: impl Into<String>,
        label: impl Into<SharedString>,
    ) -> V {
        let key = key.into();
        let tid = format!("{}.{key}", self.effective_test_id());
        self.bind_item(view, key, label).test_id(&tid)
    }
}

/// Mounts an [`AutocompleteParts`] controller on the ambient `AgentRegistry` and `PartsStore`.
pub fn use_autocomplete_parts(config: AutocompletePartsConfig) -> AutocompleteParts {
    let mut machine = TriggerAutocomplete::<String>::with_triggers(config.triggers);
    for (trigger, items) in config.initial_items {
        match trigger {
            Some(ch) => {
                machine.set_items_for_trigger(ch, items);
            }
            None => {
                machine.set_items(items);
            }
        }
    }
    let engine = Arc::new(Mutex::new(machine));
    let revision = signal(0u64);
    let on_accept = config.on_accept.clone();
    let test_id_bindings = new_test_id_slot();

    let items_engine = Arc::clone(&engine);
    let state_engine = Arc::clone(&engine);
    let accept_engine = Arc::clone(&engine);
    let accept_cb = on_accept.clone();
    let select_engine = Arc::clone(&engine);
    let select_cb = on_accept.clone();
    let dismiss_engine = Arc::clone(&engine);

    let desc = ComponentDescriptor::new("autocomplete")
        .id(config.id.clone())
        .label(config.label.clone())
        .auto_observe(true)
        .test_id_fn(test_id_provider(&test_id_bindings))
        .items_fn(move || {
            items_engine
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .filtered_items()
                .into_iter()
                .map(|i| {
                    let mut item = AgentItem::new(i.key.clone(), i.label.clone());
                    if i.disabled {
                        item.disabled = Some(true);
                    }
                    item
                })
                .collect()
        })
        .state_fn(move || {
            let guard = state_engine.lock().unwrap_or_else(|e| e.into_inner());
            let mut map = BTreeMap::new();
            map.insert("open".to_string(), Value::Bool(guard.is_open()));
            map.insert(
                "trigger".to_string(),
                serde_json::json!(guard.active_span().map(|s| s.trigger.to_string())),
            );
            map.insert(
                "query".to_string(),
                serde_json::json!(guard.active_span().map(|s| s.query.clone())),
            );
            map.insert(
                "highlighted".to_string(),
                serde_json::json!(guard.highlighted()),
            );
            map
        })
        .action("accept", move |_| {
            let accepted = accept_engine
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .accept();
            let Some(acc) = accepted else {
                return ActionOutcome::Error("no-highlighted-candidate".to_string());
            };
            let next = untracked(|| revision.try_get()).unwrap_or(0) + 1;
            let _ = revision.try_set(next);
            if let Some(ref cb) = accept_cb {
                cb(&acc);
            }
            ActionOutcome::Ok
        })
        .action("select", move |args| {
            let Some(key) = args.first().and_then(Value::as_str) else {
                return ActionOutcome::Error("expected string candidate key".to_string());
            };
            let key_owned = key.to_string();
            let accepted = select_engine
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .accept_key(&key_owned);
            let Some(acc) = accepted else {
                return ActionOutcome::Error(format!("invalid-option:{key}"));
            };
            let next = untracked(|| revision.try_get()).unwrap_or(0) + 1;
            let _ = revision.try_set(next);
            if let Some(ref cb) = select_cb {
                cb(&acc);
            }
            ActionOutcome::Ok
        })
        .action("dismiss", move |_| {
            dismiss_engine
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .dismiss();
            let next = untracked(|| revision.try_get()).unwrap_or(0) + 1;
            let _ = revision.try_set(next);
            ActionOutcome::Ok
        });

    let scope = scope_for(config.section.as_deref(), config.reveal_by.as_ref());
    let handle = with_agent_scope(scope, || register_control(desc));

    let parts = AutocompleteParts {
        id: config.id.clone(),
        label: config.label,
        handle,
        engine,
        on_accept,
        revision,
        test_id_bindings,
    };
    register_part_handle(&config.id, parts.clone());
    parts
}
