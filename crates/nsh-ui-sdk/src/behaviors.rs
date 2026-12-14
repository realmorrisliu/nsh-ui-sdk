//! Reactive `nsh-core` bindings for [`nsh_ui_behaviors`] primitives.
//!
//! Connects pure-Rust headless state machines ([`LayerStack`],
//! [`SelectionModel`], [`Typeahead`]) directly to `nsh-core`'s reactive
//! signals, effects, and `Owner::cleanup` lifecycle.

use std::collections::HashMap;
use std::hash::Hash;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use nsh_core::prelude::{Signal, cleanup, effect, provide_context, signal, untracked, use_context};
use nsh_ui_behaviors::{
    DismissedLayer, ExtendOptions, LayerDismissReason, LayerStack, SelectionMode, SelectionModel,
    Typeahead, TypeaheadItem,
};

type DismissHandler = Arc<dyn Fn(LayerDismissReason) + Send + Sync>;
type LayerOpenGetter = Arc<dyn Fn() -> Option<bool> + Send + Sync>;

#[derive(Clone)]
struct RegisteredLayer {
    id: String,
    get_open: LayerOpenGetter,
    dismissible: bool,
}

#[derive(Default)]
struct LayerStackInner {
    stack: LayerStack,
    handlers: HashMap<String, DismissHandler>,
    registered: Vec<RegisteredLayer>,
}

impl LayerStackInner {
    /// Synchronizes any synchronous `Signal<bool>` or closure getter changes that
    /// have not yet been flushed through an NSH `effect` tick.
    fn reconcile(&mut self) -> Vec<String> {
        let entries = self.registered.clone();
        for layer in entries {
            let Some(is_open) = untracked(|| (layer.get_open)()) else {
                self.stack.remove(&layer.id);
                continue;
            };
            let present = self.stack.ids().contains(&layer.id.as_str());
            if is_open && !present {
                self.stack
                    .push_with_dismissible(layer.id.clone(), layer.dismissible);
            } else if !is_open && present {
                self.stack.remove(&layer.id);
            }
        }
        self.stack.ids().into_iter().map(str::to_string).collect()
    }
}

/// Reactive LIFO overlay coordinator built on [`nsh_ui_behaviors::LayerStack`].
///
/// Provide one instance near the root component via [`provide_layer_stack`] and
/// let individual dialogs/sheets/palettes register themselves with
/// [`AgentLayerStack::register_layer`]. Calling [`AgentLayerStack::dismiss_top`]
/// from an Escape handler or backdrop click strictly closes the top-most
/// dismissible layer in true LIFO open order.
#[derive(Clone)]
pub struct AgentLayerStack {
    inner: Arc<Mutex<LayerStackInner>>,
    order: Signal<Vec<String>>,
}

impl Default for AgentLayerStack {
    fn default() -> Self {
        Self::new()
    }
}

impl AgentLayerStack {
    /// Creates an empty reactive overlay stack.
    pub fn new() -> Self {
        Self {
            inner: Arc::new(Mutex::new(LayerStackInner::default())),
            order: signal(Vec::new()),
        }
    }

    fn sync_order_signal(&self, snapshot: Vec<String>) {
        let _ = self.order.try_set(snapshot);
    }

    /// Registers a modal/overlay layer bound to reactive signal `open` and the
    /// active NSH `Owner`.
    ///
    /// Whenever `open` becomes `true`, `id` is pushed onto the top of the stack;
    /// when `open` becomes `false` (or the owning component unmounts), `id` is
    /// removed cleanly. Calling `dismiss_top(reason)` pops the top-most layer
    /// and invokes `on_dismiss(reason)`.
    pub fn register_layer<F>(&self, id: impl Into<String>, open: Signal<bool>, on_dismiss: F)
    where
        F: Fn(LayerDismissReason) + Send + Sync + 'static,
    {
        self.register_layer_with_dismissible(id, open, true, on_dismiss);
    }

