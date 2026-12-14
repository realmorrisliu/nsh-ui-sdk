use nsh_ui_behaviors::{SelectionMode, SelectionModel};

use super::*;

/// Column sort direction for [`TableParts`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SortDirection {
    Asc,
    Desc,
}

impl SortDirection {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Asc => "asc",
            Self::Desc => "desc",
        }
    }

    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "asc" => Some(Self::Asc),
            "desc" => Some(Self::Desc),
            _ => None,
        }
    }
}

/// Row metadata tracked by [`TableParts`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TableRowMeta {
    pub id: String,
    pub label: String,
    pub disabled: bool,
}

impl TableRowMeta {
    pub fn new(id: impl Into<String>, label: impl Into<String>) -> Self {
        Self {
            id: id.into(),
            label: label.into(),
            disabled: false,
        }
    }

    pub fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }
}

pub(super) type TableRowsProvider = Arc<dyn Fn() -> Vec<TableRowMeta> + Send + Sync>;
type TableSortCallback = Arc<dyn Fn(Option<&str>, Option<SortDirection>) + Send + Sync>;
type TableSelectCallback = Arc<dyn Fn(&[String]) + Send + Sync>;

#[derive(Debug, Clone)]
struct TableInternalState {
    sort_by: Option<String>,
    sort_direction: Option<SortDirection>,
    selection: SelectionModel<String>,
}

impl TableInternalState {
    fn new(mode: SelectionMode) -> Self {
        Self {
            sort_by: None,
            sort_direction: None,
            selection: SelectionModel::new(mode),
        }
    }
}

/// Configuration for [`use_table_parts`].
#[derive(Clone)]
pub struct TablePartsConfig {
    pub id: String,
    pub label: String,
    pub interactive_grid: bool,
    pub selection_mode: SelectionMode,
    section: Option<String>,
    reveal_by: Option<(String, Value)>,
    rows: TableRowsProvider,
    on_sort: Option<TableSortCallback>,
    on_select: Option<TableSelectCallback>,
    disabled_fn: Option<BoolPredicate>,
}

impl TablePartsConfig {
    pub fn new(id: impl Into<String>, label: impl Into<String>, rows: Vec<TableRowMeta>) -> Self {
        Self {
            id: id.into(),
            label: label.into(),
            interactive_grid: false,
            selection_mode: SelectionMode::Single,
            section: None,
            reveal_by: None,
            rows: Arc::new(move || rows.clone()),
            on_sort: None,
            on_select: None,
            disabled_fn: None,
        }
    }

    /// Replaces static rows with a dynamic reactive/computed rows provider.
    pub fn rows_fn<F>(mut self, f: F) -> Self
    where
        F: Fn() -> Vec<TableRowMeta> + Send + Sync + 'static,
    {
        self.rows = Arc::new(f);
        self
    }

    /// Registers a callback invoked whenever sort column or direction changes (UI or agent).
    pub fn on_sort<F>(mut self, f: F) -> Self
    where
        F: Fn(Option<&str>, Option<SortDirection>) + Send + Sync + 'static,
    {
        self.on_sort = Some(Arc::new(f));
        self
    }

    /// Registers a callback invoked whenever selected rows change (UI or agent).
    pub fn on_select<F>(mut self, f: F) -> Self
    where
        F: Fn(&[String]) + Send + Sync + 'static,
    {
        self.on_select = Some(Arc::new(f));
        self
    }

    pub fn interactive_grid(mut self, grid: bool) -> Self {
        self.interactive_grid = grid;
        self
    }

    pub fn selection_mode(mut self, mode: SelectionMode) -> Self {
        self.selection_mode = mode;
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

    pub fn disabled_fn<F>(mut self, f: F) -> Self
    where
        F: Fn() -> bool + Send + Sync + 'static,
    {
        self.disabled_fn = Some(Arc::new(f));
        self
    }
}

/// Composable headless parts controller for multi-column sortable, row-selectable
/// `Table` / `DataGrid` containers powered by `nsh_ui_behaviors::SelectionModel`.
#[derive(Clone)]
pub struct TableParts {
    id: String,
    label: String,
    interactive_grid: bool,
    selection_mode: SelectionMode,
    rows: TableRowsProvider,
    state: Arc<Mutex<TableInternalState>>,
    on_sort: Option<TableSortCallback>,
    on_select: Option<TableSelectCallback>,
    disabled_fn: Option<BoolPredicate>,
    handle: Option<AgentControlHandle>,
}

impl TableParts {
    pub fn id(&self) -> &str {
        &self.id
    }

