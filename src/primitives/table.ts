import { createSelection } from "../behaviors/selection";
import { createChange } from "../kernel/change";
import { createController } from "../kernel/controller";
import type { ChangeDetails, ChangeOptions } from "../kernel/details";
import { definePrimitive } from "../kernel/primitive";
import { selects } from "../kernel/selects";
import { createOrder } from "../nsh/order";

export type SortDirection = "asc" | "desc" | null;
export type TableSelectionMode = "none" | "single" | "multiple";
export type TableChangeReason =
  | "row-press"
  | "header-press"
  | "keyboard"
  | "imperative";

export interface TableColumnSlotProps {
  id?: string;
  value: string;
  label?: string;
  sortable?: boolean;
}

export interface TableRowSlotProps {
  id?: string;
  value: string;
  label?: string;
  disabled?: boolean;
  order?: number;
}

export type TableController = ReturnType<typeof createTableController>;

export function createTableController() {
  return createController<{
    getSortBy: () => string | null;
    getSortDirection: () => SortDirection;
    sort: (
      column: string | null,
      direction?: SortDirection,
      options?: ChangeOptions<TableChangeReason>
    ) => boolean;
    toggleSort: (
      column: string,
      options?: ChangeOptions<TableChangeReason>
    ) => boolean;
    getSelectedRows: () => string[];
    selectRow: (
      key: string,
      options?: ChangeOptions<TableChangeReason>
    ) => boolean;
    toggleRow: (
      key: string,
      options?: ChangeOptions<TableChangeReason>
    ) => boolean;
    clearSelection: (options?: ChangeOptions<TableChangeReason>) => boolean;
  }>();
}

export interface TableOptions {
  /** Role variant: `"table"` (default) or interactive `"grid"`. */
  role?: "table" | "grid";
  selectionMode?: TableSelectionMode;
  selectedRows?: string[];
  defaultSelectedRows?: string[];
  onSelectedRowsChange?: (
    selectedRows: string[],
    details: ChangeDetails<TableChangeReason>
  ) => void;
  sortBy?: string | null;
  defaultSortBy?: string | null;
  onSortByChange?: (
    sortBy: string | null,
    details: ChangeDetails<TableChangeReason>
  ) => void;
  sortDirection?: SortDirection;
  defaultSortDirection?: SortDirection;
  onSortDirectionChange?: (
    direction: SortDirection,
    details: ChangeDetails<TableChangeReason>
  ) => void;
  disabled?: boolean;
  accessibilityLabel?: string;
  controller?: TableController;
}

export interface TableState {
  sortBy: string | null;
  sortDirection: SortDirection;
  selectedRows: string[];
  rowCount: number;
  disabled?: boolean;
}

/**
 * Headless Table / DataGrid primitive uniting multi-column sorting,
 * `createSelection` row selection, O(1) `selects`, and native `nsh 0.9.0`
 * table/grid roles (`table`/`grid`, `rowgroup`, `columnheader`, `row`, `cell`).
 */
