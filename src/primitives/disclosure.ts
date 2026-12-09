import { declareOffPage, type OffPageDescriptor } from "../agent/index";
import { createChange } from "../kernel/change";
import { createController } from "../kernel/controller";
import type { ChangeDetails, ChangeOptions } from "../kernel/details";
import { definePrimitive } from "../kernel/primitive";

export type DisclosureOpenChangeReason =
  | "trigger-press"
  | "keyboard"
  | "imperative";

export type DisclosureController = ReturnType<
  typeof createDisclosureController
>;

export function createDisclosureController() {
  return createController<{
    isOpen: () => boolean;
    setOpen: (
      open: boolean,
      options?: ChangeOptions<DisclosureOpenChangeReason>
    ) => boolean;
    open: (options?: ChangeOptions<DisclosureOpenChangeReason>) => boolean;
    close: (options?: ChangeOptions<DisclosureOpenChangeReason>) => boolean;
    toggle: (options?: ChangeOptions<DisclosureOpenChangeReason>) => boolean;
    focus: () => void;
  }>();
}

export interface DisclosureOptions {
  open?: boolean;
  defaultOpen?: boolean;
  onOpenChange?: (
    open: boolean,
    details: ChangeDetails<DisclosureOpenChangeReason>
  ) => void;
  disabled?: boolean;
  accessibilityLabel?: string;
  accessibilityHint?: string;
  offPage?: OffPageDescriptor[];
  controller?: DisclosureController;
}

export interface DisclosureState {
  open: boolean;
  disabled?: boolean;
}

/**
 * Headless Disclosure (collapsible section) primitive with controlled /
 * uncontrolled `open` state, `expanded` + `accessibilityControls` ARIA linking,
 * cold-start `declareOffPage` stubs, and Agent Bridge (`setOpen`, `reveals: true`).
 */
export const disclosure = definePrimitive({
  name: "disclosure",
  options: {
    open: "boolean",
    defaultOpen: "boolean",
    onOpenChange: "callback",
    disabled: "boolean",
    accessibilityLabel: "string",
    accessibilityHint: "string",
    offPage: "value",
    controller: "value",
  },
  state: (options: DisclosureOptions): DisclosureState => ({
    open: options.open ?? options.defaultOpen ?? false,
    disabled: options.disabled,
  }),
  controlled: ["open"],
  sync: (options) => {
    const patch: Partial<DisclosureState> = {};
    if (options.open !== undefined) patch.open = options.open;
    if (options.disabled !== undefined) patch.disabled = options.disabled;
    return patch;
  },
  api: (context) => {
    const change = createChange<
      DisclosureOptions,
      DisclosureState,
      DisclosureOpenChangeReason
    >(context);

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

    const setOpen = (
      next: boolean,
      opts: ChangeOptions<DisclosureOpenChangeReason> = {}
    ): boolean => {
      if (context.options().disabled) {
        return false;
      }
      return change("open", next, {
        reason: opts.reason ?? "imperative",
        ...opts,
      });
    };

    const open = (opts?: ChangeOptions<DisclosureOpenChangeReason>) =>
      setOpen(true, opts);
    const close = (opts?: ChangeOptions<DisclosureOpenChangeReason>) =>
      setOpen(false, opts);
    const toggle = (opts?: ChangeOptions<DisclosureOpenChangeReason>) =>
      setOpen(!context.store.get().open, opts);

    return {
      isOpen: () => context.store.get().open,
      setOpen,
      open,
      close,
      toggle,
      focus: () => context.ref("trigger")?.focus(),
      internal: {
        options: () => context.options(),
        contentRef: () => context.ref("content"),
      },
    };
  },
  slots: (slot) => ({
    root: slot({}),
    trigger: slot<{}, { open: boolean; disabled: boolean }>({
      state: (state) => ({
        open: state.open,
        disabled: Boolean(state.disabled),
      }),
      bindings: (state, part) => {
        const opts = part.api.internal.options();
        const disabled = Boolean(state.disabled);
        return {
          role: "button",
          focusable: !disabled,
          disabled,
          accessibilityLabel: opts.accessibilityLabel,
          accessibilityHint: opts.accessibilityHint,
          accessibilityControls: part.api.internal.contentRef() ?? null,
          accessibilityState: {
            expanded: state.open,
            disabled,
          },
          captureKeys: ["enter", "space"],
          onKeyDown: (event) => {
            if (event.key === "Enter" || event.key === " ") {
              part.api.toggle({ reason: "keyboard", event });
            }
          },
        };
      },
      press: (part, event) => {
        part.api.toggle({ reason: "trigger-press", event });
      },
    }),
    content: slot<{}, { open: boolean }>({
      present: (state) => state.open,
      state: (state) => ({ open: state.open }),
      bindings: (_state, part) => ({
        role: "region",
        accessibilityLabel: part.api.internal.options().accessibilityLabel,
      }),
    }),
  }),
  agent: {
    actions: ["setOpen"],
    reveals: true,
    label: (opts: DisclosureOptions) => opts.accessibilityLabel,
  },
});