    pub fn handle(&self) -> Option<&AgentControlHandle> {
        self.handle.as_ref()
    }

    pub fn sort_by(&self) -> Option<String> {
        self.state
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .sort_by
            .clone()
    }

    pub fn sort_direction(&self) -> Option<SortDirection> {
        self.state
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .sort_direction
    }

    pub fn selected_rows(&self) -> Vec<String> {
        self.state
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .selection
            .selected()
            .to_vec()
    }

    pub fn sort(
        &self,
        column: Option<String>,
        direction: Option<SortDirection>,
    ) -> Result<(), String> {
        if self.disabled_fn.as_ref().is_some_and(|f| f()) {
            return Err("disabled".to_string());
        }
        let next_dir = if column.is_none() {
            None
        } else {
            Some(direction.unwrap_or(SortDirection::Asc))
        };
        let next_col = if next_dir.is_none() { None } else { column };
        let prev = {
            let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
            let old = st.clone();
            st.sort_by = next_col.clone();
            st.sort_direction = next_dir;
            old
        };
        if let Some(ref cb) = self.on_sort {
            cb(next_col.as_deref(), next_dir);
        }
        emit_user_diff(
            &self.handle,
            "sortBy",
            serde_json::json!(prev.sort_by),
            serde_json::json!(next_col),
        );
        emit_user_diff(
            &self.handle,
            "sortDirection",
            serde_json::json!(prev.sort_direction.map(SortDirection::as_str)),
            serde_json::json!(next_dir.map(SortDirection::as_str)),
        );
        Ok(())
    }

    pub fn toggle_sort(&self, column: &str) -> Result<(), String> {
        let (cur_col, cur_dir) = {
            let st = self.state.lock().unwrap_or_else(|e| e.into_inner());
            (st.sort_by.clone(), st.sort_direction)
        };
        if cur_col.as_deref() != Some(column) {
            self.sort(Some(column.to_string()), Some(SortDirection::Asc))
        } else if cur_dir == Some(SortDirection::Asc) {
            self.sort(Some(column.to_string()), Some(SortDirection::Desc))
        } else {
            self.sort(None, None)
        }
    }

    fn apply_selection(&self, op: impl FnOnce(&mut SelectionModel<String>)) -> Result<(), String> {
        if self.disabled_fn.as_ref().is_some_and(|f| f()) {
            return Err("disabled".to_string());
        }
        let (prev, next) = {
            let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
            let prev = st.selection.selected().to_vec();
            op(&mut st.selection);
            let next = st.selection.selected().to_vec();
            (prev, next)
        };
        if prev != next
            && let Some(ref cb) = self.on_select
        {
            cb(&next);
        }
        emit_user_diff(
            &self.handle,
            "selectedRows",
            serde_json::json!(prev),
            serde_json::json!(next),
        );
        Ok(())
    }

    pub fn select_row(&self, key: &str) -> Result<(), String> {
        let rows = (self.rows)();
        let Some(row) = rows.iter().find(|r| r.id == key) else {
            return Err(format!("invalid-option:{key}"));
        };
        if row.disabled {
            return Err(format!("disabled-option:{key}"));
        }
        let target = key.to_string();
        self.apply_selection(|model| {
            let _ = model.replace(target);
        })
    }

    pub fn toggle_row(&self, key: &str) -> Result<(), String> {
        let rows = (self.rows)();
        let Some(row) = rows.iter().find(|r| r.id == key) else {
            return Err(format!("invalid-option:{key}"));
        };
        if row.disabled {
            return Err(format!("disabled-option:{key}"));
        }
        let target = key.to_string();
        self.apply_selection(|model| {
            let _ = model.toggle(target);
        })
    }

