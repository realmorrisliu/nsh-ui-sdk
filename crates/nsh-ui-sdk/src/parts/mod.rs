//! Composable Headless Parts for custom-styled `nsh_core::view()` applications.
//!
//! Each `use_*_parts` hook is the single source of truth connecting:
//! - Semantic `AgentRegistry` control registration (`auto_observe: true` by default)
//! - Ambient `PartsStore` publishing (`use_part::<T>(id)`)
//! - Two-way state synchronization (`ChangeSource::Pointer` from UI events, `ChangeSource::Agent` from `act`)
//! - Native accessibility props (`role`, `label`, `accessibility_state`, `accessibility_orientation`)
//! - Native keyboard navigation (`RovingFocus` + `FocusScopeHandle` + `AgentLayerStack`)
//!
//! Instead of maintaining a parallel shadow registration file alongside custom views,
//! create the parts controller once in the owning component and bind `.bind_*()` onto
//! the actual rendered `View` / `Input` nodes.

mod autocomplete;
mod button;
mod combobox;
mod command_palette;
mod dialog;
mod disclosure;
mod hierarchy;
mod input;
mod list;
mod menu;
mod overlay;
mod range;
mod select;
mod shortcut;
mod sortable_list;
mod split_pane;
mod status;
mod switch;
mod table;
mod tabs;
#[cfg(test)]
mod tests;
mod toast;

pub use autocomplete::{AutocompleteParts, AutocompletePartsConfig, use_autocomplete_parts};
pub use button::{ButtonParts, ButtonPartsConfig, DEFAULT_DOUBLE_PRESS_WINDOW, use_button_parts};
pub use combobox::{ComboboxParts, ComboboxPartsConfig, use_combobox_parts};
pub use command_palette::{
    CommandPaletteItem, CommandPaletteParts, CommandPalettePartsConfig, use_command_palette_parts,
};
pub use dialog::{DialogParts, DialogPartsConfig, use_dialog_parts};
pub use disclosure::{DisclosureParts, DisclosurePartsConfig, use_disclosure_parts};
pub use hierarchy::{
    AccordionParts, AccordionPartsConfig, TreeNode, TreeParts, TreePartsConfig,
    use_accordion_parts, use_tree_parts,
};
pub use input::{InputParts, InputPartsConfig, use_input_parts};
pub use list::{ListParts, ListPartsConfig, use_list_parts};
pub use menu::{
    ClampedMenuPosition, ContextMenuParts, ContextMenuPartsConfig, MenuItem, MenuParts,
    MenuPartsConfig, MenuPlacement, MenuRect, clamp_context_menu_position, clamp_menu_position,
    use_context_menu_parts, use_menu_parts,
};
pub use overlay::{
    PopoverParts, PopoverPartsConfig, TooltipParts, TooltipPartsConfig, use_popover_parts,
    use_tooltip_parts,
};
pub use range::{
    NumberFieldParts, RangePartsConfig, SliderDragCommit, SliderOrientation, SliderParts,
    clamp_and_snap, use_number_field_parts, use_slider_parts,
};
pub use select::{SelectParts, SelectPartsConfig, use_select_parts};
pub use shortcut::{
    ShortcutRegistryHandle, provide_shortcut_registry, use_modal_shortcut_pause,
    use_shortcut_registry, use_shortcut_scope,
};
pub use sortable_list::{SortableListParts, SortableListPartsConfig, use_sortable_list_parts};
pub use split_pane::{SplitPaneParts, SplitPanePartsConfig, use_split_pane_parts};
pub use status::{StatusParts, StatusPartsConfig, use_status_parts};
pub use switch::{SwitchParts, SwitchPartsConfig, use_switch_parts};
pub use table::{SortDirection, TableParts, TablePartsConfig, TableRowMeta, use_table_parts};
pub use tabs::{TabsParts, TabsPartsConfig, use_tabs_parts};
pub use toast::{
    BannerParts, BannerPartsConfig, ToastParts, ToastPartsConfig, use_banner_parts, use_toast_parts,
};

