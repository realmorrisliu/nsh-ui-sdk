import type { Align, Placement } from "nsh";
import { declareOffPage, type OffPageDescriptor } from "../agent/index";
import {
  type LayerStack,
  type PopupOpenChangeReason,
  createPopup,
} from "../behaviors/popup";
import { createChange } from "../kernel/change";
import { createController } from "../kernel/controller";
import type { ChangeDetails, ChangeOptions } from "../kernel/details";
import { definePrimitive } from "../kernel/primitive";

// ============================================================================
// Popover
// ============================================================================

export type PopoverController = ReturnType<typeof createPopoverController>;

export function createPopoverController() {
  return createController<{
    isOpen: () => boolean;
    open: (options?: ChangeOptions<PopupOpenChangeReason>) => boolean;
    close: (options?: ChangeOptions<PopupOpenChangeReason>) => boolean;
    toggle: (options?: ChangeOptions<PopupOpenChangeReason>) => boolean;
    setOpen: (
      open: boolean,
      options?: ChangeOptions<PopupOpenChangeReason>
    ) => boolean;
  }>();
}

export interface PopoverOptions {
  open?: boolean;
  defaultOpen?: boolean;
  onOpenChange?: (
    open: boolean,
    details: ChangeDetails<PopupOpenChangeReason>
  ) => void;
  dismissible?: boolean;
  disabled?: boolean;
  accessibilityLabel?: string;
  offPage?: OffPageDescriptor[];
  stack?: LayerStack;
  placement?: Placement;
  align?: Align;
  offset?: number;
  margin?: number;
  controller?: PopoverController;
}

export interface PopoverState {
  open: boolean;
  disabled?: boolean;
}

/**
 * Anchored interactive floating surface reusing `createPopup` + `LayerStack` +
 * `offPage` / `reveals`.
 */
export const popover = definePrimitive({
  name: "popover",
  options: {
    open: "boolean",
    defaultOpen: "boolean",
    onOpenChange: "callback",
    dismissible: "boolean",
    disabled: "boolean",
    accessibilityLabel: "string",
    offPage: "value",
    stack: "value",
    placement: "string",
    align: "string",
    offset: "number",
    margin: "number",
    controller: "value",
  },
  state: (options: PopoverOptions): PopoverState => ({
    open: options.open ?? options.defaultOpen ?? false,
    disabled: options.disabled,
  }),
  controlled: ["open"],
  sync: (options) => {
    const patch: Partial<PopoverState> = {};
    if (options.open !== undefined) patch.open = options.open;
    if (options.disabled !== undefined) patch.disabled = options.disabled;
    return patch;
  },
  api: (context) => {
    const popup = createPopup(context, {
      triggerSlot: "trigger",
      restoreFocusOnClose: true,
      stack: context.options().stack,
    });

    const initialOffPage = context.options().offPage;
    if (Array.isArray(initialOffPage)) {
      for (const stub of initialOffPage) {
        const unsub = declareOffPage({
          ...stub,
          revealBy: stub.revealBy ?? context.id,
        });
        context.onDestroy(unsub);
      }
    }

    return {
      isOpen: () => popup.isOpen(),
      open: (opts?: ChangeOptions<PopupOpenChangeReason>) =>
        context.options().disabled ? false : popup.open(opts),
      close: (opts?: ChangeOptions<PopupOpenChangeReason>) => popup.close(opts),
      toggle: (opts?: ChangeOptions<PopupOpenChangeReason>) =>
        context.options().disabled ? false : popup.toggle(opts),
      setOpen: (next: boolean, opts?: ChangeOptions<PopupOpenChangeReason>) =>
        context.options().disabled ? false : popup.setOpen(next, opts),
      internal: {
        popup,
        options: () => context.options(),
      },
    };
  },
  slots: (slot) => ({
    root: slot({}),
    trigger: slot<{}, { open: boolean; disabled: boolean }>({
      state: (state) => ({ open: state.open, disabled: Boolean(state.disabled) }),
      bindings: (state, part) => ({
        role: "button",
        focusable: !state.disabled,
        disabled: Boolean(state.disabled),
        accessibilityLabel: part.api.internal.options().accessibilityLabel,
        accessibilityState: {
          expanded: state.open,
          hasPopup: true,
          disabled: Boolean(state.disabled),
        },
        captureKeys: state.open ? ["escape"] : [],
        onKeyDown: (event) => {
          if (event.key === "Escape" && state.open) {
            part.api.internal.popup.onCancel();
          }
        },
      }),
      press: (part, event) => {
        part.api.toggle({ reason: "trigger-press", event });
      },
    }),
    content: slot<{}, { open: boolean }>({
      present: (state) => state.open,
      state: (state) => ({ open: state.open }),
      bindings: (_state, part) => {
        const opts = part.api.internal.options();
        return {
          role: "dialog",
          accessibilityLabel: opts.accessibilityLabel,
          anchor: part.api.internal.popup.anchor(),
          placement: opts.placement ?? "bottom",
          align: opts.align ?? "center",
          offset: opts.offset ?? 6,
          margin: opts.margin ?? 8,
          onPressOutside: () => part.api.internal.popup.onPressOutside(),
          onCancel: () => part.api.internal.popup.onCancel(),
        };
      },
    }),
    close: slot({
      bindings: () => ({
        role: "button",
        focusable: true,
        accessibilityLabel: "Close",
      }),
      press: (part, event) => {
        part.api.close({ reason: "trigger-press", event });
      },
    }),
  }),
  agent: {
    actions: ["open", "close", "toggle"],
    reveals: true,
    label: (opts: PopoverOptions) => opts.accessibilityLabel,
  },
});

// ============================================================================
// Tooltip
// ============================================================================

