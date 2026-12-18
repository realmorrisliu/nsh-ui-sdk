//! Customizable, click-through virtual cursor overlay for Human-Agent Co-use.
//!
//! [`AgentPresenceOverlay`] mounts as a full-window absolute layer with
//! [`PointerEvents::None`] and `focusable(false)` so human pointer and keyboard
//! input pass straight through without interruption.

use std::rc::Rc;
use std::time::Duration;

use nsh_core::prelude::{
    AdaptiveColor, Interactive, IntoElement, IntoReactive, ParentElement, PointerEvents, Reactive,
    Styled, View, dynamic, px, rgb, text, view, white,
};
use nsh_ui_agent::AgentPresencePhase;

use crate::presence::{AgentCursorState, AgentPresenceStore, DEFAULT_IDLE_TIMEOUT};

/// Visual shape of the default virtual agent cursor indicator.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum AgentCursorShape {
    /// Classic sharp pointer marker.
    #[default]
    Arrow,
    /// Zero-radius industrial crosshair reticle (e.g. CAD viewports).
    Reticle,
    /// Minimal compact dot indicator.
    Dot,
}

/// Window corner where fallback status pills appear when an action has no
/// measurable UI element bounds (e.g. domain commands or `offPage` controls).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum AgentFallbackCorner {
    #[default]
    BottomRight,
    TopRight,
    BottomLeft,
    TopLeft,
}

/// Visual tokens configuring [`AgentPresenceOverlay`]'s built-in cursor,
/// target highlight ring, and fallback corner pill.
#[derive(Debug, Clone, PartialEq)]
pub struct AgentCursorStyle {
    pub accent_hex: u32,
    pub border_width: f32,
    pub corner_radius: f32,
    pub highlight_padding: f32,
    pub show_label: bool,
    pub show_highlight_ring: bool,
    pub shape: AgentCursorShape,
    pub fallback_corner: AgentFallbackCorner,
    pub idle_timeout: Duration,
}

impl Default for AgentCursorStyle {
    fn default() -> Self {
        Self {
            accent_hex: 0x2563EB,
            border_width: 1.5,
            corner_radius: 6.0,
            highlight_padding: 3.0,
            show_label: true,
            show_highlight_ring: true,
            shape: AgentCursorShape::Arrow,
            fallback_corner: AgentFallbackCorner::BottomRight,
            idle_timeout: DEFAULT_IDLE_TIMEOUT,
        }
    }
}

impl AgentCursorStyle {
    /// Zero-radius industrial drafting reticle preset (`Reticle`, `1px` hairline border).
    pub fn industrial_reticle() -> Self {
        Self {
            accent_hex: 0x0EA5E9,
            border_width: 1.0,
            corner_radius: 0.0,
            highlight_padding: 2.0,
            show_label: true,
            show_highlight_ring: true,
            shape: AgentCursorShape::Reticle,
            fallback_corner: AgentFallbackCorner::BottomRight,
            idle_timeout: DEFAULT_IDLE_TIMEOUT,
        }
    }

    /// Minimal low-distraction preset (`Dot`, `1px` hairline, `2s` idle fade).
    pub fn minimal() -> Self {
        Self {
            accent_hex: 0x64748B,
            border_width: 1.0,
            corner_radius: 4.0,
            highlight_padding: 2.0,
            show_label: true,
            show_highlight_ring: true,
            shape: AgentCursorShape::Dot,
            fallback_corner: AgentFallbackCorner::BottomRight,
            idle_timeout: Duration::from_millis(2000),
        }
    }

    pub fn accent_hex(mut self, hex: u32) -> Self {
        self.accent_hex = hex;
        self
    }

    pub fn border_width(mut self, width: f32) -> Self {
        self.border_width = width.max(0.0);
        self
    }

    pub fn corner_radius(mut self, radius: f32) -> Self {
        self.corner_radius = radius.max(0.0);
        self
    }

    pub fn highlight_padding(mut self, padding: f32) -> Self {
        self.highlight_padding = padding.max(0.0);
        self
    }

    pub fn show_label(mut self, show: bool) -> Self {
        self.show_label = show;
        self
    }

    pub fn show_highlight_ring(mut self, show: bool) -> Self {
        self.show_highlight_ring = show;
        self
    }

    pub fn shape(mut self, shape: AgentCursorShape) -> Self {
        self.shape = shape;
        self
    }

    pub fn fallback_corner(mut self, corner: AgentFallbackCorner) -> Self {
        self.fallback_corner = corner;
        self
    }

    pub fn idle_timeout(mut self, timeout: Duration) -> Self {
        self.idle_timeout = timeout;
        self
    }
}

type CustomCursorRenderer = Rc<dyn Fn(&AgentCursorState) -> View>;

/// Full-window, click-through (`PointerEvents::None`, non-focusable) overlay
/// rendering virtual agent cursors, target control highlight rings, and
/// fallback corner status pills from an [`AgentPresenceStore`].
pub struct AgentPresenceOverlay {
    store: AgentPresenceStore,
    style: AgentCursorStyle,
    custom_renderer: Option<CustomCursorRenderer>,
    enabled: Option<Reactive<bool>>,
}

