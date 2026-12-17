#![no_main]

use std::collections::BTreeMap;
use std::io::Cursor;
use std::sync::{Arc, Mutex};

use libfuzzer_sys::fuzz_target;
use nsh_ui_agent::{
    ActResult, AgentRegistry, AgentStepResult, ComponentDescriptor, IpcId, IpcRequest,
};
use serde_json::{Value, json};

fuzz_target!(|data: &[u8]| {
    // 1. Direct wire envelope deserialization must never panic on arbitrary bytes.
    let _ = serde_json::from_slice::<IpcRequest>(data);

    // 2. Full NDJSON session framing, UTF-8 validation, line-cap checks, dispatch,
    //    and response frame truncation over an in-memory cursor.
    #[cfg(unix)]
    {
        use nsh_ui_agent::ActParams;
        use nsh_ui_agent::ipc::{
            IpcSession, fit_act_result_to_ipc_frame_for_id, validate_ipc_act_params,
        };

        let registry = AgentRegistry::new();
        let _guard = registry.register(
            ComponentDescriptor::new("input")
                .id("fuzz.ctrl")
                .label("Fuzz Control")
                .action("setValue", |_| Ok(()))
                .action("clear", |_| Ok(()))
                .state_fn(|| BTreeMap::from([("value".to_string(), json!("init"))])),
        );

        let writer = Arc::new(Mutex::new(Vec::<u8>::new()));
        let mut session = IpcSession::new(writer, registry);
        let mut cursor = Cursor::new(data);
        let _ = session.run_connection(&mut cursor);

        if let Ok(text) = std::str::from_utf8(data) {
            let _ = session.handle_line(text);
            let act_result = ActResult {
                ok: true,
                results: vec![AgentStepResult::success("fuzz.ctrl", "setValue").with_detail(text)],
                appeared: Vec::new(),
                stopped_at: None,
                changes: Vec::new(),
                changes_truncated: Some(false),
            };
            let fitted = fit_act_result_to_ipc_frame_for_id(&IpcId::Number(1), act_result);
            let _ = serde_json::to_vec(&fitted);
        }

        if let Ok(params) = serde_json::from_slice::<ActParams>(data) {
            let _ = validate_ipc_act_params(&IpcId::Number(1), &params);
        }
    }

    // 3. Ensure arbitrary JSON Value never panics when inspected as an IPC frame.
    let _ = serde_json::from_slice::<Value>(data);
});