export type TooltipChangeReason =
  | "hover"
  | "focus"
  | "blur"
  | "escape-key"
  | "imperative";

export type TooltipController = ReturnType<typeof createTooltipController>;

export function createTooltipController() {
  return createController<{
    isOpen: () => boolean;
    open: (options?: ChangeOptions<TooltipChangeReason>) => boolean;
    close: (options?: ChangeOptions<TooltipChangeReason>) => boolean;
  }>();
}

export interface TooltipOptions {
  open?: boolean;
  defaultOpen?: boolean;
  onOpenChange?: (
    open: boolean,
    details: ChangeDetails<TooltipChangeReason>
  ) => void;
  /** Optional text exposed to the Agent Bridge when rendered as a hint. */
  text?: string;
  /** Hover open delay in milliseconds (defaults to `0`). */
  openDelayMs?: number;
  /** Hover close delay in milliseconds (defaults to `0`). */
  closeDelayMs?: number;
  disabled?: boolean;
  accessibilityLabel?: string;
  placement?: Placement;
  align?: Align;
  offset?: number;
  margin?: number;
  controller?: TooltipController;
}

export interface TooltipState {
  open: boolean;
  disabled?: boolean;
}

/**
 * Lightweight non-modal hover/focus tooltip hint with timer cleanup and Escape dismissal.
 */
export const tooltip = definePrimitive({
  name: "tooltip",
  options: {
    open: "boolean",
    defaultOpen: "boolean",
    onOpenChange: "callback",
    text: "string",
    openDelayMs: "number",
    closeDelayMs: "number",
    disabled: "boolean",
    accessibilityLabel: "string",
    placement: "string",
    align: "string",
    offset: "number",
    margin: "number",
    controller: "value",
  },
  state: (options: TooltipOptions): TooltipState => ({
    open: options.open ?? options.defaultOpen ?? false,
    disabled: options.disabled,
  }),
  controlled: ["open"],
  sync: (options) => {
    const patch: Partial<TooltipState> = {};
    if (options.open !== undefined) patch.open = options.open;
    if (options.disabled !== undefined) patch.disabled = options.disabled;
    return patch;
  },
  api: (context) => {
    const change = createChange<TooltipOptions, TooltipState, TooltipChangeReason>(
      context
    );
    let timer: ReturnType<typeof setTimeout> | undefined;

    const clearTimer = () => {
      if (timer !== undefined && typeof clearTimeout === "function") {
        clearTimeout(timer);
      }
      timer = undefined;
    };

    const setOpen = (
      next: boolean,
      opts: ChangeOptions<TooltipChangeReason> = {}
    ): boolean => {
      clearTimer();
      if (next && context.options().disabled) return false;
      return change("open", next, {
        reason: opts.reason ?? "imperative",
        ...opts,
      });
    };

    const scheduleOpen = (reason: TooltipChangeReason = "hover") => {
      clearTimer();
      if (context.options().disabled) return;
      const delay = context.options().openDelayMs ?? 0;
      if (delay > 0 && typeof setTimeout === "function") {
        timer = setTimeout(() => {
          timer = undefined;
          setOpen(true, { reason });
        }, delay);
      } else {
        setOpen(true, { reason });
      }
    };

    const scheduleClose = (reason: TooltipChangeReason = "hover") => {
      clearTimer();
      const delay = context.options().closeDelayMs ?? 0;
      if (delay > 0 && typeof setTimeout === "function") {
        timer = setTimeout(() => {
          timer = undefined;
          setOpen(false, { reason });
        }, delay);
      } else {
        setOpen(false, { reason });
      }
    };

    context.onDestroy(() => clearTimer());

    return {
      isOpen: () => context.store.get().open,
      open: (opts?: ChangeOptions<TooltipChangeReason>) => setOpen(true, opts),
      close: (opts?: ChangeOptions<TooltipChangeReason>) => setOpen(false, opts),
      internal: {
        scheduleOpen,
        scheduleClose,
        anchor: () => context.ref("trigger"),
        options: () => context.options(),
      },
    };
  },
  slots: (slot) => ({
    root: slot({}),
    trigger: slot<{}, { open: boolean }>({
      state: (state) => ({ open: state.open }),
      bindings: (state, part) => ({
        focusable: !state.disabled,
        disabled: Boolean(state.disabled),
        captureKeys: state.open ? ["escape"] : [],
        onMouseEnter: () => part.api.internal.scheduleOpen("hover"),
        onMouseLeave: () => part.api.internal.scheduleClose("hover"),
        onFocus: () => part.api.open({ reason: "focus" }),
        onBlur: () => part.api.close({ reason: "blur" }),
        onKeyDown: (event) => {
          if (event.key === "Escape" && state.open) {
            part.api.close({ reason: "escape-key", event });
          }
        },
      }),
    }),
    content: slot<{}, { open: boolean; text?: string }>({
      present: (state) => state.open,
      state: (state, part) => ({
        open: state.open,
        text: part.api.internal.options().text,
      }),
      bindings: (_state, part) => {
        const opts = part.api.internal.options();
        // shortcut: nsh 0.9.0 AccessibilityRole lacks "tooltip", upgrade to "tooltip" when upstream adds it.
        return {
          role: "summary",
          accessibilityLabel: opts.accessibilityLabel ?? opts.text,
          anchor: part.api.internal.anchor(),
          placement: opts.placement ?? "top",
          align: opts.align ?? "center",
          offset: opts.offset ?? 6,
          margin: opts.margin ?? 8,
        };
      },
    }),
  }),
  agent: {
    actions: ["open", "close"],
    label: (opts: TooltipOptions) => opts.accessibilityLabel ?? opts.text,
    text: (_state, api) => {
      const t = api.internal.options().text;
      return t ? [t] : [];
    },
  },
});