    /// Registers a modal/overlay layer with configurable `dismissible` behavior.
    pub fn register_layer_with_dismissible<F>(
        &self,
        id: impl Into<String>,
        open: Signal<bool>,
        dismissible: bool,
        on_dismiss: F,
    ) where
        F: Fn(LayerDismissReason) + Send + Sync + 'static,
    {
        self.register_layer_with_getter_opt(
            id,
            Arc::new(move || open.try_get()),
            dismissible,
            on_dismiss,
        );
    }

    /// Registers a modal/overlay layer backed by a reactive closure `get_open` so
    /// synchronous mutations (e.g. `Signal<Option<T>>::set(Some(...))`) are observed
    /// immediately by `reconcile` / `dismiss_top` without waiting for an `effect` tick.
    pub fn register_layer_with_getter<G, F>(
        &self,
        id: impl Into<String>,
        get_open: G,
        dismissible: bool,
        on_dismiss: F,
    ) where
        G: Fn() -> bool + Send + Sync + 'static,
        F: Fn(LayerDismissReason) + Send + Sync + 'static,
    {
        self.register_layer_with_getter_opt(
            id,
            Arc::new(move || Some(get_open())),
            dismissible,
            on_dismiss,
        );
    }

    fn register_layer_with_getter_opt<F>(
        &self,
        id: impl Into<String>,
        get_open: LayerOpenGetter,
        dismissible: bool,
        on_dismiss: F,
    ) where
        F: Fn(LayerDismissReason) + Send + Sync + 'static,
    {
        let id = id.into();
        let handler: DismissHandler = Arc::new(on_dismiss);

        let initial_order = {
            let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            inner.handlers.insert(id.clone(), handler);
            inner.registered.retain(|entry| entry.id != id);
            inner.registered.push(RegisteredLayer {
                id: id.clone(),
                get_open: Arc::clone(&get_open),
                dismissible,
            });
            if untracked(|| get_open()).unwrap_or(false) {
                inner.stack.push_with_dismissible(id.clone(), dismissible);
            } else {
                inner.stack.remove(&id);
            }
            inner.stack.ids().into_iter().map(str::to_string).collect()
        };
        self.sync_order_signal(initial_order);

        let this = self.clone();
        let eff_id = id.clone();
        effect(move || {
            let is_open = get_open().unwrap_or(false);
            let next_order = {
                let mut inner = this.inner.lock().unwrap_or_else(|e| e.into_inner());
                if is_open {
                    inner
                        .stack
                        .push_with_dismissible(eff_id.clone(), dismissible);
                } else {
                    inner.stack.remove(&eff_id);
                }
                inner.stack.ids().into_iter().map(str::to_string).collect()
            };
            this.sync_order_signal(next_order);
        });

        let cleanup_this = self.clone();
        let cleanup_id = id;
        cleanup(move || {
            let next_order = {
                let mut inner = cleanup_this.inner.lock().unwrap_or_else(|e| e.into_inner());
                inner.handlers.remove(&cleanup_id);
                inner.registered.retain(|entry| entry.id != cleanup_id);
                inner.stack.remove(&cleanup_id);
                inner.stack.ids().into_iter().map(str::to_string).collect()
            };
            cleanup_this.sync_order_signal(next_order);
        });
    }

    /// Dismisses the top-most dismissible layer and invokes its dismiss handler.
    pub fn dismiss_top(&self, reason: LayerDismissReason) -> Option<DismissedLayer> {
        let (dismissed, handler, next_order) = {
            let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            let _ = inner.reconcile();
            let dismissed = inner.stack.dismiss_top(reason)?;
            let handler = inner.handlers.get(&dismissed.id).cloned();
            let next_order = inner.stack.ids().into_iter().map(str::to_string).collect();
            (dismissed, handler, next_order)
        };
        self.sync_order_signal(next_order);
        if let Some(cb) = handler {
            cb(reason);
        }
        Some(dismissed)
    }

