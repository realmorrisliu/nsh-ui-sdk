//! First-class modal/overlay focus management (`FocusScopeHandle`) built purely
//! on public `nsh-core` focus APIs (`ElementRef::node()`, `ElementRef::focus()`),
//! live shadow-tree `watch_order`, and [`AgentLayerStack`](crate::AgentLayerStack).

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use nsh_core::element::{OrderWatch, watch_order};
use nsh_core::keymap::When;
use nsh_core::prelude::{
    ElementRef, IntoReactive, KeyOptions, Memo, Signal, cleanup, computed, effect, on_key_with,
    provide_context, signal, try_os, untracked, use_context,
};

use crate::use_layer_stack;

/// Controls whether pointer-initiated dismissals restore focus on close.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum FocusRestorePolicy {
    /// Always restore focus on close regardless of dismissal modality (default).
    #[default]
    Always,
    /// Restore focus for keyboard or imperative dismissals, skipping restoration
    /// when the dismissal was explicitly marked as [`FocusDismissSource::Pointer`].
    KeyboardOnly,
}

/// Records the interaction modality that dismissed a focus scope.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum FocusDismissSource {
    /// Keyboard dismissal (e.g. Escape key or Enter/Space on a close button).
    #[default]
    Keyboard,
    /// Pointer dismissal (e.g. clicking outside on a backdrop scrim).
    Pointer,
    /// Programmatic / imperative dismissal.
    Imperative,
}

/// Configuration options for [`use_focus_scope`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FocusScopeOptions {
    /// Trap `Tab` and `Shift+Tab` within registered focusable items while active.
    pub trap: bool,
    /// Restore focus to the trigger (or fallback / parent scope) when `open`
    /// transitions from `true` back to `false` or when the scope unmounts while open.
    pub restore_on_close: bool,
    /// Modality policy governing whether pointer dismissals restore focus.
    pub restore_policy: FocusRestorePolicy,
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
            restore_policy: FocusRestorePolicy::Always,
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

    pub fn restore_policy(mut self, policy: FocusRestorePolicy) -> Self {
        self.restore_policy = policy;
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
    #[allow(dead_code)]
    container: ElementRef,
    trigger: Option<ElementRef>,
    initial_focus: Signal<Option<ElementRef>>,
    fallback_focus: Signal<Option<ElementRef>>,
    parent_scope: Option<FocusScopeHandle>,
    dismiss_source: Cell<FocusDismissSource>,
    options: FocusScopeOptions,
    items: Rc<RefCell<Vec<FocusEntry>>>,
    active_key: Signal<Option<String>>,
    next_id: Cell<u64>,
    changed: Signal<u64>,
    _order: OrderWatch,
}

/// Handle returned by [`use_focus_scope`] for registering focusable descendants,
/// inspecting active state, stepping `Tab` / `Shift+Tab` cycles, and recovering
/// focus cleanly on close or unmount.
#[derive(Clone)]
pub struct FocusScopeHandle(Rc<FocusScopeInner>);

impl FocusScopeHandle {
    /// Sets a specific [`ElementRef`] to receive focus when the scope opens
    /// (falling back to the first enabled registered item if unset).
    pub fn set_initial_focus(&self, node: ElementRef) {
        self.0.initial_focus.try_set(Some(node));
    }

    /// Sets a secondary fallback [`ElementRef`] to receive focus on close if the
    /// primary `trigger` is absent or has unmounted (`trigger.node().is_none()`).
    pub fn set_fallback_focus(&self, node: ElementRef) {
        self.0.fallback_focus.try_set(Some(node));
    }

    /// Records the interaction modality for the upcoming close/unmount transition.
    ///
    /// When [`FocusScopeOptions::restore_policy`] is [`FocusRestorePolicy::KeyboardOnly`],
    /// marking [`FocusDismissSource::Pointer`] suppresses automatic focus restoration
    /// on close. Resets to [`FocusDismissSource::Keyboard`] after the transition.
    pub fn mark_dismiss_source(&self, source: FocusDismissSource) {
        self.0.dismiss_source.set(source);
    }

