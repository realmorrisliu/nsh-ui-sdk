//! Headless UI and semantic agent controls for Native Shell apps.
//!
//! This crate connects the UI-agnostic [`nsh_ui_agent`] semantic Agent Bridge
//! (`nsh-agent/0.3`) and [`nsh_ui_behaviors`] state machines to `nsh-core`'s
//! reactive runtime:
//!
//! - **Root bootstrap & fail-closed IPC**: [`use_agent_root`],
//!   [`dispatch_ipc_request`], and [`fail_closed_confirm_policy`].
//! - **Composable Headless Parts** ([`parts`]) — each
//!   uniting accessibility props, native [`RovingFocus`]/[`FocusScopeHandle`],
//!   `ChangeSource::Pointer` auto-observation, and ambient lookup via
//!   [`use_part`] / [`use_part_in`].
//! - **Declarative `offPage` scoping**: [`use_revealed_scope`] and
//!   [`use_revealed_scope_unit`] keep dynamic overlays/subtrees synchronized with
//!   reactive signals, `AgentRegistry::on_settle`, and lazy first-read flushes in
//!   [`use_part_in`].
//! - **Bespoke domain escape hatch**: [`register_control`] /
//!   [`register_control_in`] paired with [`AgentScope`] (`with_agent_scope`).

#![forbid(unsafe_code)]

pub mod agent;
#[cfg(feature = "base")]
pub mod base;
pub mod behaviors;
#[cfg(feature = "ely")]
pub mod ely;
pub mod focus;
pub mod inspection;
#[cfg(all(feature = "ipc-unix", unix))]
pub mod ipc;
pub mod live_bridge;
pub mod parts;
pub mod parts_store;
pub mod presence;
pub mod presence_overlay;
pub mod revealed;
pub mod roving;
pub mod testing;
pub mod view_ext;