    /// Returns the ID of the current top-most layer (tracked reactively).
    pub fn top_id(&self) -> Option<String> {
        let reconciled = {
            let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            inner.reconcile()
        };
        let tracked = self.order.get();
        let _ = self.order.try_set(reconciled.clone());
        reconciled
            .last()
            .cloned()
            .or_else(|| tracked.last().cloned())
    }

    /// Returns the ID of the current top-most layer without reactive tracking.
    pub fn top_id_untracked(&self) -> Option<String> {
        let reconciled = {
            let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            inner.reconcile()
        };
        self.sync_order_signal(reconciled.clone());
        reconciled.last().cloned()
    }

    /// Returns `true` if `id` is currently the top-most layer (tracked reactively).
    pub fn is_top(&self, id: &str) -> bool {
        self.top_id().as_deref() == Some(id)
    }

    /// Returns the current number of open layers (tracked reactively).
    pub fn depth(&self) -> usize {
        let reconciled = {
            let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            inner.reconcile()
        };
        let _ = self.order.get();
        let len = reconciled.len();
        self.sync_order_signal(reconciled);
        len
    }

    /// Returns a snapshot of active layer IDs from bottom to top.
    pub fn snapshot_layers(&self) -> Vec<String> {
        let reconciled = {
            let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            inner.reconcile()
        };
        self.sync_order_signal(reconciled.clone());
        reconciled
    }
}

/// Provides a fresh [`AgentLayerStack`] in ambient `nsh-core` context and returns it.
pub fn provide_layer_stack() -> AgentLayerStack {
    let stack = AgentLayerStack::new();
    provide_context(stack.clone());
    stack
}

/// Looks up the nearest ambient [`AgentLayerStack`].
pub fn use_layer_stack() -> Option<AgentLayerStack> {
    use_context::<AgentLayerStack>()
}

/// Reactive handle wrapping [`nsh_ui_behaviors::SelectionModel<K>`].
#[derive(Clone)]
pub struct SelectionHandle<K: 'static> {
    model: Arc<Mutex<SelectionModel<K>>>,
    selected: Signal<Vec<K>>,
    anchor: Signal<Option<K>>,
}

