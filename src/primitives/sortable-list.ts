import type { Bounds } from "nsh";
import {
  type ReorderDraft,
  type ReorderReason,
  createReorder,
} from "../behaviors/reorder";
import { createRovingFocus } from "../behaviors/roving-focus";
import { isComposingKeyEvent } from "../behaviors/typeahead";
import { createChange, createCommit } from "../kernel/change";
import { createController } from "../kernel/controller";
import type { ChangeDetails } from "../kernel/details";
import { definePrimitive } from "../kernel/primitive";
import { selects } from "../kernel/selects";

export type SortableListController = ReturnType<
  typeof createSortableListController
>;

export function createSortableListController() {
  return createController<{
    getOrder: () => readonly string[];
    move: (key: string, toIndex: number) => boolean;
    moveUp: (key: string) => boolean;
    moveDown: (key: string) => boolean;
    reorder: (nextOrder: string[]) => boolean;
  }>();
}

export interface SortableListOptions {
  order?: readonly string[];
  defaultOrder?: readonly string[];
  onOrderChange?: (
    order: string[],
    details: ChangeDetails<ReorderReason>
  ) => void;
  onOrderCommit?: (
    order: string[],
    details: ChangeDetails<ReorderReason>
  ) => void;
  accessibilityLabel?: string;
  controller?: SortableListController;
}

export interface SortableListState {
  order: string[];
  focused: string | null;
  grabbed: string | null;
  draft: ReorderDraft | null;
}

export interface SortableItemSlotProps {
  id?: string;
  value: string;
  label?: string;
  disabled?: boolean;
  order?: number;
}

/**
 * SortableList primitive composed from `createReorder` + `createRovingFocus`:
 * demonstrates a keyboard/pointer/agent-reorderable list (`Space` to grab/drop
 * or `Alt+ArrowUp`/`Alt+ArrowDown`, plus `move(key, toIndex)` for Agent Bridge),
 * filling a gap not covered as a primitive in `nsh/base`.
 */
