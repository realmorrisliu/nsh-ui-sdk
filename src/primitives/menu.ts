import type { Align, Placement } from "nsh";
import {
  type LayerStack,
  type PopupOpenChangeReason,
  createPopup,
} from "../behaviors/popup";
import { createRovingFocus } from "../behaviors/roving-focus";
import { createTypeahead, isTypeaheadKey } from "../behaviors/typeahead";
import { createController } from "../kernel/controller";
import type { ChangeDetails, ChangeOptions } from "../kernel/details";
import { definePrimitive } from "../kernel/primitive";
import { selects } from "../kernel/selects";

export interface MenuItemSlotProps {
  id?: string;
  value: string;
  label?: string;
  disabled?: boolean;
  confirm?: string;
  closeOnSelect?: boolean;
  order?: number;
  onSelect?: () => void;
}

export type MenuController = ReturnType<typeof createMenuController>;

export function createMenuController() {
  return createController<{
    isOpen: () => boolean;
    setOpen: (
      open: boolean,
      options?: ChangeOptions<PopupOpenChangeReason>
    ) => boolean;
    selectItem: (value: string) => boolean;
  }>();
}

export interface MenuOptions {
  open?: boolean;
  defaultOpen?: boolean;
  onOpenChange?: (
    open: boolean,
    details: ChangeDetails<PopupOpenChangeReason>
  ) => void;
  disabled?: boolean;
  dismissible?: boolean;
  loop?: boolean;
  closeOnSelect?: boolean;
  accessibilityLabel?: string;
  onSelect?: (value: string) => void;
  stack?: LayerStack;
  placement?: Placement;
  align?: Align;
  offset?: number;
  margin?: number;
  controller?: MenuController;
}

export interface MenuState {
  open: boolean;
  focused: string | null;
}

/**
 * Headless Menu primitive composed from `createPopup` + `createRovingFocus` +
 * `createTypeahead` + Agent Bridge (`setOpen`, `selectItem`, `reveals: true`).
 */
export const menu = definePrimitive({
  name: "menu",
  options: {
    open: "boolean",
    defaultOpen: "boolean",
    onOpenChange: "callback",
    disabled: "boolean",
    dismissible: "boolean",
    loop: "boolean",
    closeOnSelect: "boolean",
    accessibilityLabel: "string",
    onSelect: "callback",
    stack: "value",
    placement: "string",
    align: "string",
    offset: "number",
    margin: "number",
    controller: "value",
  },
  state: (options: MenuOptions): MenuState => ({
    open: options.open ?? options.defaultOpen ?? false,
    focused: null,
  }),
  live: ["focused"],
  controlled: ["open"],
  sync: (options) =>
    options.open === undefined ? {} : { open: options.open },
  api: (context) => {
    const popup = createPopup(context, {
      triggerSlot: "trigger",
      restoreFocusOnClose: true,
      stack: context.options().stack,
    });

    const roving = createRovingFocus<MenuState, MenuItemSlotProps>(context, {
      key: "focused",
      orientation: () => "vertical",
      loop: () => context.options().loop ?? true,
    });

    const typeahead = createTypeahead({
      items: () =>
        roving.order().map((entry) => ({
          key: entry.key,
          label: entry.props.label ?? entry.key,
          disabled: entry.props.disabled,
        })),
      activeKey: () => context.store.get().focused,
      onMatch: (key) => {
        roving.setStop(key);
        context.ref("item", key)?.focus();
      },
    });

    const selectItem = (value: string): boolean => {
      const entry = roving.order().find((item) => item.key === value);
      if (entry?.props.disabled) {
        return false;
      }
      entry?.props.onSelect?.();
      context.options().onSelect?.(value);
      const shouldClose =
        entry?.props.closeOnSelect ?? context.options().closeOnSelect ?? true;
      if (shouldClose) {
        popup.close({ reason: "select" });
      }
      return true;
    };

    return {
      isOpen: () => popup.isOpen(),
      isTop: () => popup.isTop(),
      setOpen: (
        next: boolean,
        opts?: ChangeOptions<PopupOpenChangeReason>
      ) => popup.setOpen(next, opts),
      open: (opts?: ChangeOptions<PopupOpenChangeReason>) => popup.open(opts),
      close: (opts?: ChangeOptions<PopupOpenChangeReason>) => popup.close(opts),
      toggle: (opts?: ChangeOptions<PopupOpenChangeReason>) =>
        popup.toggle(opts),
      selectItem,
      internal: {
        popup,
        roving,
        typeahead,
        accessibilityLabel: () => context.options().accessibilityLabel,
        options: () => context.options(),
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
        captureKeys: ["down", "enter", "space"],
        onKeyDown: (event) => {
          if (event.key === "ArrowDown" || event.key === "Enter" || event.key === " ") {
            part.api.open({ reason: "trigger-press", event });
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
          role: "menu",
          anchor: part.api.internal.popup.anchor(),
          placement: opts.placement ?? "bottom",
          align: opts.align ?? "start",
          offset: opts.offset ?? 6,
          margin: opts.margin ?? 8,
          onPressOutside: () => part.api.internal.popup.onPressOutside(),
          onCancel: () => part.api.internal.popup.onCancel(),
          onKeyDown: (event) => {
            if (event.key === "Escape") {
              part.api.internal.popup.onCancel();
              return;
            }
            if (isTypeaheadKey(event)) {
              part.api.internal.typeahead.onKeyDown(event);
            }
          },
        };
      },
    }),
    item: slot<MenuItemSlotProps, { focused: boolean }>({
      props: {
        value: "string",
        label: "string",
        disabled: "boolean",
        confirm: "string",
        closeOnSelect: "boolean",
        order: "number",
        onSelect: "callback",
      },
      selects: selects<MenuState, any, MenuItemSlotProps>({
        focused: ({ key }) => [key],
      }),
      state: (state, part) => ({
        focused: state.focused === part.key,
      }),
      bindings: (state, part) => ({
        role: "menuitem",
        focusable: part.api.internal.roving.focusable(state, part),
        captureKeys: part.api.internal.roving.captureKeys(),
        disabled: part.props.disabled,
        accessibilityLabel: part.props.label ?? part.key,
        accessibilityState: {
          disabled: Boolean(part.props.disabled),
        },
        onFocus: () => {
          part.api.internal.roving.setStop(part.key);
        },
        onMouseEnter: () => {
          if (!part.props.disabled) {
            part.api.internal.roving.setStop(part.key);
          }
        },
        onKeyDown: (event) => {
          if (event.key === "Escape") {
            part.api.internal.popup.onCancel();
            return;
          }
          if (event.key === "Enter" || event.key === " ") {
            part.api.selectItem(part.key);
            return;
          }
          if (isTypeaheadKey(event) && part.api.internal.typeahead.onKeyDown(event)) {
            return;
          }
          part.api.internal.roving.onKeyDown(part, event);
        },
      }),
      press: (part) => {
        part.api.selectItem(part.key);
      },
      bind: (ref, part) => part.api.internal.roving.bind(ref, part),
    }),
  }),
  agent: {
    actions: ["setOpen", "selectItem"],
    closed: true,
    reveals: true,
    label: (opts: MenuOptions) => opts.accessibilityLabel,
    items: (api) =>
      api.internal.roving.order().map((entry) => ({
        value: entry.key,
        label: entry.props.label ?? entry.key,
        disabled: Boolean(entry.props.disabled),
      })),
  },
});
