use super::*;

// ============================================================================
// AccordionParts (`use_accordion_parts`)
// ============================================================================

pub(super) type StringVecGetter = Arc<dyn Fn() -> Vec<String> + Send + Sync>;
pub(super) type StringVecSetter = Arc<dyn Fn(Vec<String>) -> Result<(), String> + Send + Sync>;

/// Configuration for [`use_accordion_parts`].
#[derive(Clone)]
pub struct AccordionPartsConfig {
    pub id: String,
    pub label: String,
    pub multiple: bool,
    pub collapsible: bool,
    section: Option<String>,
    reveal_by: Option<(String, Value)>,
    get_expanded: StringVecGetter,
    on_set_expanded: StringVecSetter,
    disabled_fn: Option<BoolPredicate>,
    off_page: Vec<OffPageDescriptor>,
}

impl AccordionPartsConfig {
    pub fn new<G, S>(
        id: impl Into<String>,
        label: impl Into<String>,
        get_expanded: G,
        on_set_expanded: S,
    ) -> Self
    where
        G: Fn() -> Vec<String> + Send + Sync + 'static,
        S: Fn(Vec<String>) -> Result<(), String> + Send + Sync + 'static,
    {
        Self {
            id: id.into(),
            label: label.into(),
            multiple: false,
            collapsible: true,
            section: None,
            reveal_by: None,
            get_expanded: Arc::new(get_expanded),
            on_set_expanded: Arc::new(on_set_expanded),
            disabled_fn: None,
            off_page: Vec::new(),
        }
    }

    pub fn from_signal(
        id: impl Into<String>,
        label: impl Into<String>,
        signal: Signal<Vec<String>>,
    ) -> Self {
        Self::new(
            id,
            label,
            move || untracked(|| signal.try_get()).unwrap_or_default(),
            move |next| {
                if signal.try_set(next) {
                    Ok(())
                } else {
                    Err("accordion signal disposed".to_string())
                }
            },
        )
    }

    pub fn multiple(mut self, multiple: bool) -> Self {
        self.multiple = multiple;
        self
    }

    pub fn collapsible(mut self, collapsible: bool) -> Self {
        self.collapsible = collapsible;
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

    pub fn off_page(mut self, descriptors: Vec<OffPageDescriptor>) -> Self {
        self.off_page = descriptors;
        self
    }
}

/// Composable headless parts controller for multi/single-open Accordion sections.
#[derive(Clone)]
pub struct AccordionParts {
    id: String,
    multiple: bool,
    collapsible: bool,
    get_expanded: StringVecGetter,
    on_set_expanded: StringVecSetter,
    disabled_fn: Option<BoolPredicate>,
    handle: Option<AgentControlHandle>,
    test_id_slot: TestIdBindingSlot,
}

fn normalize_expanded(keys: Vec<String>, multiple: bool) -> Vec<String> {
    if multiple {
        let mut out = Vec::new();
        for k in keys {
            if !out.contains(&k) {
                out.push(k);
            }
        }
        out
    } else {
        keys.into_iter().last().into_iter().collect()
    }
}

impl AccordionParts {
    pub fn id(&self) -> &str {
        &self.id
    }

    pub fn handle(&self) -> Option<&AgentControlHandle> {
        self.handle.as_ref()
    }

    pub fn expanded(&self) -> Vec<String> {
        (self.get_expanded)()
    }

    pub fn is_expanded(&self, key: &str) -> bool {
        (self.get_expanded)().iter().any(|k| k == key)
    }

    pub fn expand(&self, key: &str) -> Result<(), String> {
        if self.disabled_fn.as_ref().is_some_and(|f| f()) {
            return Err("disabled".to_string());
        }
        let prev = self.expanded();
        if prev.iter().any(|k| k == key) {
            return Ok(());
        }
        let next = if self.multiple {
            let mut v = prev.clone();
            v.push(key.to_string());
            v
        } else {
            vec![key.to_string()]
        };
        with_agent_source(AgentChangeSource::Pointer, || {
            (self.on_set_expanded)(next.clone())
        })?;
        emit_user_diff(
            &self.handle,
            "expanded",
            serde_json::json!(prev),
            serde_json::json!(next),
        );
        Ok(())
    }

