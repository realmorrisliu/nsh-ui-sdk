use nsh_ui_behaviors::{ListboxConfig, ListboxEngine, ListboxItem, ListboxMove};

use super::*;

pub(super) type CommandSelectHook = Arc<dyn Fn(&str) + Send + Sync>;

/// Configuration for [`use_command_palette_parts`].
#[derive(Clone)]
pub struct CommandPalettePartsConfig {
    pub id: String,
    pub label: String,
    pub close_on_select: bool,
    section: Option<String>,
    reveal_by: Option<(String, Value)>,
    items: Vec<ListboxItem<String>>,
    get_open: BoolGetter,
    on_set_open: BoolSetter,
    on_select: CommandSelectHook,
}

impl CommandPalettePartsConfig {
    pub fn from_signal<F>(
        id: impl Into<String>,
        label: impl Into<String>,
        open: Signal<bool>,
        items: Vec<ListboxItem<String>>,
        on_select: F,
    ) -> Self
    where
        F: Fn(&str) + Send + Sync + 'static,
    {
        Self {
            id: id.into(),
            label: label.into(),
            close_on_select: true,
            section: None,
            reveal_by: None,
            items,
            get_open: Arc::new(move || untracked(|| open.try_get()).unwrap_or(false)),
            on_set_open: Arc::new(move |next| {
                if open.try_set(next) {
                    Ok(())
                } else {
                    Err("command palette open signal disposed".to_string())
                }
            }),
            on_select: Arc::new(on_select),
        }
    }

