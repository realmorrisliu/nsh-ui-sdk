use nsh_ui_behaviors::{Reorder, ReorderAxis, ReorderCommit, ReorderDraft, ReorderReason};

use super::*;

type OrderGetter = Arc<dyn Fn() -> Vec<String> + Send + Sync>;
type OrderSetter = Arc<dyn Fn(Vec<String>) -> Result<(), String> + Send + Sync>;
type LabelsProvider = Arc<dyn Fn() -> BTreeMap<String, String> + Send + Sync>;

/// Configuration for [`use_sortable_list_parts`].
#[derive(Clone)]
pub struct SortableListPartsConfig {
    pub id: String,
    pub label: String,
    pub axis: ReorderAxis,
    pub item_extent: f64,
    pub threshold: Option<f64>,
    section: Option<String>,
    reveal_by: Option<(String, Value)>,
    get_order: OrderGetter,
    on_reorder: OrderSetter,
    labels_fn: Option<LabelsProvider>,
    disabled_fn: Option<BoolPredicate>,
}

impl SortableListPartsConfig {
    /// Creates a sortable list config backed by getter/setter closures.
    pub fn new<G, S, R>(
        id: impl Into<String>,
        label: impl Into<String>,
        get_order: G,
        on_reorder: S,
    ) -> Self
    where
        G: Fn() -> Vec<String> + Send + Sync + 'static,
        S: Fn(Vec<String>) -> R + Send + Sync + 'static,
        R: IntoSetResult,
    {
        Self {
            id: id.into(),
            label: label.into(),
            axis: ReorderAxis::Vertical,
            item_extent: nsh_ui_behaviors::reorder::DEFAULT_ITEM_EXTENT,
            threshold: None,
            section: None,
            reveal_by: None,
            get_order: Arc::new(get_order),
            on_reorder: Arc::new(move |next| on_reorder(next).into_set_result()),
            labels_fn: None,
            disabled_fn: None,
        }
    }

    pub fn from_signal(
        id: impl Into<String>,
        label: impl Into<String>,
        order: Signal<Vec<String>>,
    ) -> Self {
        Self::new(
            id,
            label,
            move || order.try_get().unwrap_or_default(),
            move |next| {
                if order.try_set(next) {
                    Ok(())
                } else {
                    Err("sortable list signal disposed".to_string())
                }
            },
        )
    }

    pub fn axis(mut self, axis: ReorderAxis) -> Self {
        self.axis = axis;
        self
    }

    pub fn item_extent(mut self, extent: f64) -> Self {
        self.item_extent = extent;
        self
    }

    pub fn threshold(mut self, threshold: f64) -> Self {
        self.threshold = Some(threshold);
        self
    }

