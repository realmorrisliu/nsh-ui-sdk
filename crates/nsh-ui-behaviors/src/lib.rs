//! Pure-Rust headless UI interaction behaviors for `nsh-ui-sdk`.
//!
//! This crate intentionally has **zero** UI framework or `nsh-core` dependencies
//! so every state machine can be composed cleanly across desktop, mobile, TUI,
//! and headless test harnesses.

#![forbid(unsafe_code)]

pub mod autocomplete;
pub mod details;
pub mod fuzzy;
pub mod hover_intent;
pub mod listbox;
pub mod loading_gate;
pub mod popup;
pub mod reorder;
pub mod scrub;
pub mod selection;
pub mod shortcut;
pub mod spatial;
pub mod splitter;
pub mod toast;
pub mod typeahead;
pub mod undo_stack;

pub use autocomplete::{
    AutocompleteAccept, AutocompleteItem, TriggerAutocomplete, TriggerConfig, TriggerSpan,
};
pub use details::{
    ChangeDetails, ChangeOptions, ChangeSource, current_source, is_dismissal, resolve_source,
    with_source,
};
pub use fuzzy::{FuzzyMatch, fuzzy_filter, fuzzy_score};
pub use hover_intent::{
    CascadeHoverAction, CascadeMenuConfig, CascadeMenuIntent, DEFAULT_CARD_WARMUP_DELAY_MS,
    DEFAULT_CASCADE_CLOSE_DELAY_MS, DEFAULT_CASCADE_DWELL_CEILING_MS,
    DEFAULT_CASCADE_OPEN_DELAY_MS, DEFAULT_COOLDOWN_MS, DEFAULT_GRACE_PERIOD_MS,
    DEFAULT_PREVIEW_WARMUP_DELAY_MS, DEFAULT_WARMUP_DELAY_MS, HoverGroupAction, HoverGroupConfig,
    HoverGroupIntent, HoverSizeTier, LARGE_PREVIEW_GRACE_PERIOD_MS, Point2D, SubmenuBounds,
    SubmenuSide, point_in_safe_triangle, point_in_triangle,
};
pub use listbox::{ListboxConfig, ListboxEngine, ListboxFocusMode, ListboxItem, ListboxMove};
pub use loading_gate::{
    DEFAULT_LOADING_DELAY_MS, DEFAULT_LOADING_MIN_HOLD_MS, LoadingGate, LoadingGateConfig,
    LoadingPhase,
};
pub use popup::{
    CursorSide, CursorTooltipConfig, CursorTooltipPosition, DEFAULT_ANCHOR_OFFSET,
    DEFAULT_CURSOR_HYSTERESIS, DEFAULT_VIEWPORT_INSET, DismissedLayer, LayerDismissReason,
    LayerStack, OpenChangeReason, PopupAlign, PopupPlacement, PopupPosition, PopupPositionInput,
    PopupPresence, PopupRect, PopupSide, PopupSize, PopupState, PopupTransition, ViewportInsets,
    compute_cursor_tooltip_position, compute_popup_position, is_anchor_occluded_by_fixed_bars,
};
pub use reorder::{
    CARD_RIPPLE_BASE_DISPLACEMENT, DEFAULT_RIPPLE_BASE_DISPLACEMENT, DEFAULT_RIPPLE_DECAY,
    DEFAULT_RIPPLE_STAGGER_MS, DragDeltaOptions, Reorder, ReorderAxis, ReorderCommit, ReorderDraft,
    ReorderReason, RippleConfig, RippleOffset, array_move, compute_drag_delta,
    compute_list_ripples, compute_neighbor_ripple, drop_index, ripple_delay_ms,
    ripple_displacement,
};
pub use scrub::{ScrubCommit, ScrubConfig, ScrubController, ScrubState};
pub use selection::{ExtendOptions, SelectionMode, SelectionModel};
pub use shortcut::{
    ShortcutBinding, ShortcutChord, ShortcutContext, ShortcutDisplayEntry, ShortcutModifiers,
    ShortcutRegistry, ShortcutScope, ShortcutWhen,
};
pub use spatial::{
    SpatialCandidate, SpatialDirection, SpatialRect, nearest_in_direction, spatial_move,
};
pub use splitter::{SplitterBehavior, SplitterConfig, SplitterOrientation};
pub use toast::{
    DEFAULT_MAX_TOASTS, ToastEnqueueOutcome, ToastItem, ToastOrigin, ToastQueue, ToastSeverity,
};
pub use typeahead::{
    DEFAULT_TYPEAHEAD_TIMEOUT, Typeahead, TypeaheadItem, is_typeahead_char, is_typeahead_key,
};
pub use undo_stack::{DEFAULT_MAX_HISTORY, UndoStack};
