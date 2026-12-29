## Why

Desktop hosts need keyboard and pointer users to select a visible sibling or the space between siblings on a read-only copy, including unregistered components.

## What Changes

Add a Rust layout helper for ordered sibling intervals. The host supplies already authorized geometry and owns input, presentation and disclosure.

## Impact

Additive Rust SDK only. No core behavior, TSX, IPC, agent registry or dependency changes.
