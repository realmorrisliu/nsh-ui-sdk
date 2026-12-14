# Proposal: Compact Command Catalog MCP Facade (`compact-command-catalog-mcp`)

## Why

`nsh-ui-sdk` (`nsh-ui-agent` + `nsh-agent-mcp`) provides a token-bounded, 5-tool MCP bridge (`nsh_ping`, `nsh_snapshot`, `nsh_query`, `nsh_act`, `nsh_wait`) for semantic UI controls. However, real NSH desktop applications (`cadio` with 264 typed commands, `m3`, `slowpage`, `alan-gui`) also expose large typed domain command registries.

Today, applications that expose their command registry over MCP must hand-roll a stdio JSON-RPC server and either dump all 50–300+ command schemas flat into `tools/list` (consuming tens of thousands of prompt tokens before the agent performs a single action) or invent an ad-hoc second vocabulary that drifts from the application's authoritative registry.

## What Changes

- **Zero-UI-dependency `CommandCatalog` & `CommandExecutor` contracts in `nsh-ui-agent`**:
  - Define typed traits and data structures for domain-grouped command metadata (`id`, `domain`, `label`, `summary`, `params_schema`, `result_schema`, `mutating`, `path_scoped`), transactional batch execution (`if_revision`, `steps[]`, atomic rollback), and structured refusals (`kind`, `message`, optional `suggestion`).
  - Keep these traits strictly UI-free so headless binaries and CLI daemons can adopt them without pulling windowing or GPU dependencies.
- **O(1) Token-Budgeted Progressive-Disclosure MCP Facade in `nsh-agent-mcp`**:
  - Provide a reusable `CommandCatalogMcpServer` / router that exposes any `CommandCatalog` + `CommandExecutor` in a fixed, compact MCP tool budget (`<= 1,500` tokens across `tools/list` by default):
    - `cmd_catalog`: list domains with counts, fuzzy-search commands (`domain`, `query`), or fetch exact closed-object JSON schemas on demand (`ids[]`).
    - `cmd_exec`: execute a single command or atomic transactional batch (`steps[]`, `if_revision`, `strict`) directly against the host's authoritative command registry, returning delta-first observation summaries and optional `sync:` staleness markers.
  - Support host-registered high-level extension tools (e.g., an application's single-turn DSL evaluator or domain inspector) alongside the core catalog tools, plus an explicit `--raw-tools` opt-in mode that enumerates every command 1:1 for legacy clients or parity tests.
- **IPC Wire Parity (`nsh-agent/0.3` optional capability)**:
  - Advertise `"commandCatalog": true` in `ping` capabilities when a live NSH application registers a `CommandCatalog` alongside its UI `AgentRegistry`, allowing `nsh-agent-mcp` to bridge both UI controls (`nsh_*`) and domain commands (`cmd_*`) over the same `0o600` Unix socket.

## Out of Scope

- Application-specific domain DSLs, CAD geometry, or file-format exporters (those remain in host applications such as `cadio`).
- Replacing or breaking the existing 5 `nsh_*` semantic UI tools or `nsh-agent/0.3` UI guardrails (`secret`, `hidden`, `confirmToken`, `offPage`).

## Impact

- New spec capability `command-catalog-mcp` under `openspec/specs/`.
- New modules in `crates/nsh-ui-agent` (`catalog.rs`) and `crates/nsh-agent-mcp` (`catalog_server.rs`).
- Enables `cadio`, `m3`, `slowpage`, and `alan-gui` to share one battle-tested, token-budgeted MCP command facade without duplicating JSON-RPC framing or bloating LLM context windows.
