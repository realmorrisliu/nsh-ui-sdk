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
}

export interface PopupState {
  open: boolean;
}

export interface PopupBehavior {
  isOpen(): boolean;
  isTop(): boolean;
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

    const ok = change("open", next as State["open"], {
      reason: options.reason ?? "imperative",
      source: options.source,
      event: options.event,
    });

    if (ok && !next && restoreFocusOnClose) {
      const reason = options.reason ?? "imperative";
      if (reason === "escape-key" || reason === "select") {
        context.ref(triggerSlot)?.focus();
      }
    }
    return ok;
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

  syncLayerMembership(Boolean(context.store.get().open));

  const unsubStore = context.store.subscribe((changedKeys) => {
    if (changedKeys.includes("open" as keyof State & string)) {
      syncLayerMembership(Boolean(context.store.get().open));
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
      if (entering) {
        clearTimers();
      } else {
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
