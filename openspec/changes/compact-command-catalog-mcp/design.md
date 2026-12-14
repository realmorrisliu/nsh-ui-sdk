# Design: Compact Command Catalog MCP Facade

## Architecture & Dependency Boundaries

`nsh-ui-agent` already has zero windowing/GPU dependencies and owns the canonical `nsh-agent/0.3` data types and MCP schema definitions. `nsh-agent-mcp` owns stdio JSON-RPC 2.0 framing, socket discovery, and tool dispatch.

```text
Host App (e.g. cadio-app / m3-nsh / headless daemon)
  ├── implements nsh_ui_agent::catalog::CommandCatalog
  ├── implements nsh_ui_agent::catalog::CommandExecutor
  └── optionally registers host extension tools (e.g. cadio_eval, cadio_inspect)
          │
          ▼
  nsh-agent-mcp::CatalogMcpServer (stdio JSON-RPC 2.0)
  ├── Default compact mode (<= 1,500 tokens):
  │     cmd_catalog, cmd_exec, [+ optional nsh_* UI tools], [+ host extensions]
  └── Opt-in --raw-tools mode:
        1:1 enumeration of every CommandDescriptor as an individual MCP tool
```

## Core Contracts (`nsh_ui_agent::catalog`)

1. **Single Authoritative Vocabulary**:
   - `CommandDescriptor` carries `id: String`, `domain: String`, `label: String`, `summary: String`, `params_schema: Value`, `result_schema: Value`, and `mutating: bool`.
   - `cmd_catalog` never invents aliases or hand-written wrappers; it slices and returns the exact `id` and `params_schema` declared by the host registry.
2. **Progressive Disclosure Modes in `cmd_catalog`**:
   - No args: returns `{ total, domains: [{ name, count, sample_ids }] }` (~80–200 tokens even for 300+ commands).
   - `domain` and/or `query`: filters using `nsh_ui_behaviors::fuzzy_score` (or deterministic substring fallback) and returns compact `{ id, domain, summary }` rows without full schemas (capped by `limit`, default 25).
   - `ids: Vec<String>`: returns exact `params_schema` and `result_schema` only for the requested command IDs.
3. **Transactional Execution & Delta-First Envelopes in `cmd_exec`**:
   - Accepts either a single `{ id, params }` or a batch `{ steps: [{ id, params }], if_revision?, strict?, observe_mode? }`.
   - `strict` defaults to `true`: any unknown parameter key or step refusal aborts the batch, leaves host state untouched (rollback), and returns `isError: false` with structured `{ ok: false, failed_step, refusal: { kind, message, suggestion? }, revision }` (protocol errors are reserved for malformed JSON-RPC or unknown MCP tool names).
   - `observe_mode`: `"delta"` (default) returns only entities/fields changed since the pre-call revision plus optional `sync` staleness hints; `"full"` returns full state; `"none"` omits observation payload.
4. **Host Extension Tools**:
   - Hosts may attach domain-specific fused tools (such as Cadio's single-turn `cadio_eval` returning inline PNG image blocks) via a `CustomToolHandler` trait.
   - `CatalogMcpServer` enforces that extension tool names do not collide with `cmd_*` or `nsh_*` names and supports returning MCP `content` blocks of both `type: "text"` and `type: "image"` (`image/png`, base64).

## Token Budget Verification

- A unit test in `nsh-agent-mcp` serializes `tools/list` for a synthetic 300-command registry in compact mode and asserts that the serialized JSON byte length stays strictly below `6,000` bytes (~1,500 tokens), proving O(1) scaling independent of registry size.
