import { fuzzyScore } from "../behaviors/fuzzy";
import { createListbox } from "../behaviors/listbox";
import {
  type LayerStack,
  type PopupOpenChangeReason,
  createPopup,
} from "../behaviors/popup";
import { isComposingKeyEvent } from "../behaviors/typeahead";
import { createController } from "../kernel/controller";
import type { ChangeDetails, ChangeOptions } from "../kernel/details";
import { definePrimitive } from "../kernel/primitive";
import { selects } from "../kernel/selects";
import { createOrder } from "../nsh/order";

export interface CommandPaletteItemSlotProps {
  id?: string;
  value: string;
  label?: string;
  keywords?: string[];
  disabled?: boolean;
  order?: number;
  onSelect?: () => void;
}

export type CommandPaletteController = ReturnType<
  typeof createCommandPaletteController
>;

export function createCommandPaletteController() {
  return createController<{
    isOpen: () => boolean;
    open: (options?: ChangeOptions<PopupOpenChangeReason>) => boolean;
    close: (options?: ChangeOptions<PopupOpenChangeReason>) => boolean;
    toggle: (options?: ChangeOptions<PopupOpenChangeReason>) => boolean;
    getQuery: () => string;
    setQuery: (query: string) => void;
    select: (key: string) => boolean;
  }>();
}

export interface CommandPaletteOptions {
  open?: boolean;
  defaultOpen?: boolean;
  onOpenChange?: (
    open: boolean,
    details: ChangeDetails<PopupOpenChangeReason>
  ) => void;
  query?: string;
  defaultQuery?: string;
  onQueryChange?: (query: string) => void;
  onSelect?: (key: string) => void;
  closeOnSelect?: boolean;
  placeholder?: string;
  accessibilityLabel?: string;
  stack?: LayerStack;
  controller?: CommandPaletteController;
}

export interface CommandPaletteState {
  open: boolean;
  query: string;
  highlighted: string | null;
  lastInvoked: string | null;
}

/**
 * Composed CommandPalette primitive uniting `createPopup` + `createListbox` +
 * `fuzzyScore` without duplicating filtering or overlay dismissal logic.
 */
