import type { Align, Placement, ViewRef } from "nsh";
import type { ChangeDetails, ChangeOptions } from "../kernel/details";
import { createChange } from "../kernel/change";
import type { PrimitiveContext } from "../kernel/types";

export type PopupOpenChangeReason =
  | "trigger-press"
  | "press-outside"
  | "escape-key"
  | "select"
  | "hover"
  | "focus"
  | "input-change"
  | "imperative";

export type LayerDismissReason = "escape-key" | "press-outside";

export interface LayerEntry {
  readonly id: string;
  dismiss(reason: LayerDismissReason): void;
}

export interface LayerStack {
  /** Registers (or promotes) a layer at the top of the stack. Returns a remove function. */
  push(entry: LayerEntry): () => void;
  /** Removes a layer by id. */
  remove(id: string): void;
  /** Returns the current top-most layer, if any. */
  top(): LayerEntry | undefined;
  /** True when `id` is currently the top-most layer on the stack. */
  isTop(id: string): boolean;
  /** Dismisses only the top-most layer. Returns true if a layer was present. */
  dismissTop(reason: LayerDismissReason): boolean;
  /** Number of open layers in the stack. */
  size(): number;
  /** Ordered layer ids from bottom to top. */
  ids(): readonly string[];
  /** Clears all entries (useful for test isolation). */
  clear(): void;
}

/**
 * Creates a LIFO overlay layer stack so nested popups (e.g. a Combobox inside
 * a Dialog or Popover) only dismiss the top-most layer on Escape or outside press.
 */
export function createLayerStack(): LayerStack {
  const stack: LayerEntry[] = [];

  const remove = (id: string) => {
    const idx = stack.findIndex((item) => item.id === id);
    if (idx >= 0) {
      stack.splice(idx, 1);
    }
  };

  return {
    push(entry) {
      remove(entry.id);
      stack.push(entry);
      return () => {
        remove(entry.id);
      };
    },
    remove,
    top() {
      return stack.length > 0 ? stack[stack.length - 1] : undefined;
    },
    isTop(id) {
      return stack.length > 0 && stack[stack.length - 1].id === id;
    },
    dismissTop(reason) {
      const current = stack.length > 0 ? stack[stack.length - 1] : undefined;
      if (!current) return false;
      current.dismiss(reason);
      return true;
    },
    size() {
      return stack.length;
    },
    ids() {
      return stack.map((item) => item.id);
    },
    clear() {
      stack.length = 0;
    },
  };
}

/** Shared default layer stack coordinating nested popups across an app. */
export const defaultLayerStack: LayerStack = createLayerStack();

export interface PopupOptions {
  open?: boolean;
  defaultOpen?: boolean;
  onOpenChange?: (
    open: boolean,
    details: ChangeDetails<PopupOpenChangeReason>
  ) => void;
  disabled?: boolean;
  dismissible?: boolean;
  openOnHover?: boolean;
  delay?: number;
  closeDelay?: number;
  placement?: Placement;
  align?: Align;
  offset?: number;
  margin?: number;
  animatedExit?: boolean;
}

export type PopupPresence = "closed" | "open" | "exiting";

export interface PopupState {
  open: boolean;
}

export interface PopupBehavior {
  isOpen(): boolean;
  isTop(): boolean;
  presence(): PopupPresence;
  isMounted(): boolean;
  finishExit(): void;
  open(options?: ChangeOptions<PopupOpenChangeReason>): boolean;
  close(options?: ChangeOptions<PopupOpenChangeReason>): boolean;
  toggle(options?: ChangeOptions<PopupOpenChangeReason>): boolean;
  setOpen(open: boolean, options?: ChangeOptions<PopupOpenChangeReason>): boolean;
  onTriggerHover(entering: boolean): void;
  onContentHover(entering: boolean): void;
  onPressOutside(): void;
  onCancel(): void;
  anchor(): ViewRef | null;
  restoreFocus(): void;
}

/**
 * Popup open/dismissal state machine mapped onto NSH `<Overlay>` (`anchor`,
 * `onPressOutside`, `onCancel`), coordinated through a LIFO `LayerStack` so
 * nested popups dismiss only the top-most layer, with `ViewRef.focus()` restoration.
 */
export function createPopup<
  Options extends PopupOptions,
  State extends PopupState,