export const table = definePrimitive({
  name: "table",
  options: {
    role: "string",
    selectionMode: "string",
    selectedRows: "value",
    defaultSelectedRows: "value",
    onSelectedRowsChange: "callback",
    sortBy: "string",
    defaultSortBy: "string",
    onSortByChange: "callback",
    sortDirection: "string",
    defaultSortDirection: "string",
    onSortDirectionChange: "callback",
    disabled: "boolean",
    accessibilityLabel: "string",
    controller: "value",
  },
  state: (options: TableOptions): TableState => ({
    sortBy: options.sortBy ?? options.defaultSortBy ?? null,
    sortDirection: options.sortDirection ?? options.defaultSortDirection ?? null,
    selectedRows: [...(options.selectedRows ?? options.defaultSelectedRows ?? [])],
    rowCount: 0,
    disabled: options.disabled,
  }),
  controlled: ["selectedRows", "sortBy", "sortDirection"],
  sync: (options) => {
    const patch: Partial<TableState> = {};
    if (options.selectedRows !== undefined) {
      patch.selectedRows = [...options.selectedRows];
    }
    if (options.sortBy !== undefined) patch.sortBy = options.sortBy;
    if (options.sortDirection !== undefined) {
      patch.sortDirection = options.sortDirection;
    }
    if (options.disabled !== undefined) patch.disabled = options.disabled;
    return patch;
  },
  api: (context) => {
    const change = createChange<TableOptions, TableState, TableChangeReason>(
      context
    );

    const rowOrder = createOrder<{
      key: string;
      ref: any;
      props: TableRowSlotProps;
      order?: number;
    }>();

    const syncRowCount = () => {
      const count = rowOrder.items().length;
      if (context.store.get().rowCount !== count) {
        context.store.set({ rowCount: count });
      }
    };

    const setSelectedRows = (
      keys: string[],
      opts: ChangeOptions<TableChangeReason> = {}
    ): boolean => {
      if (context.options().disabled) return false;
      const mode = context.options().selectionMode ?? "single";
      if (mode === "none") return false;
      const normalized =
        mode === "single" ? (keys.length > 0 ? [keys[keys.length - 1]] : []) : keys;
      return change("selectedRows", normalized, {
        reason: opts.reason ?? "imperative",
        ...opts,
      });
    };

    const selection = createSelection<string, TableChangeReason>({
      multiple: () => (context.options().selectionMode ?? "single") === "multiple",
      keys: () => context.store.get().selectedRows,
      set: (keys, why) => setSelectedRows(keys, why),
      order: () => rowOrder.items().map((i) => i.key),
      selectable: (key) => {
        const entry = rowOrder.get(key);
        return entry ? !entry.props.disabled : true;
      },
    });

    const sort = (
      column: string | null,
      direction?: SortDirection,
      opts: ChangeOptions<TableChangeReason> = {}
    ): boolean => {
      if (context.options().disabled) return false;
      const nextDir: SortDirection =
        column === null ? null : (direction === undefined ? "asc" : direction);
      const nextCol = nextDir === null ? null : column;
      const okCol = change("sortBy", nextCol, {
        reason: opts.reason ?? "imperative",
        ...opts,
      });
      const okDir = change("sortDirection", nextDir, {
        reason: opts.reason ?? "imperative",
        ...opts,
      });
      return okCol || okDir;
    };

    const toggleSort = (
      column: string,
      opts: ChangeOptions<TableChangeReason> = {}
    ): boolean => {
      const st = context.store.get();
      if (st.sortBy !== column) {
        return sort(column, "asc", opts);
      }
      if (st.sortDirection === "asc") {
        return sort(column, "desc", opts);
      }
      if (st.sortDirection === "desc") {
        return sort(null, null, opts);
      }
      return sort(column, "asc", opts);
    };

    const selectRow = (
      key: string,
      opts: ChangeOptions<TableChangeReason> = {}
    ): boolean => {
      if (context.options().disabled) return false;
      if ((context.options().selectionMode ?? "single") === "none") return false;
      if (rowOrder.get(key)?.props.disabled) return false;
      return selection.replace(key, {
        reason: opts.reason ?? "imperative",
        ...opts,
      });
    };

    const toggleRow = (
      key: string,
      opts: ChangeOptions<TableChangeReason> = {}
    ): boolean => {
      if (context.options().disabled) return false;
      if ((context.options().selectionMode ?? "single") === "none") return false;
      if (rowOrder.get(key)?.props.disabled) return false;
      return selection.toggle(key, {
        reason: opts.reason ?? "imperative",
        ...opts,
      });
    };

    const clearSelection = (
      opts: ChangeOptions<TableChangeReason> = {}
    ): boolean => {
      if (context.options().disabled) return false;
      return setSelectedRows([], {
        reason: opts.reason ?? "imperative",
        ...opts,
      });
    };

    context.onDestroy(() => rowOrder.clear());

    return {
      getSortBy: () => context.store.get().sortBy,
      getSortDirection: () => context.store.get().sortDirection,
      sort,
      toggleSort,
      getSelectedRows: () => context.store.get().selectedRows,
      selectRow,
      toggleRow,
      clearSelection,
      internal: {
        rowOrder,
        syncRowCount,
        selection,
        options: () => context.options(),
      },
    };
  },
  slots: (slot) => ({
    root: slot({
      bindings: (_state, part) => {
        const opts = part.api.internal.options();
        return {
          role: opts.role ?? "table",
          accessibilityLabel: opts.accessibilityLabel,
        };
      },
    }),
    headerGroup: slot({
      bindings: () => ({ role: "rowgroup" }),
    }),
    body: slot({
      bindings: () => ({ role: "rowgroup" }),
    }),
    columnHeader: slot<TableColumnSlotProps, { sortDirection: SortDirection }>({
      props: { value: "string", label: "string", sortable: "boolean" },
      selects: selects<TableState, any, TableColumnSlotProps>({
        sortBy: "*",
        sortDirection: "*",
      }),
      state: (state, part) => ({
        sortDirection: state.sortBy === part.key ? state.sortDirection : null,
      }),
      bindings: (state, part) => {
        const sortable = part.props.sortable ?? true;
        return {
          role: "columnheader",
          focusable: sortable && !state.disabled,
          disabled: Boolean(state.disabled),
          accessibilityLabel: part.props.label ?? part.key,
          captureKeys: sortable ? ["enter", "space"] : [],
          onKeyDown: (event) => {
            if (sortable && (event.key === "Enter" || event.key === " ")) {
              part.api.toggleSort(part.key, { reason: "keyboard", event });
            }
          },
        };
      },
      press: (part, event) => {
        if (part.props.sortable ?? true) {
          part.api.toggleSort(part.key, { reason: "header-press", event });
        }
      },
    }),
    row: slot<TableRowSlotProps, { selected: boolean }>({
      props: { value: "string", label: "string", disabled: "boolean", order: "number" },
      selects: selects<TableState, any, TableRowSlotProps>({
        selectedRows: ({ key }) => [key],
      }),
      state: (state, part) => ({
        selected: state.selectedRows.includes(part.key),
      }),
      bindings: (state, part) => {
        const disabled = Boolean(state.disabled || part.props.disabled);
        const mode = part.api.internal.options().selectionMode ?? "single";
        return {
          role: "row",
          focusable: !disabled && mode !== "none",
          disabled,
          accessibilityLabel: part.props.label ?? part.key,
          accessibilityState: {
            selected: state.selectedRows.includes(part.key),
            disabled,
          },
          captureKeys: mode !== "none" ? ["enter", "space"] : [],
          onKeyDown: (event) => {
            if (disabled || mode === "none") return;
            if (event.key === "Enter" || event.key === " ") {
              if (mode === "multiple") {
                part.api.toggleRow(part.key, { reason: "keyboard", event });
              } else {
                part.api.selectRow(part.key, { reason: "keyboard", event });
              }
            }
          },
        };
      },
      press: (part, event) => {
        const mode = part.api.internal.options().selectionMode ?? "single";
        if (mode === "multiple") {
          part.api.toggleRow(part.key, { reason: "row-press", event });
        } else if (mode === "single") {
          part.api.selectRow(part.key, { reason: "row-press", event });
        }
      },
      bind: (ref, part) => {
        const unreg = part.api.internal.rowOrder.register({
          key: part.key,
          ref,
          props: part.props,
          order: part.props.order,
        });
        part.api.internal.syncRowCount();
        return () => {
          unreg();
          part.api.internal.syncRowCount();
        };
      },
    }),
    cell: slot({
      bindings: () => ({ role: "cell" }),
    }),
  }),
  agent: {
    actions: ["sort", "selectRow", "toggleRow", "clearSelection"],
    label: (opts: TableOptions) => opts.accessibilityLabel,
    items: (api) =>
      api.internal.rowOrder.items().map((entry) => ({
        value: entry.key,
        label: entry.props.label ?? entry.key,
        disabled: Boolean(entry.props.disabled),
      })),
  },
});

export { table as dataGrid };