impl AgentPresenceOverlay {
    /// Creates an overlay bound to `store` with default visual tokens.
    pub fn new(store: AgentPresenceStore) -> Self {
        Self {
            store,
            style: AgentCursorStyle::default(),
            custom_renderer: None,
            enabled: None,
        }
    }

    /// Configures visual tokens and synchronizes `style.idle_timeout` onto the store.
    pub fn style(mut self, style: AgentCursorStyle) -> Self {
        self.store.set_idle_timeout(style.idle_timeout);
        self.style = style;
        self
    }

    /// Installs a custom render slot for each active [`AgentCursorState`].
    ///
    /// The returned `View` is wrapped in a `PointerEvents::None` + `focusable(false)`
    /// container so click-through and non-focusability invariants always hold.
    pub fn render_cursor<F>(mut self, renderer: F) -> Self
    where
        F: Fn(&AgentCursorState) -> View + 'static,
    {
        self.custom_renderer = Some(Rc::new(renderer));
        self
    }

    /// Binds a reactive visibility toggle (in addition to [`AgentPresenceStore::is_enabled`]).
    pub fn enabled(mut self, enabled: impl IntoReactive<bool> + 'static) -> Self {
        self.enabled = Some(enabled.into_reactive());
        self
    }

    /// Builds the click-through overlay [`View`] to mount at the window root.
    pub fn into_view(self) -> View {
        let store = self.store;
        let style = self.style;
        let custom_renderer = self.custom_renderer;
        let enabled_override = self.enabled;

        view()
            .absolute()
            .inset_0()
            .z_index(9999)
            .pointer_events(PointerEvents::None)
            .focusable(false)
            .child(dynamic(move || {
                let is_enabled =
                    store.is_enabled() && enabled_override.as_ref().is_none_or(Reactive::get);
                if !is_enabled {
                    return view()
                        .absolute()
                        .inset_0()
                        .pointer_events(PointerEvents::None)
                        .focusable(false);
                }

                let active = store.active_cursors();
                if active.is_empty() {
                    return view()
                        .absolute()
                        .inset_0()
                        .pointer_events(PointerEvents::None)
                        .focusable(false);
                }

                let mut out = Vec::with_capacity(active.len());
                let mut fallback_index = 0usize;

                for cursor in &active {
                    if let Some(ref custom) = custom_renderer {
                        let rendered = custom(cursor);
                        out.push(
                            view()
                                .absolute()
                                .inset_0()
                                .pointer_events(PointerEvents::None)
                                .focusable(false)
                                .child(rendered)
                                .into_element(),
                        );
                        continue;
                    }

                    if cursor.bounds.is_some() {
                        out.push(render_targeted_cursor(cursor, &style).into_element());
                    } else {
                        out.push(
                            render_fallback_pill(cursor, &style, fallback_index).into_element(),
                        );
                        fallback_index += 1;
                    }
                }
                view()
                    .absolute()
                    .inset_0()
                    .pointer_events(PointerEvents::None)
                    .focusable(false)
                    .children(out)
            }))
    }
}

impl IntoElement for AgentPresenceOverlay {
    fn into_element(self) -> nsh_core::prelude::AnyElement {
        self.into_view().into_element()
    }
}

/// Formats a concise, redacted cursor pill label from an [`AgentCursorState`].
pub fn format_cursor_caption(cursor: &AgentCursorState) -> String {
    let target = cursor
        .label
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or(cursor.action.as_str());
    let mut caption = if target.is_empty() {
        cursor.actor.name.clone()
    } else if cursor.label.is_some() && !cursor.action.is_empty() {
        format!("{} · {} {}", cursor.actor.name, cursor.action, target)
    } else {
        format!("{} · {}", cursor.actor.name, target)
    };
    if let Some(detail) = cursor
        .detail
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        caption.push_str(" (");
        caption.push_str(detail);
        caption.push(')');
    }
    caption
}

fn parse_hex_color(hint: &str) -> Option<u32> {
    let trimmed = hint.trim();
    let hex = trimmed
        .strip_prefix('#')
        .or_else(|| trimmed.strip_prefix("0x"))
        .or_else(|| trimmed.strip_prefix("0X"))
        .unwrap_or(trimmed);
    if hex.len() != 6 || !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    u32::from_str_radix(hex, 16).ok()
}

fn resolve_accent(cursor: &AgentCursorState, style: &AgentCursorStyle) -> AdaptiveColor {
    let hex = cursor
        .actor
        .color_hint
        .as_deref()
        .and_then(parse_hex_color)
        .unwrap_or(style.accent_hex);
    AdaptiveColor::from(rgb(hex))
}

