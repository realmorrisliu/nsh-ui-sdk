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

mod button;
mod combobox;
mod dialog;
mod disclosure;
mod input;
mod list;
mod select;
mod status;
mod switch;
mod tabs;

pub use button::{ButtonParts, ButtonPartsConfig, use_button_parts};
pub use combobox::{ComboboxParts, ComboboxPartsConfig, use_combobox_parts};
pub use dialog::{DialogParts, DialogPartsConfig, use_dialog_parts};
pub use disclosure::{DisclosureParts, DisclosurePartsConfig, use_disclosure_parts};
pub use input::{InputParts, InputPartsConfig, use_input_parts};
pub use list::{ListParts, ListPartsConfig, use_list_parts};
pub use select::{SelectParts, SelectPartsConfig, use_select_parts};
pub use status::{StatusParts, StatusPartsConfig, use_status_parts};
pub use switch::{SwitchParts, SwitchPartsConfig, use_switch_parts};
pub use tabs::{TabsParts, TabsPartsConfig, use_tabs_parts};

use std::collections::BTreeMap;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use nsh_core::Checked;
use nsh_core::geometry::Axis;
use nsh_core::prelude::{
    AccessibilityRole, AccessibilityState, Accessible, ElementRef, Interactive, SharedString,
    Signal, element_ref, untracked,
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

pub(super) fn outcome_from_result(res: Result<(), String>) -> ActionOutcome {
    match res {
        Ok(()) => ActionOutcome::Ok,
        Err(msg) => ActionOutcome::Error(msg),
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

/// Ref-counted RAII guard held inside a bound native element's reactive attribute closure
/// so semantic `testId` publication tracks the exact mount/unmount lifetime of the native
/// view (never advertising a dangling `testId` after conditional unmount or drop).
pub(super) struct TestIdBindingGuard(Arc<AtomicUsize>);

impl TestIdBindingGuard {
    pub(super) fn acquire(count: &Arc<AtomicUsize>) -> Self {
        count.fetch_add(1, Ordering::Relaxed);
        Self(Arc::clone(count))
    }
}

impl Drop for TestIdBindingGuard {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::Relaxed);
    }
}

pub(super) fn test_id_provider(
    count: &Arc<AtomicUsize>,
    id: String,
) -> impl Fn() -> Option<String> + Send + Sync + 'static {
    let count = Arc::clone(count);
    move || (count.load(Ordering::Relaxed) > 0).then(|| id.clone())
}