impl<K: Clone + Eq + Hash + 'static> SelectionHandle<K> {
    /// Creates a new reactive selection handle in the given [`SelectionMode`].
    pub fn new(mode: SelectionMode) -> Self {
        Self::with_selected(mode, std::iter::empty())
    }

    /// Creates a new reactive selection handle seeded with initial keys.
    pub fn with_selected(mode: SelectionMode, keys: impl IntoIterator<Item = K>) -> Self {
        let model = SelectionModel::with_selected(mode, keys);
        let initial = model.selected().to_vec();
        Self {
            model: Arc::new(Mutex::new(model)),
            selected: signal(initial),
            anchor: signal(None),
        }
    }

    fn sync_signals(&self, selected: Vec<K>, anchor: Option<K>) {
        let _ = self.selected.try_set(selected);
        let _ = self.anchor.try_set(anchor);
    }

    /// Returns the reactive signal containing selected keys in insertion order.
    pub fn selected_signal(&self) -> Signal<Vec<K>> {
        self.selected
    }

    /// Returns the current selected keys (tracked reactively).
    pub fn selected(&self) -> Vec<K> {
        self.selected.get()
    }

    /// Returns `true` if `key` is selected (tracked reactively).
    pub fn is_selected(&self, key: &K) -> bool {
        self.selected.get().contains(key)
    }

    /// Returns the current Shift-range anchor key (tracked reactively).
    pub fn anchor(&self) -> Option<K> {
        self.anchor.get()
    }

    /// Replaces the selected keys unconditionally (e.g. syncing from controlled props).
    pub fn set_selected(&self, keys: impl IntoIterator<Item = K>) {
        let (sel, anc) = {
            let mut model = self.model.lock().unwrap_or_else(|e| e.into_inner());
            model.set_selected(keys);
            (model.selected().to_vec(), model.anchor().cloned())
        };
        self.sync_signals(sel, anc);
    }

    /// Selects a single key cleanly (updating the Shift-range anchor).
    /// Returns `true` if the selection changed.
    pub fn select(&self, key: K) -> bool {
        let (changed, sel, anc) = {
            let mut model = self.model.lock().unwrap_or_else(|e| e.into_inner());
            let changed = model.select(key);
            (changed, model.selected().to_vec(), model.anchor().cloned())
        };
        self.sync_signals(sel, anc);
        changed
    }

    /// Toggles membership of `key` cleanly. Returns `true` if the selection changed.
    pub fn toggle(&self, key: K) -> bool {
        let (changed, sel, anc) = {
            let mut model = self.model.lock().unwrap_or_else(|e| e.into_inner());
            let changed = model.toggle(key);
            (changed, model.selected().to_vec(), model.anchor().cloned())
        };
        self.sync_signals(sel, anc);
        changed
    }

    /// Extends Shift-range selection from anchor to `to_key` along ordered keys.
    /// Returns `true` if the selection changed.
    pub fn extend(&self, ordered_keys: &[K], to_key: K, options: ExtendOptions<K>) -> bool {
        let (changed, sel, anc) = {
            let mut model = self.model.lock().unwrap_or_else(|e| e.into_inner());
            let changed = model.extend(to_key, ordered_keys, |_| true, options);
            (changed, model.selected().to_vec(), model.anchor().cloned())
        };
        self.sync_signals(sel, anc);
        changed
    }

    /// Clears all selected keys and resets anchor. Returns `true` if the selection changed.
    pub fn clear(&self) -> bool {
        let (changed, sel, anc) = {
            let mut model = self.model.lock().unwrap_or_else(|e| e.into_inner());
            let changed = model.clear();
            (changed, model.selected().to_vec(), model.anchor().cloned())
        };
        self.sync_signals(sel, anc);
        changed
    }
}

/// Creates a reactive [`SelectionHandle<K>`] for single or multi-select workflows.
pub fn use_selection<K: Clone + Eq + Hash + 'static>(mode: SelectionMode) -> SelectionHandle<K> {
    SelectionHandle::new(mode)
}

/// Reactive handle wrapping [`nsh_ui_behaviors::Typeahead`].
#[derive(Clone)]
pub struct TypeaheadHandle {
    inner: Arc<Mutex<Typeahead>>,
    query: Signal<String>,
}

impl TypeaheadHandle {
    /// Creates a new typeahead buffer with `timeout`.
    pub fn new(timeout: Duration) -> Self {
        Self {
            inner: Arc::new(Mutex::new(Typeahead::with_timeout(timeout))),
            query: signal(String::new()),
        }
    }

    /// Returns the reactive buffered query string.
    pub fn query(&self) -> String {
        self.query.get()
    }

    /// Feeds one typed character and returns matching key (wrapping from `active_key`).
    pub fn push_char<'a, K: PartialEq>(
        &self,
        ch: char,
        items: &'a [TypeaheadItem<K>],
        active_key: Option<&K>,
    ) -> Option<&'a K> {
        let (matched, next_q) = {
            let mut ta = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            let mut buf = [0_u8; 4];
            let s = ch.encode_utf8(&mut buf);
            let matched = ta.push_key(s, items, active_key);
            let next_q = ta.buffer().to_string();
            (matched, next_q)
        };
        let _ = self.query.try_set(next_q);
        matched
    }

    /// Clears the active typeahead buffer immediately.
    pub fn clear(&self) {
        {
            let mut ta = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            ta.reset();
        }
        let _ = self.query.try_set(String::new());
    }
}

/// Creates a reactive [`TypeaheadHandle`] with custom timeout.
pub fn use_typeahead(timeout: Duration) -> TypeaheadHandle {
    TypeaheadHandle::new(timeout)
}