>(
  context: PrimitiveContext<Options, State, string>,
  config: {
    triggerSlot?: string;
    restoreFocusOnClose?: boolean;
    stack?: LayerStack;
  } = {}
): PopupBehavior {
  const triggerSlot = config.triggerSlot ?? "trigger";
  const restoreFocusOnClose = config.restoreFocusOnClose ?? true;
  const stack = config.stack ?? defaultLayerStack;
  const change = createChange<Options, State, PopupOpenChangeReason>(context);

  let openTimer: ReturnType<typeof setTimeout> | undefined;
  let closeTimer: ReturnType<typeof setTimeout> | undefined;
  let inStack = false;
  let lastOpen = Boolean(context.store.get().open);
  let exiting = false;
  let pendingRestoreFocus = false;

  const clearTimers = () => {
    if (openTimer !== undefined) {
      clearTimeout(openTimer);
      openTimer = undefined;
    }
    if (closeTimer !== undefined) {
      clearTimeout(closeTimer);
      closeTimer = undefined;
    }
  };

  const setOpen = (
    next: boolean,
    options: ChangeOptions<PopupOpenChangeReason> = {}
  ): boolean => {
    clearTimers();
    if (context.options().disabled && next) {
      return false;
    }
    const prev = context.store.get().open;
    if (prev === next) return true;

    const reason = options.reason ?? "imperative";
    const wantsRestoreFocus =
      !next &&
      restoreFocusOnClose &&
      (reason === "escape-key" || reason === "select");
    pendingRestoreFocus = wantsRestoreFocus;

    const ok = change("open", next as State["open"], {
      reason,
      source: options.source,
      event: options.event,
    });

    if (!ok) {
      pendingRestoreFocus = false;
      return false;
    }

    const nowOpen = Boolean(context.store.get().open);
    if (nowOpen) {
      exiting = false;
      pendingRestoreFocus = false;
    } else if (prev && !nowOpen) {
      if (context.options().animatedExit) {
        exiting = true;
      }
      if (pendingRestoreFocus) {
        pendingRestoreFocus = false;
        context.ref(triggerSlot)?.focus();
      }
    }
    return true;
  };

  const syncLayerMembership = (open: boolean) => {
    if (open && !inStack) {
      inStack = true;
      stack.push({
        id: context.id,
        dismiss(reason) {
          if (context.options().dismissible === false) return;
          setOpen(false, { reason });
        },
      });
    } else if (!open && inStack) {
      inStack = false;
      stack.remove(context.id);
    }
  };

  syncLayerMembership(lastOpen);

  const unsubStore = context.store.subscribe((changedKeys) => {
    if (changedKeys.includes("open" as keyof State & string)) {
      const nextOpen = Boolean(context.store.get().open);
      syncLayerMembership(nextOpen);
      if (nextOpen) {
        exiting = false;
        pendingRestoreFocus = false;
      } else if (lastOpen && !nextOpen) {
        if (context.options().animatedExit) {
          exiting = true;
        }
        if (pendingRestoreFocus) {
          pendingRestoreFocus = false;
          context.ref(triggerSlot)?.focus();
        }
      }
      lastOpen = nextOpen;
    }
  });

  context.onDestroy(() => {
    clearTimers();
    unsubStore();
    if (inStack) {
      inStack = false;
      stack.remove(context.id);
    }
  });

  return {
    isOpen() {
      return Boolean(context.store.get().open);
    },
    isTop() {
      return Boolean(context.store.get().open) && stack.isTop(context.id);
    },
    presence() {
      if (context.store.get().open) return "open";
      return exiting ? "exiting" : "closed";
    },
    isMounted() {
      return Boolean(context.store.get().open) || exiting;
    },
    finishExit() {
      if (exiting) {
        exiting = false;
        context.store.set({} as Partial<State>);
      }
    },
    setOpen,
    open(options = {}) {
      return setOpen(true, options);
    },
    close(options = {}) {
      return setOpen(false, options);
    },
    toggle(options = {}) {
      return setOpen(!context.store.get().open, options);
    },
    onTriggerHover(entering) {
      if (!context.options().openOnHover || context.options().disabled) return;
      clearTimers();
      if (entering) {
        const delay = context.options().delay ?? 120;
        openTimer = setTimeout(
          () => setOpen(true, { reason: "hover" }),
          delay
        );
      } else {
        const closeDelay = context.options().closeDelay ?? 150;
        closeTimer = setTimeout(
          () => setOpen(false, { reason: "hover" }),
          closeDelay
        );
      }
    },
    onContentHover(entering) {
      if (!context.options().openOnHover) return;
      clearTimers();
      if (!entering) {
        const closeDelay = context.options().closeDelay ?? 150;
        closeTimer = setTimeout(
          () => setOpen(false, { reason: "hover" }),
          closeDelay
        );
      }
    },
    onPressOutside() {
      if (context.options().dismissible === false) return;
      if (!stack.isTop(context.id)) return;
      setOpen(false, { reason: "press-outside" });
    },
    onCancel() {
      if (context.options().dismissible === false) return;
      if (!stack.isTop(context.id)) return;
      setOpen(false, { reason: "escape-key" });
    },
    anchor() {
      return context.ref(triggerSlot) ?? null;
    },
    restoreFocus() {
      context.ref(triggerSlot)?.focus();
    },
  };
}