fn render_cursor_marker(shape: AgentCursorShape, accent: AdaptiveColor, radius: f32) -> View {
    match shape {
        AgentCursorShape::Arrow => view()
            .w(px(10.0))
            .h(px(10.0))
            .bg(accent)
            .border(px(1.5))
            .border_color(white())
            .rounded(px(radius.min(3.0)))
            .pointer_events(PointerEvents::None)
            .focusable(false),
        AgentCursorShape::Reticle => view()
            .w(px(12.0))
            .h(px(12.0))
            .border(px(1.0))
            .border_color(accent)
            .rounded(px(0.0))
            .pointer_events(PointerEvents::None)
            .focusable(false)
            .child(
                view()
                    .absolute()
                    .left(px(5.0))
                    .top(px(1.0))
                    .w(px(1.0))
                    .h(px(10.0))
                    .bg(accent)
                    .pointer_events(PointerEvents::None)
                    .focusable(false),
            )
            .child(
                view()
                    .absolute()
                    .left(px(1.0))
                    .top(px(5.0))
                    .w(px(10.0))
                    .h(px(1.0))
                    .bg(accent)
                    .pointer_events(PointerEvents::None)
                    .focusable(false),
            ),
        AgentCursorShape::Dot => view()
            .w(px(8.0))
            .h(px(8.0))
            .bg(accent)
            .border(px(1.0))
            .border_color(white())
            .rounded(px(999.0))
            .pointer_events(PointerEvents::None)
            .focusable(false),
    }
}

fn render_targeted_cursor(cursor: &AgentCursorState, style: &AgentCursorStyle) -> View {
    let Some(bounds) = cursor.bounds else {
        return render_fallback_pill(cursor, style, 0);
    };
    let accent = resolve_accent(cursor, style);
    let pad = style.highlight_padding;
    let ring_x = (bounds.x - pad).max(0.0);
    let ring_y = (bounds.y - pad).max(0.0);
    let ring_w = (bounds.width + pad * 2.0).max(1.0);
    let ring_h = (bounds.height + pad * 2.0).max(1.0);
    let ring_opacity = match cursor.phase {
        AgentPresencePhase::Acting => 1.0,
        AgentPresencePhase::Hovering => 0.9,
        AgentPresencePhase::Settled => 0.72,
        AgentPresencePhase::Idle => 0.0,
    };

    let mut container = view()
        .absolute()
        .inset_0()
        .pointer_events(PointerEvents::None)
        .focusable(false);

    if style.show_highlight_ring {
        container = container.child(
            view()
                .absolute()
                .left(px(ring_x))
                .top(px(ring_y))
                .w(px(ring_w))
                .h(px(ring_h))
                .border(px(style.border_width))
                .border_color(accent)
                .bg(accent.opacity(0.08))
                .rounded(px(style.corner_radius))
                .opacity(ring_opacity)
                .transition_all()
                .pointer_events(PointerEvents::None)
                .focusable(false),
        );
    }

    let pointer_x = (bounds.x + bounds.width - 4.0).max(0.0);
    let pointer_y = (bounds.y + bounds.height - 4.0).max(0.0);

    let mut badge = view()
        .absolute()
        .left(px(pointer_x))
        .top(px(pointer_y))
        .flex_row()
        .items_center()
        .gap(px(4.0))
        .opacity(ring_opacity)
        .transition_all()
        .pointer_events(PointerEvents::None)
        .focusable(false)
        .child(render_cursor_marker(
            style.shape,
            accent,
            style.corner_radius,
        ));

    if style.show_label {
        let caption = format_cursor_caption(cursor);
        badge = badge.child(
            view()
                .bg(accent)
                .rounded(px(style.corner_radius))
                .px(px(6.0))
                .py(px(2.0))
                .pointer_events(PointerEvents::None)
                .focusable(false)
                .child(
                    text(caption)
                        .text_size(px(11.0))
                        .text_color(white())
                        .pointer_events(PointerEvents::None),
                ),
        );
    }

    container.child(badge)
}

fn render_fallback_pill(
    cursor: &AgentCursorState,
    style: &AgentCursorStyle,
    stack_index: usize,
) -> View {
    let accent = resolve_accent(cursor, style);
    let offset = 12.0 + (stack_index as f32) * 30.0;
    let caption = format_cursor_caption(cursor);

    let mut pill = view()
        .absolute()
        .flex_row()
        .items_center()
        .gap(px(6.0))
        .bg(accent)
        .border(px(style.border_width))
        .border_color(accent)
        .rounded(px(style.corner_radius))
        .px(px(8.0))
        .py(px(4.0))
        .transition_all()
        .pointer_events(PointerEvents::None)
        .focusable(false);

    pill = match style.fallback_corner {
        AgentFallbackCorner::BottomRight => pill.right(px(12.0)).bottom(px(offset)),
        AgentFallbackCorner::TopRight => pill.right(px(12.0)).top(px(offset)),
        AgentFallbackCorner::BottomLeft => pill.left(px(12.0)).bottom(px(offset)),
        AgentFallbackCorner::TopLeft => pill.left(px(12.0)).top(px(offset)),
    };

    pill.child(render_cursor_marker(
        style.shape,
        AdaptiveColor::from(white()),
        style.corner_radius,
    ))
    .child(
        text(caption)
            .text_size(px(11.0))
            .text_color(white())
            .pointer_events(PointerEvents::None),
    )
}
