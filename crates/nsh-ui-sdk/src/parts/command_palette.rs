use nsh_ui_behaviors::{ListboxConfig, ListboxEngine, ListboxItem, ListboxMove};

use super::*;

pub(super) type CommandSelectHook = Arc<dyn Fn(&str) + Send + Sync>;
type CommandItemsProvider = Arc<dyn Fn() -> Vec<CommandPaletteItem> + Send + Sync>;

/// Rich command palette item with optional grouping, shortcut display, and disabled reason.
///
/// Backwards-compatible with [`ListboxItem<String>`] via `From<ListboxItem<String>>`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommandPaletteItem {
    pub key: String,
    pub label: String,
    pub keywords: Vec<String>,
    pub disabled: bool,
    pub group: Option<String>,
    pub shortcut: Option<String>,
    pub disabled_reason: Option<String>,
}

impl CommandPaletteItem {
    pub fn new(key: impl Into<String>, label: impl Into<String>) -> Self {
        Self {
            key: key.into(),
            label: label.into(),
            keywords: Vec::new(),
            disabled: false,
            group: None,
            shortcut: None,
            disabled_reason: None,
        }
    }

    pub fn keywords<I, S>(mut self, keywords: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        self.keywords = keywords.into_iter().map(Into::into).collect();
        self
    }

    pub fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }

    pub fn group(mut self, group: impl Into<String>) -> Self {
        self.group = Some(group.into());
        self
    }

    pub fn shortcut(mut self, shortcut: impl Into<String>) -> Self {
        self.shortcut = Some(shortcut.into());
        self
    }

    pub fn disabled_reason(mut self, reason: impl Into<String>) -> Self {
        self.disabled = true;
        self.disabled_reason = Some(reason.into());
        self
    }

    pub fn to_listbox_item(&self) -> ListboxItem<String> {
        ListboxItem {
            key: self.key.clone(),
            label: self.label.clone(),
            keywords: self.keywords.clone(),
            disabled: self.disabled,
        }
    }
}

impl<K: Into<String>> From<ListboxItem<K>> for CommandPaletteItem {
    fn from(item: ListboxItem<K>) -> Self {
        Self {
            key: item.key.into(),
            label: item.label,
            keywords: item.keywords,
            disabled: item.disabled,
            group: None,
            shortcut: None,
            disabled_reason: None,
        }
    }
}

/// Configuration for [`use_command_palette_parts`].
#[derive(Clone)]
pub struct CommandPalettePartsConfig {
    pub id: String,
    pub label: String,
    pub close_on_select: bool,
    pub close_on_escape: bool,
    pub close_on_outside_click: bool,
    section: Option<String>,
    reveal_by: Option<(String, Value)>,
    items: Vec<CommandPaletteItem>,
    items_fn: Option<CommandItemsProvider>,
    open_signal: Option<Signal<bool>>,
    get_open: BoolGetter,
    on_set_open: BoolSetter,
    on_select: CommandSelectHook,
}

