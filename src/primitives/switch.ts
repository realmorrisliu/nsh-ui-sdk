import { createChange } from "../kernel/change";
import { createController } from "../kernel/controller";
import type { ChangeDetails, ChangeOptions } from "../kernel/details";
import { definePrimitive } from "../kernel/primitive";

export type SwitchCheckedChangeReason = "press" | "keyboard" | "imperative";

export type SwitchController = ReturnType<typeof createSwitchController>;

export function createSwitchController() {
  return createController<{
    isChecked: () => boolean;
    setChecked: (
      checked: boolean,
      options?: ChangeOptions<SwitchCheckedChangeReason>
    ) => boolean;
    toggle: (options?: ChangeOptions<SwitchCheckedChangeReason>) => boolean;
    focus: () => void;
  }>();
}

export interface SwitchOptions {
  checked?: boolean;
  defaultChecked?: boolean;
  onCheckedChange?: (
    checked: boolean,
    details: ChangeDetails<SwitchCheckedChangeReason>
  ) => void;
  disabled?: boolean;
  readonly?: boolean;
  pending?: boolean;
  error?: string;
  accessibilityLabel?: string;
  accessibilityHint?: string;
  controller?: SwitchController;
}

export interface SwitchState {
  checked: boolean;
  disabled?: boolean;
  readonly?: boolean;
}

/**
 * Headless Switch primitive with controlled/uncontrolled `checked` state,
 * native `role: "switch"` + `accessibilityState.checked` bindings, keyboard
 * Space/Enter toggling, and Agent Bridge (`setChecked`, `toggle`).
 *
 * Named `switchControl` in TypeScript because `switch` is a JS reserved word;
 * its primitive and Agent Bridge component name is `"switch"`.
 */
export const switchControl = definePrimitive({
  name: "switch",
  options: {
    checked: "boolean",
    defaultChecked: "boolean",
    onCheckedChange: "callback",
    disabled: "boolean",
    readonly: "boolean",
    pending: "boolean",
    error: "string",
    accessibilityLabel: "string",
    accessibilityHint: "string",
    controller: "value",
  },
  state: (options: SwitchOptions): SwitchState => ({
    checked: options.checked ?? options.defaultChecked ?? false,
    disabled: options.disabled,
    readonly: options.readonly,
  }),
  controlled: ["checked"],
  sync: (options) => {
    const patch: Partial<SwitchState> = {};
    if (options.checked !== undefined) patch.checked = options.checked;
    if (options.disabled !== undefined) patch.disabled = options.disabled;
    if (options.readonly !== undefined) patch.readonly = options.readonly;
    return patch;
  },
  api: (context) => {
    const change = createChange<
      SwitchOptions,
      SwitchState,
      SwitchCheckedChangeReason
    >(context);

    const setChecked = (
      next: boolean,
      opts: ChangeOptions<SwitchCheckedChangeReason> = {}
    ): boolean => {
      const optsNow = context.options();
      if (optsNow.disabled || optsNow.readonly) {
        return false;
      }
      return change("checked", next, {
        reason: opts.reason ?? "imperative",
        ...opts,
      });
    };

    const toggle = (
      opts: ChangeOptions<SwitchCheckedChangeReason> = {}
    ): boolean => setChecked(!context.store.get().checked, opts);

    return {
      isChecked: () => context.store.get().checked,
      setChecked,
      toggle,
      focus: () => context.ref("root")?.focus(),
      internal: {
        options: () => context.options(),
      },
    };
  },
  slots: (slot) => ({
    root: slot<{}, { checked: boolean; disabled: boolean; readonly: boolean }>({
      state: (state) => ({
        checked: state.checked,
        disabled: Boolean(state.disabled),
        readonly: Boolean(state.readonly),
      }),
      bindings: (state, part) => {
        const opts = part.api.internal.options();
        const disabled = Boolean(state.disabled);
        return {
          role: "switch",
          focusable: !disabled,
          disabled,
          accessibilityLabel: opts.accessibilityLabel,
          accessibilityHint: opts.accessibilityHint,
          accessibilityState: {
            checked: state.checked,
            disabled,
          },
          captureKeys: ["space", "enter"],
          onKeyDown: (event) => {
            if (event.key === " " || event.key === "Enter") {
              part.api.toggle({ reason: "keyboard", event });
            }
          },
        };
      },
      press: (part, event) => {
        part.api.toggle({ reason: "press", event });
      },
    }),
    thumb: slot<{}, { checked: boolean; disabled: boolean }>({
      state: (state) => ({
        checked: state.checked,
        disabled: Boolean(state.disabled),
      }),
    }),
  }),
  agent: {
    actions: ["setChecked", "toggle"],
    label: (opts: SwitchOptions) => opts.accessibilityLabel,
  },
});
