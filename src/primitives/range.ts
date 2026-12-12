import { createChange } from "../kernel/change";
import { createController } from "../kernel/controller";
import type { ChangeDetails, ChangeOptions } from "../kernel/details";
import { definePrimitive } from "../kernel/primitive";

export type RangeValueChangeReason =
  | "keyboard"
  | "step-button"
  | "input-commit"
  | "imperative";

/** Clamps `value` to `[min, max]` and snaps to `step` from `min`. */
export function clampAndSnap(
  value: number,
  min: number,
  max: number,
  step: number
): number {
  const lo = Math.min(min, max);
  const hi = Math.max(min, max);
  if (!Number.isFinite(value)) return lo;
  const clamped = Math.min(hi, Math.max(lo, value));
  if (!Number.isFinite(step) || step <= 0) return clamped;
  const steps = Math.round((clamped - lo) / step);
  const snapped = lo + steps * step;
  const fixed = Number(snapped.toPrecision(12));
  return Math.min(hi, Math.max(lo, fixed));
}

export type RangeController = ReturnType<typeof createRangeController>;

export function createRangeController() {
  return createController<{
    getValue: () => number;
    setValue: (
      value: number,
      options?: ChangeOptions<RangeValueChangeReason>
    ) => boolean;
    increment: (
      steps?: number,
      options?: ChangeOptions<RangeValueChangeReason>
    ) => boolean;
    decrement: (
      steps?: number,
      options?: ChangeOptions<RangeValueChangeReason>
    ) => boolean;
  }>();
}

export interface SliderOptions {
  value?: number;
  defaultValue?: number;
  min?: number;
  max?: number;
  step?: number;
  largeStep?: number;
  disabled?: boolean;
  pending?: boolean;
  error?: string;
  accessibilityLabel?: string;
  onValueChange?: (
    value: number,
    details: ChangeDetails<RangeValueChangeReason>
  ) => void;
  controller?: RangeController;
}

export interface SliderState {
  value: number;
  min: number;
  max: number;
  step: number;
  disabled?: boolean;
}

export const slider = definePrimitive({
  name: "slider",
  options: {
    value: "number",
    defaultValue: "number",
    min: "number",
    max: "number",
    step: "number",
    largeStep: "number",
    disabled: "boolean",
    pending: "boolean",
    error: "string",
    accessibilityLabel: "string",
    onValueChange: "callback",
    controller: "value",
  },
  state: (options: SliderOptions): SliderState => {
    const min = options.min ?? 0;
    const max = options.max ?? 100;
    const step = options.step ?? 1;
    const initial = options.value ?? options.defaultValue ?? min;
    return {
      value: clampAndSnap(initial, min, max, step),
      min,
      max,
      step,
      disabled: options.disabled,
    };
  },
  controlled: ["value"],
  sync: (options) => {
    const min = options.min ?? 0;
    const max = options.max ?? 100;
    const step = options.step ?? 1;
    const patch: Partial<SliderState> = { min, max, step };
    if (options.value !== undefined) {
      patch.value = clampAndSnap(options.value, min, max, step);
    }
    if (options.disabled !== undefined) patch.disabled = options.disabled;
    return patch;
  },
  api: (context) => {
    const change = createChange<
      SliderOptions,
      SliderState,
      RangeValueChangeReason
    >(context);

    const setValue = (
      next: number,
      opts: ChangeOptions<RangeValueChangeReason> = {}
    ): boolean => {
      if (context.options().disabled) return false;
      const st = context.store.get();
      const clamped = clampAndSnap(next, st.min, st.max, st.step);
      return change("value", clamped, {
        reason: opts.reason ?? "imperative",
        ...opts,
      });
    };

    const stepBy = (
      deltaSteps: number,
      opts: ChangeOptions<RangeValueChangeReason> = {}
    ): boolean => {
      const st = context.store.get();
      return setValue(st.value + deltaSteps * st.step, opts);
    };

    return {
      getValue: () => context.store.get().value,
      setValue,
      increment: (steps = 1, opts?: ChangeOptions<RangeValueChangeReason>) =>
        stepBy(Math.abs(steps), opts),
      decrement: (steps = 1, opts?: ChangeOptions<RangeValueChangeReason>) =>
        stepBy(-Math.abs(steps), opts),
      internal: {
        options: () => context.options(),
      },
    };
  },
  slots: (slot) => ({
    root: slot({}),
    track: slot({}),
    thumb: slot<{}, { value: number; percent: number }>({
      state: (state) => {
        const span = state.max - state.min;
        const percent =
          span > 0 ? ((state.value - state.min) / span) * 100 : 0;
        return { value: state.value, percent };
      },
      bindings: (state, part) => {
        const opts = part.api.internal.options();
        const disabled = Boolean(state.disabled);
        const largeStep = opts.largeStep ?? Math.max(1, Math.round((state.max - state.min) / (10 * state.step)));
        return {
          role: "adjustable",
          focusable: !disabled,
          disabled,
          accessibilityLabel: opts.accessibilityLabel,
          accessibilityState: { disabled },
          captureKeys: ["left", "right", "up", "down", "home", "end"],
          onKeyDown: (event) => {
            if (disabled) return;
            if (event.key === "ArrowRight" || event.key === "ArrowUp") {
              part.api.increment(1, { reason: "keyboard", event });
            } else if (event.key === "ArrowLeft" || event.key === "ArrowDown") {
              part.api.decrement(1, { reason: "keyboard", event });
            } else if (event.key === "PageUp") {
              part.api.increment(largeStep, { reason: "keyboard", event });
            } else if (event.key === "PageDown") {
              part.api.decrement(largeStep, { reason: "keyboard", event });
            } else if (event.key === "Home") {
              part.api.setValue(state.min, { reason: "keyboard", event });
            } else if (event.key === "End") {
              part.api.setValue(state.max, { reason: "keyboard", event });
            }
          },
        };
      },
    }),
  }),
  agent: {
    actions: ["setValue", "increment", "decrement"],
    label: (opts: SliderOptions) => opts.accessibilityLabel,
  },
});