    /// Registers a focusable child inside this scope for the lifetime of the
    /// current reactive `Owner`, maintaining shadow-tree order via `watch_order`.
    ///
    /// If the currently focused item unmounts while the scope is still active,
    /// focus automatically recovers to the next available enabled item (or
    /// `fallback_focus` if none remain).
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
            key: key.clone(),
            node,
            disabled: disabled_memo,
        });
        self.0.changed.update(|n| *n += 1);
        self.0._order.invalidate();

        let inner = Rc::downgrade(&self.0);
        cleanup(move || {
            let Some(inner) = inner.upgrade() else {
                return;
            };
            let removed_idx = {
                let mut list = inner.items.borrow_mut();
                let pos = list.iter().position(|item| item.id == id);
                if let Some(idx) = pos {
                    list.remove(idx);
                }
                pos
            };
            inner.changed.update(|n| *n += 1);

            let was_active = untracked(|| inner.active_key.try_get())
                .flatten()
                .as_deref()
                == Some(key.as_str());
            if !was_active {
                return;
            }

            let scope = FocusScopeHandle(inner);
            if !scope.is_active() {
                scope.0.active_key.try_set(None);
                return;
            }

            // Recover focus to the nearest remaining enabled item (at or before
            // the removed index), or fall back if the scope is now empty.
            let replacement: Option<(String, ElementRef)> = {
                let list = scope.0.items.borrow();
                let start = removed_idx.unwrap_or(0);
                list.iter()
                    .skip(start)
                    .find(|e| !e.is_disabled())
                    .or_else(|| list.iter().take(start).rev().find(|e| !e.is_disabled()))
                    .map(|e| (e.key.clone(), e.node))
            };

            if let Some((next_key, next_node)) = replacement {
                if !crate::live_bridge::is_agent_action_in_progress() {
                    untracked(|| next_node.focus());
                }
                scope.0.active_key.try_set(Some(next_key));
            } else {
                scope.0.active_key.try_set(None);
                if !crate::live_bridge::is_agent_action_in_progress()
                    && let Some(fb) = untracked(|| scope.0.fallback_focus.try_get()).flatten()
                    && fb.node().is_some()
                {
                    untracked(|| fb.focus());
                }
            }
        });
    }

    /// Records that `key` received focus (e.g. from a pointer press).
    pub fn mark_focused(&self, key: &str) {
        self.0.active_key.try_set(Some(key.to_string()));
    }

    /// Returns the currently tracked focused item key inside this scope.
    pub fn active_key(&self) -> Option<String> {
        untracked(|| self.0.active_key.try_get()).flatten()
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
                let current_key = self.active_key();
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

    /// Re-focuses this scope's remembered `active_key` (if still enabled and mounted)
    /// or falls back to its first enabled mounted item.
    ///
    /// Useful when a nested child overlay closes and control returns to an outer scope.
    pub fn restore_active_focus(&self) -> bool {
        let target: Option<(String, ElementRef)> = {
            let list = self.0.items.borrow();
            let active = self.active_key();
            let remembered = active.as_deref().and_then(|cur| {
                list.iter()
                    .find(|e| e.key == cur && !e.is_disabled() && e.node.node().is_some())
            });
            remembered
                .or_else(|| {
                    list.iter()
                        .find(|e| !e.is_disabled() && e.node.node().is_some())
                })
                .map(|e| (e.key.clone(), e.node))
        };

        if let Some((key, node)) = target {
            untracked(|| node.focus());
            self.0.active_key.try_set(Some(key));
            return true;
        }
        false
    }

    /// Restores focus using public `ElementRef::node()` + `ElementRef::focus()` APIs
    /// in priority order:
    /// 1. Primary `trigger` (if provided and still mounted in the shadow tree)
    /// 2. Secondary `fallback_focus` (if set via [`Self::set_fallback_focus`] and still mounted)
    /// 3. Ambient parent [`FocusScopeHandle`] (for nested overlays when the child trigger
    ///    is absent or unmounted and the parent scope is still open/active)
    ///
    /// Respects [`FocusScopeOptions::restore_on_close`] and [`FocusScopeOptions::restore_policy`].
    /// Returns `true` if a mounted target received focus.
    pub fn restore_focus(&self) -> bool {
        let dismiss_source = self.0.dismiss_source.replace(FocusDismissSource::Keyboard);
        if !self.0.options.restore_on_close {
            return false;
        }
        if self.0.options.restore_policy == FocusRestorePolicy::KeyboardOnly
            && dismiss_source == FocusDismissSource::Pointer
        {
            return false;
        }

        if let Some(tr) = &self.0.trigger
            && tr.node().is_some()
        {
            untracked(|| tr.focus());
            return true;
        }

        if let Some(fb) = untracked(|| self.0.fallback_focus.try_get()).flatten()
            && fb.node().is_some()
        {
            untracked(|| fb.focus());
            return true;
        }

        if let Some(parent) = &self.0.parent_scope
            && parent.is_active()
        {
            return parent.restore_active_focus();
        }

        false
    }

    fn focus_initial(&self) {
        if let Some(initial) = untracked(|| self.0.initial_focus.try_get()).flatten() {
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

/// Binds declarative modal focus management (`FocusScopeHandle`) to `open` using
/// public `nsh-core` focus APIs (`ElementRef::node()` / `ElementRef::focus()`):
/// - On open: resets dismissal modality and optionally focuses `initial_focus`
///   or the first enabled registered child.
/// - While open (and top-most in [`AgentLayerStack`](crate::AgentLayerStack) when
///   `layer_id` is set): traps `Tab` / `Shift+Tab` inside registered focusables
///   and recovers focus if the currently focused child unmounts.
/// - On close (or reactive `Owner` disposal while still open): restores focus to
///   `trigger` -> `fallback_focus` -> active parent scope, respecting
///   [`FocusScopeOptions::restore_policy`].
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
    let fallback_focus = signal(None::<ElementRef>);
    let parent_scope = use_focus_scope_context();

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
    let auto_focus = options.auto_focus_first;

    let scope = FocusScopeHandle(Rc::new(FocusScopeInner {
        open,
        container,
        trigger,
        initial_focus,
        fallback_focus,
        parent_scope,
        dismiss_source: Cell::new(FocusDismissSource::Keyboard),
        options,
        items,
        active_key,
        next_id: Cell::new(1),
        changed,
        _order: order,
    }));

    // Track open transitions: initial focus on open; public focus recovery on close
    // or reactive Owner disposal while open.
    //
    // Using `Arc<AtomicBool>` lets an optional `AgentRegistry::on_settle` listener
    // absorb Agent-driven `open` transitions before `Core::commit()` flushes the
    // deferred reactive `effect`, preventing Agent actions from stealing the human's
    // active text-input focus in a shared window.
    let was_open = Arc::new(AtomicBool::new(false));
    if let Some(registry) = crate::agent::use_agent_registry() {
        let was_open_settle = Arc::clone(&was_open);
        let active_key_settle = scope.0.active_key;
        let settle_guard = registry.on_settle(move || {
            let is_open = untracked(|| open.try_get()).unwrap_or(false);
            let prev = was_open_settle.swap(is_open, Ordering::AcqRel);
            if prev && !is_open {
                active_key_settle.try_set(None);
            }
        });
        cleanup(move || drop(settle_guard));
    }
    {
        let scope = scope.clone();
        let was_open = Arc::clone(&was_open);
        effect(move || {
            let is_open = open.get();
            let prev = was_open.swap(is_open, Ordering::AcqRel);
            if !prev && is_open {
                scope.0.dismiss_source.set(FocusDismissSource::Keyboard);
                if auto_focus
                    && scope.is_active()
                    && !crate::live_bridge::is_agent_action_in_progress()
                {
                    scope.focus_initial();
                }
            } else if prev && !is_open {
                scope.0.active_key.try_set(None);
                if !crate::live_bridge::is_agent_action_in_progress() {
                    let _ = scope.restore_focus();
                }
            }
        });
    }

    {
        let scope = scope.clone();
        let was_open = Arc::clone(&was_open);
        cleanup(move || {
            if was_open.swap(false, Ordering::AcqRel) {
                scope.0.active_key.try_set(None);
                if !crate::live_bridge::is_agent_action_in_progress() {
                    let _ = scope.restore_focus();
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
