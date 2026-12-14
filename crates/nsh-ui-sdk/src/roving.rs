//! Native Rust `RovingFocus` built on `nsh-core 0.7.2` (`watch_order` +
//! `ElementRef::focus()`).
//!
//! Solves the tree-ordering gap that JS/TSX runtimes cannot observe directly:
//! components mount in creation order rather than shadow-tree order, so
//! [`RovingFocus`] subscribes to [`nsh_core::element::watch_order`] and keeps
//! its registered items sorted in live shadow-tree order even across nested
//! groups and dynamic keyed reorders.

use std::borrow::Cow;
use std::cell::{Cell, RefCell};
use std::rc::Rc;

use nsh_core::element::{OrderWatch, layout_rtl, watch_order};
use nsh_core::keymap::When;
use nsh_core::prelude::{
    ElementRef, Interactive, IntoReactive, KeyOptions, Memo, Reactive, Signal, batch, cleanup,
    computed, effect, on_key_with, provide_context, signal, try_os, untracked, use_context,
};

/// Which arrow keys navigate between items in a [`RovingFocus`] group.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum RovingOrientation {
    /// `ArrowLeft` / `ArrowRight` (+ `Home` / `End`).
    #[default]
    Horizontal,
    /// `ArrowUp` / `ArrowDown` (+ `Home` / `End`).
    Vertical,
    /// All four arrow keys (+ `Home` / `End`).
    Both,
}

/// Whether moving focus automatically activates the newly focused item.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum RovingActivation {
    /// Moving focus with arrows/Home/End invokes the item's `on_activate`
    /// callback (e.g. WAI-ARIA automatic tabs / radio group).
    Automatic,
    /// Moving focus only updates the tab stop and focuses the element
    /// (e.g. toolbars / manual tabs).
    #[default]
    Manual,
}

/// Direction of a roving focus step.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RovingStep {
    Previous,
    Next,
    First,
    Last,
}

/// Configuration options for [`RovingFocus::new`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RovingFocusOptions {
    pub orientation: RovingOrientation,
    pub looping: bool,
    pub activation: RovingActivation,
    pub bind_keys: bool,
    pub respect_rtl: bool,
}

impl Default for RovingFocusOptions {
    fn default() -> Self {
        Self {
            orientation: RovingOrientation::Horizontal,
            looping: true,
            activation: RovingActivation::Manual,
            bind_keys: true,
            respect_rtl: true,
        }
    }
}

impl RovingFocusOptions {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn orientation(mut self, orientation: RovingOrientation) -> Self {
        self.orientation = orientation;
        self
    }

    pub fn looping(mut self, looping: bool) -> Self {
        self.looping = looping;
        self
    }

    pub fn activation(mut self, activation: RovingActivation) -> Self {
        self.activation = activation;
        self
    }

    pub fn bind_keys(mut self, bind_keys: bool) -> Self {
        self.bind_keys = bind_keys;
        self
    }

    pub fn respect_rtl(mut self, respect_rtl: bool) -> Self {
        self.respect_rtl = respect_rtl;
        self
    }
}

/// Per-item options passed to [`RovingFocus::register`].
#[derive(Default)]
pub struct RovingItemOptions {
    disabled: Option<Reactive<bool>>,
    current: Option<Reactive<bool>>,
    on_activate: Option<Rc<dyn Fn()>>,
}

impl RovingItemOptions {
    pub fn new() -> Self {
        Self::default()
    }

    /// Marks the item as disabled (reactive or static); disabled items are
    /// skipped by keyboard navigation and never become the focus stop.
    pub fn disabled(mut self, disabled: impl IntoReactive<bool>) -> Self {
        self.disabled = Some(disabled.into_reactive());
        self
    }

    /// Marks whether this item is the current selection (e.g. active tab or
    /// checked radio) so Tab enters on it before falling back to the first
    /// enabled item.
    pub fn current(mut self, current: impl IntoReactive<bool>) -> Self {
        self.current = Some(current.into_reactive());
        self
    }

    /// Callback invoked when focus lands on this item under
    /// [`RovingActivation::Automatic`] or when [`RovingMember::activate`] is
    /// called explicitly.
    pub fn on_activate(mut self, f: impl Fn() + 'static) -> Self {
        self.on_activate = Some(Rc::new(f));
        self
    }
}