    pub fn clear_selection(&self) -> Result<(), String> {
        self.apply_selection(|model| {
            let _ = model.clear();
        })
    }

    pub fn bind_root<V>(&self, view: V) -> V
    where
        V: Accessible,
    {
        let label: SharedString = self.label.clone().into();
        let role = if self.interactive_grid {
            AccessibilityRole::Grid
        } else {
            AccessibilityRole::Table
        };
        view.role(role).label(label)
    }

    pub fn bind_row_group<V>(&self, view: V) -> V
    where
        V: Accessible,
    {
        view.role(AccessibilityRole::RowGroup)
    }

    pub fn bind_column_header<V>(
        &self,
        view: V,
        column: impl Into<String>,
        label: impl Into<String>,
    ) -> V
    where
        V: Accessible + Interactive,
    {
        let column = column.into();
        let label: SharedString = label.into().into();
        let this = self.clone();
        let disabled_fn = self.disabled_fn.clone();
        view.role(AccessibilityRole::ColumnHeader)
            .label(label)
            .focusable(move || !disabled_fn.as_ref().is_some_and(|f| f()))
            .on_press(move || {
                let _ = this.toggle_sort(&column);
            })
    }

    pub fn bind_row<V>(&self, view: V, row_id: impl Into<String>, label: impl Into<String>) -> V
    where
        V: Accessible + Interactive,
    {
        let row_id = row_id.into();
        let label: SharedString = label.into().into();
        let this = self.clone();
        let state_this = self.clone();
        let state_id = row_id.clone();
        let disabled_fn = self.disabled_fn.clone();
        view.role(AccessibilityRole::Row)
            .label(label)
            .focusable(move || !disabled_fn.as_ref().is_some_and(|f| f()))
            .accessibility_state(move || AccessibilityState {
                selected: state_this.selected_rows().iter().any(|k| k == &state_id),
                ..Default::default()
            })
            .on_press(move || {
                if this.selection_mode == SelectionMode::Multiple {
                    let _ = this.toggle_row(&row_id);
                } else {
                    let _ = this.select_row(&row_id);
                }
            })
    }