    pub fn close_on_select(mut self, close: bool) -> Self {
        self.close_on_select = close;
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

/// Composable CommandPalette parts controller powered by `nsh_ui_behaviors::ListboxEngine`.
#[derive(Clone)]
pub struct CommandPaletteParts {
    id: String,
    close_on_select: bool,
    get_open: BoolGetter,
    on_set_open: BoolSetter,
    on_select: CommandSelectHook,
    engine: Arc<Mutex<ListboxEngine<String>>>,
    last_invoked: Arc<Mutex<Option<String>>>,
    handle: Option<AgentControlHandle>,
}

impl CommandPaletteParts {
    pub fn id(&self) -> &str {
        &self.id
    }

    pub fn is_open(&self) -> bool {
        (self.get_open)()
    }

    pub fn open(&self) -> Result<(), String> {
        let prev = self.is_open();
        with_agent_source(AgentChangeSource::Pointer, || (self.on_set_open)(true))?;
        emit_user_diff(&self.handle, "open", Value::Bool(prev), Value::Bool(true));
        Ok(())
    }

    pub fn close(&self) -> Result<(), String> {
        let prev = self.is_open();
        with_agent_source(AgentChangeSource::Pointer, || (self.on_set_open)(false))?;
        self.engine
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .set_query("");
        emit_user_diff(&self.handle, "open", Value::Bool(prev), Value::Bool(false));
        Ok(())
    }

    pub fn query(&self) -> String {
        self.engine
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .query()
            .to_string()
    }

    pub fn set_query(&self, query: &str) {
        self.engine
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .set_query(query);
    }

    pub fn highlighted(&self) -> Option<String> {
        self.engine
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .highlighted()
            .cloned()
    }

    pub fn filtered_keys(&self) -> Vec<String> {
        self.engine
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .filtered_items()
            .into_iter()
            .map(|item| item.key.clone())
            .collect()
    }

    pub fn move_highlight(&self, cmd: ListboxMove) -> Option<String> {
        self.engine
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .navigate(cmd)
            .cloned()
    }

    pub fn select(&self, key: &str) -> Result<(), String> {
        let valid = {
            let guard = self.engine.lock().unwrap_or_else(|e| e.into_inner());
            guard
                .items()
                .iter()
                .find(|i| i.key == key && !i.disabled)
                .map(|i| i.key.clone())
        };
        let Some(matched) = valid else {
            return Err(format!("invalid-option:{key}"));
        };
        *self.last_invoked.lock().unwrap_or_else(|e| e.into_inner()) = Some(matched.clone());
        (self.on_select)(&matched);
        if self.close_on_select {
            let _ = self.close();
        }
        Ok(())
    }

    pub fn invoke_highlighted(&self) -> Result<(), String> {
        let Some(hi) = self.highlighted() else {
            return Err("no-highlighted-command".to_string());
        };
        self.select(&hi)
    }
}

/// Registers a [`CommandPaletteParts`] controller in the ambient `AgentRegistry` and `PartsStore`.
pub fn use_command_palette_parts(config: CommandPalettePartsConfig) -> CommandPaletteParts {
    let engine = Arc::new(Mutex::new(ListboxEngine::new(
        config.items,
        ListboxConfig::default(),
    )));
    let last_invoked: Arc<Mutex<Option<String>>> = Arc::new(Mutex::new(None));
    let close_on_select = config.close_on_select;
    let get_open = Arc::clone(&config.get_open);
    let on_set_open = Arc::clone(&config.on_set_open);
    let on_select = Arc::clone(&config.on_select);

    let state_open = Arc::clone(&get_open);
    let state_engine = Arc::clone(&engine);
    let state_last = Arc::clone(&last_invoked);
    let items_engine = Arc::clone(&engine);

    let open_set = Arc::clone(&on_set_open);
    let close_set = Arc::clone(&on_set_open);
    let close_engine = Arc::clone(&engine);
    let query_engine = Arc::clone(&engine);
    let sel_engine = Arc::clone(&engine);
    let sel_cb = Arc::clone(&on_select);
    let sel_close = Arc::clone(&on_set_open);
    let sel_last = Arc::clone(&last_invoked);

    let desc = ComponentDescriptor::new("command-palette")
        .id(config.id.clone())
        .label(config.label.clone())
        .closed(true)
        .reveals(true)
        .items_fn(move || {
            items_engine
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .items()
                .iter()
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
            let mut map = BTreeMap::new();
            let guard = state_engine.lock().unwrap_or_else(|e| e.into_inner());
            map.insert("open".to_string(), Value::Bool((state_open)()));
            map.insert(
                "query".to_string(),
                Value::String(guard.query().to_string()),
            );
            map.insert(
                "highlighted".to_string(),
                serde_json::json!(guard.highlighted()),
            );
            map.insert(
                "lastInvoked".to_string(),
                serde_json::json!(state_last.lock().unwrap_or_else(|e| e.into_inner()).clone()),
            );
            map
        })
        .action("open", move |_| outcome_from_result((open_set)(true)))
        .action("close", move |_| {
            close_engine
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .set_query("");
            outcome_from_result((close_set)(false))
        })
        .action("setQuery", move |args| {
            let Some(q) = args.first().and_then(|v| v.as_str()) else {
                return ActionOutcome::Error("invalid-args: expected string query".to_string());
            };
            query_engine
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .set_query(q);
            ActionOutcome::Ok
        })
        .action("select", move |args| {
            let Some(key) = args.first().and_then(|v| v.as_str()) else {
                return ActionOutcome::Error(
                    "invalid-args: expected string command key".to_string(),
                );
            };
            let matched = {
                let guard = sel_engine.lock().unwrap_or_else(|e| e.into_inner());
                guard
                    .items()
                    .iter()
                    .find(|i| i.key.eq_ignore_ascii_case(key) && !i.disabled)
                    .map(|i| i.key.clone())
            };
            let Some(cmd) = matched else {
                return ActionOutcome::Error(format!("invalid-option:{key}"));
            };
            *sel_last.lock().unwrap_or_else(|e| e.into_inner()) = Some(cmd.clone());
            (sel_cb)(&cmd);
            if close_on_select {
                sel_engine
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .set_query("");
                let _ = (sel_close)(false);
            }
            ActionOutcome::Ok
        });

    let scope = scope_for(config.section.as_deref(), config.reveal_by.as_ref());
    let handle = with_agent_scope(scope, || register_control(desc));

    let parts = CommandPaletteParts {
        id: config.id.clone(),
        close_on_select,
        get_open,
        on_set_open,
        on_select,
        engine,
        last_invoked,
        handle,
    };
    register_part_handle(&config.id, parts.clone());
    parts
}