struct RovingItem {
    id: u64,
    key: String,
    node: ElementRef,
    current: Option<Memo<bool>>,
    disabled: Memo<bool>,
    is_stop: Signal<bool>,
    on_activate: Option<Rc<dyn Fn()>>,
}

impl RovingItem {
    fn is_disabled(&self) -> bool {
        self.disabled.try_get().unwrap_or(true)
    }

    fn is_current(&self) -> bool {
        self.current.is_some_and(|c| c.try_get().unwrap_or(false))
    }
}

struct Inner {
    options: RovingFocusOptions,
    items: Rc<RefCell<Vec<RovingItem>>>,
    next_id: Cell<u64>,
    changed: Signal<u64>,
    focus: Signal<Option<String>>,
    last: Signal<Option<String>>,
    stop: Memo<Option<String>>,
    order: OrderWatch,
}

/// Composable single-tab-stop roving focus group for `nsh-core 0.7.2`.
///
/// - Tracks item order in the live shadow tree via [`nsh_core::element::watch_order`].
/// - Maintains per-item `is_stop` signals so moving focus updates only the item
///   leaving and the item entering (O(1) reactive notifications).
/// - Skips disabled items, supports horizontal/vertical/both orientations,
///   optional wrapping (`looping`), and automatic or manual activation.
#[derive(Clone)]
pub struct RovingFocus(Rc<Inner>);

const ROW_KEYS: &[(&str, RovingStep)] = &[
    ("left", RovingStep::Previous),
    ("right", RovingStep::Next),
    ("home", RovingStep::First),
    ("end", RovingStep::Last),
];

const COLUMN_KEYS: &[(&str, RovingStep)] = &[
    ("up", RovingStep::Previous),
    ("down", RovingStep::Next),
    ("home", RovingStep::First),
    ("end", RovingStep::Last),
];

const BOTH_KEYS: &[(&str, RovingStep)] = &[
    ("left", RovingStep::Previous),
    ("up", RovingStep::Previous),
    ("right", RovingStep::Next),
    ("down", RovingStep::Next),
    ("home", RovingStep::First),
    ("end", RovingStep::Last),
];