use std::collections::BTreeMap;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use nsh_core::Checked;
use nsh_core::geometry::Axis;
use nsh_core::prelude::{
    AccessibilityRole, AccessibilityState, Accessible, Element, ElementRef, Interactive,
    SharedString, Signal, element_ref, untracked,
};
use nsh_ui_agent::{
    ActionContext, ActionOutcome, AgentChoice, AgentItem, ChangeSource as AgentChangeSource,
    ComponentDescriptor, OffPageDescriptor, REDACTED, with_source as with_agent_source,
};
use serde_json::Value;

use crate::agent::{AgentControlHandle, AgentScope, register_control, with_agent_scope};
use crate::focus::{FocusScopeHandle, FocusScopeOptions, provide_focus_scope, use_focus_scope};
use crate::parts_store::register_part_handle;
use crate::roving::{
    RovingActivation, RovingFocus, RovingFocusOptions, RovingItemOptions, RovingOrientation,
    provide_roving_focus,
};

pub(super) type BoolPredicate = Arc<dyn Fn() -> bool + Send + Sync>;
pub(super) type ItemsProvider = Arc<dyn Fn() -> Vec<AgentItem> + Send + Sync>;
pub(super) type TextProvider = Arc<dyn Fn() -> Vec<String> + Send + Sync>;
pub(super) type ExtraStateProvider = Arc<dyn Fn() -> BTreeMap<String, Value> + Send + Sync>;
pub(super) type StringGetter = Arc<dyn Fn() -> String + Send + Sync>;
pub(super) type StringOptGetter = Arc<dyn Fn() -> Option<String> + Send + Sync>;
pub(super) type StringSetter = Arc<dyn Fn(&str) -> Result<(), String> + Send + Sync>;
pub(super) type StringBeforeHook = Arc<dyn Fn(&str) -> bool + Send + Sync>;
pub(super) type BoolGetter = Arc<dyn Fn() -> bool + Send + Sync>;
pub(super) type BoolSetter = Arc<dyn Fn(bool) -> Result<(), String> + Send + Sync>;
pub(super) type BoolBeforeHook = Arc<dyn Fn(bool) -> bool + Send + Sync>;
pub(super) type ActionRunner = Arc<dyn Fn(&[Value]) -> ActionOutcome + Send + Sync>;
pub(super) type ContextActionRunner =
    Arc<dyn Fn(&ActionContext, &[Value]) -> ActionOutcome + Send + Sync>;

/// Conversion into a reactive boolean getter accepted by overlay/dialog/menu parts configs.
///
/// Implemented for both `Signal<bool>` (preserving backwards compatibility) and arbitrary
/// `Fn() -> bool + Send + Sync + 'static` closures (e.g. `move || active.get().is_some()`).
pub trait IntoBoolGetter {
    fn into_bool_getter(self) -> (Option<Signal<bool>>, BoolGetter);
}

impl IntoBoolGetter for bool {
    fn into_bool_getter(self) -> (Option<Signal<bool>>, BoolGetter) {
        (None, Arc::new(move || self))
    }
}

impl IntoBoolGetter for Signal<bool> {
    fn into_bool_getter(self) -> (Option<Signal<bool>>, BoolGetter) {
        (
            Some(self),
            Arc::new(move || self.try_get().unwrap_or(false)),
        )
    }
}

impl<F> IntoBoolGetter for F
where
    F: Fn() -> bool + Send + Sync + 'static,
{
    fn into_bool_getter(self) -> (Option<Signal<bool>>, BoolGetter) {
        (None, Arc::new(self))
    }
}

/// Conversion into `Result<(), String>` for setter closures that may return either `()`
/// or `Result<(), String>`.
pub trait IntoSetResult {
    fn into_set_result(self) -> Result<(), String>;
}