    pub fn collapse(&self, key: &str) -> Result<(), String> {
        if self.disabled_fn.as_ref().is_some_and(|f| f()) {
            return Err("disabled".to_string());
        }
        let prev = self.expanded();
        if !prev.iter().any(|k| k == key) {
            return Ok(());
        }
        if !self.multiple && !self.collapsible && prev.len() <= 1 {
            return Ok(());
        }
        let next: Vec<String> = prev.iter().filter(|k| k.as_str() != key).cloned().collect();
        with_agent_source(AgentChangeSource::Pointer, || {
            (self.on_set_expanded)(next.clone())
        })?;
        emit_user_diff(
            &self.handle,
            "expanded",
            serde_json::json!(prev),
            serde_json::json!(next),
        );
        Ok(())
    }

    pub fn toggle(&self, key: &str) -> Result<(), String> {
        if self.is_expanded(key) {
            self.collapse(key)
        } else {
            self.expand(key)
        }
    }

    pub fn with_test_id(&self, test_id: impl Into<String>) -> Self {
        set_custom_test_id(&self.test_id_slot, &test_id.into());
        self.clone()
    }

    pub fn bind_root<V>(&self, view: V, label: impl Into<String>) -> V
    where
        V: Accessible,
    {
        let label: SharedString = label.into().into();
        view.role(AccessibilityRole::Group).label(label)
    }

    pub fn bind_panel<V>(&self, view: V, label: impl Into<String>) -> V
    where
        V: Accessible,
    {
        let label: SharedString = label.into().into();
        view.role(AccessibilityRole::Region).label(label)
    }

