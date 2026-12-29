# desktop-primitives Specification

## Purpose

Define the keyboard, accessibility and inspection behavior of headless desktop controls and host layouts.

## Requirements

### Requirement: Numeric Range primitives (`Slider` and `NumberField`) MUST enforce bounds and expose Agent actions
`Slider` and `NumberField` (TSX primitives and Rust `nsh-ui-sdk` Parts) MUST maintain `value`, `min`, `max`, and `step`, clamp updates to `[min, max]`, snap to `step`, and expose `setValue`, `increment`, and `decrement` to the Agent Bridge.

#### Scenario: Incrementing and clamping a Slider via Agent Bridge
- **WHEN** a `Slider` with `min: 0, max: 100, step: 10, value: 95` receives `increment`
- **THEN** its value clamps to `100` and `snapshot()` exposes `value: 100, min: 0, max: 100, step: 10`

### Requirement: Hierarchical `Accordion` and `Tree` MUST support keyboard navigation and `offPage` reveal
`Accordion` MUST manage multi/single-open disclosure sections with `reveals: true`. `Tree` MUST support hierarchical expand/collapse (`ArrowRight`/`ArrowLeft`), selection, and Agent Bridge actions (`expand`, `collapse`, `toggle`, `select`).

#### Scenario: Tree keyboard expand and parent jump
- **WHEN** a collapsed parent node in `Tree` receives `ArrowRight`
- **THEN** it expands; pressing `ArrowLeft` on a leaf child moves focus to its parent node

### Requirement: `CommandPalette` MUST compose `Dialog`, `Input`, `ListboxEngine`, and `fuzzyScore`
`CommandPalette` (TSX primitive and Rust Part) MUST compose existing popup/dialog, input, and listbox behaviors without duplicating filtering or overlay dismissal logic, exposing `open`, `close`, `setQuery`, and `select` to the Agent Bridge.

#### Scenario: Searching and invoking a command in CommandPalette
- **WHEN** an agent opens `CommandPalette`, runs `setQuery("gp")`, and invokes `select("git-push")`
- **THEN** the command handler fires and the palette closes

### Requirement: Read-only sibling inspection in Rust hosts

The Rust SDK SHALL derive ordered visible items and interior gaps from host-supplied sibling intervals without accessing content or invoking actions.

#### Scenario: Partial visibility

- **WHEN** a scrolled strip clips the first visible item
- **THEN** its selected offset uses the original frame and no gap is offered to an invisible neighbor

#### Scenario: Ambiguous interval

- **WHEN** any supplied frames overlap or have invalid coordinates
- **THEN** inspection returns no result for that layout
