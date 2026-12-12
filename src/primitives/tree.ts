import { declareOffPage, type OffPageDescriptor } from "../agent/index";
import { createChange } from "../kernel/change";
import { createController } from "../kernel/controller";
import type { ChangeDetails, ChangeOptions } from "../kernel/details";
import { definePrimitive } from "../kernel/primitive";
import { selects } from "../kernel/selects";
import { createOrder } from "../nsh/order";

export type TreeChangeReason = "item-press" | "keyboard" | "imperative";

export interface TreeItemSlotProps {
  id?: string;
  value: string;
  label?: string;
  parent?: string;
  hasChildren?: boolean;
  disabled?: boolean;
  order?: number;
}

export type TreeController = ReturnType<typeof createTreeController>;

export function createTreeController() {
  return createController<{
    getSelected: () => string | null;
    getExpanded: () => string[];
    getFocused: () => string | null;
    expand: (key: string, options?: ChangeOptions<TreeChangeReason>) => boolean;
    collapse: (key: string, options?: ChangeOptions<TreeChangeReason>) => boolean;
    toggle: (key: string, options?: ChangeOptions<TreeChangeReason>) => boolean;
    select: (
      key: string | null,
      options?: ChangeOptions<TreeChangeReason>
    ) => boolean;
  }>();
}

export interface TreeOptions {
  selected?: string | null;
  defaultSelected?: string | null;
  onSelectedChange?: (
    selected: string | null,
    details: ChangeDetails<TreeChangeReason>
  ) => void;
  expanded?: string[];
  defaultExpanded?: string[];
  onExpandedChange?: (
    expanded: string[],
    details: ChangeDetails<TreeChangeReason>
  ) => void;
  disabled?: boolean;
  accessibilityLabel?: string;
  offPage?: OffPageDescriptor[];
  controller?: TreeController;
}

export interface TreeState {
  selected: string | null;
  expanded: string[];
  focused: string | null;
  disabled?: boolean;
}

