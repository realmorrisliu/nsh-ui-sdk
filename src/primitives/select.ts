import type { Align, Placement } from "nsh";
import { declareOffPage, type OffPageDescriptor } from "../agent/index";
import { createListbox } from "../behaviors/listbox";
import {
  type LayerStack,
  type PopupOpenChangeReason,
  createPopup,
} from "../behaviors/popup";
import {
  type RovingOrientation,
  createRovingFocus,
} from "../behaviors/roving-focus";
import { createSelection } from "../behaviors/selection";
import { createTypeahead, isTypeaheadKey } from "../behaviors/typeahead";
import { createChange } from "../kernel/change";
import { createController } from "../kernel/controller";
import type { ChangeDetails, ChangeOptions } from "../kernel/details";
import { definePrimitive } from "../kernel/primitive";
import { selects } from "../kernel/selects";

export type SelectValueChangeReason =
  | "option-press"
  | "keyboard"
  | "list-navigation"
  | "imperative";

export interface SelectOptionSlotProps {
  id?: string;
  value: string;
  label?: string;
  disabled?: boolean;
  order?: number;
}

export type SelectController<T extends string = string> = ReturnType<
  typeof createSelectController<T>
>;

export function createSelectController<T extends string = string>() {
  return createController<{
    getValue: () => T | null;
    setValue: (
      value: T | null,
      options?: ChangeOptions<SelectValueChangeReason>
    ) => boolean;
    select: (
      value: T,
      options?: ChangeOptions<SelectValueChangeReason>
    ) => boolean;
    isOpen: () => boolean;
    setOpen: (
      open: boolean,
      options?: ChangeOptions<PopupOpenChangeReason>
    ) => boolean;
    focus: () => void;
  }>();
}

export interface SelectOptions<T extends string = string> {
  value?: T | null;
  defaultValue?: T | null;
  onValueChange?: (
    value: T | null,
    details: ChangeDetails<SelectValueChangeReason>
  ) => void;
  open?: boolean;
  defaultOpen?: boolean;
  onOpenChange?: (
    open: boolean,
    details: ChangeDetails<PopupOpenChangeReason>
  ) => void;
  orientation?: RovingOrientation;
  dir?: "ltr" | "rtl";
  activation?: "automatic" | "manual";
  loop?: boolean;
  closeOnSelect?: boolean;
  placeholder?: string;
  disabled?: boolean;
  pending?: boolean;
  error?: string;
  dismissible?: boolean;
  accessibilityLabel?: string;
  offPage?: OffPageDescriptor[];
  stack?: LayerStack;
  placement?: Placement;
  align?: Align;
  offset?: number;
  margin?: number;
  controller?: SelectController<T>;
}

export interface SelectState {
  value: string | null;
  open: boolean;
  focused: string | null;
  disabled?: boolean;
}

/**
 * Headless Select primitive supporting both inline option groups
 * (`Select.Group` + `Select.Option`) and popup dropdowns (`Select.Trigger` +
 * `Select.Content` + `Select.Option`), composed from `createPopup` +
 * `createRovingFocus` + `createSelection` + `createTypeahead` + O(1) `selects`
 * + Agent Bridge (`setValue`, `setOpen`, `closed: true`, `reveals: true`).
 */