    pub fn bind_trigger<V>(&self, view: V, key: impl Into<String>, label: impl Into<String>) -> V
    where
        V: Accessible + Interactive,
    {
        let key = key.into();
        let label: SharedString = label.into().into();
        let this = self.clone();
        let state_this = self.clone();
        let state_key = key.clone();
        let disabled_fn = self.disabled_fn.clone();
        let focus_disabled = self.disabled_fn.clone();
        view.role(AccessibilityRole::Button)
            .label(label)
            .focusable(move || !focus_disabled.as_ref().is_some_and(|f| f()))
            .accessibility_state(move || AccessibilityState {
                expanded: Some(state_this.is_expanded(&state_key)),
                disabled: disabled_fn.as_ref().is_some_and(|f| f()),
                ..Default::default()
            })
            .on_press(move || {
                let _ = this.toggle(&key);
            })
    }
}

/// Registers an [`AccordionParts`] controller in the ambient `AgentRegistry` and `PartsStore`.
pub fn use_accordion_parts(config: AccordionPartsConfig) -> AccordionParts {
    let multiple = config.multiple;
    let collapsible = config.collapsible;
    let get = Arc::clone(&config.get_expanded);
    let set = Arc::clone(&config.on_set_expanded);
    let disabled_fn = config.disabled_fn.clone();
    let test_id_slot = new_test_id_slot();

    let state_get = Arc::clone(&get);
    let state_disabled = disabled_fn.clone();

    let exp_get = Arc::clone(&get);
    let exp_set = Arc::clone(&set);
    let exp_dis = disabled_fn.clone();

    let col_get = Arc::clone(&get);
    let col_set = Arc::clone(&set);
    let col_dis = disabled_fn.clone();

    let tog_get = Arc::clone(&get);
    let tog_set = Arc::clone(&set);
    let tog_dis = disabled_fn.clone();

    let set_all_set = Arc::clone(&set);
    let set_all_dis = disabled_fn.clone();

    let desc = ComponentDescriptor::new("accordion")
        .id(config.id.clone())
        .label(config.label.clone())
        .reveals(true)
        .test_id_fn(test_id_provider(&test_id_slot))
        .state_fn(move || {
            let mut map = BTreeMap::new();
            map.insert("expanded".to_string(), serde_json::json!((state_get)()));
            if let Some(df) = &state_disabled {
                map.insert("disabled".to_string(), Value::Bool(df()));
            }
            map
        })
        .action("expand", move |args| {
            if exp_dis.as_ref().is_some_and(|f| f()) {
                return ActionOutcome::Error("disabled".to_string());
            }
            let Some(key) = args.first().and_then(|v| v.as_str()) else {
                return ActionOutcome::Error("invalid-args: expected string key".to_string());
            };
            let mut cur = (exp_get)();
            if !cur.iter().any(|k| k == key) {
                cur = if multiple {
                    cur.push(key.to_string());
                    cur
                } else {
                    vec![key.to_string()]
                };
            }
            outcome_from_result((exp_set)(cur))
        })
        .action("collapse", move |args| {
            if col_dis.as_ref().is_some_and(|f| f()) {
                return ActionOutcome::Error("disabled".to_string());
            }
            let Some(key) = args.first().and_then(|v| v.as_str()) else {
                return ActionOutcome::Error("invalid-args: expected string key".to_string());
            };
            let cur = (col_get)();
            if !multiple && !collapsible && cur.len() <= 1 && cur.iter().any(|k| k == key) {
                return ActionOutcome::Ok;
            }
            let next: Vec<String> = cur.into_iter().filter(|k| k != key).collect();
            outcome_from_result((col_set)(next))
        })
        .action("toggle", move |args| {
            if tog_dis.as_ref().is_some_and(|f| f()) {
                return ActionOutcome::Error("disabled".to_string());
            }
            let Some(key) = args.first().and_then(|v| v.as_str()) else {
                return ActionOutcome::Error("invalid-args: expected string key".to_string());
            };
            let mut cur = (tog_get)();
            if cur.iter().any(|k| k == key) {
                if !multiple && !collapsible && cur.len() <= 1 {
                    return ActionOutcome::Ok;
                }
                cur.retain(|k| k != key);
            } else if multiple {
                cur.push(key.to_string());
            } else {
                cur = vec![key.to_string()];
            }
            outcome_from_result((tog_set)(cur))
        })
        .action("setExpanded", move |args| {
            if set_all_dis.as_ref().is_some_and(|f| f()) {
                return ActionOutcome::Error("disabled".to_string());
            }
            let Some(arr) = args.first().and_then(|v| v.as_array()) else {
                return ActionOutcome::Error("invalid-args: expected string array".to_string());
            };
            let keys: Vec<String> = arr
                .iter()
                .filter_map(|v| v.as_str().map(str::to_string))
                .collect();
            outcome_from_result((set_all_set)(normalize_expanded(keys, multiple)))
        });

    let scope = scope_for(config.section.as_deref(), config.reveal_by.as_ref());
    let handle = with_agent_scope(scope, || register_control(desc));
    for mut stub in config.off_page {
        if stub.scope.reveal.is_none() {
            stub = stub.reveal_by(config.id.clone(), true);
        }
        let _ = crate::agent::declare_agent_off_page(stub);
    }

    let parts = AccordionParts {
        id: config.id.clone(),
        multiple,
        collapsible,
        get_expanded: get,
        on_set_expanded: set,
        disabled_fn,
        handle,
        test_id_slot,
    };
    register_part_handle(&config.id, parts.clone());
    parts
}

// ============================================================================
// TreeParts (`use_tree_parts`)
// ============================================================================

/// Static or dynamic node metadata for [`TreeParts`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TreeNode {
    pub id: String,
    pub label: String,
    pub parent: Option<String>,
    pub has_children: bool,
    pub disabled: bool,
}

impl TreeNode {
    pub fn new(id: impl Into<String>, label: impl Into<String>) -> Self {
        Self {
            id: id.into(),
            label: label.into(),
            parent: None,
            has_children: false,
            disabled: false,
        }
    }

