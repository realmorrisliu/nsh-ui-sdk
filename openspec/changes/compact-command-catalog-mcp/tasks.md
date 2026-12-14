# Tasks: `compact-command-catalog-mcp`

## 1. Core Catalog & Executor Traits (`crates/nsh-ui-agent`)
- [x] Add `crates/nsh-ui-agent/src/catalog.rs` defining `CommandDescriptor`, `CatalogQuery`, `CatalogResponse`, `ExecStep`, `ExecRequest`, `ExecRefusal`, `ExecResponse`, `ObserveMode`, `CommandCatalog`, and `CommandExecutor` traits.
- [x] Export compact MCP tool schemas `command_catalog_mcp_tools()` (`cmd_catalog`, `cmd_exec`) in `crates/nsh-ui-agent/src/mcp.rs` with MCP safety annotations (`readOnlyHint`, `destructiveHint`, `idempotentHint`).
- [x] Add unit tests verifying domain grouping, deterministic search ranking, on-demand `ids[]` schema lookup, and structured refusal serialization.

## 2. Reusable MCP Catalog Server (`crates/nsh-agent-mcp`)
- [x] Implement `CatalogMcpServer` in `crates/nsh-agent-mcp/src/catalog_server.rs` supporting stdio JSON-RPC 2.0 (`initialize`, `tools/list`, `tools/call`), compact mode (default), `--raw-tools` 1:1 mode, and `CustomToolHandler` extension hooks (including inline `image/png` content blocks).
- [x] Wire optional `"commandCatalog": true` capability advertisement and `command.catalog` / `command.exec` IPC forwarding over `nsh-agent/0.3` Unix sockets so live NSH apps can serve both `nsh_*` UI tools and `cmd_*` domain tools on one bridge.
- [x] Add integration tests covering:
  - 300-command synthetic registry O(1) `tools/list` byte/token budget (`< 6,000` bytes in compact mode vs 1:1 enumeration in raw mode),
  - transactional batch rollback on mid-batch refusal and `stale_revision`,
  - unknown command ID protocol vs refusal behavior,
  - inline PNG image content block return from a host extension tool.

## 3. Verification & Documentation
- [x] Run `cargo fmt --all -- --check`, `cargo clippy --workspace --all-targets -- -D warnings`, and `cargo test --workspace` in `crates/`.
- [x] Update `spec/agent-protocol.md` with the optional `commandCatalog` capability section.
- [x] Run `openspec validate --all --strict --no-interactive`.