pub use agent::{
    AgentControlHandle, AgentScope, MappedSignalControl, SignalControl, current_agent_scope,
    declare_agent_choice_off_page, declare_agent_off_page, declare_agent_off_page_in,
    provide_agent_registry, provide_agent_scope, register_control, register_control_in,
    register_mapped_signal_control, register_mapped_signal_control_in, register_signal_control,
    register_signal_control_in, setter_name_for_key, use_agent_action, use_agent_choice,
    use_agent_input, use_agent_input_secret, use_agent_registry, use_agent_root, use_agent_switch,
    with_agent_scope,
};
#[cfg(feature = "base")]
pub use base::{
    AgentMenuItem, agent_accordion, agent_button, agent_checkbox, agent_combobox, agent_dialog,
    agent_input, agent_menu, agent_number_input, agent_popover, agent_radio_group,
    agent_searchable_select, agent_secret_input, agent_select, agent_slider, agent_switch,
    agent_tabs_panel,
};
pub use behaviors::{
    AgentLayerStack, SelectionHandle, TypeaheadHandle, provide_layer_stack, use_layer_stack,
    use_selection, use_typeahead,
};
#[cfg(feature = "ely")]
pub use ely::{
    ElyControl, ely_button, ely_dialog, ely_inspector, ely_number_field, ely_select, ely_slider,
    ely_switch, ely_tabs, ely_text_field,
};
pub use focus::{
    FocusDismissSource, FocusRestorePolicy, FocusScopeHandle, FocusScopeOptions,
    provide_focus_scope, use_focus_scope, use_focus_scope_context,
};
#[cfg(all(feature = "ipc-unix", unix))]
pub use ipc::{
    ActControlPredicate, AgentIpcOptions, AgentIpcQueue, AgentIpcReceiver, AllowDecisionPolicy,
    ChannelPolicy, CoUseIpcHandle, ConfirmRequestHook as IpcConfirmRequestHook,
    DEFAULT_DISPATCH_TIMEOUT, ENV_IPC_ENABLE, HostApprovalHook as IpcHostApprovalHook,
    IpcExposurePolicy, PendingIpcRequest, ReadControlPredicate, dispatch_ipc_request,
    dispatch_ipc_request_with_policy, fail_closed_confirm_policy, host_approval_confirm_policy,
    is_co_use_ipc_enabled, is_ipc_exposure_allowed, spawn_agent_ipc, spawn_agent_ipc_if_enabled,
    spawn_co_use_ipc, start_agent_ipc,
};
pub use live_bridge::{
    ENV_AGENT_BACKGROUND, LiveAgentBridge, LiveBridgeError, LiveBridgeMcpExecutor,
    LiveSnapshotOptions, current_bridge_policy, eval_background_launch,
    is_agent_action_in_progress, is_background_launch_requested, should_activate_window,
    should_apply_startup_activation, suppress_during_agent_action, use_live_agent_bridge,
    with_agent_action_guard,
};
pub use parts::{
    AccordionParts, AccordionPartsConfig, AutocompleteParts, AutocompletePartsConfig, BannerParts,
    BannerPartsConfig, ButtonParts, ButtonPartsConfig, ClampedMenuPosition, ComboboxParts,
    ComboboxPartsConfig, CommandPaletteItem, CommandPaletteParts, CommandPalettePartsConfig,
    ContextMenuParts, ContextMenuPartsConfig, DEFAULT_DOUBLE_PRESS_WINDOW, DialogParts,
    DialogPartsConfig, DisclosureParts, DisclosurePartsConfig, InputParts, InputPartsConfig,
    IntoBoolGetter, IntoSetResult, ListParts, ListPartsConfig, MenuItem, MenuParts,
    MenuPartsConfig, MenuPlacement, MenuRect, NumberFieldParts, PopoverParts, PopoverPartsConfig,
    RangePartsConfig, SelectParts, SelectPartsConfig, ShortcutRegistryHandle, SliderDragCommit,
    SliderOrientation, SliderParts, SortDirection, SortableListParts, SortableListPartsConfig,
    SplitPaneParts, SplitPanePartsConfig, StatusParts, StatusPartsConfig, SwitchParts,
    SwitchPartsConfig, TableParts, TablePartsConfig, TableRowMeta, TabsParts, TabsPartsConfig,
    ToastParts, ToastPartsConfig, TooltipParts, TooltipPartsConfig, TreeNode, TreeParts,
    TreePartsConfig, clamp_and_snap, clamp_context_menu_position, clamp_menu_position,
    provide_shortcut_registry, use_accordion_parts, use_autocomplete_parts, use_banner_parts,
    use_button_parts, use_combobox_parts, use_command_palette_parts, use_context_menu_parts,
    use_dialog_parts, use_disclosure_parts, use_input_parts, use_list_parts, use_menu_parts,
    use_modal_shortcut_pause, use_number_field_parts, use_popover_parts, use_select_parts,
    use_shortcut_registry, use_shortcut_scope, use_slider_parts, use_sortable_list_parts,
    use_split_pane_parts, use_status_parts, use_switch_parts, use_table_parts, use_tabs_parts,
    use_toast_parts, use_tooltip_parts, use_tree_parts,
};
pub use parts_store::{use_part, use_part_in};
pub use presence::{
    AgentCursorBounds, AgentCursorState, AgentPresenceStore, DEFAULT_IDLE_TIMEOUT,
    bind_presence_element, use_agent_presence, use_agent_presence_store,
};
pub use presence_overlay::{
    AgentCursorShape, AgentCursorStyle, AgentFallbackCorner, AgentPresenceOverlay,
    format_cursor_caption,
};
pub use revealed::{RevealedScope, use_revealed_scope, use_revealed_scope_unit};
pub use roving::{
    RovingActivation, RovingFocus, RovingFocusOptions, RovingItemOptions, RovingMember,
    RovingOrientation, RovingStep, provide_roving_focus, use_roving_focus,
};
#[cfg(all(feature = "ipc-unix", unix))]
pub use testing::assert_ipc_socket_contract;
pub use testing::{
    AgentCoreHarness, AgentTestHarness, assert_confirm_token_guardrail,
    assert_off_page_auto_reveal, assert_parts_parity,
};
pub use view_ext::AgentViewExt;

// Re-export sibling crates and key types for downstream app ergonomics.
pub use nsh_ui_agent;
pub use nsh_ui_behaviors;

