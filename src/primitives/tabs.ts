import {
  type RovingOrientation,
  createRovingFocus,
} from "../behaviors/roving-focus";
import { createSelection } from "../behaviors/selection";
import { createChange } from "../kernel/change";
import { createController } from "../kernel/controller";
import type { ChangeDetails, ChangeOptions } from "../kernel/details";
import { definePrimitive } from "../kernel/primitive";
import { selects } from "../kernel/selects";

export type TabsValueChangeReason =
  | "item-press"
  | "list-navigation"
  | "item-removed"
  | "imperative";

export type TabsController<T extends string = string> = ReturnType<
  typeof createTabsController<T>
>;

export function createTabsController<T extends string = string>() {
  return createController<{
    getValue: () => T | null;
    setValue: (
      value: T | null,
      options?: ChangeOptions<TabsValueChangeReason>
    ) => boolean;
    select: (value: T, options?: ChangeOptions<TabsValueChangeReason>) => boolean;
    focus: () => void;
  }>();
}

export interface TabsOptions<T extends string = string> {
  value?: T | null;
  defaultValue?: T | null;
  onValueChange?: (
    value: T | null,
    details: ChangeDetails<TabsValueChangeReason>
  ) => void;
  orientation?: RovingOrientation;
  dir?: "ltr" | "rtl";
  activation?: "automatic" | "manual";
  loop?: boolean;
  accessibilityLabel?: string;
  controller?: TabsController<T>;
}

export interface TabsState {
  value: string | null;
  focused: string | null;
}

export interface TabSlotProps {
  id?: string;
  value: string;
  label?: string;
  disabled?: boolean;
  order?: number;
}

export interface TabPanelSlotProps {
  id?: string;
  value: string;
}

/**
 * Tabs primitive composed from `createRovingFocus` + `createSelection` + `selects`
 * O(1) slot narrowing + `agent: { closed: true, reveals: true }`.
 */
export const tabs = definePrimitive({
  name: "tabs",
  options: {
    value: "string",
    defaultValue: "string",
    onValueChange: "callback",
    orientation: "string",
    dir: "string",
    activation: "string",
    loop: "boolean",
    controller: "value",
  },
  state: (options: TabsOptions): TabsState => ({
    value: options.value ?? options.defaultValue ?? null,
    focused: options.value ?? options.defaultValue ?? null,
  }),
  live: ["focused"],
  controlled: ["value"],
  sync: (options) =>
    options.value === undefined ? {} : { value: options.value },
  api: (context) => {
    const change = createChange<TabsOptions, TabsState, TabsValueChangeReason>(
      context
    );

    const setValue = (
      next: string | null,
      opts: ChangeOptions<TabsValueChangeReason> = {}
    ): boolean => {
      if (next !== null) {
        const entry = roving.order().find((item) => item.key === next);
        if (entry?.props?.disabled) return false;
      }
      const ok = change("value", next, {
        reason: opts.reason ?? "imperative",
        ...opts,
      });
      if (ok && next !== null) {
        roving.setStop(next);
      }
      return ok;
    };

    const selection = createSelection<string, TabsValueChangeReason>({
      keys: () => {
        const v = context.store.get().value;
        return v === null ? [] : [v];
      },
      set: (keys, why) => setValue(keys[0] ?? null, why),
      order: () => roving.order().map((item) => item.key),
      selectable: (key) => {
        const found = roving.order().find((item) => item.key === key);
        return !found?.props?.disabled;
      },
    });

    const roving = createRovingFocus<TabsState, TabSlotProps>(context, {
      key: "focused",
      orientation: () => context.options().orientation ?? "horizontal",
      dir: () => context.options().dir ?? "ltr",
      loop: () => context.options().loop ?? true,
      onMove: (key, event) => {
        if ((context.options().activation ?? "automatic") === "automatic") {
          selection.replace(key, { reason: "list-navigation", event });
        }
      },
    });

    return {
      getValue: () => context.store.get().value,
      setValue,
      select: (value: string, opts?: ChangeOptions<TabsValueChangeReason>) =>
        setValue(value, opts),
      focus: () => {
        const active =
          context.store.get().focused ?? context.store.get().value;
        if (active) context.ref("tab", active)?.focus();
      },
      internal: { selection, roving },
    };
  },
  slots: (slot) => ({
    root: slot({}),
    list: slot({
      bindings: () => ({
        role: "tablist",
      }),
    }),
    tab: slot<TabSlotProps, { selected: boolean; focused: boolean }>({
      props: {
        value: "string",
        label: "string",
        disabled: "boolean",
        order: "number",
      },
      selects: selects<TabsState, any, TabSlotProps>({
        value: ({ key }) => [key],
        focused: ({ key }) => [key],
      }),
      state: (state, part) => ({
        selected: state.value === part.key,
        focused: state.focused === part.key,
      }),
      bindings: (state, part) => ({
        role: "tab",
        focusable: part.api.internal.roving.focusable(state, part),
        disabled: part.props.disabled,
        accessibilityLabel: part.props.label,
        accessibilityState: {
          selected: state.value === part.key,
          disabled: Boolean(part.props.disabled),
        },
        captureKeys: part.api.internal.roving.captureKeys(),
        onKeyDown: (event) => {
          if (event.key === "Enter" || event.key === " ") {
            part.api.internal.selection.replace(part.key, {
              reason: "item-press",
              event,
            });
            return;
          }
          part.api.internal.roving.onKeyDown(part, event);
        },
        onFocus: () => {
          part.api.internal.roving.setStop(part.key);
        },
      }),
      press: (part, event) => {
        part.api.internal.selection.replace(part.key, {
          reason: "item-press",
          event,
        });
      },
      bind: (ref, part) => {
        const stopRoving = part.api.internal.roving.bind(ref, part);
        if (
          part.store.get().value === null &&
          !part.props.disabled
        ) {
          part.store.set({ value: part.key, focused: part.key });
        }
        return stopRoving;
      },
    }),
    panel: slot<TabPanelSlotProps, { active: boolean }>({
      props: { value: "string" },
      selects: selects<TabsState, any, TabPanelSlotProps>({
        value: ({ key }) => [key],
      }),
      present: (state, part) => state.value === part.key,
      state: (state, part) => ({
        active: state.value === part.key,
      }),
      bindings: () => ({
        role: "tabpanel",
      }),
    }),
  }),
  agent: {
    actions: ["setValue"],
    closed: true,
    reveals: true,
    items: (api) =>
      api.internal.roving.order().map((entry) => ({
        value: entry.key,
        label: entry.props.label ?? entry.key,
        disabled: Boolean(entry.props.disabled),
      })),
  },
});