    pub fn parent(mut self, parent: impl Into<String>) -> Self {
        self.parent = Some(parent.into());
        self
    }

    pub fn has_children(mut self, has_children: bool) -> Self {
        self.has_children = has_children;
        self
    }

    pub fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }
}

pub(super) type TreeNodesProvider = Arc<dyn Fn() -> Vec<TreeNode> + Send + Sync>;

/// Configuration for [`use_tree_parts`].
#[derive(Clone)]
pub struct TreePartsConfig {
    pub id: String,
    pub label: String,
    section: Option<String>,
    reveal_by: Option<(String, Value)>,
    nodes: TreeNodesProvider,
    get_expanded: StringVecGetter,
    on_set_expanded: StringVecSetter,
    get_selected: StringOptGetter,
    on_select: Arc<dyn Fn(Option<String>) -> Result<(), String> + Send + Sync>,
    disabled_fn: Option<BoolPredicate>,
    off_page: Vec<OffPageDescriptor>,
}

impl TreePartsConfig {
    pub fn from_signals(
        id: impl Into<String>,
        label: impl Into<String>,
        nodes: Vec<TreeNode>,
        expanded: Signal<Vec<String>>,
        selected: Signal<Option<String>>,
    ) -> Self {
        Self {
            id: id.into(),
            label: label.into(),
            section: None,
            reveal_by: None,
            nodes: Arc::new(move || nodes.clone()),
            get_expanded: Arc::new(move || untracked(|| expanded.try_get()).unwrap_or_default()),
            on_set_expanded: Arc::new(move |next| {
                if expanded.try_set(next) {
                    Ok(())
                } else {
                    Err("tree expanded signal disposed".to_string())
                }
            }),
            get_selected: Arc::new(move || untracked(|| selected.try_get()).flatten()),
            on_select: Arc::new(move |next| {
                if selected.try_set(next) {
                    Ok(())
                } else {
                    Err("tree selected signal disposed".to_string())
                }
            }),
            disabled_fn: None,
            off_page: Vec::new(),
        }
    }

    /// Replaces static nodes with a dynamic reactive/computed nodes provider.
    pub fn nodes_fn<F>(mut self, f: F) -> Self
    where
        F: Fn() -> Vec<TreeNode> + Send + Sync + 'static,
    {
        self.nodes = Arc::new(f);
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

    pub fn off_page(mut self, descriptors: Vec<OffPageDescriptor>) -> Self {
        self.off_page = descriptors;
        self
    }
}

/// Composable headless parts controller for hierarchical `Tree` views.
#[derive(Clone)]
pub struct TreeParts {
    id: String,
    nodes: TreeNodesProvider,
    get_expanded: StringVecGetter,
    on_set_expanded: StringVecSetter,
    get_selected: StringOptGetter,
    on_select: Arc<dyn Fn(Option<String>) -> Result<(), String> + Send + Sync>,
    focused: Arc<Mutex<Option<String>>>,
    disabled_fn: Option<BoolPredicate>,
    handle: Option<AgentControlHandle>,
}

impl TreeParts {
    pub fn id(&self) -> &str {
        &self.id
    }

    pub fn handle(&self) -> Option<&AgentControlHandle> {
        self.handle.as_ref()
    }

    pub fn expanded(&self) -> Vec<String> {
        (self.get_expanded)()
    }

    pub fn selected(&self) -> Option<String> {
        (self.get_selected)()
    }

