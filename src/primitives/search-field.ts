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
  pending?: boolean;
  error?: string;
  accessibilityLabel?: string;
  controller?: SearchFieldController;
}

export interface SearchFieldState {
  value: string;
  placeholder?: string;
  disabled?: boolean;
  readonly?: boolean;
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
    pending: "boolean",
    error: "string",
    controller: "value",
  },
  state: (options: SearchFieldOptions): SearchFieldState => ({
    value: options.value ?? options.defaultValue ?? "",
    placeholder: options.placeholder,
    disabled: options.disabled,
    readonly: options.readonly,
  }),
  controlled: ["value"],
  sync: (options) => {
    const patch: Partial<SearchFieldState> = {};
    if (options.value !== undefined) patch.value = options.value;
    if (options.placeholder !== undefined) patch.placeholder = options.placeholder;
    if (options.disabled !== undefined) patch.disabled = options.disabled;
    if (options.readonly !== undefined) patch.readonly = options.readonly;
    return patch;
  },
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
      internal: {
        recovery,
        options: () => context.options(),
      },
    };
  },
  slots: (slot) => ({
    root: slot({
      bindings: (_, part) => ({
        role: "search",
        accessibilityLabel: part.api.internal.options().accessibilityLabel,
      }),
    }),
    input: slot({
      bindings: (state, part) => ({
        role: "search",
        value: state.value,
        placeholder: state.placeholder,
        disabled: state.disabled,
        readonly: state.readonly,
        onChange: ({ value }) => {
          if (state.disabled || state.readonly) return;
          part.api.setValue(value, { reason: "input-change" });
        },
        onSubmit: ({ text }) => {
          if (state.disabled) return;
          if (!state.readonly) {
            part.api.setValue(text, { reason: "input-change" });
          }
          part.api.internal.options().onSubmit?.(text);
        },
      }),
    }),
    clear: slot<{}, { value: string; canClear: boolean }>({
      present: (state) => state.value !== "",
      state: (state) => ({
        value: state.value,
        canClear: state.value !== "" && !state.disabled && !state.readonly,
      }),
      bindings: (state, part) => ({
        role: "button",
        accessibilityLabel: "Clear search",
        focusable: !(state.disabled || state.readonly),
        disabled: Boolean(state.disabled || state.readonly),
        ...part.api.internal.recovery.bindings(part),
      }),
      press: ({ api }, event) => {
        if (api.clear({ reason: "clear", event })) {
          api.internal.recovery.recover();
        }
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