    pub fn labels_fn<F>(mut self, f: F) -> Self
    where
        F: Fn() -> BTreeMap<String, String> + Send + Sync + 'static,
    {
        self.labels_fn = Some(Arc::new(f));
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

/// Composable headless sortable list controller wrapping [`nsh_ui_behaviors::Reorder`],
/// `RovingFocus`, keyboard reorder shortcuts, and semantic `AgentRegistry` actions.
#[derive(Clone)]
pub struct SortableListParts {
    id: String,
    label: String,
    axis: ReorderAxis,
    handle: Option<AgentControlHandle>,
    roving: RovingFocus,
    get_order: OrderGetter,
    on_reorder: OrderSetter,
    disabled_fn: Option<BoolPredicate>,
    reorder: Arc<Mutex<Reorder<String>>>,
    revision: Signal<u64>,
    test_id_bindings: TestIdBindingSlot,
}

impl SortableListParts {
    fn bump(&self) {
        let next = untracked(|| self.revision.try_get()).unwrap_or(0) + 1;
        let _ = self.revision.try_set(next);
    }

    pub fn id(&self) -> &str {
        &self.id
    }

    pub fn with_test_id(self, test_id: impl Into<String>) -> Self {
        set_custom_test_id(&self.test_id_bindings, &test_id.into());
        self
    }

    fn effective_test_id(&self) -> String {
        effective_test_id_for(&self.test_id_bindings, &self.id)
    }

    pub fn handle(&self) -> Option<&AgentControlHandle> {
        self.handle.as_ref()
    }

    pub fn roving(&self) -> &RovingFocus {
        &self.roving
    }

    /// Returns the committed item order (untracked snapshot).
    pub fn order(&self) -> Vec<String> {
        untracked(|| (self.get_order)())
    }

    /// Returns the live display order (reactive read: subscribes to drag drafts,
    /// cancellations, commits, and the underlying order getter).
    pub fn display_order(&self) -> Vec<String> {
        let _ = self.revision.try_get();
        let live = (self.get_order)();
        if let Some(draft) = self.draft()
            && is_order_permutation(&live, &draft.order)
        {
            return draft.order;
        }
        live
    }

    /// Returns the active reorder draft, if a drag/grab is in progress (reactive read).
    pub fn draft(&self) -> Option<ReorderDraft<String>> {
        let _ = self.revision.try_get();
        self.reorder
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .draft()
            .cloned()
    }

    pub fn is_dragging(&self) -> bool {
        self.draft().is_some()
    }

    /// Begins a pointer/keyboard reorder draft for `key`.
    pub fn start_drag(&self, key: &str) -> Option<ReorderDraft<String>> {
        if self.disabled_fn.as_ref().is_some_and(|f| f()) {
            return None;
        }
        let keys = self.order();
        let key_owned = key.to_string();
        let draft = self
            .reorder
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .pan_start(&keys, &key_owned)
            .cloned();
        if draft.is_some() {
            self.bump();
        }
        draft
    }

    /// Updates the active drag draft from cumulative pan translation `(dx, dy)`.
    pub fn update_drag(&self, dx: f64, dy: f64) -> Option<ReorderDraft<String>> {
        let draft = self
            .reorder
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .pan_move(dx, dy)
            .cloned();
        if draft.is_some() {
            self.bump();
        }
        draft
    }

    /// Moves the active draft item to `index`.
    pub fn move_draft_to(&self, index: usize) -> Option<ReorderDraft<String>> {
        let draft = self
            .reorder
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .move_to(index)
            .cloned();
        if draft.is_some() {
            self.bump();
        }
        draft
    }

    /// Moves the active draft item by signed `delta`.
    pub fn move_draft_by(&self, delta: isize) -> Option<ReorderDraft<String>> {
        let draft = self
            .reorder
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .move_by(delta)
            .cloned();
        if draft.is_some() {
            self.bump();
        }
        draft
    }

    /// Cancels the active drag draft without committing.
    pub fn cancel_drag(&self) {
        self.reorder
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .cancel();
        self.bump();
    }

    fn apply_commit(
        &self,
        commit: Option<ReorderCommit<String>>,
    ) -> Result<Option<ReorderCommit<String>>, String> {
        let Some(commit) = commit else {
            self.bump();
            return Ok(None);
        };
        let prev = self.order();
        if !is_order_permutation(&prev, &commit.order) {
            self.bump();
            return Ok(None);
        }
        let res = with_agent_source(AgentChangeSource::Pointer, || {
            (self.on_reorder)(commit.order.clone())
        });
        self.bump();
        res?;
        let next = self.order();
        emit_user_diff(
            &self.handle,
            "order",
            serde_json::json!(prev),
            serde_json::json!(next),
        );
        Ok(Some(commit))
    }

    /// Commits the active drag draft, invoking `on_reorder` if the item moved.
    pub fn commit_drag(
        &self,
        reason: ReorderReason,
    ) -> Result<Option<ReorderCommit<String>>, String> {
        let commit = self
            .reorder
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .commit(reason);
        self.apply_commit(commit)
    }

    /// One-shot move of `key` to `to_index`.
    pub fn move_item(
        &self,
        key: &str,
        to_index: usize,
    ) -> Result<Option<ReorderCommit<String>>, String> {
        if self.disabled_fn.as_ref().is_some_and(|f| f()) {
            return Err("disabled".to_string());
        }
        let keys = self.order();
        let key_owned = key.to_string();
        let commit = self
            .reorder
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .move_key_to(&keys, &key_owned, to_index, ReorderReason::Imperative);
        self.apply_commit(commit)
    }

    /// One-shot relative move of `key` by `delta` (`-1` up/left, `+1` down/right).
    pub fn step_item(
        &self,
        key: &str,
        delta: isize,
    ) -> Result<Option<ReorderCommit<String>>, String> {
        if self.disabled_fn.as_ref().is_some_and(|f| f()) {
            return Err("disabled".to_string());
        }
        let keys = self.order();
        let key_owned = key.to_string();
        let commit = self.reorder.lock().unwrap_or_else(|e| e.into_inner()).step(
            &keys,
            &key_owned,
            delta,
            ReorderReason::Keyboard,
        );
        self.apply_commit(commit)
    }

    /// Handles keyboard reorder shortcuts on an item (`alt+up`/`alt+down` for vertical,
    /// `alt+left`/`alt+right` for horizontal, `escape` to cancel an active draft).
    pub fn handle_item_key(&self, key: &str, keystroke: &str) -> Result<bool, String> {
        match (self.axis, keystroke) {
            (_, "escape" | "Escape") if self.is_dragging() => {
                self.cancel_drag();
                Ok(true)
            }
            (ReorderAxis::Vertical, "alt+up" | "Alt+ArrowUp")
            | (ReorderAxis::Horizontal, "alt+left" | "Alt+ArrowLeft") => {
                self.step_item(key, -1)?;
                Ok(true)
            }
            (ReorderAxis::Vertical, "alt+down" | "Alt+ArrowDown")
            | (ReorderAxis::Horizontal, "alt+right" | "Alt+ArrowRight") => {
                self.step_item(key, 1)?;
                Ok(true)
            }
            _ => Ok(false),
        }
    }

    /// Binds the list container (`AccessibilityRole::List` + axis orientation).
    pub fn bind_list<V: Accessible>(&self, view: V) -> V {
        let axis = match self.axis {
            ReorderAxis::Vertical => Axis::Vertical,
            ReorderAxis::Horizontal => Axis::Horizontal,
        };
        view.accessible(true)
            .role(AccessibilityRole::List)
            .label(SharedString::from(self.label.clone()))
            .accessibility_orientation(Some(axis))
    }

    /// Binds a sortable item with `Option` role, label, `RovingFocus`, and disabled state.
    pub fn bind_item<V: Accessible + Interactive>(
        &self,
        view: V,
        key: impl Into<String>,
        label: impl Into<SharedString>,
    ) -> V {
        let key = key.into();
        let label = label.into();
        let node = element_ref();
        let disabled_roving = self.disabled_fn.clone();
        let disabled_state = self.disabled_fn.clone();

        let member = self.roving.register(
            key,
            node,
            RovingItemOptions::new()
                .disabled(move || disabled_roving.as_ref().is_some_and(|f| f())),
        );

        let bound = view
            .accessible(true)
            .role(AccessibilityRole::Option)
            .label(label)
            .accessibility_state(move || AccessibilityState {
                disabled: disabled_state.as_ref().is_some_and(|f| f()),
                ..Default::default()
            });

        member.bind(bound)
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

/// Mounts a [`SortableListParts`] controller on the ambient `AgentRegistry` and `PartsStore`.
pub fn use_sortable_list_parts(config: SortableListPartsConfig) -> SortableListParts {
    let mut machine = Reorder::<String>::new()
        .with_axis(config.axis)
        .with_item_extent(config.item_extent);
    if let Some(th) = config.threshold {
        machine = machine.with_threshold(th);
    }
    let reorder = Arc::new(Mutex::new(machine));
    let revision = nsh_core::prelude::signal(0u64);
    let bump_rev = move || {
        let next = untracked(|| revision.try_get()).unwrap_or(0) + 1;
        let _ = revision.try_set(next);
    };

    let get_order = Arc::clone(&config.get_order);
    let on_reorder = Arc::clone(&config.on_reorder);
    let disabled_fn = config.disabled_fn.clone();
    let labels_fn = config.labels_fn.clone();
    let test_id_bindings = new_test_id_slot();

    let state_order = Arc::clone(&get_order);
    let state_reorder = Arc::clone(&reorder);
    let state_dis = disabled_fn.clone();
    let items_order = Arc::clone(&get_order);
    let items_labels = labels_fn.clone();

    let move_get = Arc::clone(&get_order);
    let move_set = Arc::clone(&on_reorder);
    let move_machine = Arc::clone(&reorder);
    let move_dis = disabled_fn.clone();

    let up_get = Arc::clone(&get_order);
    let up_set = Arc::clone(&on_reorder);
    let up_machine = Arc::clone(&reorder);
    let up_dis = disabled_fn.clone();

    let down_get = Arc::clone(&get_order);
    let down_set = Arc::clone(&on_reorder);
    let down_machine = Arc::clone(&reorder);
    let down_dis = disabled_fn.clone();

    let set_order_get = Arc::clone(&get_order);
    let set_order_cb = Arc::clone(&on_reorder);
    let set_order_dis = disabled_fn.clone();

    let desc = ComponentDescriptor::new("sortable-list")
        .id(config.id.clone())
        .label(config.label.clone())
        .auto_observe(true)
        .controlled_keys(["order"])
        .test_id_fn(test_id_provider(&test_id_bindings))
        .items_fn(move || {
            let labels = items_labels.as_ref().map(|f| f()).unwrap_or_default();
            untracked(|| (items_order)())
                .into_iter()
                .map(|k| {
                    let lbl = labels.get(&k).cloned().unwrap_or_else(|| k.clone());
                    AgentItem::new(k, lbl)
                })
                .collect()
        })
        .state_fn(move || {
            let mut map = BTreeMap::new();
            let order = untracked(|| (state_order)());
            let draft = state_reorder
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .draft()
                .cloned();
            map.insert("order".to_string(), serde_json::json!(order));
            map.insert("dragging".to_string(), Value::Bool(draft.is_some()));
            map.insert(
                "activeKey".to_string(),
                serde_json::json!(draft.map(|d| d.active_key)),
            );
            if let Some(ref df) = state_dis {
                map.insert("disabled".to_string(), Value::Bool(df()));
            }
            map
        })
        .action("moveItem", move |args| {
            if move_dis.as_ref().is_some_and(|f| f()) {
                return ActionOutcome::Error("disabled".to_string());
            }
            let Some(key) = args.first().and_then(Value::as_str) else {
                return ActionOutcome::Error("expected [key, toIndex]".to_string());
            };
            let Some(to_idx) = args.get(1).and_then(Value::as_u64) else {
                return ActionOutcome::Error("expected numeric toIndex".to_string());
            };
            let keys = untracked(|| (move_get)());
            let key_owned = key.to_string();
            let commit = move_machine
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .move_key_to(&keys, &key_owned, to_idx as usize, ReorderReason::Agent);
            match commit {
                Some(c) => {
                    let res = outcome_from_result((move_set)(c.order));
                    bump_rev();
                    res
                }
                None if keys.iter().any(|k| k == key) => ActionOutcome::Ok,
                None => ActionOutcome::Error(format!("invalid-option:{key}")),
            }
        })
        .action("moveUp", move |args| {
            if up_dis.as_ref().is_some_and(|f| f()) {
                return ActionOutcome::Error("disabled".to_string());
            }
            let Some(key) = args.first().and_then(Value::as_str) else {
                return ActionOutcome::Error("expected string key".to_string());
            };
            let keys = untracked(|| (up_get)());
            let key_owned = key.to_string();
            let commit = up_machine.lock().unwrap_or_else(|e| e.into_inner()).step(
                &keys,
                &key_owned,
                -1,
                ReorderReason::Agent,
            );
            match commit {
                Some(c) => {
                    let res = outcome_from_result((up_set)(c.order));
                    bump_rev();
                    res
                }
                None if keys.iter().any(|k| k == key) => ActionOutcome::Ok,
                None => ActionOutcome::Error(format!("invalid-option:{key}")),
            }
        })
        .action("moveDown", move |args| {
            if down_dis.as_ref().is_some_and(|f| f()) {
                return ActionOutcome::Error("disabled".to_string());
            }
            let Some(key) = args.first().and_then(Value::as_str) else {
                return ActionOutcome::Error("expected string key".to_string());
            };
            let keys = untracked(|| (down_get)());
            let key_owned = key.to_string();
            let commit = down_machine.lock().unwrap_or_else(|e| e.into_inner()).step(
                &keys,
                &key_owned,
                1,
                ReorderReason::Agent,
            );
            match commit {
                Some(c) => {
                    let res = outcome_from_result((down_set)(c.order));
                    bump_rev();
                    res
                }
                None if keys.iter().any(|k| k == key) => ActionOutcome::Ok,
                None => ActionOutcome::Error(format!("invalid-option:{key}")),
            }
        })
        .action("setOrder", move |args| {
            if set_order_dis.as_ref().is_some_and(|f| f()) {
                return ActionOutcome::Error("disabled".to_string());
            }
            let Some(arr) = args.first().and_then(Value::as_array) else {
                return ActionOutcome::Error("expected string array order".to_string());
            };
            let next: Option<Vec<String>> =
                arr.iter().map(|v| v.as_str().map(str::to_string)).collect();
            let Some(next) = next else {
                return ActionOutcome::Error("expected string array order".to_string());
            };
            let current = untracked(|| (set_order_get)());
            if !is_order_permutation(&current, &next) {
                return ActionOutcome::Error(
                    "invalid-order: must be a permutation of current items".to_string(),
                );
            }
            let res = outcome_from_result((set_order_cb)(next));
            bump_rev();
            res
        });

    let scope = scope_for(config.section.as_deref(), config.reveal_by.as_ref());
    let handle = with_agent_scope(scope, || register_control(desc));

    let orientation = match config.axis {
        ReorderAxis::Vertical => RovingOrientation::Vertical,
        ReorderAxis::Horizontal => RovingOrientation::Horizontal,
    };
    let roving = RovingFocus::new(
        RovingFocusOptions::new()
            .orientation(orientation)
            .looping(false)
            .activation(RovingActivation::Manual),
    );
    provide_roving_focus(roving.clone());

    let parts = SortableListParts {
        id: config.id.clone(),
        label: config.label,
        axis: config.axis,
        handle,
        roving,
        get_order,
        on_reorder,
        disabled_fn,
        reorder,
        revision,
        test_id_bindings,
    };
    register_part_handle(&config.id, parts.clone());
    parts
}

fn is_order_permutation(current: &[String], next: &[String]) -> bool {
    if current.len() != next.len() {
        return false;
    }
    let mut a: Vec<&str> = current.iter().map(String::as_str).collect();
    let mut b: Vec<&str> = next.iter().map(String::as_str).collect();
    a.sort_unstable();
    b.sort_unstable();
    a == b
}