export const DEFAULT_VIEWPORT_INSET = 16;
export const DEFAULT_ANCHOR_OFFSET = 8;
export const DEFAULT_CURSOR_HYSTERESIS = 24;

export interface PopupRect {
  x: number;
  y: number;
  width: number;
  height: number;
}

export interface PopupSize {
  width: number;
  height: number;
}

export interface ViewportInsets {
  top?: number;
  right?: number;
  bottom?: number;
  left?: number;
  topFixedBar?: number;
  bottomFixedBar?: number;
}

export type PopupSide = "top" | "bottom" | "left" | "right";
export type PopupAlign = "start" | "center" | "end";
export type CursorSide = "right" | "left";

export interface PopupPositionInput {
  anchor: PopupRect;
  popup: PopupSize;
  viewport: PopupSize;
  side?: PopupSide;
  align?: PopupAlign;
  offset?: number;
  insets?: ViewportInsets;
}

export interface PopupPosition {
  x: number;
  y: number;
  side: PopupSide;
  transformOriginSide: PopupSide;
  flipped: boolean;
  shifted: boolean;
  maxHeight: number | null;
  maxWidth: number | null;
  scrollable: boolean;
  arrowOffset: number;
  anchorOccluded: boolean;
}

function oppositeSide(side: PopupSide): PopupSide {
  switch (side) {
    case "top":
      return "bottom";
    case "bottom":
      return "top";
    case "left":
      return "right";
    case "right":
      return "left";
  }
}

function nonNeg(v: number | undefined, fallback = 0): number {
  const n = v ?? fallback;
  return Number.isFinite(n) && n > 0 ? n : 0;
}

function safeRect(viewport: PopupSize, insets: ViewportInsets = {}): PopupRect {
  const vw = nonNeg(viewport.width);
  const vh = nonNeg(viewport.height);
  const left = nonNeg(insets.left, DEFAULT_VIEWPORT_INSET);
  const right = nonNeg(insets.right, DEFAULT_VIEWPORT_INSET);
  const top =
    nonNeg(insets.top, DEFAULT_VIEWPORT_INSET) + nonNeg(insets.topFixedBar);
  const bottom =
    nonNeg(insets.bottom, DEFAULT_VIEWPORT_INSET) +
    nonNeg(insets.bottomFixedBar);
  const x = Math.min(left, vw);
  const y = Math.min(top, vh);
  return {
    x,
    y,
    width: Math.max(0, vw - right - x),
    height: Math.max(0, vh - bottom - y),
  };
}

export function isAnchorOccludedByFixedBars(
  anchor: PopupRect,
  viewport: PopupSize,
  insets: ViewportInsets = {}
): boolean {
  const topBar = nonNeg(insets.topFixedBar);
  const bottomBar = nonNeg(insets.bottomFixedBar);
  const vh = nonNeg(viewport.height);
  return (
    (topBar > 0 && anchor.y + nonNeg(anchor.height) <= topBar) ||
    (bottomBar > 0 && anchor.y >= Math.max(0, vh - bottomBar))
  );
}

/**
 * Pure safe-area popup positioning (Kubai 026):
 * safe area -> flip -> shift -> max-height scroll fallback.
 */
