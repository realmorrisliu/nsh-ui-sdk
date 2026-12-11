import type { Align, Placement } from "nsh";
import {
  type LayerStack,
  type PopupOpenChangeReason,
  createPopup,
} from "../behaviors/popup";
import { createSelection } from "../behaviors/selection";
import { createTypeahead, isComposingKeyEvent } from "../behaviors/typeahead";
import { createChange } from "../kernel/change";
import { createController } from "../kernel/controller";
import type { ChangeDetails, ChangeOptions } from "../kernel/details";
import { definePrimitive } from "../kernel/primitive";
import { selects } from "../kernel/selects";
import { createOrder } from "../nsh/order";

export type ComboboxValueChangeReason =
  | "item-press"
  | "keyboard"
  | "clear"
  | "imperative";

export interface ComboboxItemData {
  value: string;
  label: string;
  disabled?: boolean;
}

export type ComboboxController<T extends string = string> = ReturnType<
  typeof createComboboxController<T>
>;

export function createComboboxController<T extends string = string>() {
  return createController<{
    getValue: () => T | null;
    setValue: (
      value: T | null,
      options?: ChangeOptions<ComboboxValueChangeReason>
    ) => boolean;
    getQuery: () => string;
    setQuery: (query: string) => void;
    isOpen: () => boolean;
    setOpen: (
      open: boolean,
      options?: ChangeOptions<PopupOpenChangeReason>
    ) => boolean;
  }>();
}

export interface ComboboxOptions<T extends string = string> {
  value?: T | null;
  defaultValue?: T | null;
  onValueChange?: (
    value: T | null,
    details: ChangeDetails<ComboboxValueChangeReason>
  ) => void;
  open?: boolean;
  defaultOpen?: boolean;
  onOpenChange?: (
    open: boolean,
    details: ChangeDetails<PopupOpenChangeReason>
  ) => void;
  query?: string;
  defaultQuery?: string;
  onQueryChange?: (query: string) => void;
  placeholder?: string;
  disabled?: boolean;
  pending?: boolean;
  error?: string;
  accessibilityLabel?: string;
  stack?: LayerStack;
  placement?: Placement;
  align?: Align;
  offset?: number;
  margin?: number;
  controller?: ComboboxController<T>;
}

export interface ComboboxState {
  value: string | null;
  open: boolean;
  query: string;
  highlighted: string | null;
}

export interface ComboboxItemSlotProps {
  id?: string;
  value: string;
  label?: string;
  disabled?: boolean;
  order?: number;
}

/**
 * Combobox primitive composed from `createPopup` + `createSelection` +
 * `createTypeahead` + `selects` O(1) highlight updates + NSH `<Overlay>`.
 */
