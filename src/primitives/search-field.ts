import { createFocusRecovery } from "../behaviors/focus-recovery";
import { createChange } from "../kernel/change";
import { createController } from "../kernel/controller";
import type { ChangeDetails, ChangeOptions } from "../kernel/details";
import { definePrimitive } from "../kernel/primitive";

export type SearchFieldValueChangeReason = "input-change" | "clear" | "imperative";

export type SearchFieldController = ReturnType<
  typeof createSearchFieldController
>;

export function createSearchFieldController() {
  return createController<{
    getValue: () => string;
    setValue: (
      value: string,
      options?: ChangeOptions<SearchFieldValueChangeReason>
    ) => boolean;
    clear: (options?: ChangeOptions<SearchFieldValueChangeReason>) => boolean;
    focus: () => void;
  }>();
}

export interface SearchFieldOptions {
  value?: string;
  defaultValue?: string;
  onValueChange?: (
    value: string,
    details: ChangeDetails<SearchFieldValueChangeReason>
  ) => void;
  onSubmit?: (value: string) => void;
  placeholder?: string;
  disabled?: boolean;
  readonly?: boolean;
  accessibilityLabel?: string;
  controller?: SearchFieldController;
}

export interface SearchFieldState {
  value: string;
}

/**
 * SearchField primitive demonstrating `createFocusRecovery`:
 * pressing Clear empties the field, removes the Clear button (`present`),
 * and automatically returns keyboard focus to the Input.
 */
export const searchField = definePrimitive({
  name: "search-field",
  options: {
    value: "string",
    defaultValue: "string",
    onValueChange: "callback",
    onSubmit: "callback",
    placeholder: "string",
    disabled: "boolean",
    readonly: "boolean",
    controller: "value",
  },
  state: (options: SearchFieldOptions): SearchFieldState => ({
    value: options.value ?? options.defaultValue ?? "",
  }),
  controlled: ["value"],
  sync: (options) =>
    options.value === undefined ? {} : { value: options.value },
  api: (context) => {
    const change = createChange<
      SearchFieldOptions,
      SearchFieldState,
      SearchFieldValueChangeReason
    >(context);

    const recovery = createFocusRecovery({
      fallback: () => context.ref("input"),
    });

    const setValue = (
      next: string,
      opts: ChangeOptions<SearchFieldValueChangeReason> = {}
    ) => change("value", next, { reason: opts.reason ?? "imperative", ...opts });

    return {
      getValue: () => context.store.get().value,
      setValue,
      clear: (opts: ChangeOptions<SearchFieldValueChangeReason> = {}) =>
        setValue("", { reason: opts.reason ?? "clear", ...opts }),
      focus: () => context.ref("input")?.focus(),
      internal: { recovery },
    };
  },
  slots: (slot) => ({
    root: slot({
      bindings: (_, part) => ({
        role: "search",
        accessibilityLabel: part.api ? undefined : undefined,
      }),
    }),
    input: slot({
      bindings: (state, part) => ({
        role: "search",
        value: state.value,
        placeholder: undefined,
        onChange: ({ value }) => {
          part.api.setValue(value, { reason: "input-change" });
        },
        onSubmit: ({ text }) => {
          part.api.setValue(text, { reason: "input-change" });
        },
      }),
    }),
    clear: slot<{}, { value: string; canClear: boolean }>({
      present: (state) => state.value !== "",
      state: (state) => ({
        value: state.value,
        canClear: state.value !== "",
      }),
      bindings: (_, part) => ({
        role: "button",
        accessibilityLabel: "Clear search",
        focusable: true,
        onFocus: () => part.api.internal.recovery.noteFocus(true),
        onBlur: () => part.api.internal.recovery.noteFocus(false),
      }),
      press: ({ api }, event) => {
        api.clear({ reason: "clear", event });
        api.internal.recovery.recover();
      },
      bind: (ref, part) => {
        return part.api.internal.recovery.bind(ref, part);
      },
    }),
  }),
  agent: {
    actions: ["setValue", "clear"],
  },
});