export function computePopupPosition(input: PopupPositionInput): PopupPosition {
  const insets = input.insets ?? {};
  const safe = safeRect(input.viewport, insets);
  const offset = Number.isFinite(input.offset)
    ? (input.offset as number)
    : DEFAULT_ANCHOR_OFFSET;
  const pw = nonNeg(input.popup.width);
  const ph = nonNeg(input.popup.height);
  const { anchor } = input;
  const anchorRight = anchor.x + nonNeg(anchor.width);
  const anchorBottom = anchor.y + nonNeg(anchor.height);
  const anchorCenterX = anchor.x + nonNeg(anchor.width) * 0.5;
  const anchorCenterY = anchor.y + nonNeg(anchor.height) * 0.5;

  const safeRight = safe.x + safe.width;
  const safeBottom = safe.y + safe.height;
  const spaceBelow = Math.max(0, safeBottom - (anchorBottom + offset));
  const spaceAbove = Math.max(0, anchor.y - offset - safe.y);
  const spaceRight = Math.max(0, safeRight - (anchorRight + offset));
  const spaceLeft = Math.max(0, anchor.x - offset - safe.x);

  const preferred: PopupSide = input.side ?? "bottom";
  let side: PopupSide = preferred;
  if (preferred === "bottom" && ph > spaceBelow && spaceAbove > spaceBelow) {
    side = "top";
  } else if (preferred === "top" && ph > spaceAbove && spaceBelow > spaceAbove) {
    side = "bottom";
  } else if (preferred === "right" && pw > spaceRight && spaceLeft > spaceRight) {
    side = "left";
  } else if (preferred === "left" && pw > spaceLeft && spaceRight > spaceLeft) {
    side = "right";
  }

  const availableHeight =
    side === "bottom"
      ? Math.min(spaceBelow, safe.height)
      : side === "top"
        ? Math.min(spaceAbove, safe.height)
        : safe.height;
  const scrollable = ph > availableHeight;
  const maxHeight = scrollable ? availableHeight : null;
  const effH = scrollable ? availableHeight : ph;
  const maxWidth = pw > safe.width ? safe.width : null;
  const effW = maxWidth ?? pw;

  const align: PopupAlign = input.align ?? "start";
  let rawX: number;
  if (side === "right") {
    rawX = anchorRight + offset;
  } else if (side === "left") {
    rawX = anchor.x - effW - offset;
  } else if (align === "center") {
    rawX = anchorCenterX - effW * 0.5;
  } else if (align === "end") {
    rawX = anchorRight - effW;
  } else {
    rawX = anchor.x;
  }

  let rawY: number;
  if (side === "bottom") {
    rawY = anchorBottom + offset;
  } else if (side === "top") {
    rawY = anchor.y - effH - offset;
  } else if (align === "center") {
    rawY = anchorCenterY - effH * 0.5;
  } else if (align === "end") {
    rawY = anchorBottom - effH;
  } else {
    rawY = anchor.y;
  }

  const maxX = Math.max(safe.x, safeRight - effW);
  const maxY = Math.max(safe.y, safeBottom - effH);
  const x = Math.max(safe.x, Math.min(maxX, rawX));
  const y = Math.max(safe.y, Math.min(maxY, rawY));
  const shifted = Math.abs(x - rawX) > 1e-6 || Math.abs(y - rawY) > 1e-6;
  const arrowOffset =
    side === "top" || side === "bottom"
      ? Math.max(0, Math.min(effW, anchorCenterX - x))
      : Math.max(0, Math.min(effH, anchorCenterY - y));

  return {
    x,
    y,
    side,
    transformOriginSide: oppositeSide(side),
    flipped: side !== preferred,
    shifted,
    maxHeight,
    maxWidth,
    scrollable,
    arrowOffset,
    anchorOccluded: isAnchorOccludedByFixedBars(anchor, input.viewport, insets),
  };
}

export interface CursorTooltipConfig {
  cursorOffsetX?: number;
  cursorOffsetY?: number;
  hysteresis?: number;
  insets?: ViewportInsets;
}

export interface CursorTooltipPosition {
  x: number;
  y: number;
  side: CursorSide;
  flippedY: boolean;
}

/**
 * Positions a cursor-following tooltip with 24px horizontal hysteresis (Kubai 026).
 */
export function computeCursorTooltipPosition(
  cursorX: number,
  cursorY: number,
  tooltip: PopupSize,
  viewport: PopupSize,
  previousSide: CursorSide = "right",
  config: CursorTooltipConfig = {}
): CursorTooltipPosition {
  const safe = safeRect(viewport, config.insets);
  const safeRight = safe.x + safe.width;
  const safeBottom = safe.y + safe.height;
  const tw = nonNeg(tooltip.width);
  const th = nonNeg(tooltip.height);
  const ox = nonNeg(config.cursorOffsetX, 12);
  const oy = nonNeg(config.cursorOffsetY, 12);
  const hyst = nonNeg(config.hysteresis, DEFAULT_CURSOR_HYSTERESIS);
  const cx = Number.isFinite(cursorX) ? cursorX : safe.x;
  const cy = Number.isFinite(cursorY) ? cursorY : safe.y;

  const rightX = cx + ox;
  const leftX = cx - ox - tw;
  let side: CursorSide = previousSide;
  if (previousSide === "right") {
    if (rightX + tw > safeRight) side = "left";
  } else if (rightX + tw + hyst <= safeRight) {
    side = "right";
  }

  const rawX = side === "right" ? rightX : leftX;
  const belowY = cy + oy;
  const aboveY = cy - oy - th;
  const flippedY = belowY + th > safeBottom && aboveY >= safe.y;
  const rawY = flippedY ? aboveY : belowY;

  return {
    x: Math.max(safe.x, Math.min(Math.max(safe.x, safeRight - tw), rawX)),
    y: Math.max(safe.y, Math.min(Math.max(safe.y, safeBottom - th), rawY)),
    side,
    flippedY,
  };
}
