## ADDED Requirements

### Requirement: Read-only sibling inspection in Rust hosts

The Rust SDK SHALL derive ordered visible items and interior gaps from host-supplied sibling intervals without accessing content or invoking actions.

#### Scenario: Partial visibility

- **WHEN** a scrolled strip clips the first visible item
- **THEN** its selected offset uses the original frame and no gap is offered to an invisible neighbor

#### Scenario: Ambiguous interval

- **WHEN** any supplied frames overlap or have invalid coordinates
- **THEN** inspection returns no result for that layout