export const combobox = definePrimitive({
  name: "combobox",
  options: {
    value: "string",
    defaultValue: "string",
    onValueChange: "callback",
    open: "boolean",
    defaultOpen: "boolean",
    onOpenChange: "callback",
    query: "string",
    defaultQuery: "string",
    onQueryChange: "callback",
    placeholder: "string",
    disabled: "boolean",
    pending: "boolean",
    error: "string",
    stack: "value",
    placement: "string",
    align: "string",
    offset: "number",
    margin: "number",
    controller: "value",
  },
  state: (options: ComboboxOptions): ComboboxState => ({
    value: options.value ?? options.defaultValue ?? null,
    open: options.open ?? options.defaultOpen ?? false,
    query: options.query ?? options.defaultQuery ?? "",
    highlighted: options.value ?? options.defaultValue ?? null,
  }),
  live: ["highlighted"],
  controlled: ["value", "open", "query"],
  sync: (options) => {
    const patch: Partial<ComboboxState> = {};
    if (options.value !== undefined) patch.value = options.value;
    if (options.open !== undefined) patch.open = options.open;
    if (options.query !== undefined) patch.query = options.query;
    return patch;
  },
  api: (context) => {
    const change = createChange<
      ComboboxOptions,
      ComboboxState,
      ComboboxValueChangeReason
    >(context);
    const popup = createPopup(context, {
      triggerSlot: "trigger",
      restoreFocusOnClose: true,
      stack: context.options().stack,
    });

    const itemOrder = createOrder<{
      key: string;
      ref: any;
      props: ComboboxItemSlotProps;
      order?: number;
    }>();

    const setValue = (
      next: string | null,
      opts: ChangeOptions<ComboboxValueChangeReason> = {}
    ) => {
      const ok = change("value", next, {
        reason: opts.reason ?? "imperative",
        ...opts,
      });
      if (ok && next !== null) {
        context.store.set({ highlighted: next });
      }
      return ok;
    };

    const setQuery = (nextQuery: string) => {
      context.options().onQueryChange?.(nextQuery);
      if (context.options().query === undefined) {
        context.store.set({ query: nextQuery });
      }
    };

    const selection = createSelection<string, ComboboxValueChangeReason>({
      keys: () => {
        const v = context.store.get().value;
        return v === null ? [] : [v];
      },
      set: (keys, why) => setValue(keys[0] ?? null, why),
      order: () => itemOrder.items().map((i) => i.key),
      selectable: (key) => {
        const item = itemOrder.get(key);
        return !item?.props.disabled;
      },
    });

    const visibleItems = () => {
      const q = context.store.get().query.trim().toLowerCase();
      return itemOrder.items().filter((entry) => {
        if (!q) return true;
        const label = (entry.props.label ?? entry.key).toLowerCase();
        return label.includes(q) || entry.key.toLowerCase().includes(q);
      });
    };

    const moveHighlight = (delta: 1 | -1) => {
      const list = visibleItems().filter((i) => !i.props.disabled);
      if (list.length === 0) return;
      const cur = context.store.get().highlighted;
      const idx = cur ? list.findIndex((i) => i.key === cur) : -1;
      const nextIdx =
        idx < 0
          ? delta > 0
            ? 0
            : list.length - 1
          : (idx + delta + list.length) % list.length;
      const target = list[nextIdx];
      if (target) {
        context.store.set({ highlighted: target.key });
        target.ref?.reveal({ vertical: "nearest" });
      }
    };

    const typeahead = createTypeahead({
      items: () =>
        visibleItems().map((entry) => ({
          key: entry.key,
          label: entry.props.label ?? entry.key,
          disabled: entry.props.disabled,
        })),
      activeKey: () => context.store.get().highlighted,
      onMatch: (key) => {
        context.store.set({ highlighted: key });
      },
    });

    const syncHighlightedToVisible = () => {
      const visible = visibleItems().filter((i) => !i.props.disabled);
      const cur = context.store.get().highlighted;
      if (!cur || !visible.some((i) => i.key === cur)) {
        context.store.set({ highlighted: visible[0]?.key ?? null });
      }
    };

    const unsubStore = context.store.subscribe((changedKeys) => {
      if (changedKeys.includes("open") && !context.store.get().open) {
        if (context.store.get().query !== "") {
          setQuery("");
        }
        context.store.set({ highlighted: context.store.get().value });
        return;
      }
      if (changedKeys.includes("query") && context.store.get().open) {
        syncHighlightedToVisible();
      }
    });

    context.onDestroy(() => {
      unsubStore();
      itemOrder.clear();
    });

    return {
      getValue: () => context.store.get().value,
      setValue,
      getQuery: () => context.store.get().query,
      setQuery,
      isOpen: () => popup.isOpen(),
      setOpen: (open: boolean, opts?: ChangeOptions<PopupOpenChangeReason>) =>
        popup.setOpen(open, opts),
      internal: {
        popup,
        selection,
        itemOrder,
        visibleItems,
        moveHighlight,
        typeahead,
        options: () => context.options(),
      },
    };
  },
  slots: (slot) => ({
    root: slot({}),
    trigger: slot<{}, { open: boolean; value: string | null }>({
      state: (state) => ({ open: state.open, value: state.value }),
      bindings: (state, part) => ({
        role: "combobox",
        focusable: true,
        accessibilityState: {
          expanded: state.open,
          hasPopup: true,
        },
        captureKeys: state.open
          ? ["up", "down", "enter", "escape"]
          : ["down", "enter", "space"],
        onKeyDown: (event) => {
          if (isComposingKeyEvent(event)) return;
          if (!state.open) {
            if (
              event.key === "ArrowDown" ||
              event.key === "Enter" ||
              event.key === " "
            ) {
              part.api.setOpen(true, { reason: "trigger-press", event });
              return;
            }
            part.api.internal.typeahead.onKeyDown(event);
            return;
          }
          if (event.key === "ArrowDown") {
            part.api.internal.moveHighlight(1);
          } else if (event.key === "ArrowUp") {
            part.api.internal.moveHighlight(-1);
          } else if (event.key === "Enter") {
            const hi = part.store.get().highlighted;
            if (hi) {
              part.api.internal.selection.replace(hi, {
                reason: "keyboard",
                event,
              });
              part.api.setOpen(false, { reason: "select", event });
            }
          } else if (event.key === "Escape") {
            part.api.setOpen(false, { reason: "escape-key", event });
          }
        },
      }),
      press: (part, event) => {
        part.api.internal.popup.toggle({ reason: "trigger-press", event });
      },
    }),
    input: slot({
      bindings: (state, part) => ({
        role: "textbox",
        value: state.query,
        captureKeys: ["up", "down", "enter", "escape"],
        onChange: ({ value }) => {
          part.api.setQuery(value);
          if (!state.open) {
            part.api.setOpen(true, { reason: "input-change" });
          }
        },
        onSubmit: () => {
          if (!part.store.get().open) return;
          const hi = part.store.get().highlighted;
          if (hi) {
            part.api.internal.selection.replace(hi, {
              reason: "keyboard",
            });
            part.api.setOpen(false, { reason: "select" });
          }
        },
        onKeyDown: (event) => {
          if (isComposingKeyEvent(event)) return;
          if (event.key === "ArrowDown") {
            if (!state.open) {
              part.api.setOpen(true, { reason: "input-change", event });
            } else {
              part.api.internal.moveHighlight(1);
            }
          } else if (event.key === "ArrowUp") {
            part.api.internal.moveHighlight(-1);
          } else if (event.key === "Enter") {
            const hi = part.store.get().highlighted;
            if (hi) {
              part.api.internal.selection.replace(hi, {
                reason: "keyboard",
                event,
              });
              part.api.setOpen(false, { reason: "select", event });
            }
          } else if (event.key === "Escape") {
            part.api.setOpen(false, { reason: "escape-key", event });
          }
        },
      }),
    }),
    content: slot<{}, { open: boolean }>({
      present: (state) => state.open,
      state: (state) => ({ open: state.open }),
      bindings: (_, part) => {
        const opts = part.api.internal.options();
        return {
          role: "listbox",
          anchor: part.api.internal.popup.anchor(),
          placement: opts.placement ?? "bottom",
          align: opts.align ?? "start",
          offset: opts.offset ?? 6,
          margin: opts.margin ?? 8,
          onPressOutside: () => part.api.internal.popup.onPressOutside(),
          onCancel: () => part.api.internal.popup.onCancel(),
        };
      },
    }),
    item: slot<
      ComboboxItemSlotProps,
      { selected: boolean; highlighted: boolean; visible: boolean }
    >({
      props: {
        value: "string",
        label: "string",
        disabled: "boolean",
        order: "number",
      },
      selects: selects<ComboboxState, any, ComboboxItemSlotProps>({
        value: ({ key }) => [key],
        highlighted: ({ key }) => [key],
        query: "*",
      }),
      present: (state, part) => {
        const q = state.query.trim().toLowerCase();
        if (!q) return true;
        const label = (part.props.label ?? part.key).toLowerCase();
        return label.includes(q) || part.key.toLowerCase().includes(q);
      },
      state: (state, part) => {
        const q = state.query.trim().toLowerCase();
        const label = (part.props.label ?? part.key).toLowerCase();
        const visible = !q || label.includes(q) || part.key.toLowerCase().includes(q);
        return {
          selected: state.value === part.key,
          highlighted: state.highlighted === part.key,
          visible,
        };
      },
      bindings: (state, part) => ({
        role: "option",
        focusable: false,
        disabled: part.props.disabled,
        accessibilityLabel: part.props.label ?? part.key,
        accessibilityState: {
          selected: state.value === part.key,
          disabled: Boolean(part.props.disabled),
        },
        onMouseEnter: () => {
          part.store.set({ highlighted: part.key });
        },
      }),
      press: (part, event) => {
        part.api.internal.selection.replace(part.key, {
          reason: "item-press",
          event,
        });
        part.api.setOpen(false, { reason: "select", event });
      },
      bind: (ref, part) =>
        part.api.internal.itemOrder.register({
          key: part.key,
          ref,
          props: part.props,
          order: part.props.order,
        }),
    }),
  }),
  agent: {
    actions: ["setValue", "setOpen", "setQuery"],
    closed: true,
    items: (api) =>
      api.internal.itemOrder.items().map((entry) => ({
        value: entry.key,
        label: entry.props.label ?? entry.key,
        disabled: Boolean(entry.props.disabled),
      })),
  },
});
