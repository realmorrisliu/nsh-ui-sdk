## ADDED Requirements

### Requirement: `nsh-ui-agent` MUST define UI-independent `CommandCatalog` and `CommandExecutor` contracts
`nsh-ui-agent` MUST provide `CommandCatalog` and `CommandExecutor` traits with typed descriptors (`id`, `domain`, `label`, `summary`, `params_schema`, `result_schema`, `mutating`), transactional batch execution (`steps`, `if_revision`, `strict`, `observe_mode`), and structured refusals (`kind`, `message`, optional `suggestion`) without introducing any windowing or GPU crate dependencies.

#### Scenario: Headless application implements `CommandCatalog` without UI dependencies
- **WHEN** a headless Rust crate depends only on `nsh-ui-agent` and implements `CommandCatalog` and `CommandExecutor`
- **THEN** it compiles without pulling `nsh-core`, `nsh-gpu`, or platform windowing toolkits
- **AND** `CommandCatalog::describe_ids` returns the exact `params_schema` and `result_schema` registered by the host with zero hand-written wrapper vocabulary

### Requirement: `nsh-agent-mcp` MUST expose a constant-size progressive-disclosure MCP facade by default
When serving a `CommandCatalog`, `CatalogMcpServer` MUST expose `cmd_catalog` and `cmd_exec` in default compact mode so that `tools/list` size stays O(1) (`<= 6,000` serialized JSON bytes for the core facade regardless of registry size), while supporting an explicit raw-tools mode that enumerates every registered command 1:1.

#### Scenario: 300-command registry stays within O(1) tool schema budget
- **WHEN** `tools/list` is called on a `CatalogMcpServer` backed by 300 registered commands in compact mode
- **THEN** `tools/list` returns `cmd_catalog` and `cmd_exec` (plus any host-registered extension tools) in `<= 6,000` serialized JSON bytes for the core facade
- **AND** calling `cmd_catalog` with no arguments returns domain summaries with counts, calling with `query` returns matching command summaries, and calling with `ids` returns exact closed-object schemas only for those IDs

#### Scenario: Raw-tools mode enumerates every command 1:1
- **WHEN** `CatalogMcpServer` is started in raw-tools mode for the same 300-command registry
- **THEN** `tools/list` returns exactly 300 tools whose names and `inputSchema` objects match the registry descriptors field for field

### Requirement: `cmd_exec` MUST enforce atomic transactional execution and structured refusals
`cmd_exec` MUST execute single commands and multi-step batches against `CommandExecutor`, preserving `if_revision` optimistic locking and rolling back all earlier steps when a step refuses in strict mode. A domain refusal MUST be returned as a structured JSON tool result rather than a JSON-RPC protocol error, while an unknown MCP tool name MUST return a JSON-RPC protocol error.

#### Scenario: Mid-batch refusal rolls back prior steps and reports the failing index
- **WHEN** `cmd_exec` runs a 3-step batch in strict mode and step 2 refuses with `stale_revision` or `invalid_params`
- **THEN** step 1's mutations are rolled back so the host revision is unchanged
- **AND** step 3 does not run
- **AND** the response reports `ok: false`, `failed_step: 1`, and the structured refusal `kind` and `message`

### Requirement: `CatalogMcpServer` MUST support host extension tools with multimodal content blocks
`CatalogMcpServer` MUST allow host applications to register domain-specific extension tools (rejecting collisions with `cmd_*` and `nsh_*` names) and return both `text` and base64 `image` (`image/png`) MCP content blocks in a single tool response.

#### Scenario: Host extension tool returns text summary and inline PNG in one turn
- **WHEN** a host registers a custom tool that returns a text summary and a PNG byte buffer
- **THEN** calling that tool over MCP stdio returns a single `tools/call` result containing both a `type: "text"` block and a `type: "image"` (`mimeType: "image/png"`) block
