import type { RevealOptions, ViewRef } from "nsh";

export function focusRef(ref: ViewRef | undefined): void {
  ref?.focus();
}

export function blurRef(ref: ViewRef | undefined): void {
  ref?.blur();
}

export function revealRef(
  ref: ViewRef | undefined,
  options?: RevealOptions
): void {
  ref?.reveal(options);
}