export const tree = definePrimitive({
  name: "tree",
  options: {
    selected: "string",
    defaultSelected: "string",
    onSelectedChange: "callback",
    expanded: "value",
    defaultExpanded: "value",
    onExpandedChange: "callback",
    disabled: "boolean",
    accessibilityLabel: "string",
    offPage: "value",
    controller: "value",
  },
  state: (options: TreeOptions): TreeState => ({
    selected: options.selected ?? options.defaultSelected ?? null,
    expanded: [...(options.expanded ?? options.defaultExpanded ?? [])],
    focused: options.selected ?? options.defaultSelected ?? null,
    disabled: options.disabled,
  }),
  live: ["focused"],
  controlled: ["selected", "expanded"],
  sync: (options) => {
    const patch: Partial<TreeState> = {};
    if (options.selected !== undefined) patch.selected = options.selected;
    if (options.expanded !== undefined) patch.expanded = [...options.expanded];
    if (options.disabled !== undefined) patch.disabled = options.disabled;
    return patch;
  },
  api: (context) => {
    const change = createChange<TreeOptions, TreeState, TreeChangeReason>(
      context
    );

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

    const itemOrder = createOrder<{
      key: string;
      ref: any;
      props: TreeItemSlotProps;
      order?: number;
    }>();

    const isNodeVisible = (key: string): boolean => {
      const expanded = context.store.get().expanded;
      let cur = itemOrder.get(key);
      const seen = new Set<string>();
      while (cur?.props.parent) {
        const parentKey = cur.props.parent;
        if (seen.has(parentKey)) break;
        seen.add(parentKey);
        if (!expanded.includes(parentKey)) return false;
        cur = itemOrder.get(parentKey);
      }
      return true;
    };

    const visibleItems = () =>
      itemOrder.items().filter((entry) => isNodeVisible(entry.key));

    const hasChildren = (key: string): boolean => {
      const entry = itemOrder.get(key);
      if (entry?.props.hasChildren) return true;
      return itemOrder.items().some((i) => i.props.parent === key);
    };

    const focusNode = (key: string) => {
      context.store.set({ focused: key });
      itemOrder.get(key)?.ref?.focus?.();
    };

    const expand = (
      key: string,
      opts: ChangeOptions<TreeChangeReason> = {}
    ): boolean => {
      if (context.options().disabled) return false;
      const cur = context.store.get().expanded;
      if (cur.includes(key)) return true;
      return change("expanded", [...cur, key], {
        reason: opts.reason ?? "imperative",
        ...opts,
      });
    };

    const collapse = (
      key: string,
      opts: ChangeOptions<TreeChangeReason> = {}
    ): boolean => {
      if (context.options().disabled) return false;
      const cur = context.store.get().expanded;
      if (!cur.includes(key)) return true;
      return change(
        "expanded",
        cur.filter((k) => k !== key),
        { reason: opts.reason ?? "imperative", ...opts }
      );
    };

    const toggle = (
      key: string,
      opts: ChangeOptions<TreeChangeReason> = {}
    ): boolean =>
      context.store.get().expanded.includes(key)
        ? collapse(key, opts)
        : expand(key, opts);

    const select = (
      key: string | null,
      opts: ChangeOptions<TreeChangeReason> = {}
    ): boolean => {
      if (context.options().disabled) return false;
      if (key !== null && itemOrder.get(key)?.props.disabled) return false;
      const ok = change("selected", key, {
        reason: opts.reason ?? "imperative",
        ...opts,
      });
      if (ok && key !== null) {
        context.store.set({ focused: key });
      }
      return ok;
    };

    const handleKeyDown = (key: string, event: { key?: string }) => {
      const enabled = visibleItems().filter((i) => !i.props.disabled);
      const idx = enabled.findIndex((i) => i.key === key);
      if (event.key === "ArrowDown") {
        const next = enabled[idx + 1];
        if (next) focusNode(next.key);
      } else if (event.key === "ArrowUp") {
        const prev = enabled[idx - 1];
        if (prev) focusNode(prev.key);
      } else if (event.key === "Home") {
        if (enabled[0]) focusNode(enabled[0].key);
      } else if (event.key === "End") {
        if (enabled[enabled.length - 1])
          focusNode(enabled[enabled.length - 1].key);
      } else if (event.key === "ArrowRight") {
        if (hasChildren(key)) {
          if (!context.store.get().expanded.includes(key)) {
            expand(key, { reason: "keyboard", event });
          } else {
            const firstChild = enabled.find((i) => i.props.parent === key);
            if (firstChild) focusNode(firstChild.key);
          }
        }
      } else if (event.key === "ArrowLeft") {
        if (context.store.get().expanded.includes(key)) {
          collapse(key, { reason: "keyboard", event });
        } else {
          const parentKey = itemOrder.get(key)?.props.parent;
          if (parentKey && !itemOrder.get(parentKey)?.props.disabled) {
            focusNode(parentKey);
          }
        }
      } else if (event.key === "Enter" || event.key === " ") {
        select(key, { reason: "keyboard", event });
      }
    };

    context.onDestroy(() => itemOrder.clear());

    return {
      getSelected: () => context.store.get().selected,
      getExpanded: () => context.store.get().expanded,
      getFocused: () => context.store.get().focused,
      expand,
      collapse,
      toggle,
      select,
      internal: {
        itemOrder,
        isNodeVisible,
        hasChildren,
        focusNode,
        handleKeyDown,
        options: () => context.options(),
      },
    };
  },
  slots: (slot) => ({
    root: slot({
      bindings: (_state, part) => ({
        role: "tree",
        accessibilityLabel: part.api.internal.options().accessibilityLabel,
      }),
    }),
    item: slot<
      TreeItemSlotProps,
      { selected: boolean; expanded: boolean; focused: boolean; visible: boolean }
    >({
      props: {
        value: "string",
        label: "string",
        parent: "string",
        hasChildren: "boolean",
        disabled: "boolean",
        order: "number",
      },
      selects: selects<TreeState, any, TreeItemSlotProps>({
        selected: ({ key }) => [key],
        focused: ({ key }) => [key],
        expanded: "*",
      }),
      present: (_state, part) => part.api.internal.isNodeVisible(part.key),
      state: (state, part) => ({
        selected: state.selected === part.key,
        expanded: state.expanded.includes(part.key),
        focused: state.focused === part.key,
        visible: part.api.internal.isNodeVisible(part.key),
      }),
      bindings: (state, part) => {
        const disabled = Boolean(state.disabled || part.props.disabled);
        const expanded = state.expanded.includes(part.key);
        const hasKids = part.api.internal.hasChildren(part.key);
        return {
          role: "treeitem",
          focusable: !disabled,
          disabled,
          accessibilityLabel: part.props.label ?? part.key,
          accessibilityState: {
            selected: state.selected === part.key,
            expanded: hasKids ? expanded : undefined,
            disabled,
          },
          captureKeys: ["up", "down", "left", "right", "home", "end", "enter", "space"],
          onFocus: () => {
            part.store.set({ focused: part.key });
          },
          onKeyDown: (event) => {
            if (!disabled) {
              part.api.internal.handleKeyDown(part.key, event);
            }
          },
        };
      },
      press: (part, event) => {
        if (!part.props.disabled) {
          part.api.select(part.key, { reason: "item-press", event });
        }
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
    actions: ["expand", "collapse", "toggle", "select"],
    reveals: true,
    label: (opts: TreeOptions) => opts.accessibilityLabel,
    items: (api) =>
      api.internal.itemOrder.items().map((entry) => ({
        value: entry.key,
        label: entry.props.label ?? entry.key,
        disabled: Boolean(entry.props.disabled),
      })),
  },
});