impl RovingFocus {
    /// Creates a new [`RovingFocus`] group owned by the current reactive owner.
    ///
    /// Must be called inside an `nsh-core` component tree (where the core's
    /// reactive executor is active so [`watch_order`] can observe tree order).
    pub fn new(options: RovingFocusOptions) -> Self {
        let items = Rc::new(RefCell::new(Vec::<RovingItem>::new()));
        let changed = signal(0u64);
        let focus = signal(None::<String>);
        let last = signal(None::<String>);

        let stop = {
            let items = items.clone();
            computed(move || {
                changed.get();
                let list = items.borrow();
                let is_enabled = |key: &str| {
                    list.iter()
                        .any(|item| item.key == key && !item.is_disabled())
                };

                if let Some(key) = focus.get()
                    && is_enabled(&key)
                {
                    return Some(key);
                }
                if let Some(item) = list.iter().find(|i| i.is_current() && !i.is_disabled()) {
                    return Some(item.key.clone());
                }
                if let Some(key) = last.get()
                    && is_enabled(&key)
                {
                    return Some(key);
                }
                list.iter()
                    .find(|i| !i.is_disabled())
                    .map(|i| i.key.clone())
            })
        };

        // O(1) stop notification: update only the previous stop and next stop.
        {
            let items = items.clone();
            let shown = Cell::new(None::<u64>);
            effect(move || {
                changed.get();
                let next_key = stop.get();
                let next_id = next_key.as_deref().and_then(|key| {
                    items
                        .borrow()
                        .iter()
                        .find(|item| item.key == key)
                        .map(|item| item.id)
                });
                let prev_id = shown.replace(next_id);
                if prev_id == next_id {
                    return;
                }
                let updates: Vec<(Signal<bool>, bool)> = items
                    .borrow()
                    .iter()
                    .filter_map(|item| {
                        let id = Some(item.id);
                        (id == prev_id || id == next_id).then_some((item.is_stop, id == next_id))
                    })
                    .collect();
                for (flag, active) in updates {
                    flag.try_set(active);
                }
            });
        }

        // Subscribe to real shadow-tree order via nsh-core's `watch_order`.
        let order = {
            let listed = items.clone();
            let sorted = items.clone();
            watch_order(
                move || listed.borrow().iter().map(|i| i.node).collect(),
                move |order| {
                    {
                        let mut list = sorted.borrow_mut();
                        let mut taken: Vec<Option<RovingItem>> = list.drain(..).map(Some).collect();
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

        let group = Self(Rc::new(Inner {
            options,
            items,
            next_id: Cell::new(1),
            changed,
            focus,
            last,
            stop,
            order,
        }));

        if options.bind_keys {
            let focused = computed(move || focus.get().is_some());
            let keys = match options.orientation {
                RovingOrientation::Horizontal => ROW_KEYS,
                RovingOrientation::Vertical => COLUMN_KEYS,
                RovingOrientation::Both => BOTH_KEYS,
            };
            let nav = group.clone();
            effect(move || {
                if !focused.get() || try_os().is_none() {
                    return;
                }
                let rtl = options.respect_rtl && layout_rtl();
                for &(keystroke, step) in keys {
                    let nav = nav.clone();
                    let bound = directed_keystroke(keystroke, rtl);
                    on_key_with(
                        &bound,
                        KeyOptions {
                            when: When::NotEditing,
                            repeat: true,
                            for_focus: true,
                            ..Default::default()
                        },
                        move |_| {
                            nav.move_focus(step);
                        },
                    );
                }
            });
        }

        group
    }

    /// Registers an item with this roving focus group for the lifetime of the
    /// current reactive owner.
    pub fn register(
        &self,
        key: impl Into<String>,
        node: ElementRef,
        options: RovingItemOptions,
    ) -> RovingMember {
        let key = key.into();
        let id = self.0.next_id.get();
        self.0.next_id.set(id + 1);

        let disabled = match options.disabled {
            Some(reactive) => computed(move || reactive.get()),
            None => computed(|| false),
        };
        let current = options
            .current
            .map(|reactive| computed(move || reactive.get()));
        let is_stop = signal(false);
        let on_activate = options.on_activate;

        self.0.items.borrow_mut().push(RovingItem {
            id,
            key: key.clone(),
            node,
            current,
            disabled,
            is_stop,
            on_activate: on_activate.clone(),
        });
        self.0.changed.update(|n| *n += 1);
        self.0.order.invalidate();

        let inner = self.0.clone();
        let removed_key = key.clone();
        cleanup(move || {
            inner.items.borrow_mut().retain(|i| i.id != id);
            if untracked(|| inner.focus.try_get()).flatten().as_deref()
                == Some(removed_key.as_str())
            {
                inner.focus.try_set(None);
            }
            if untracked(|| inner.last.try_get()).flatten().as_deref() == Some(removed_key.as_str())
            {
                inner.last.try_set(None);
            }
            if let Some(n) = untracked(|| inner.changed.try_get()) {
                inner.changed.try_set(n + 1);
            }
        });

        RovingMember {
            key,
            node,
            is_stop,
            disabled,
            focus: self.0.focus,
            last: self.0.last,
            on_activate,
        }
    }

    /// Moves focus by `step` across enabled items in current tree order.
    ///
    /// Updates the tab stop before calling [`ElementRef::focus()`] so the
    /// target element is focusable in the same commit batch. Under
    /// [`RovingActivation::Automatic`], also invokes the item's `on_activate`.
    pub fn move_focus(&self, step: RovingStep) -> Option<String> {
        let target = {
            let items = self.0.items.borrow();
            let enabled: Vec<usize> = (0..items.len())
                .filter(|&idx| !untracked(|| items[idx].is_disabled()))
                .collect();
            let (&first, &last) = (enabled.first()?, enabled.last()?);

            let current_focused = self.0.focus.get_untracked();
            let anchor_key = current_focused
                .as_deref()
                .or_else(|| {
                    // Use current stop when no item has reported focus yet.
                    let _ = &items;
                    None
                })
                .map(str::to_string)
                .or_else(|| untracked(|| self.0.stop.try_get()).flatten());

            let from = anchor_key
                .as_deref()
                .and_then(|key| enabled.iter().position(|&idx| items[idx].key == key));

            let target_idx = match (step, from) {
                (RovingStep::First, _) | (RovingStep::Next, None) => first,
                (RovingStep::Last, _) | (RovingStep::Previous, None) => last,
                (RovingStep::Next, Some(pos)) => {
                    if self.0.options.looping {
                        enabled[(pos + 1) % enabled.len()]
                    } else {
                        enabled[(pos + 1).min(enabled.len() - 1)]
                    }
                }
                (RovingStep::Previous, Some(pos)) => {
                    if self.0.options.looping {
                        enabled[(pos + enabled.len() - 1) % enabled.len()]
                    } else {
                        enabled[pos.saturating_sub(1)]
                    }
                }
            };

            let item = &items[target_idx];
            if !self.0.options.looping
                && current_focused.as_deref() == Some(item.key.as_str())
                && from.is_some_and(|pos| enabled[pos] == target_idx)
            {
                return Some(item.key.clone());
            }

            (item.key.clone(), item.node, item.on_activate.clone())
        };

        let (key, node, on_activate) = target;
        batch(|| {
            self.0.focus.set(Some(key.clone()));
            self.0.last.set(Some(key.clone()));
        });
        node.focus();
        if self.0.options.activation == RovingActivation::Automatic
            && let Some(activate) = on_activate
        {
            activate();
        }
        Some(key)
    }

    /// Programmatically focuses an enabled item by its `key`.
    pub fn focus_key(&self, key: &str) -> bool {
        let target = {
            let items = self.0.items.borrow();
            items
                .iter()
                .find(|item| item.key == key && !untracked(|| item.is_disabled()))
                .map(|item| (item.key.clone(), item.node, item.on_activate.clone()))
        };
        let Some((key, node, on_activate)) = target else {
            return false;
        };
        batch(|| {
            self.0.focus.set(Some(key.clone()));
            self.0.last.set(Some(key));
        });
        node.focus();
        if self.0.options.activation == RovingActivation::Automatic
            && let Some(activate) = on_activate
        {
            activate();
        }
        true
    }

    /// Handles a key name (`"left"`/`"ArrowLeft"`, `"right"`/`"ArrowRight"`,
    /// `"up"`/`"ArrowUp"`, `"down"`/`"ArrowDown"`, `"home"`/`"Home"`,
    /// `"end"`/`"End"`) respecting [`RovingOrientation`] and LTR/RTL direction.
    ///
    /// Returns `true` if the key matched this group's orientation.
    pub fn handle_key(&self, key: &str) -> bool {
        let rtl = self.0.options.respect_rtl && try_os().is_some() && layout_rtl();
        self.handle_key_with_rtl(key, rtl)
    }

    /// Like [`Self::handle_key`] with an explicit `rtl` flag.
    pub fn handle_key_with_rtl(&self, key: &str, rtl: bool) -> bool {
        let step = match (self.0.options.orientation, key) {
            (_, "home" | "Home") => Some(RovingStep::First),
            (_, "end" | "End") => Some(RovingStep::Last),
            (RovingOrientation::Horizontal | RovingOrientation::Both, "left" | "ArrowLeft") => {
                Some(if rtl {
                    RovingStep::Next
                } else {
                    RovingStep::Previous
                })
            }
            (RovingOrientation::Horizontal | RovingOrientation::Both, "right" | "ArrowRight") => {
                Some(if rtl {
                    RovingStep::Previous
                } else {
                    RovingStep::Next
                })
            }
            (RovingOrientation::Vertical | RovingOrientation::Both, "up" | "ArrowUp") => {
                Some(RovingStep::Previous)
            }
            (RovingOrientation::Vertical | RovingOrientation::Both, "down" | "ArrowDown") => {
                Some(RovingStep::Next)
            }
            _ => None,
        };

        if let Some(step) = step {
            self.move_focus(step);
            true
        } else {
            false
        }
    }

    /// Returns the key of the current tab stop (subscribes reactively).
    pub fn active_stop(&self) -> Option<String> {
        self.0.stop.get()
    }

    /// Returns the key of the currently focused item, if any (subscribes reactively).
    pub fn focused_key(&self) -> Option<String> {
        self.0.focus.get()
    }

    /// Returns the keys of all registered items in their current shadow-tree order.
    pub fn ordered_keys(&self) -> Vec<String> {
        self.0.changed.get();
        self.0
            .items
            .borrow()
            .iter()
            .map(|item| item.key.clone())
            .collect()
    }

    /// Invalidates the underlying [`OrderWatch`] so `nsh-core` re-evaluates
    /// tree order at the end of the current commit round.
    pub fn invalidate_order(&self) {
        self.0.order.invalidate();
    }
}

/// An item's handle inside a [`RovingFocus`] group.
#[derive(Clone)]
pub struct RovingMember {
    key: String,
    node: ElementRef,
    is_stop: Signal<bool>,
    disabled: Memo<bool>,
    focus: Signal<Option<String>>,
    last: Signal<Option<String>>,
    on_activate: Option<Rc<dyn Fn()>>,
}

impl RovingMember {
    /// Returns this item's key.
    pub fn key(&self) -> &str {
        &self.key
    }

    /// Returns this item's [`ElementRef`].
    pub fn node(&self) -> ElementRef {
        self.node
    }

    /// Whether this item is currently the group's single keyboard tab stop
    /// (O(1) reactive read).
    pub fn is_stop(&self) -> bool {
        self.is_stop.get()
    }

    /// Whether this item currently has keyboard focus.
    pub fn is_focused(&self) -> bool {
        self.focus.get().as_deref() == Some(self.key.as_str())
    }

    /// Reports that keyboard focus arrived on this item (`on_focus`).
    pub fn focused(&self) {
        if untracked(|| self.disabled.try_get()).unwrap_or(true) {
            return;
        }
        batch(|| {
            self.focus.try_set(Some(self.key.clone()));
            self.last.try_set(Some(self.key.clone()));
        });
    }

    /// Reports that keyboard focus left this item (`on_blur`).
    pub fn blurred(&self) {
        if untracked(|| self.focus.try_get()).flatten().as_deref() == Some(self.key.as_str()) {
            self.focus.try_set(None);
        }
    }

    /// Explicitly invokes this item's `on_activate` callback when enabled.
    pub fn activate(&self) {
        if untracked(|| self.disabled.try_get()).unwrap_or(true) {
            return;
        }
        if let Some(activate) = &self.on_activate {
            activate();
        }
    }

    /// Handles keyboard activation keys (`"enter"`/`"Enter"`/`"Return"`,
    /// `"space"`/`"Space"`/`" "`) when this member currently has keyboard focus
    /// and an `on_activate` callback is registered.
    pub fn handle_key(&self, key: &str) -> bool {
        if self.on_activate.is_none() || !untracked(|| self.is_focused()) {
            return false;
        }
        match key {
            "enter" | "Enter" | "Return" | "space" | "Space" | " " => {
                self.activate();
                true
            }
            _ => false,
        }
    }

    /// Attaches `element_ref`, `focusable`, `on_focus`, `on_blur`, and built-in
    /// `Enter`/`Space` keyboard activation (respecting [`When::NotEditing`]) to an
    /// `nsh-core` [`Interactive`] view in one step.
    pub fn bind<V: Interactive>(&self, view: V) -> V {
        let stop = self.clone();
        let on_focus = self.clone();
        let on_blur = self.clone();
        if self.on_activate.is_some() {
            let member = self.clone();
            effect(move || {
                if !member.is_focused() || try_os().is_none() {
                    return;
                }
                for keystroke in ["enter", "space"] {
                    let act = member.clone();
                    on_key_with(
                        keystroke,
                        KeyOptions {
                            when: When::NotEditing,
                            repeat: false,
                            for_focus: true,
                            ..Default::default()
                        },
                        move |_| {
                            act.activate();
                        },
                    );
                }
            });
        }
        view.element_ref(&self.node)
            .focusable(move || stop.is_stop())
            .on_focus(move || on_focus.focused())
            .on_blur(move || on_blur.blurred())
    }
}

/// Provides a [`RovingFocus`] group in `nsh-core`'s ambient context.
pub fn provide_roving_focus(group: RovingFocus) {
    provide_context(group);
}

/// Looks up the enclosing [`RovingFocus`] group from ambient context, if any.
pub fn use_roving_focus() -> Option<RovingFocus> {
    use_context::<RovingFocus>()
}

fn directed_keystroke(keystroke: &str, rtl: bool) -> Cow<'_, str> {
    if !rtl {
        return Cow::Borrowed(keystroke);
    }
    match keystroke {
        "left" => Cow::Borrowed("right"),
        "right" => Cow::Borrowed("left"),
        _ => Cow::Borrowed(keystroke),
    }
}
