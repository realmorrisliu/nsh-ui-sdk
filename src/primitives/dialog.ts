import { declareOffPage, type OffPageDescriptor } from "../agent/index";
import { createFocusRecovery } from "../behaviors/focus-recovery";
import {
  type LayerStack,
  type PopupOpenChangeReason,
  createPopup,
} from "../behaviors/popup";
import { createController } from "../kernel/controller";
import type { ChangeDetails, ChangeOptions } from "../kernel/details";
import { definePrimitive } from "../kernel/primitive";

export type DialogController = ReturnType<typeof createDialogController>;

export function createDialogController() {
  return createController<{
    isOpen: () => boolean;
    setOpen: (
      open: boolean,
      options?: ChangeOptions<PopupOpenChangeReason>
    ) => boolean;
  }>();
}

export interface DialogOptions {
  open?: boolean;
  defaultOpen?: boolean;
  onOpenChange?: (
    open: boolean,
    details: ChangeDetails<PopupOpenChangeReason>
  ) => void;
  disabled?: boolean;
  dismissible?: boolean;
  animatedExit?: boolean;
  accessibilityLabel?: string;
  offPage?: OffPageDescriptor[];
  stack?: LayerStack;
  controller?: DialogController;
}

export interface DialogState {
  open: boolean;
}

/**
 * Headless Dialog primitive composed from `createPopup` (backed by
 * `LayerStack`) + `createFocusRecovery` + cold-start `declareOffPage` stubs +
 * Agent Bridge (`setOpen`, `reveals: true`).
 */
export const dialog = definePrimitive({
  name: "dialog",
  options: {
    open: "boolean",
    defaultOpen: "boolean",
    onOpenChange: "callback",
    disabled: "boolean",
    dismissible: "boolean",
    animatedExit: "boolean",
    accessibilityLabel: "string",
    offPage: "value",
    stack: "value",
    controller: "value",
  },
  state: (options: DialogOptions): DialogState => ({
    open: options.open ?? options.defaultOpen ?? false,
  }),
  controlled: ["open"],
  sync: (options) =>
    options.open === undefined ? {} : { open: options.open },
  api: (context) => {
    const popup = createPopup(context, {
      triggerSlot: "trigger",
      restoreFocusOnClose: true,
      stack: context.options().stack,
    });

    const recovery = createFocusRecovery({
      fallback: () => context.ref("trigger"),
      when: () => !context.store.get().open,
    });

    const initialOffPage = context.options().offPage;
    if (Array.isArray(initialOffPage)) {
      for (const stub of initialOffPage) {
        const unsub = declareOffPage({
          ...stub,
          revealBy: stub.revealBy ?? context.id,
          revealValue: stub.revealValue ?? true,
        });
        context.onDestroy(unsub);
      }
    }

    return {
      isOpen: () => popup.isOpen(),
      isTop: () => popup.isTop(),
      presence: () => popup.presence(),
      isMounted: () => popup.isMounted(),
      setOpen: (
        next: boolean,
        opts?: ChangeOptions<PopupOpenChangeReason>
      ) => popup.setOpen(next, opts),
      open: (opts?: ChangeOptions<PopupOpenChangeReason>) => popup.open(opts),
      close: (opts?: ChangeOptions<PopupOpenChangeReason>) => popup.close(opts),
      toggle: (opts?: ChangeOptions<PopupOpenChangeReason>) =>
        popup.toggle(opts),
      internal: {
        popup,
        recovery,
        accessibilityLabel: () => context.options().accessibilityLabel,
      },
    };
  },
  slots: (slot) => ({
    root: slot({}),
    trigger: slot<{}, { open: boolean }>({
      state: (state) => ({ open: state.open }),
      bindings: (state, part) => ({
        role: "button",
        focusable: true,
        accessibilityState: {
          expanded: state.open,
          hasPopup: true,
        },
        accessibilityLabel: part.api.internal.accessibilityLabel(),
      }),
      press: (part, event) => {
        part.api.toggle({ reason: "trigger-press", event });
      },
    }),
    backdrop: slot<{}, { open: boolean }>({
      present: (state) => state.open,
      state: (state) => ({ open: state.open }),
      press: (part) => {
        part.api.internal.popup.onPressOutside();
      },
    }),
    content: slot<{}, { open: boolean }>({
      present: (state) => state.open,
      state: (state) => ({ open: state.open }),
      bindings: (_state, part) => ({
        role: "dialog",
        focusable: true,
        accessibilityLabel: part.api.internal.accessibilityLabel(),
        captureKeys: ["escape"],
        onCancel: () => part.api.internal.popup.onCancel(),
        onKeyDown: (event) => {
          if (event.key === "Escape") {
            part.api.internal.popup.onCancel();
          }
        },
        ...part.api.internal.recovery.bindings(part),
      }),
      bind: (ref, part) => part.api.internal.recovery.bind(ref, part),
    }),
    close: slot({
      bindings: () => ({
        role: "button",
        focusable: true,
        accessibilityLabel: "Close",
      }),
      press: (part, event) => {
        part.api.close({ reason: "imperative", event });
      },
    }),
  }),
  agent: {
    actions: ["setOpen"],
    reveals: true,
    label: (opts: DialogOptions) => opts.accessibilityLabel,
  },
});