export interface NumberFieldOptions extends SliderOptions {}

export interface NumberFieldState extends SliderState {
  text: string;
}

export const numberField = definePrimitive({
  name: "number-field",
  options: {
    value: "number",
    defaultValue: "number",
    min: "number",
    max: "number",
    step: "number",
    largeStep: "number",
    disabled: "boolean",
    pending: "boolean",
    error: "string",
    accessibilityLabel: "string",
    onValueChange: "callback",
    controller: "value",
  },
  state: (options: NumberFieldOptions): NumberFieldState => {
    const min = options.min ?? Number.NEGATIVE_INFINITY;
    const max = options.max ?? Number.POSITIVE_INFINITY;
    const step = options.step ?? 1;
    const raw = options.value ?? options.defaultValue ?? (Number.isFinite(min) ? min : 0);
    const value =
      Number.isFinite(min) && Number.isFinite(max)
        ? clampAndSnap(raw, min, max, step)
        : raw;
    return {
      value,
      text: String(value),
      min,
      max,
      step,
      disabled: options.disabled,
    };
  },
  controlled: ["value"],
  sync: (options) => {
    const min = options.min ?? Number.NEGATIVE_INFINITY;
    const max = options.max ?? Number.POSITIVE_INFINITY;
    const step = options.step ?? 1;
    const patch: Partial<NumberFieldState> = { min, max, step };
    if (options.value !== undefined) {
      const clamped =
        Number.isFinite(min) && Number.isFinite(max)
          ? clampAndSnap(options.value, min, max, step)
          : options.value;
      patch.value = clamped;
      patch.text = String(clamped);
    }
    if (options.disabled !== undefined) patch.disabled = options.disabled;
    return patch;
  },
  api: (context) => {
    const change = createChange<
      NumberFieldOptions,
      NumberFieldState,
      RangeValueChangeReason
    >(context);

    const normalize = (next: number): number => {
      const st = context.store.get();
      if (Number.isFinite(st.min) && Number.isFinite(st.max)) {
        return clampAndSnap(next, st.min, st.max, st.step);
      }
      let out = next;
      if (Number.isFinite(st.min)) out = Math.max(st.min, out);
      if (Number.isFinite(st.max)) out = Math.min(st.max, out);
      return out;
    };

    const setValue = (
      next: number,
      opts: ChangeOptions<RangeValueChangeReason> = {}
    ): boolean => {
      if (context.options().disabled || !Number.isFinite(next)) return false;
      const clamped = normalize(next);
      const ok = change("value", clamped, {
        reason: opts.reason ?? "imperative",
        ...opts,
      });
      if (ok) {
        context.store.set({ text: String(clamped) });
      }
      return ok;
    };

    const commitText = (
      text: string,
      opts: ChangeOptions<RangeValueChangeReason> = {}
    ): boolean => {
      const parsed = Number(text.trim());
      if (text.trim() === "" || !Number.isFinite(parsed)) {
        context.store.set({ text: String(context.store.get().value) });
        return false;
      }
      return setValue(parsed, { reason: "input-commit", ...opts });
    };

    return {
      getValue: () => context.store.get().value,
      setValue,
      increment: (steps = 1, opts?: ChangeOptions<RangeValueChangeReason>) =>
        setValue(
          context.store.get().value + Math.abs(steps) * context.store.get().step,
          opts
        ),
      decrement: (steps = 1, opts?: ChangeOptions<RangeValueChangeReason>) =>
        setValue(
          context.store.get().value - Math.abs(steps) * context.store.get().step,
          opts
        ),
      commitText,
      internal: {
        options: () => context.options(),
      },
    };
  },
  slots: (slot) => ({
    root: slot({}),
    input: slot({
      bindings: (state, part) => ({
        role: "spinbutton",
        value: state.text,
        disabled: Boolean(state.disabled),
        accessibilityLabel: part.api.internal.options().accessibilityLabel,
        captureKeys: ["up", "down", "enter"],
        onChange: ({ value }) => {
          part.store.set({ text: value });
        },
        onSubmit: ({ text }) => {
          part.api.commitText(text);
        },
        onBlur: () => {
          part.api.commitText(part.store.get().text);
        },
        onKeyDown: (event) => {
          if (state.disabled) return;
          if (event.key === "ArrowUp") {
            part.api.increment(1, { reason: "keyboard", event });
          } else if (event.key === "ArrowDown") {
            part.api.decrement(1, { reason: "keyboard", event });
          }
        },
      }),
    }),
    increment: slot({
      bindings: (state) => ({
        role: "button",
        focusable: !state.disabled,
        disabled: Boolean(state.disabled) || state.value >= state.max,
        accessibilityLabel: "Increment",
      }),
      press: (part, event) => {
        part.api.increment(1, { reason: "step-button", event });
      },
    }),
    decrement: slot({
      bindings: (state) => ({
        role: "button",
        focusable: !state.disabled,
        disabled: Boolean(state.disabled) || state.value <= state.min,
        accessibilityLabel: "Decrement",
      }),
      press: (part, event) => {
        part.api.decrement(1, { reason: "step-button", event });
      },
    }),
  }),
  agent: {
    actions: ["setValue", "increment", "decrement"],
    label: (opts: NumberFieldOptions) => opts.accessibilityLabel,
  },
});