export const commandPalette = definePrimitive({
  name: "command-palette",
  options: {
    open: "boolean",
    defaultOpen: "boolean",
    onOpenChange: "callback",
    query: "string",
    defaultQuery: "string",
    onQueryChange: "callback",
    onSelect: "callback",
    closeOnSelect: "boolean",
    placeholder: "string",
    accessibilityLabel: "string",
    stack: "value",
    controller: "value",
  },
  state: (options: CommandPaletteOptions): CommandPaletteState => ({
    open: options.open ?? options.defaultOpen ?? false,
    query: options.query ?? options.defaultQuery ?? "",
    highlighted: null,
    lastInvoked: null,
  }),
  live: ["highlighted"],
  controlled: ["open", "query"],
  sync: (options) => {
    const patch: Partial<CommandPaletteState> = {};
    if (options.open !== undefined) patch.open = options.open;
    if (options.query !== undefined) patch.query = options.query;
    return patch;
  },
  api: (context) => {
    const popup = createPopup(context, {
      triggerSlot: "trigger",
      restoreFocusOnClose: true,
      stack: context.options().stack,
    });

    const itemOrder = createOrder<{
      key: string;
      ref: any;
      props: CommandPaletteItemSlotProps;
      order?: number;
    }>();

    const setQuery = (nextQuery: string) => {
      context.options().onQueryChange?.(nextQuery);
      if (context.options().query === undefined) {
        context.store.set({ query: nextQuery });
      }
    };

    const listbox = createListbox<string>({
      items: () =>
        itemOrder.items().map((entry) => ({
          key: entry.key,
          label: entry.props.label ?? entry.key,
          keywords: entry.props.keywords,
          disabled: entry.props.disabled,
        })),
      query: () => context.store.get().query,
      highlighted: () => context.store.get().highlighted,
      onHighlight: (key) => {
        context.store.set({ highlighted: key });
        if (key !== null) {
          itemOrder.get(key)?.ref?.reveal?.({ vertical: "nearest" });
        }
      },
      focusMode: "virtual",
      loop: true,
    });

    const select = (key: string): boolean => {
      const entry = itemOrder.get(key);
      if (!entry || entry.props.disabled) return false;
      context.store.set({ lastInvoked: key });
      entry.props.onSelect?.();
      context.options().onSelect?.(key);
      if (context.options().closeOnSelect ?? true) {
        popup.close({ reason: "select" });
      }
      return true;
    };

    const unsub = context.store.subscribe((changedKeys) => {
      if (changedKeys.includes("open")) {
        if (context.store.get().open) {
          listbox.syncHighlight();
        } else if (context.store.get().query !== "") {
          setQuery("");
        }
        return;
      }
      if (changedKeys.includes("query") && context.store.get().open) {
        const first = listbox.filteredItems().find((i) => !i.disabled);
        context.store.set({ highlighted: first?.key ?? null });
      }
    });

    context.onDestroy(() => {
      unsub();
      itemOrder.clear();
    });

    return {
      isOpen: () => popup.isOpen(),
      open: (opts?: ChangeOptions<PopupOpenChangeReason>) => popup.open(opts),
      close: (opts?: ChangeOptions<PopupOpenChangeReason>) => popup.close(opts),
      toggle: (opts?: ChangeOptions<PopupOpenChangeReason>) => popup.toggle(opts),
      getQuery: () => context.store.get().query,
      setQuery,
      select,
      internal: {
        popup,
        listbox,
        itemOrder,
        options: () => context.options(),
      },
    };
  },
  slots: (slot) => ({
    root: slot({}),
    trigger: slot({
      bindings: (state) => ({
        role: "button",
        focusable: true,
        accessibilityState: { expanded: state.open, hasPopup: true },
      }),
      press: (part, event) => {
        part.api.toggle({ reason: "trigger-press", event });
      },
    }),
    content: slot<{}, { open: boolean }>({
      present: (state) => state.open,
      state: (state) => ({ open: state.open }),
      bindings: (_state, part) => ({
        role: "dialog",
        accessibilityLabel:
          part.api.internal.options().accessibilityLabel ?? "Command Palette",
        onPressOutside: () => part.api.internal.popup.onPressOutside(),
        onCancel: () => part.api.internal.popup.onCancel(),
      }),
    }),
    input: slot({
      bindings: (state, part) => ({
        role: "textbox",
        value: state.query,
        placeholder: part.api.internal.options().placeholder ?? "Type a command...",
        captureKeys: ["up", "down", "home", "end", "enter", "escape"],
        onChange: ({ value }) => {
          part.api.setQuery(value);
        },
        onSubmit: () => {
          const hi = part.store.get().highlighted;
          if (hi) part.api.select(hi);
        },
        onKeyDown: (event) => {
          if (isComposingKeyEvent(event)) return;
          if (part.api.internal.listbox.onKeyDown(event)) return;
          if (event.key === "Enter") {
            const hi = part.store.get().highlighted;
            if (hi) part.api.select(hi);
          } else if (event.key === "Escape") {
            part.api.close({ reason: "escape-key", event });
          }
        },
      }),
    }),
    item: slot<
      CommandPaletteItemSlotProps,
      { highlighted: boolean; visible: boolean }
    >({
      props: {
        value: "string",
        label: "string",
        keywords: "value",
        disabled: "boolean",
        order: "number",
        onSelect: "callback",
      },
      selects: selects<CommandPaletteState, any, CommandPaletteItemSlotProps>({
        highlighted: ({ key }) => [key],
        query: "*",
      }),
      present: (state, part) => {
        const q = state.query.trim();
        if (!q) return true;
        const label = part.props.label ?? part.key;
        if (fuzzyScore(label, q) > 0 || fuzzyScore(part.key, q) > 0) return true;
        return Boolean(part.props.keywords?.some((kw) => fuzzyScore(kw, q) > 0));
      },
      state: (state, part) => {
        const q = state.query.trim();
        const label = part.props.label ?? part.key;
        const visible =
          !q ||
          fuzzyScore(label, q) > 0 ||
          fuzzyScore(part.key, q) > 0 ||
          Boolean(part.props.keywords?.some((kw) => fuzzyScore(kw, q) > 0));
        return {
          highlighted: state.highlighted === part.key,
          visible,
        };
      },
      bindings: (state, part) => ({
        role: "option",
        focusable: false,
        disabled: Boolean(part.props.disabled),
        accessibilityLabel: part.props.label ?? part.key,
        accessibilityState: {
          selected: state.highlighted === part.key,
          disabled: Boolean(part.props.disabled),
        },
        onMouseEnter: () => {
          if (!part.props.disabled) {
            part.store.set({ highlighted: part.key });
          }
        },
      }),
      press: (part) => {
        part.api.select(part.key);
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
    actions: ["open", "close", "setQuery", "select"],
    closed: true,
    reveals: true,
    label: (opts: CommandPaletteOptions) =>
      opts.accessibilityLabel ?? "Command Palette",
    items: (api) =>
      api.internal.itemOrder.items().map((entry) => ({
        value: entry.key,
        label: entry.props.label ?? entry.key,
        disabled: Boolean(entry.props.disabled),
      })),
  },
});