    pub fn focused(&self) -> Option<String> {
        self.focused
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    pub fn set_focused(&self, id: Option<String>) {
        *self.focused.lock().unwrap_or_else(|e| e.into_inner()) = id;
    }

    pub fn is_node_visible(&self, id: &str) -> bool {
        let nodes = (self.nodes)();
        let expanded = self.expanded();
        let mut cur = nodes.iter().find(|n| n.id == id);
        let mut depth = 0usize;
        while let Some(node) = cur {
            let Some(parent_id) = &node.parent else {
                return true;
            };
            if !expanded.iter().any(|k| k == parent_id) {
                return false;
            }
            depth += 1;
            if depth > nodes.len() {
                break;
            }
            cur = nodes.iter().find(|n| &n.id == parent_id);
        }
        true
    }

    pub fn expand(&self, id: &str) -> Result<(), String> {
        let prev = self.expanded();
        if prev.iter().any(|k| k == id) {
            return Ok(());
        }
        let mut next = prev.clone();
        next.push(id.to_string());
        with_agent_source(AgentChangeSource::Pointer, || {
            (self.on_set_expanded)(next.clone())
        })?;
        emit_user_diff(
            &self.handle,
            "expanded",
            serde_json::json!(prev),
            serde_json::json!(next),
        );
        Ok(())
    }

    pub fn collapse(&self, id: &str) -> Result<(), String> {
        let prev = self.expanded();
        if !prev.iter().any(|k| k == id) {
            return Ok(());
        }
        let next: Vec<String> = prev.iter().filter(|k| k.as_str() != id).cloned().collect();
        with_agent_source(AgentChangeSource::Pointer, || {
            (self.on_set_expanded)(next.clone())
        })?;
        emit_user_diff(
            &self.handle,
            "expanded",
            serde_json::json!(prev),
            serde_json::json!(next),
        );
        Ok(())
    }

    pub fn select(&self, id: Option<String>) -> Result<(), String> {
        let prev = self.selected();
        with_agent_source(AgentChangeSource::Pointer, || (self.on_select)(id.clone()))?;
        if let Some(ref k) = id {
            self.set_focused(Some(k.clone()));
        }
        emit_user_diff(
            &self.handle,
            "selected",
            serde_json::json!(prev),
            serde_json::json!(id),
        );
        Ok(())
    }

    /// Keyboard `ArrowRight`: expand collapsed parent, or move focus to first visible child.
    pub fn handle_arrow_right(&self, id: &str) -> Option<String> {
        let nodes = (self.nodes)();
        let has_kids = nodes
            .iter()
            .any(|n| (n.id == id && n.has_children) || n.parent.as_deref() == Some(id));
        if !has_kids {
            return self.focused();
        }
        if !self.expanded().iter().any(|k| k == id) {
            let _ = self.expand(id);
            return Some(id.to_string());
        }
        if let Some(child) = nodes
            .iter()
            .find(|n| n.parent.as_deref() == Some(id) && !n.disabled)
        {
            self.set_focused(Some(child.id.clone()));
            return Some(child.id.clone());
        }
        self.focused()
    }

    /// Keyboard `ArrowLeft`: collapse expanded parent, or jump focus to parent node.
    pub fn handle_arrow_left(&self, id: &str) -> Option<String> {
        if self.expanded().iter().any(|k| k == id) {
            let _ = self.collapse(id);
            return Some(id.to_string());
        }
        let nodes = (self.nodes)();
        if let Some(parent_id) = nodes
            .iter()
            .find(|n| n.id == id)
            .and_then(|n| n.parent.clone())
        {
            self.set_focused(Some(parent_id.clone()));
            return Some(parent_id);
        }
        self.focused()
    }

    pub fn bind_root<V>(&self, view: V, label: impl Into<String>) -> V
    where
        V: Accessible,
    {
        let label: SharedString = label.into().into();
        view.role(AccessibilityRole::Tree).label(label)
    }

    pub fn bind_item<V>(&self, view: V, id: impl Into<String>, label: impl Into<String>) -> V
    where
        V: Accessible + Interactive,
    {
        let id = id.into();
        let label: SharedString = label.into().into();
        let this = self.clone();
        let state_this = self.clone();
        let state_id = id.clone();
        let disabled_fn = self.disabled_fn.clone();
        view.role(AccessibilityRole::TreeItem)
            .label(label)
            .focusable(move || !disabled_fn.as_ref().is_some_and(|f| f()))
            .accessibility_state(move || AccessibilityState {
                selected: state_this.selected().as_deref() == Some(state_id.as_str()),
                expanded: Some(state_this.expanded().iter().any(|k| k == &state_id)),
                ..Default::default()
            })
            .on_press(move || {
                let _ = this.select(Some(id.clone()));
            })
    }
}

/// Registers a [`TreeParts`] controller in the ambient `AgentRegistry` and `PartsStore`.
pub fn use_tree_parts(config: TreePartsConfig) -> TreeParts {
    let nodes = Arc::clone(&config.nodes);
    let get_expanded = Arc::clone(&config.get_expanded);
    let on_set_expanded = Arc::clone(&config.on_set_expanded);
    let get_selected = Arc::clone(&config.get_selected);
    let on_select = Arc::clone(&config.on_select);
    let disabled_fn = config.disabled_fn.clone();

    let state_exp = Arc::clone(&get_expanded);
    let state_sel = Arc::clone(&get_selected);
    let items_nodes = Arc::clone(&nodes);

    let exp_get = Arc::clone(&get_expanded);
    let exp_set = Arc::clone(&on_set_expanded);
    let col_get = Arc::clone(&get_expanded);
    let col_set = Arc::clone(&on_set_expanded);
    let tog_get = Arc::clone(&get_expanded);
    let tog_set = Arc::clone(&on_set_expanded);
    let sel_set = Arc::clone(&on_select);

    let desc = ComponentDescriptor::new("tree")
        .id(config.id.clone())
        .label(config.label.clone())
        .reveals(true)
        .items_fn(move || {
            (items_nodes)()
                .into_iter()
                .map(|n| {
                    let mut item = AgentItem::new(n.id, n.label);
                    if n.disabled {
                        item.disabled = Some(true);
                    }
                    item
                })
                .collect()
        })
        .state_fn(move || {
            let mut map = BTreeMap::new();
            map.insert("expanded".to_string(), serde_json::json!((state_exp)()));
            map.insert("selected".to_string(), serde_json::json!((state_sel)()));
            map
        })
        .action("expand", move |args| {
            let Some(key) = args.first().and_then(|v| v.as_str()) else {
                return ActionOutcome::Error("invalid-args: expected string node id".to_string());
            };
            let mut cur = (exp_get)();
            if !cur.iter().any(|k| k == key) {
                cur.push(key.to_string());
            }
            outcome_from_result((exp_set)(cur))
        })
        .action("collapse", move |args| {
            let Some(key) = args.first().and_then(|v| v.as_str()) else {
                return ActionOutcome::Error("invalid-args: expected string node id".to_string());
            };
            let next: Vec<String> = (col_get)().into_iter().filter(|k| k != key).collect();
            outcome_from_result((col_set)(next))
        })
        .action("toggle", move |args| {
            let Some(key) = args.first().and_then(|v| v.as_str()) else {
                return ActionOutcome::Error("invalid-args: expected string node id".to_string());
            };
            let mut cur = (tog_get)();
            if cur.iter().any(|k| k == key) {
                cur.retain(|k| k != key);
            } else {
                cur.push(key.to_string());
            }
            outcome_from_result((tog_set)(cur))
        })
        .action("select", move |args| {
            let next = args.first().and_then(|v| v.as_str()).map(str::to_string);
            outcome_from_result((sel_set)(next))
        });

    let scope = scope_for(config.section.as_deref(), config.reveal_by.as_ref());
    let handle = with_agent_scope(scope, || register_control(desc));
    for mut stub in config.off_page {
        if stub.scope.reveal.is_none() {
            stub = stub.reveal_by(config.id.clone(), true);
        }
        let _ = crate::agent::declare_agent_off_page(stub);
    }

    let parts = TreeParts {
        id: config.id.clone(),
        nodes,
        get_expanded,
        on_set_expanded,
        get_selected,
        on_select,
        focused: Arc::new(Mutex::new(None)),
        disabled_fn,
        handle,
    };
    register_part_handle(&config.id, parts.clone());
    parts
}