    pub fn bind_cell<V>(&self, view: V) -> V
    where
        V: Accessible,
    {
        view.role(AccessibilityRole::Cell)
    }
}

/// Registers a [`TableParts`] controller in the ambient `AgentRegistry` and `PartsStore`.
pub fn use_table_parts(config: TablePartsConfig) -> TableParts {
    let rows = Arc::clone(&config.rows);
    let selection_mode = config.selection_mode;
    let state = Arc::new(Mutex::new(TableInternalState::new(selection_mode)));
    let disabled_fn = config.disabled_fn.clone();
    let on_sort = config.on_sort.clone();
    let on_select = config.on_select.clone();

    let state_r = Arc::clone(&state);
    let rows_r = Arc::clone(&rows);
    let items_r = Arc::clone(&rows);

    let sort_state = Arc::clone(&state);
    let sort_dis = disabled_fn.clone();
    let sort_cb = on_sort.clone();

    let sel_state = Arc::clone(&state);
    let sel_rows = Arc::clone(&rows);
    let sel_dis = disabled_fn.clone();
    let sel_cb = on_select.clone();

    let tog_state = Arc::clone(&state);
    let tog_rows = Arc::clone(&rows);
    let tog_dis = disabled_fn.clone();
    let tog_cb = on_select.clone();

    let clr_state = Arc::clone(&state);
    let clr_dis = disabled_fn.clone();
    let clr_cb = on_select.clone();

    let desc = ComponentDescriptor::new("table")
        .id(config.id.clone())
        .label(config.label.clone())
        .items_fn(move || {
            (items_r)()
                .into_iter()
                .map(|r| {
                    let mut item = AgentItem::new(r.id, r.label);
                    if r.disabled {
                        item.disabled = Some(true);
                    }
                    item
                })
                .collect()
        })
        .state_fn(move || {
            let mut map = BTreeMap::new();
            let st = state_r.lock().unwrap_or_else(|e| e.into_inner());
            map.insert("sortBy".to_string(), serde_json::json!(st.sort_by));
            map.insert(
                "sortDirection".to_string(),
                serde_json::json!(st.sort_direction.map(SortDirection::as_str)),
            );
            map.insert(
                "selectedRows".to_string(),
                serde_json::json!(st.selection.selected()),
            );
            map.insert("rowCount".to_string(), serde_json::json!((rows_r)().len()));
            map
        })
        .action("sort", move |args| {
            if sort_dis.as_ref().is_some_and(|f| f()) {
                return ActionOutcome::Error("disabled".to_string());
            }
            let col = args.first().and_then(|v| v.as_str()).map(str::to_string);
            let dir = args
                .get(1)
                .and_then(|v| v.as_str())
                .and_then(SortDirection::parse);
            let (next_col, next_dir) = {
                let mut st = sort_state.lock().unwrap_or_else(|e| e.into_inner());
                if col.is_none() {
                    st.sort_by = None;
                    st.sort_direction = None;
                } else {
                    st.sort_by = col;
                    st.sort_direction = Some(dir.unwrap_or(SortDirection::Asc));
                }
                (st.sort_by.clone(), st.sort_direction)
            };
            if let Some(ref cb) = sort_cb {
                cb(next_col.as_deref(), next_dir);
            }
            ActionOutcome::Ok
        })
        .action("selectRow", move |args| {
            if sel_dis.as_ref().is_some_and(|f| f()) {
                return ActionOutcome::Error("disabled".to_string());
            }
            let Some(key) = args.first().and_then(|v| v.as_str()) else {
                return ActionOutcome::Error("invalid-args: expected row id".to_string());
            };
            let current_rows = (sel_rows)();
            let Some(row) = current_rows.iter().find(|r| r.id == key) else {
                return ActionOutcome::Error(format!("invalid-option:{key}"));
            };
            if row.disabled {
                return ActionOutcome::Error(format!("disabled-option:{key}"));
            }
            let selected = {
                let mut st = sel_state.lock().unwrap_or_else(|e| e.into_inner());
                let _ = st.selection.replace(key.to_string());
                st.selection.selected().to_vec()
            };
            if let Some(ref cb) = sel_cb {
                cb(&selected);
            }
            ActionOutcome::Ok
        })
        .action("toggleRow", move |args| {
            if tog_dis.as_ref().is_some_and(|f| f()) {
                return ActionOutcome::Error("disabled".to_string());
            }
            let Some(key) = args.first().and_then(|v| v.as_str()) else {
                return ActionOutcome::Error("invalid-args: expected row id".to_string());
            };
            let current_rows = (tog_rows)();
            let Some(row) = current_rows.iter().find(|r| r.id == key) else {
                return ActionOutcome::Error(format!("invalid-option:{key}"));
            };
            if row.disabled {
                return ActionOutcome::Error(format!("disabled-option:{key}"));
            }
            let selected = {
                let mut st = tog_state.lock().unwrap_or_else(|e| e.into_inner());
                let _ = st.selection.toggle(key.to_string());
                st.selection.selected().to_vec()
            };
            if let Some(ref cb) = tog_cb {
                cb(&selected);
            }
            ActionOutcome::Ok
        })
        .action("clearSelection", move |_| {
            if clr_dis.as_ref().is_some_and(|f| f()) {
                return ActionOutcome::Error("disabled".to_string());
            }
            let selected = {
                let mut st = clr_state.lock().unwrap_or_else(|e| e.into_inner());
                let _ = st.selection.clear();
                st.selection.selected().to_vec()
            };
            if let Some(ref cb) = clr_cb {
                cb(&selected);
            }
            ActionOutcome::Ok
        });

    let scope = scope_for(config.section.as_deref(), config.reveal_by.as_ref());
    let handle = with_agent_scope(scope, || register_control(desc));

    let parts = TableParts {
        id: config.id.clone(),
        label: config.label,
        interactive_grid: config.interactive_grid,
        selection_mode,
        rows,
        state,
        on_sort,
        on_select,
        disabled_fn,
        handle,
    };
    register_part_handle(&config.id, parts.clone());
    parts
}