impl IntoSetResult for () {
    fn into_set_result(self) -> Result<(), String> {
        Ok(())
    }
}

impl IntoSetResult for Result<(), String> {
    fn into_set_result(self) -> Result<(), String> {
        self
    }
}

/// Resolves a reactive `Signal<bool>` for `AgentLayerStack` / `FocusScopeHandle` from either
/// a direct `Signal<bool>` or a closure getter (syncing via an internal `effect` when closure-backed).
pub(super) fn resolve_open_signal(
    open_signal: Option<Signal<bool>>,
    get_open: &BoolGetter,
) -> (Signal<bool>, bool) {
    if let Some(sig) = open_signal {
        return (sig, false);
    }
    let initial = untracked(|| (get_open)());
    let sig = nsh_core::prelude::signal(initial);
    let getter = Arc::clone(get_open);
    nsh_core::prelude::effect(move || {
        let next = getter();
        let _ = sig.try_set(next);
    });
    (sig, true)
}

pub(super) fn outcome_from_result(res: Result<(), String>) -> ActionOutcome {
    match res {
        Ok(()) => ActionOutcome::Ok,
        Err(msg) => ActionOutcome::Error(msg),
    }
}

/// Subscribes reactive `pending_fn` / `error_fn` providers to emit normalized
/// `pending` and `error` `ObservedChange` events whenever their backing signals change,
/// deduplicated against action-diff publications and bound to the original registration.
pub(super) fn attach_status_observers(
    handle: &Option<AgentControlHandle>,
    pending_fn: Option<BoolPredicate>,
    error_fn: Option<StringOptGetter>,
) {
    let Some(handle) = handle else {
        return;
    };
    if pending_fn.is_none() && error_fn.is_none() {
        return;
    }

    struct ResetFlag<'a>(&'a AtomicBool);
    impl Drop for ResetFlag<'_> {
        fn drop(&mut self) {
            self.0.store(false, Ordering::Release);
        }
    }

    let last_pending: Arc<Mutex<Option<bool>>> = Arc::new(Mutex::new(None));
    let last_error: Arc<Mutex<Option<Option<String>>>> = Arc::new(Mutex::new(None));
    let in_managed_emit = Arc::new(AtomicBool::new(false));
    let ext_pending_redacted = Arc::new(AtomicBool::new(false));
    let ext_error_redacted = Arc::new(AtomicBool::new(false));

    // Watch published `pending` / `error` transitions on this registration so reactive
    // effects never duplicate transitions already emitted by an action diff.
    {
        let obs_handle = handle.clone();
        let obs_pending = Arc::clone(&last_pending);
        let obs_error = Arc::clone(&last_error);
        let obs_managed = Arc::clone(&in_managed_emit);
        let obs_pending_redacted = Arc::clone(&ext_pending_redacted);
        let obs_error_redacted = Arc::clone(&ext_error_redacted);
        let obs_guard = handle.registry().observe(
            move |change| {
                if obs_managed.load(Ordering::Acquire) || !obs_handle.is_live() {
                    return;
                }
                if change.key == "pending" {
                    if change.value == Value::String(REDACTED.to_string()) {
                        obs_pending_redacted.store(true, Ordering::Release);
                    } else if let Some(b) = change.value.as_bool() {
                        *obs_pending.lock().unwrap_or_else(|e| e.into_inner()) = Some(b);
                        obs_pending_redacted.store(false, Ordering::Release);
                    }
                } else if change.key == "error" {
                    if change.value == Value::String(REDACTED.to_string()) {
                        obs_error_redacted.store(true, Ordering::Release);
                    } else {
                        let norm = change
                            .value
                            .as_str()
                            .filter(|s| !s.is_empty())
                            .map(str::to_string);
                        *obs_error.lock().unwrap_or_else(|e| e.into_inner()) = Some(norm);
                        obs_error_redacted.store(false, Ordering::Release);
                    }
                }
            },
            nsh_ui_agent::ObserveOptions {
                r#ref: Some(handle.ref_id().to_string()),
                ..Default::default()
            },
        );
        nsh_core::prelude::cleanup(move || drop(obs_guard));
    }

    if let Some(pf) = pending_fn {
        let h = handle.clone();
        let last = Arc::clone(&last_pending);
        let managed = Arc::clone(&in_managed_emit);
        let redacted_flag = Arc::clone(&ext_pending_redacted);
        nsh_core::prelude::effect(move || {
            let next = pf();
            if !h.is_live() {
                return;
            }
            let prior = {
                let mut slot = last.lock().unwrap_or_else(|e| e.into_inner());
                match *slot {
                    None => {
                        *slot = Some(next);
                        return;
                    }
                    Some(existing) if existing == next => {
                        redacted_flag.store(false, Ordering::Release);
                        return;
                    }
                    Some(existing) => {
                        *slot = Some(next);
                        Some(existing)
                    }
                }
            };
            if redacted_flag.swap(false, Ordering::AcqRel) {
                return;
            }
            if let Some(prev) = prior {
                let source = nsh_ui_agent::current_change_source()
                    .unwrap_or(AgentChangeSource::Programmatic);
                let reason = if source == AgentChangeSource::Agent {
                    "agent-action"
                } else {
                    "status-change"
                };
                managed.store(true, Ordering::Release);
                let _reset = ResetFlag(&managed);
                h.emit_change_if_live(
                    "pending",
                    Value::Bool(next),
                    Value::Bool(prev),
                    reason,
                    source,
                );
            }
        });
    }
    if let Some(ef) = error_fn {
        let h = handle.clone();
        let last = Arc::clone(&last_error);
        let managed = Arc::clone(&in_managed_emit);
        let redacted_flag = Arc::clone(&ext_error_redacted);
        nsh_core::prelude::effect(move || {
            let next = ef().filter(|s| !s.is_empty());
            if !h.is_live() {
                return;
            }
            let prior = {
                let mut slot = last.lock().unwrap_or_else(|e| e.into_inner());
                match slot.as_ref() {
                    None => {
                        *slot = Some(next);
                        return;
                    }
                    Some(existing) if *existing == next => {
                        redacted_flag.store(false, Ordering::Release);
                        return;
                    }
                    Some(_) => slot.replace(next.clone()),
                }
            };
            if redacted_flag.swap(false, Ordering::AcqRel) {
                return;
            }
            if let Some(prev) = prior {
                let source = nsh_ui_agent::current_change_source()
                    .unwrap_or(AgentChangeSource::Programmatic);
                let reason = if source == AgentChangeSource::Agent {
                    "agent-action"
                } else {
                    "status-change"
                };
                managed.store(true, Ordering::Release);
                let _reset = ResetFlag(&managed);
                h.emit_change_if_live(
                    "error",
                    next.map(Value::String).unwrap_or(Value::Null),
                    prev.map(Value::String).unwrap_or(Value::Null),
                    reason,
                    source,
                );
            }
        });
    }
}