export const sortableList = definePrimitive({
  name: "sortable-list",
  options: {
    order: "list",
    defaultOrder: "list",
    onOrderChange: "callback",
    onOrderCommit: "callback",
    controller: "value",
  },
  state: (options: SortableListOptions): SortableListState => ({
    order: [...(options.order ?? options.defaultOrder ?? [])],
    focused: (options.order ?? options.defaultOrder ?? [])[0] ?? null,
    grabbed: null,
    draft: null,
  }),
  live: ["focused"],
  controlled: ["order"],
  commits: ["order"],
  sync: (options) =>
    options.order === undefined ? {} : { order: [...options.order] },
  api: (context) => {
    const change = createChange<SortableListOptions, SortableListState, ReorderReason>(
      context
    );
    const commit = createCommit<SortableListOptions, SortableListState, ReorderReason>(
      context
    );

    const applyOrder = (nextOrder: string[], reason: ReorderReason) => {
      const ok = change("order", nextOrder, { reason });
      if (ok) {
        commit("order", nextOrder, { reason });
      }
      return ok;
    };

    let measuredItemExtent = 44;
    const itemBoundsMap = new Map<string, Bounds>();

    const reorderBehavior = createReorder({
      keys: () => context.store.get().order,
      axis: "vertical",
      itemExtent: () => measuredItemExtent,
      itemBounds: () => itemBoundsMap,
      onDraft: (draft) => {
        context.store.set({
          draft,
          grabbed: draft?.activeKey ?? null,
        });
      },
      onCommit: (nextKeys, { reason }) => {
        applyOrder(nextKeys, reason);
      },
    });

    context.onDestroy(() => {
      itemBoundsMap.clear();
    });

    const roving = createRovingFocus<SortableListState, SortableItemSlotProps>(
      context,
      {
        key: "focused",
        orientation: () => "vertical",
        loop: () => false,
      }
    );

    return {
      getOrder: () => context.store.get().order,
      move: (key: string, toIndex: number) =>
        reorderBehavior.moveKeyTo(key, toIndex, "imperative"),
      moveUp: (key: string) => reorderBehavior.step(key, -1, "keyboard"),
      moveDown: (key: string) => reorderBehavior.step(key, 1, "keyboard"),
      reorder: (nextOrder: string[]) => applyOrder([...nextOrder], "imperative"),
      internal: {
        reorder: reorderBehavior,
        roving,
        setMeasuredItemExtent: (height: number) => {
          if (height > 0) measuredItemExtent = height;
        },
        setItemBounds: (key: string, bounds: Bounds) => {
          itemBoundsMap.set(key, bounds);
        },
        deleteItemBounds: (key: string) => {
          itemBoundsMap.delete(key);
        },
      },
    };
  },
  slots: (slot) => ({
    root: slot({
      bindings: () => ({
        role: "list",
      }),
    }),
    item: slot<
      SortableItemSlotProps,
      { focused: boolean; grabbed: boolean; index: number }
    >({
      props: {
        value: "string",
        label: "string",
        disabled: "boolean",
        order: "number",
      },
      selects: selects<SortableListState, any, SortableItemSlotProps>({
        focused: ({ key }) => [key],
        grabbed: ({ key }) => [key],
        order: "*",
      }),
      state: (state, part) => ({
        focused: state.focused === part.key,
        grabbed: state.grabbed === part.key,
        index: state.order.indexOf(part.key),
      }),
      bindings: (state, part) => ({
        role: "row",
        focusable: part.api.internal.roving.focusable(state, part),
        disabled: part.props.disabled,
        accessibilityLabel: part.props.label ?? part.key,
        accessibilityState: {
          selected: state.grabbed === part.key,
          disabled: Boolean(part.props.disabled),
        },
        captureKeys: ["up", "down", "home", "end", "space", "escape", "alt+up", "alt+down"],
        onKeyDown: (event) => {
          if (isComposingKeyEvent(event)) return;
          const reorder = part.api.internal.reorder;
          if (event.modifiers.alt && event.key === "ArrowUp") {
            reorder.step(part.key, -1, "keyboard");
            return;
          }
          if (event.modifiers.alt && event.key === "ArrowDown") {
            reorder.step(part.key, 1, "keyboard");
            return;
          }
          if (event.key === " ") {
            if (state.grabbed === part.key) {
              reorder.commit("keyboard");
            } else {
              reorder.start(part.key);
            }
            return;
          }
          if (event.key === "Escape" && state.grabbed === part.key) {
            reorder.cancel();
            return;
          }
          if (state.grabbed === part.key) {
            if (event.key === "ArrowUp") {
              reorder.moveBy(-1);
              return;
            }
            if (event.key === "ArrowDown") {
              reorder.moveBy(1);
              return;
            }
          }
          part.api.internal.roving.onKeyDown(part, event);
        },
        onFocus: () => {
          part.api.internal.roving.setStop(part.key);
        },
        onLayout: ({ bounds }) => {
          part.api.internal.setMeasuredItemExtent(bounds.size.height);
          part.api.internal.setItemBounds(part.key, bounds);
        },
        panActivation: part.api.internal.reorder.panActivation(),
        onPanStart: (event) => {
          if (part.props.disabled) return;
          part.api.internal.reorder.onPanStart(part.key, event);
        },
        onPanEnd: (event) => {
          part.api.internal.reorder.onPanEnd(event);
        },
      }),
      bind: (ref, part) => {
        const unbind = part.api.internal.roving.bind(ref, part);
        return () => {
          part.api.internal.deleteItemBounds(part.key);
          unbind();
        };
      },
    }),
  }),
  agent: {
    actions: ["move", "moveUp", "moveDown", "reorder"],
    items: (api, state) =>
      state.order.map((key) => {
        const entry = api.internal.roving.order().find((i) => i.key === key);
        return {
          value: key,
          label: entry?.props.label ?? key,
          disabled: Boolean(entry?.props.disabled),
        };
      }),
  },
});