#[cfg(all(feature = "ipc-unix", unix))]
pub use nsh_ui_agent::ipc::{
    AppDiscoveryManifest, AppManifestGuard, DiscoveredSocket, IpcClient, IpcServer, IpcSession,
    app_control_socket_path, app_data_dir, app_manifest_path, app_socket_path, default_socket_dir,
    default_socket_path, discover_app_manifest, discover_app_manifest_in, discover_sockets,
    discover_sockets_in, write_app_manifest,
};
#[cfg(feature = "mcp")]
pub use nsh_ui_agent::mcp_tool_definitions;
pub use nsh_ui_agent::{
    ActOptions, ActResult, ActionContext, ActionOutcome, AgentActionRequest, AgentActor,
    AgentChoice, AgentComponent, AgentErrorCode, AgentItem, AgentPresenceEvent, AgentPresencePhase,
    AgentQueryOptions, AgentQueryResult, AgentRegistry, AgentRevealBinding, AgentScopeMeta,
    AgentSnapshotOptions, AgentStep, AgentStepResult, AllowDecision, ApprovalStatus,
    ChangeSource as AgentChangeSource, ComponentDescriptor, ConfirmRequestHook, ConfirmTokenError,
    ContextActionHandler, DEFAULT_CONFIRM_TOKEN_TTL, HostApprovalHook, MAX_SNAPSHOT_COMPONENTS,
    ObserveGuard, ObserveOptions, ObservedChange, OffPageDescriptor, PROTOCOL_VERSION,
    PendingApprovalInfo, PresenceGuard, PresenceSink, REDACTED, RegistrationGuard, SPEC_VERSION,
    SettleGuard, SnapshotResult, UiBridgeExecutor, agent_choice, current_agent_actor,
    current_change_source, mint_confirm_token, mint_confirm_token_at, resolve_action_synonym,
    verify_confirm_token, verify_confirm_token_at, with_agent_actor,
    with_source as with_agent_source,
};
pub use nsh_ui_behaviors::{
    AutocompleteAccept, AutocompleteItem, CARD_RIPPLE_BASE_DISPLACEMENT, CascadeHoverAction,
    CascadeMenuConfig, CascadeMenuIntent, ChangeDetails, ChangeOptions, ChangeSource, CursorSide,
    CursorTooltipConfig, CursorTooltipPosition, DEFAULT_ANCHOR_OFFSET,
    DEFAULT_CARD_WARMUP_DELAY_MS, DEFAULT_CASCADE_CLOSE_DELAY_MS, DEFAULT_CASCADE_DWELL_CEILING_MS,
    DEFAULT_CASCADE_OPEN_DELAY_MS, DEFAULT_COOLDOWN_MS, DEFAULT_CURSOR_HYSTERESIS,
    DEFAULT_GRACE_PERIOD_MS, DEFAULT_LOADING_DELAY_MS, DEFAULT_LOADING_MIN_HOLD_MS,
    DEFAULT_MAX_TOASTS, DEFAULT_PREVIEW_WARMUP_DELAY_MS, DEFAULT_RIPPLE_BASE_DISPLACEMENT,
    DEFAULT_RIPPLE_DECAY, DEFAULT_RIPPLE_STAGGER_MS, DEFAULT_VIEWPORT_INSET,
    DEFAULT_WARMUP_DELAY_MS, DismissedLayer, DragDeltaOptions, ExtendOptions, HoverGroupAction,
    HoverGroupConfig, HoverGroupIntent, HoverSizeTier, LARGE_PREVIEW_GRACE_PERIOD_MS,
    LayerDismissReason, LayerStack, LoadingGate, LoadingGateConfig, LoadingPhase, OpenChangeReason,
    Point2D, PopupAlign, PopupPlacement, PopupPosition, PopupPositionInput, PopupPresence,
    PopupRect, PopupSide, PopupSize, PopupState, PopupTransition, Reorder, ReorderAxis,
    ReorderCommit, ReorderDraft, ReorderReason, RippleConfig, RippleOffset, ScrubCommit,
    ScrubConfig, ScrubController, ScrubState, SelectionMode, SelectionModel, ShortcutBinding,
    ShortcutChord, ShortcutContext, ShortcutDisplayEntry, ShortcutModifiers, ShortcutRegistry,
    ShortcutScope, ShortcutWhen, SplitterBehavior, SplitterConfig, SplitterOrientation,
    SubmenuBounds, SubmenuSide, ToastEnqueueOutcome, ToastItem, ToastOrigin, ToastQueue,
    ToastSeverity, TriggerAutocomplete, TriggerConfig, TriggerSpan, Typeahead, TypeaheadItem,
    UndoStack, ViewportInsets, array_move, compute_cursor_tooltip_position, compute_drag_delta,
    compute_list_ripples, compute_neighbor_ripple, compute_popup_position, drop_index,
    is_anchor_occluded_by_fixed_bars, is_dismissal, point_in_safe_triangle, point_in_triangle,
    ripple_delay_ms, ripple_displacement,
};
