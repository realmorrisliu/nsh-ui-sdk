import type {
  AccessibilityState,
  KeyEvent,
  MouseEvent,
  PanEvent,
  PressEvent,
  ViewProps,
} from "nsh";
import type { Part, SlotBinding, SlotDefinition } from "../kernel/types";

export function mergeAccessibilityState(
  slotState: AccessibilityState | undefined,
  userState: AccessibilityState | undefined,
  disabled: boolean | undefined
): AccessibilityState | undefined {
  if (!slotState && !userState && disabled === undefined) {
    return undefined;
  }
  const merged: AccessibilityState = {
    ...slotState,
    ...userState,
  };
  if (disabled !== undefined && merged.disabled === undefined) {
    merged.disabled = disabled;
  }
  return merged;
}

export function mergeCaptureKeys(
  slotKeys: ViewProps["captureKeys"],
  userKeys: ViewProps["captureKeys"]
): ViewProps["captureKeys"] {
  if (!slotKeys || slotKeys === "none") return userKeys;
  if (!userKeys || userKeys === "none") return slotKeys;
  if (slotKeys === "all" || userKeys === "all") return "all";
  if (slotKeys === "text" || userKeys === "text") return "text";
  return [...new Set([...slotKeys, ...userKeys])];
}

export function invokePress(
  part: Part,
  slotDef: SlotDefinition<any, any, any, any>,
  binding: SlotBinding,
  userOnPress: ((e: PressEvent) => void) | undefined,
  disabled: boolean | undefined,
  event: PressEvent
) {
  if (disabled) return;
  binding.onPress?.(event);
  slotDef.press?.(part, event);
  userOnPress?.(event);
}

export function invokeKeyDown(
  binding: SlotBinding,
  userOnKeyDown: ((e: KeyEvent) => void) | undefined,
  disabled: boolean | undefined,
  event: KeyEvent
) {
  if (disabled) return;
  binding.onKeyDown?.(event);
  userOnKeyDown?.(event);
}

export function invokeKeyUp(
  binding: SlotBinding,
  userOnKeyUp: ((e: KeyEvent) => void) | undefined,
  disabled: boolean | undefined,
  event: KeyEvent
) {
  if (disabled) return;
  binding.onKeyUp?.(event);
  userOnKeyUp?.(event);
}

export function invokeMouseEnter(
  binding: SlotBinding,
  userHandler: ((e: MouseEvent) => void) | undefined,
  event: MouseEvent
) {
  binding.onMouseEnter?.(event);
  userHandler?.(event);
}

export function invokeMouseLeave(
  binding: SlotBinding,
  userHandler: ((e: MouseEvent) => void) | undefined,
  event: MouseEvent
) {
  binding.onMouseLeave?.(event);
  userHandler?.(event);
}

export function invokePanStart(
  binding: SlotBinding,
  userHandler: ((e: PanEvent) => void) | undefined,
  disabled: boolean | undefined,
  event: PanEvent
) {
  if (disabled) return;
  binding.onPanStart?.(event);
  userHandler?.(event);
}

export function invokePanEnd(
  binding: SlotBinding,
  userHandler: ((e: PanEvent) => void) | undefined,
  disabled: boolean | undefined,
  event: PanEvent
) {
  if (disabled) return;
  binding.onPanEnd?.(event);
  userHandler?.(event);
}
