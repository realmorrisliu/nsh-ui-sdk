//! Pure-Rust headless UI interaction behaviors for `nsh-ui-sdk`.
//!
//! This crate intentionally has **zero** UI framework or `nsh-core` dependencies
//! so every state machine can be composed cleanly across desktop, mobile, TUI,
//! and headless test harnesses.

#![forbid(unsafe_code)]

pub mod autocomplete;
pub mod details;
pub mod fuzzy;
pub mod listbox;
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
pub use listbox::{ListboxConfig, ListboxEngine, ListboxFocusMode, ListboxItem, ListboxMove};
pub use popup::{
    DismissedLayer, LayerDismissReason, LayerStack, OpenChangeReason, PopupPresence, PopupState,
    PopupTransition,
};
pub use reorder::{
    DragDeltaOptions, Reorder, ReorderAxis, ReorderCommit, ReorderDraft, ReorderReason, array_move,
    compute_drag_delta, drop_index,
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
pub use toast::{DEFAULT_MAX_TOASTS, ToastEnqueueOutcome, ToastItem, ToastQueue, ToastSeverity};
pub use typeahead::{
    DEFAULT_TYPEAHEAD_TIMEOUT, Typeahead, TypeaheadItem, is_typeahead_char, is_typeahead_key,
};
pub use undo_stack::{DEFAULT_MAX_HISTORY, UndoStack};