export const select = definePrimitive({
  name: "select",
  options: {
    value: "string",
    defaultValue: "string",
    onValueChange: "callback",
    open: "boolean",
    defaultOpen: "boolean",
    onOpenChange: "callback",
    orientation: "string",
    dir: "string",
    activation: "string",
    loop: "boolean",
    closeOnSelect: "boolean",
    placeholder: "string",
    disabled: "boolean",
    pending: "boolean",
    error: "string",
    dismissible: "boolean",
    accessibilityLabel: "string",
    offPage: "value",
    stack: "value",
    placement: "string",
    align: "string",
    offset: "number",
    margin: "number",
    controller: "value",
  },
  state: (options: SelectOptions): SelectState => ({
    value: options.value ?? options.defaultValue ?? null,
    open: options.open ?? options.defaultOpen ?? false,
    focused: options.value ?? options.defaultValue ?? null,
    disabled: options.disabled,
  }),
  live: ["focused"],
  controlled: ["value", "open"],
  sync: (options) => {
    const patch: Partial<SelectState> = {};
    if (options.value !== undefined) patch.value = options.value;
    if (options.open !== undefined) patch.open = options.open;
    if (options.disabled !== undefined) patch.disabled = options.disabled;
    return patch;
  },
  api: (context) => {
    const change = createChange<
      SelectOptions,
      SelectState,
      SelectValueChangeReason
    >(context);

    const popup = createPopup(context, {
      triggerSlot: "trigger",
      restoreFocusOnClose: true,
      stack: context.options().stack,
    });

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

    const setValue = (
      next: string | null,
      opts: ChangeOptions<SelectValueChangeReason> = {}
    ): boolean => {
      if (context.options().disabled) return false;
      if (next !== null) {
        const entry = roving.order().find((item) => item.key === next);
        if (entry?.props?.disabled) return false;
      }
      const alreadySelected = next === context.store.get().value;
      const ok = change("value", next, {
        reason: opts.reason ?? "imperative",
        ...opts,
      });
      if (ok && next !== null) {
        roving.setStop(next);
      }
      if (
        (ok || alreadySelected) &&
        popup.isOpen() &&
        (context.options().closeOnSelect ?? true)
      ) {
        popup.close({ reason: "select" });
      }
      return ok;
    };

    const selection = createSelection<string, SelectValueChangeReason>({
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

    const roving = createRovingFocus<SelectState, SelectOptionSlotProps>(
      context,
      {
        key: "focused",
        orientation: () => context.options().orientation ?? "vertical",
        dir: () => context.options().dir ?? "ltr",
        loop: () => context.options().loop ?? true,
        onMove: (key, event) => {
          if ((context.options().activation ?? "manual") === "automatic") {
            selection.replace(key, { reason: "list-navigation", event });
          }
        },
      }
    );

    const listbox = createListbox<string>({
      items: () =>
        roving.order().map((entry) => ({
          key: entry.key,
          label: entry.props.label ?? entry.key,
          disabled: entry.props.disabled,
        })),
      highlighted: () => context.store.get().focused,
      onHighlight: (key) => {
        if (key !== null) {
          roving.setStop(key);
          context.ref("option", key)?.focus();
          if ((context.options().activation ?? "manual") === "automatic") {
            selection.replace(key, { reason: "list-navigation" });
          }
        }
      },
      focusMode: "real",
      loop: () => context.options().loop ?? true,
    });

    const typeahead = createTypeahead({
      items: () => listbox.filteredItems(),
      activeKey: () => context.store.get().focused,
      onMatch: (key) => {
        roving.setStop(key);
        context.ref("option", key)?.focus();
      },
    });

    const selectedLabel = (): string | undefined => {
      const v = context.store.get().value;
      if (v === null) return undefined;
      const entry = roving.order().find((item) => item.key === v);
      return entry?.props.label ?? v;
    };

    const activateOption = (
      key: string,
      reason: SelectValueChangeReason,
      event?: unknown
    ): boolean => {
      if (context.options().disabled) return false;
      const entry = roving.order().find((item) => item.key === key);
      if (entry?.props?.disabled) return false;
      const alreadySelected = key === context.store.get().value;
      const changed = selection.replace(key, { reason, event });
      if (
        alreadySelected &&
        popup.isOpen() &&
        (context.options().closeOnSelect ?? true)
      ) {
        popup.close({ reason: "select" });
      }
      return changed;
    };

    return {
      getValue: () => context.store.get().value,
      setValue,
      select: (value: string, opts?: ChangeOptions<SelectValueChangeReason>) =>
        setValue(value, opts),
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
      focus: () => {
        const trigger = context.ref("trigger");
        if (trigger) {
          trigger.focus();
          return;
        }
        const active =
          context.store.get().focused ?? context.store.get().value;
        if (active) context.ref("option", active)?.focus();
      },
      internal: {
        popup,
        selection,
        roving,
        listbox,
        typeahead,
        activateOption,
        selectedLabel,
        options: () => context.options(),
      },
    };
  },
  slots: (slot) => ({
    root: slot({}),
    trigger: slot<{}, { open: boolean; value: string | null; disabled: boolean }>({
      state: (state) => ({
        open: state.open,
        value: state.value,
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
          accessibilityState: {
            expanded: state.open,
            hasPopup: true,
            disabled,
          },
          captureKeys: state.open
            ? ["escape", "down", "up", "enter", "space"]
            : ["down", "up", "enter", "space"],
          onKeyDown: (event) => {
            if (event.key === "Escape" && state.open) {
              part.api.internal.popup.onCancel();
              return;
            }
            if (
              event.key === "ArrowDown" ||
              event.key === "ArrowUp" ||
              event.key === "Enter" ||
              event.key === " "
            ) {
              part.api.open({ reason: "trigger-press", event });
            }
          },
        };
      },
      press: (part, event) => {
        part.api.toggle({ reason: "trigger-press", event });
      },
    }),
    value: slot<{}, { value: string | null; label?: string; placeholder?: string }>({
      state: (state, part) => ({
        value: state.value,
        label: part.api.internal.selectedLabel(),
        placeholder: part.api.internal.options().placeholder,
      }),
    }),
    group: slot({
      bindings: (_state, part) => ({
        role: "radiogroup",
        accessibilityLabel: part.api.internal.options().accessibilityLabel,
      }),
    }),
    content: slot<{}, { open: boolean }>({
      present: (state) => state.open,
      state: (state) => ({ open: state.open }),
      bindings: (_state, part) => {
        const opts = part.api.internal.options();
        return {
          role: "listbox",
          accessibilityLabel: opts.accessibilityLabel,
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
    option: slot<SelectOptionSlotProps, { selected: boolean; focused: boolean }>({
      props: {
        value: "string",
        label: "string",
        disabled: "boolean",
        order: "number",
      },
      selects: selects<SelectState, any, SelectOptionSlotProps>({
        value: ({ key }) => [key],
        focused: ({ key }) => [key],
      }),
      state: (state, part) => ({
        selected: state.value === part.key,
        focused: state.focused === part.key,
      }),
      bindings: (state, part) => {
        const disabled = Boolean(state.disabled || part.props.disabled);
        return {
          role: "option",
          focusable:
            !disabled && part.api.internal.roving.focusable(state, part),
          disabled,
          accessibilityLabel: part.props.label ?? part.key,
          accessibilityState: {
            selected: state.value === part.key,
            disabled,
          },
          captureKeys: part.api.internal.roving.captureKeys(),
          onFocus: () => {
            part.api.internal.roving.setStop(part.key);
          },
          onMouseEnter: () => {
            if (!disabled) {
              part.api.internal.roving.setStop(part.key);
            }
          },
          onKeyDown: (event) => {
            if (event.key === "Escape" && state.open) {
              part.api.internal.popup.onCancel();
              return;
            }
            if (event.key === "Enter" || event.key === " ") {
              part.api.internal.activateOption(part.key, "keyboard", event);
              return;
            }
            if (
              isTypeaheadKey(event) &&
              part.api.internal.typeahead.onKeyDown(event)
            ) {
              return;
            }
            if (event.key === "PageDown" || event.key === "PageUp") {
              part.api.internal.listbox.onKeyDown(event);
              return;
            }
            part.api.internal.roving.onKeyDown(part, event);
          },
        };
      },
      press: (part, event) => {
        part.api.internal.activateOption(part.key, "option-press", event);
      },
      bind: (ref, part) => part.api.internal.roving.bind(ref, part),
    }),
  }),
  agent: {
    actions: ["setValue", "setOpen"],
    closed: true,
    reveals: true,
    label: (opts: SelectOptions) => opts.accessibilityLabel,
    items: (api) =>
      api.internal.roving.order().map((entry) => ({
        value: entry.key,
        label: entry.props.label ?? entry.key,
        disabled: Boolean(entry.props.disabled),
      })),
  },
});
