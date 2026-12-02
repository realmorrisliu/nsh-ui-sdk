//! Declarative modal/overlay focus management (`FocusScopeHandle`) built on
//! `nsh-core 0.7.2`'s native `ElementRef::focus_back_origin()` /
//! `ElementRef::focus_back(from)` primitives, live shadow-tree `watch_order`,
//! and [`AgentLayerStack`](crate::AgentLayerStack).

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use nsh_core::element::{OrderWatch, watch_order};
use nsh_core::keymap::When;
use nsh_core::prelude::{
    ElementRef, IntoReactive, KeyOptions, Memo, Signal, cleanup, computed, effect, on_key_with,
    provide_context, signal, try_os, untracked, use_context,
};

use crate::use_layer_stack;

/// Configuration options for [`use_focus_scope`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FocusScopeOptions {
    /// Trap `Tab` and `Shift+Tab` within registered focusable items while active.
    pub trap: bool,
    /// Restore keyboard focus via `focus_back_origin()` / `focus_back(container)`
    /// when `open` transitions from `true` back to `false`.
    pub restore_on_close: bool,
    /// Focus `initial_focus` (or the first enabled focusable item) when opened.
    pub auto_focus_first: bool,
    /// Optional layer identifier coordinated with ambient [`AgentLayerStack`].
    /// When set and an [`AgentLayerStack`] is present, focus trapping and
    /// initial-focus moves only activate while this layer is top-most.
    pub layer_id: Option<String>,
}

impl Default for FocusScopeOptions {
    fn default() -> Self {
        Self {
            trap: true,
            restore_on_close: true,
            auto_focus_first: true,
            layer_id: None,
        }
    }
}

impl FocusScopeOptions {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn trap(mut self, trap: bool) -> Self {
        self.trap = trap;
        self
    }

    pub fn restore_on_close(mut self, restore: bool) -> Self {
        self.restore_on_close = restore;
        self
    }

    pub fn auto_focus_first(mut self, auto_focus: bool) -> Self {
        self.auto_focus_first = auto_focus;
        self
    }

    pub fn layer_id(mut self, layer_id: impl Into<String>) -> Self {
        self.layer_id = Some(layer_id.into());
        self
    }
}

struct FocusEntry {
    id: u64,
    key: String,
    node: ElementRef,
    disabled: Memo<bool>,
}

impl FocusEntry {
    fn is_disabled(&self) -> bool {
        self.disabled.try_get().unwrap_or(true)
    }
}

struct FocusScopeInner {
    open: Signal<bool>,
    container: ElementRef,
    trigger: Option<ElementRef>,
    initial_focus: Signal<Option<ElementRef>>,
    options: FocusScopeOptions,
    items: Rc<RefCell<Vec<FocusEntry>>>,
    active_key: Signal<Option<String>>,
    next_id: Cell<u64>,
    changed: Signal<u64>,
    _order: OrderWatch,
}

/// Handle returned by [`use_focus_scope`] for registering focusable descendants,
/// inspecting active state, and stepping `Tab` / `Shift+Tab` cycles cleanly.
#[derive(Clone)]
pub struct FocusScopeHandle(Rc<FocusScopeInner>);

impl FocusScopeHandle {
    /// Sets a specific [`ElementRef`] to receive focus when the scope opens
    /// (falling back to the first enabled registered item if unset).
    pub fn set_initial_focus(&self, node: ElementRef) {
        self.0.initial_focus.try_set(Some(node));
    }

    /// Registers a focusable child inside this scope for the lifetime of the
    /// current reactive `Owner`, maintaining shadow-tree order via `watch_order`.
    pub fn register_focusable(
        &self,
        key: impl Into<String>,
        node: ElementRef,
        disabled: impl IntoReactive<bool> + 'static,
    ) {
        let key = key.into();
        let id = self.0.next_id.get();
        self.0.next_id.set(id + 1);

        let reactive_disabled = disabled.into_reactive();
        let disabled_memo = computed(move || reactive_disabled.get());

        self.0.items.borrow_mut().push(FocusEntry {
            id,
            key,
            node,
            disabled: disabled_memo,
        });
        self.0.changed.update(|n| *n += 1);
        self.0._order.invalidate();

        let inner = Rc::downgrade(&self.0);
        cleanup(move || {
            if let Some(inner) = inner.upgrade() {
                inner.items.borrow_mut().retain(|item| item.id != id);
                inner.changed.update(|n| *n += 1);
            }
        });
    }

    /// Records that `key` received focus (e.g. from a pointer press).
    pub fn mark_focused(&self, key: &str) {
        self.0.active_key.try_set(Some(key.to_string()));
    }

    /// Returns the currently tracked focused item key inside this scope.
    pub fn active_key(&self) -> Option<String> {
        self.0.active_key.get_untracked()
    }

    /// Returns `true` when `open` is `true` and (if `layer_id` is configured with an
    /// ambient [`AgentLayerStack`]) this layer is currently top-most.
    pub fn is_active(&self) -> bool {
        if !self.0.open.try_get().unwrap_or(false) {
            return false;
        }
        if let Some(layer_id) = self.0.options.layer_id.as_deref()
            && let Some(layers) = use_layer_stack()
        {
            return layers.is_top(layer_id);
        }
        true
    }