pub(super) fn validate_closed_item(
    items: &[AgentItem],
    candidate: &str,
) -> Result<String, ActionOutcome> {
    let Some(matched) = items
        .iter()
        .find(|item| item.value.eq_ignore_ascii_case(candidate))
    else {
        return Err(ActionOutcome::Error(format!("invalid-option:{candidate}")));
    };
    if matched.is_disabled() {
        return Err(ActionOutcome::Error(format!(
            "disabled-option:{}",
            matched.value
        )));
    }
    Ok(matched.value.clone())
}

pub(super) fn axis_for_orientation(orientation: RovingOrientation) -> Option<Axis> {
    match orientation {
        RovingOrientation::Horizontal => Some(Axis::Horizontal),
        RovingOrientation::Vertical => Some(Axis::Vertical),
        RovingOrientation::Both => None,
    }
}

pub(super) fn scope_for(section: Option<&str>, reveal_by: Option<&(String, Value)>) -> AgentScope {
    let mut scope = AgentScope::new();
    if let Some(sec) = section {
        scope = scope.with_section(sec.to_string());
    }
    if let Some((revealer, val)) = reveal_by {
        scope = scope.reveal_by(revealer.clone(), val.clone());
    }
    scope
}

pub(super) fn emit_user_diff(
    handle: &Option<AgentControlHandle>,
    key: &str,
    previous: Value,
    next: Value,
) {
    if previous != next
        && let Some(h) = handle
    {
        h.emit_change(
            key,
            next,
            previous,
            "user-press",
            AgentChangeSource::Pointer,
        );
    }
}