impl CommandPalettePartsConfig {
    /// Creates a command palette config from a getter (`Signal<bool>` or `Fn() -> bool`)
    /// and setter (`Fn(bool)` or `Fn(bool) -> Result<(), String>`).
    ///
    /// Chain `.items(...)` or `.items_fn(...)` and `.on_select(...)` to populate commands.
    pub fn new<G, S, R>(
        id: impl Into<String>,
        label: impl Into<String>,
        get_open: G,
        on_set_open: S,
    ) -> Self
    where
        G: IntoBoolGetter,
        S: Fn(bool) -> R + Send + Sync + 'static,
        R: IntoSetResult,
    {
        let (open_signal, get_open) = get_open.into_bool_getter();
        Self {
            id: id.into(),
            label: label.into(),
            close_on_select: true,
            close_on_escape: true,
            close_on_outside_click: true,
            section: None,
            reveal_by: None,
            items: Vec::new(),
            items_fn: None,
            open_signal,
            get_open,
            on_set_open: Arc::new(move |next| on_set_open(next).into_set_result()),
            on_select: Arc::new(|_| {}),
        }
    }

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
        Self::new(id, label, open, move |next| {
            if open.try_set(next) {
                Ok(())
            } else {
                Err("command palette open signal disposed".to_string())
            }
        })
        .items(items)
        .on_select(on_select)
    }

    pub fn items<I>(mut self, items: Vec<I>) -> Self
    where
        I: Into<CommandPaletteItem>,
    {
        self.items = items.into_iter().map(Into::into).collect();
        self.items_fn = None;
        self
    }

    /// Configures a dynamic items provider re-evaluated on filter, navigation, selection,
    /// and agent snapshots. Accepts `ListboxItem<String>` or [`CommandPaletteItem`].
    pub fn items_fn<I, F>(mut self, f: F) -> Self
    where
        I: Into<CommandPaletteItem>,
        F: Fn() -> Vec<I> + Send + Sync + 'static,
    {
        self.items_fn = Some(Arc::new(move || f().into_iter().map(Into::into).collect()));
        self
    }

    pub fn on_select<F>(mut self, f: F) -> Self
    where
        F: Fn(&str) + Send + Sync + 'static,
    {
        self.on_select = Arc::new(f);
        self
    }

    pub fn close_on_select(mut self, close: bool) -> Self {
        self.close_on_select = close;
        self
    }

    pub fn close_on_escape(mut self, close: bool) -> Self {
        self.close_on_escape = close;
        self
    }

    pub fn close_on_outside_click(mut self, close: bool) -> Self {
        self.close_on_outside_click = close;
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

fn sync_palette_engine(
    items_fn: &Option<CommandItemsProvider>,
    rich_items: &Arc<Mutex<Vec<CommandPaletteItem>>>,
    engine: &Arc<Mutex<ListboxEngine<String>>>,
    track_dependencies: bool,
) {
    let Some(provider) = items_fn else {
        return;
    };
    let next_rich = if track_dependencies {
        provider()
    } else {
        untracked(|| provider())
    };
    let next_listbox: Vec<ListboxItem<String>> = next_rich
        .iter()
        .map(CommandPaletteItem::to_listbox_item)
        .collect();
    *rich_items.lock().unwrap_or_else(|e| e.into_inner()) = next_rich;
    let mut guard = engine.lock().unwrap_or_else(|e| e.into_inner());
    if guard.items() != next_listbox.as_slice() {
        guard.set_items(next_listbox);
    }
}

/// Composable CommandPalette parts controller powered by `nsh_ui_behaviors::ListboxEngine`.
#[derive(Clone)]
pub struct CommandPaletteParts {
    id: String,
    label: String,
    close_on_select: bool,
    close_on_escape: bool,
    close_on_outside_click: bool,
    open_signal: Signal<bool>,
    derived_signal: bool,
    get_open: BoolGetter,
    on_set_open: BoolSetter,
    on_select: CommandSelectHook,
    items_fn: Option<CommandItemsProvider>,
    rich_items: Arc<Mutex<Vec<CommandPaletteItem>>>,
    engine: Arc<Mutex<ListboxEngine<String>>>,
    revision: Signal<u64>,
    last_invoked: Arc<Mutex<Option<String>>>,
    input_ref: Arc<Mutex<Option<ElementRef>>>,
    handle: Option<AgentControlHandle>,
}

impl CommandPaletteParts {
    pub fn id(&self) -> &str {
        &self.id
    }

    pub fn handle(&self) -> Option<&AgentControlHandle> {
        self.handle.as_ref()
    }

    pub fn is_open(&self) -> bool {
        (self.get_open)()
    }

    pub fn open(&self) -> Result<(), String> {
        let prev = untracked(|| self.is_open());
        with_agent_source(AgentChangeSource::Pointer, || (self.on_set_open)(true))?;
        let after = untracked(|| self.is_open());
        if self.derived_signal {
            let _ = self.open_signal.try_set(after);
        }
        emit_user_diff(&self.handle, "open", Value::Bool(prev), Value::Bool(after));
        Ok(())
    }

    pub fn close(&self) -> Result<(), String> {
        let prev = untracked(|| self.is_open());
        with_agent_source(AgentChangeSource::Pointer, || (self.on_set_open)(false))?;
        let after = untracked(|| self.is_open());
        if self.derived_signal {
            let _ = self.open_signal.try_set(after);
        }
        self.engine
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .set_query("");
        self.bump();
        emit_user_diff(&self.handle, "open", Value::Bool(prev), Value::Bool(after));
        Ok(())
    }

    pub fn input_ref(&self) -> ElementRef {
        lazy_element_ref(&self.input_ref)
    }

    pub fn focus_input(&self) {
        self.input_ref().focus();
    }

    fn bump(&self) {
        let next = untracked(|| self.revision.try_get()).unwrap_or(0) + 1;
        let _ = self.revision.try_set(next);
    }

    fn sync_items(&self) {
        sync_palette_engine(&self.items_fn, &self.rich_items, &self.engine, false);
    }

    fn sync_items_tracked(&self) {
        sync_palette_engine(&self.items_fn, &self.rich_items, &self.engine, true);
    }

    pub fn query(&self) -> String {
        let _ = self.revision.try_get();
        self.engine
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .query()
            .to_string()
    }

    pub fn set_query(&self, query: &str) {
        self.sync_items();
        self.engine
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .set_query(query);
        self.bump();
    }

    pub fn highlighted(&self) -> Option<String> {
        let _ = self.revision.try_get();
        self.sync_items_tracked();
        self.engine
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .highlighted()
            .cloned()
    }

    pub fn filtered_keys(&self) -> Vec<String> {
        let _ = self.revision.try_get();
        self.sync_items_tracked();
        self.engine
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .filtered_items()
            .into_iter()
            .map(|item| item.key.clone())
            .collect()
    }

    /// Returns filtered [`CommandPaletteItem`] entries preserving metadata (`group`, `shortcut`, `disabled_reason`).
    pub fn filtered_items(&self) -> Vec<CommandPaletteItem> {
        let _ = self.revision.try_get();
        self.sync_items_tracked();
        let keys: Vec<String> = self
            .engine
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .filtered_items()
            .into_iter()
            .map(|item| item.key.clone())
            .collect();
        let rich = self.rich_items.lock().unwrap_or_else(|e| e.into_inner());
        keys.into_iter()
            .filter_map(|key| rich.iter().find(|item| item.key == key).cloned())
            .collect()
    }

    pub fn move_highlight(&self, cmd: ListboxMove) -> Option<String> {
        self.sync_items();
        let hi = self
            .engine
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .navigate(cmd)
            .cloned();
        self.bump();
        hi
    }

    pub fn select(&self, key: &str) -> Result<(), String> {
        self.sync_items();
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

    /// Handles keyboard input for the palette search field:
    /// `ArrowDown`/`ArrowUp`/`Home`/`End` move highlight, `Enter` invokes the highlighted item,
    /// and `Escape` closes the palette.
    pub fn handle_input_key(&self, key: &str) -> bool {
        match key {
            "ArrowDown" | "down" => {
                self.move_highlight(ListboxMove::Next);
                true
            }
            "ArrowUp" | "up" => {
                self.move_highlight(ListboxMove::Prev);
                true
            }
            "Home" | "home" => {
                self.move_highlight(ListboxMove::First);
                true
            }
            "End" | "end" => {
                self.move_highlight(ListboxMove::Last);
                true
            }
            "Enter" | "Return" | "enter" => {
                let _ = self.invoke_highlighted();
                true
            }
            "Escape" | "escape" if self.close_on_escape => {
                let _ = self.close();
                true
            }
            _ => false,
        }
    }

    /// Binds an [`nsh_core::element::Input`] to the palette search query and keyboard navigation
    /// (`ArrowDown`/`ArrowUp` highlight movement, `Enter` select, `Escape` close).
    pub fn bind_input(&self, input: nsh_core::element::Input) -> nsh_core::element::Input {
        let input_ref = self.input_ref();
        let on_change_this = self.clone();
        let on_key_this = self.clone();
        input
            .accessible(true)
            .role(AccessibilityRole::Search)
            .label(SharedString::from(self.label.clone()))
            .element_ref(&input_ref)
            .on_change(move |val: &str| {
                on_change_this.set_query(val);
            })
            .on_key_press(move |key: &str| {
                let _ = on_key_this.handle_input_key(key);
            })
    }

    /// Binds a backdrop/scrim view to close the palette when clicked (if `close_on_outside_click`).
    pub fn bind_backdrop<V: Interactive>(&self, view: V) -> V {
        let allow = self.close_on_outside_click;
        let this = self.clone();
        view.on_press(move || {
            if allow {
                let _ = this.close();
            }
        })
    }
}

/// Registers a [`CommandPaletteParts`] controller in the ambient `AgentRegistry`,
/// active [`crate::AgentLayerStack`], and `PartsStore`.
pub fn use_command_palette_parts(config: CommandPalettePartsConfig) -> CommandPaletteParts {
    let initial_rich = match &config.items_fn {
        Some(provider) => untracked(|| provider()),
        None => config.items,
    };
    let initial_listbox: Vec<ListboxItem<String>> = initial_rich
        .iter()
        .map(CommandPaletteItem::to_listbox_item)
        .collect();
    let rich_items = Arc::new(Mutex::new(initial_rich));
    let engine = Arc::new(Mutex::new(ListboxEngine::new(
        initial_listbox,
        ListboxConfig::default(),
    )));
    let revision = nsh_core::prelude::signal(0u64);
    let bump_rev = move || {
        let next = untracked(|| revision.try_get()).unwrap_or(0) + 1;
        let _ = revision.try_set(next);
    };
    let last_invoked: Arc<Mutex<Option<String>>> = Arc::new(Mutex::new(None));
    let close_on_select = config.close_on_select;
    let close_on_escape = config.close_on_escape;
    let close_on_outside_click = config.close_on_outside_click;
    let get_open = Arc::clone(&config.get_open);
    let on_set_open = Arc::clone(&config.on_set_open);
    let on_select = Arc::clone(&config.on_select);
    let (open_signal, derived_signal) = resolve_open_signal(config.open_signal, &get_open);

    let state_open = Arc::clone(&get_open);
    let state_engine = Arc::clone(&engine);
    let state_last = Arc::clone(&last_invoked);
    let state_items_fn = config.items_fn.clone();
    let state_rich = Arc::clone(&rich_items);

    let items_engine = Arc::clone(&engine);
    let items_fn_desc = config.items_fn.clone();
    let items_rich = Arc::clone(&rich_items);

    let open_set = Arc::clone(&on_set_open);
    let open_get = Arc::clone(&get_open);
    let close_set = Arc::clone(&on_set_open);
    let close_get = Arc::clone(&get_open);
    let close_engine = Arc::clone(&engine);
    let query_engine = Arc::clone(&engine);
    let query_items_fn = config.items_fn.clone();
    let query_rich = Arc::clone(&rich_items);
    let sel_engine = Arc::clone(&engine);
    let sel_items_fn = config.items_fn.clone();
    let sel_rich = Arc::clone(&rich_items);
    let sel_cb = Arc::clone(&on_select);
    let sel_close = Arc::clone(&on_set_open);
    let sel_get = Arc::clone(&get_open);
    let sel_last = Arc::clone(&last_invoked);

    let desc = ComponentDescriptor::new("command-palette")
        .id(config.id.clone())
        .label(config.label.clone())
        .closed(true)
        .reveals(true)
        .items_fn(move || {
            sync_palette_engine(&items_fn_desc, &items_rich, &items_engine, false);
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
            sync_palette_engine(&state_items_fn, &state_rich, &state_engine, false);
            let mut map = BTreeMap::new();
            let guard = state_engine.lock().unwrap_or_else(|e| e.into_inner());
            map.insert(
                "open".to_string(),
                Value::Bool(untracked(|| (state_open)())),
            );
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
        .action("open", move |_| {
            let res = outcome_from_result((open_set)(true));
            if derived_signal {
                let _ = open_signal.try_set(untracked(|| (open_get)()));
            }
            res
        })
        .action("close", move |_| {
            close_engine
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .set_query("");
            bump_rev();
            let res = outcome_from_result((close_set)(false));
            if derived_signal {
                let _ = open_signal.try_set(untracked(|| (close_get)()));
            }
            res
        })
        .action("setQuery", move |args| {
            let Some(q) = args.first().and_then(|v| v.as_str()) else {
                return ActionOutcome::Error("invalid-args: expected string query".to_string());
            };
            sync_palette_engine(&query_items_fn, &query_rich, &query_engine, false);
            query_engine
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .set_query(q);
            bump_rev();
            ActionOutcome::Ok
        })
        .action("select", move |args| {
            let Some(key) = args.first().and_then(|v| v.as_str()) else {
                return ActionOutcome::Error(
                    "invalid-args: expected string command key".to_string(),
                );
            };
            sync_palette_engine(&sel_items_fn, &sel_rich, &sel_engine, false);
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
                bump_rev();
                let _ = (sel_close)(false);
                if derived_signal {
                    let _ = open_signal.try_set(untracked(|| (sel_get)()));
                }
            }
            ActionOutcome::Ok
        });

    let scope = scope_for(config.section.as_deref(), config.reveal_by.as_ref());
    let handle = with_agent_scope(scope, || register_control(desc));

    if let Some(layers) = crate::behaviors::use_layer_stack() {
        let dismissible = close_on_escape || close_on_outside_click;
        let dismiss_set = Arc::clone(&on_set_open);
        let layer_get = Arc::clone(&get_open);
        let dismiss_get = Arc::clone(&get_open);
        let dismiss_engine = Arc::clone(&engine);
        layers.register_layer_with_getter(
            config.id.clone(),
            move || layer_get(),
            dismissible,
            move |reason: nsh_ui_behaviors::LayerDismissReason| {
                let allow = match reason {
                    nsh_ui_behaviors::LayerDismissReason::EscapeKey => close_on_escape,
                    nsh_ui_behaviors::LayerDismissReason::PressOutside => close_on_outside_click,
                };
                if allow {
                    dismiss_engine
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .set_query("");
                    bump_rev();
                    let _ = dismiss_set(false);
                    if derived_signal {
                        let _ = open_signal.try_set(untracked(|| (dismiss_get)()));
                    }
                }
            },
        );
    }

    let parts = CommandPaletteParts {
        id: config.id.clone(),
        label: config.label,
        close_on_select,
        close_on_escape,
        close_on_outside_click,
        open_signal,
        derived_signal,
        get_open,
        on_set_open,
        on_select,
        items_fn: config.items_fn,
        rich_items,
        engine,
        revision,
        last_invoked,
        input_ref: Arc::new(Mutex::new(None)),
        handle,
    };
    register_part_handle(&config.id, parts.clone());
    parts
}
