# nsh-ui-sdk

Composable headless UI behaviors, `definePrimitive` / `createParts` composition, headless contract testing, and a semantic runtime Agent Bridge for [Native Shell (NSH)](https://nsh.dev), inspired by [`vercel-labs/ui`](https://github.com/vercel-labs/ui).

## Install

```sh
nsh add github:realmorrisliu/nsh-ui-sdk
```

## Exports

- `nsh-ui-sdk`: `definePrimitive`, `defineFeature`, `createParts`, `usePrimitive`, `createController`, `createChange`, `createCommit`, `selects`, `subscribePart`, `withSource`, `isDismissal`
- `nsh-ui-sdk/behaviors`: `createSelection`, `createRovingFocus`, `createTypeahead`, `createFocusRecovery`, `createPopup`, `createLayerStack`, `defaultLayerStack`, `createReorder`, `computeDragDelta`, `arrayMove`
- `nsh-ui-sdk/agent`: `createAgent`, `AgentScope`, `WithAgent`, `useAgentBinding`, `REDACTED`
- `nsh-ui-sdk/observe`: `observe`
- `nsh-ui-sdk/primitives`: `searchField`, `tabs`, `combobox`, `sortableList`
- `nsh-ui-sdk/testing`: `checkPattern`, `assertPattern`, `checkRovingFocus`, `checkEscapeDismissal`, `checkSelectsIsolation`, `createMockViewRef`, `createKeyEvent`, `createPanEvent`

## License

Apache-2.0