pub(super) fn lazy_element_ref(slot: &Arc<Mutex<Option<ElementRef>>>) -> ElementRef {
    let mut guard = slot.lock().unwrap_or_else(|e| e.into_inner());
    *guard.get_or_insert_with(element_ref)
}

static NEXT_TEST_ID_BINDING_TOKEN: AtomicU64 = AtomicU64::new(1);

#[derive(Default)]
pub(super) struct TestIdBindingState {
    custom_test_id: Option<String>,
    mounted: Vec<(u64, String)>,
}

pub(super) type TestIdBindingSlot = Arc<Mutex<TestIdBindingState>>;

pub(super) fn new_test_id_slot() -> TestIdBindingSlot {
    Arc::new(Mutex::new(TestIdBindingState::default()))
}

pub(super) fn set_custom_test_id(slot: &TestIdBindingSlot, test_id: &str) {
    let trimmed = test_id.trim();
    slot.lock()
        .unwrap_or_else(|e| e.into_inner())
        .custom_test_id = (!trimmed.is_empty()).then(|| trimmed.to_string());
}

pub(super) fn effective_test_id_for(slot: &TestIdBindingSlot, fallback_id: &str) -> String {
    slot.lock()
        .unwrap_or_else(|e| e.into_inner())
        .custom_test_id
        .clone()
        .unwrap_or_else(|| fallback_id.trim().to_string())
}

/// Ref-counted RAII guard held inside a bound native element's reactive attribute closure
/// so semantic `testId` publication activates ONLY once the view mounts (first reactive
/// attribute evaluation by `nsh-core`) and withdraws automatically on unmount/drop — never
/// advertising a dangling `testId` for prebuilt unmounted or unmounted views.
pub(super) struct TestIdBindingGuard {
    slot: TestIdBindingSlot,
    token: u64,
    test_id: String,
    mounted: AtomicBool,
}

impl TestIdBindingGuard {
    pub(super) fn acquire(slot: &TestIdBindingSlot, test_id: &str) -> Self {
        let token = NEXT_TEST_ID_BINDING_TOKEN.fetch_add(1, Ordering::Relaxed);
        Self {
            slot: Arc::clone(slot),
            token,
            test_id: test_id.trim().to_string(),
            mounted: AtomicBool::new(false),
        }
    }

    pub(super) fn mark_mounted(&self) {
        if !self.test_id.is_empty() && !self.mounted.swap(true, Ordering::Relaxed) {
            self.slot
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .mounted
                .push((self.token, self.test_id.clone()));
        }
    }
}

impl Drop for TestIdBindingGuard {
    fn drop(&mut self) {
        if self.mounted.load(Ordering::Relaxed) {
            self.slot
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .mounted
                .retain(|(t, _)| *t != self.token);
        }
    }
}

pub(super) fn test_id_provider(
    slot: &TestIdBindingSlot,
) -> impl Fn() -> Option<String> + Send + Sync + 'static {
    let slot = Arc::clone(slot);
    move || {
        slot.lock()
            .unwrap_or_else(|e| e.into_inner())
            .mounted
            .last()
            .map(|(_, id)| id.clone())
    }
}