    /// Steps focus to the next (`backwards = false`) or previous (`backwards = true`)
    /// enabled item registered in this scope, wrapping around at the boundaries.
    ///
    /// Returns `None` when inactive (e.g. closed or shadowed by a higher modal layer)
    /// or when no enabled focusable items exist.
    pub fn step_tab(&self, backwards: bool) -> Option<String> {
        if !self.is_active() {
            return None;
        }
        let target: Option<(String, ElementRef)> = {
            let list = self.0.items.borrow();
            let enabled: Vec<&FocusEntry> = list.iter().filter(|e| !e.is_disabled()).collect();
            if enabled.is_empty() {
                None
            } else {
                let current_key = self.0.active_key.get_untracked();
                let current_idx = current_key
                    .as_deref()
                    .and_then(|cur| enabled.iter().position(|e| e.key == cur));
                let next_idx = match current_idx {
                    Some(idx) => {
                        if backwards {
                            if idx == 0 { enabled.len() - 1 } else { idx - 1 }
                        } else {
                            (idx + 1) % enabled.len()
                        }
                    }
                    None => {
                        if backwards {
                            enabled.len() - 1
                        } else {
                            0
                        }
                    }
                };
                let chosen = enabled[next_idx];
                Some((chosen.key.clone(), chosen.node))
            }
        };

        let (key, node) = target?;
        untracked(|| node.focus());
        self.0.active_key.try_set(Some(key.clone()));
        Some(key)
    }

    fn focus_initial(&self) {
        if let Some(initial) = self.0.initial_focus.get_untracked() {
            untracked(|| initial.focus());
            return;
        }
        let first: Option<(String, ElementRef)> = {
            let list = self.0.items.borrow();
            list.iter()
                .find(|e| !e.is_disabled())
                .map(|e| (e.key.clone(), e.node))
        };
        if let Some((key, node)) = first {
            untracked(|| node.focus());
            self.0.active_key.try_set(Some(key));
        }
    }
}

/// Provides a [`FocusScopeHandle`] via `nsh-core` reactive context to descendants.
pub fn provide_focus_scope(scope: FocusScopeHandle) {
    provide_context(scope);
}

/// Reads the ambient [`FocusScopeHandle`] from `nsh-core` context if present.
pub fn use_focus_scope_context() -> Option<FocusScopeHandle> {
    use_context::<FocusScopeHandle>()
}

/// Binds declarative modal focus management (`FocusScopeHandle`) to `open`:
/// - On open: records `trigger.focus_back_origin()` (for native NSH restoration)
///   and optionally focuses `initial_focus` or the first enabled child.
/// - While open (and top-most in [`AgentLayerStack`](crate::AgentLayerStack) when
///   `layer_id` is set): traps `Tab` / `Shift+Tab` inside registered focusables.
/// - On close: calls `trigger.focus_back(container)` to restore focus cleanly.
pub fn use_focus_scope(
    open: Signal<bool>,
    container: ElementRef,
    trigger: Option<ElementRef>,
    options: FocusScopeOptions,
) -> FocusScopeHandle {
    let items = Rc::new(RefCell::new(Vec::<FocusEntry>::new()));
    let changed = signal(0u64);
    let active_key = signal(None::<String>);
    let initial_focus = signal(None::<ElementRef>);

    let order = {
        let listed = items.clone();
        let sorted = items.clone();
        watch_order(
            move || listed.borrow().iter().map(|i| i.node).collect(),
            move |order| {
                {
                    let mut list = sorted.borrow_mut();
                    let mut taken: Vec<Option<FocusEntry>> = list.drain(..).map(Some).collect();
                    list.extend(
                        order
                            .iter()
                            .filter_map(|&idx| taken.get_mut(idx).and_then(Option::take)),
                    );
                    list.extend(taken.into_iter().flatten());
                }
                changed.update(|n| *n += 1);
            },
        )
    };

    let trap = options.trap;
    let restore = options.restore_on_close;
    let auto_focus = options.auto_focus_first;

    let scope = FocusScopeHandle(Rc::new(FocusScopeInner {
        open,
        container,
        trigger,
        initial_focus,
        options,
        items,
        active_key,
        next_id: Cell::new(1),
        changed,
        _order: order,
    }));

    // Track open transitions: focus_back_origin + initial focus on open; focus_back on close.
    {
        let scope = scope.clone();
        let was_open = Cell::new(false);
        effect(move || {
            let is_open = open.get();
            let prev = was_open.replace(is_open);
            if !prev && is_open {
                if restore && let Some(tr) = &scope.0.trigger {
                    untracked(|| tr.focus_back_origin());
                }
                if auto_focus && scope.is_active() {
                    scope.focus_initial();
                }
            } else if prev && !is_open {
                scope.0.active_key.try_set(None);
                if restore && let Some(tr) = &scope.0.trigger {
                    untracked(|| tr.focus_back(scope.0.container));
                }
            }
        });
    }

    // Bind Tab / Shift+Tab only while open + active so closed scopes never intercept global Tab.
    if trap {
        let scope = scope.clone();
        effect(move || {
            if !scope.is_active() || try_os().is_none() {
                return;
            }
            for (keystroke, backwards) in [("tab", false), ("shift+tab", true)] {
                let s = scope.clone();
                on_key_with(
                    keystroke,
                    KeyOptions {
                        when: When::Always,
                        repeat: true,
                        ..Default::default()
                    },
                    move |_| {
                        let _ = s.step_tab(backwards);
                    },
                );
            }
        });
    }

    scope
}
