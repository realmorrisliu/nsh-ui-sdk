#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;

use nsh_ui_agent::{
    AgentActionRequest, IpcRequest, hmac_sha256, mint_confirm_token_with_nonce, sha256,
    verify_confirm_token_at_claims,
};
use serde_json::{Value, json};

fn corpus_dir(target: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../fuzz/corpus")
        .join(target)
}

fn load_corpus_seeds(target: &str) -> Vec<(PathBuf, Vec<u8>)> {
    let dir = corpus_dir(target);
    let mut paths: Vec<PathBuf> = fs::read_dir(&dir)
        .unwrap_or_else(|e| panic!("failed to read corpus dir {}: {e}", dir.display()))
        .map(|entry| entry.unwrap().path())
        .filter(|p| p.is_file())
        .collect();
    paths.sort();
    assert!(
        !paths.is_empty(),
        "fuzz corpus dir {} must contain at least one seed",
        dir.display()
    );
    paths
        .into_iter()
        .map(|p| {
            let bytes = fs::read(&p).unwrap_or_else(|e| panic!("read {}: {e}", p.display()));
            (p, bytes)
        })
        .collect()
}

#[test]
fn replay_ipc_wire_fuzz_corpus() {
    let seeds = load_corpus_seeds("ipc_wire");
    assert!(
        seeds.len() >= 5,
        "expected >= 5 ipc_wire corpus seeds, found {}",
        seeds.len()
    );

    for (_path, data) in seeds {
        let _ = serde_json::from_slice::<IpcRequest>(&data);
        let _ = serde_json::from_slice::<Value>(&data);

        #[cfg(all(feature = "ipc-unix", unix))]
        {
            use std::collections::BTreeMap;
            use std::io::Cursor;
            use std::sync::{Arc, Mutex};

            use nsh_ui_agent::ipc::{
                IpcSession, fit_act_result_to_ipc_frame_for_id, validate_ipc_act_params,
            };
            use nsh_ui_agent::{
                ActParams, ActResult, AgentRegistry, AgentStepResult, ComponentDescriptor, IpcId,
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
            let mut cursor = Cursor::new(data.as_slice());
            let _ = session.run_connection(&mut cursor);

            if let Ok(text) = std::str::from_utf8(&data) {
                let _ = session.handle_line(text);
                let act_result = ActResult {
                    ok: true,
                    results: vec![
                        AgentStepResult::success("fuzz.ctrl", "setValue").with_detail(text),
                    ],
                    appeared: Vec::new(),
                    stopped_at: None,
                    changes: Vec::new(),
                    changes_truncated: Some(false),
                };
                let fitted = fit_act_result_to_ipc_frame_for_id(&IpcId::Number(1), act_result);
                let _ = serde_json::to_vec(&fitted);
            }

            if let Ok(params) = serde_json::from_slice::<ActParams>(&data) {
                let _ = validate_ipc_act_params(&IpcId::Number(1), &params);
            }
        }
    }
}

#[test]
fn replay_confirm_token_fuzz_corpus() {
    let seeds = load_corpus_seeds("confirm_token");
    assert!(
        seeds.len() >= 5,
        "expected >= 5 confirm_token corpus seeds, found {}",
        seeds.len()
    );

    let req = AgentActionRequest {
        r#ref: "ctrl.danger".to_string(),
        component: "button".to_string(),
        label: Some("Danger".to_string()),
        section: Some("Billing".to_string()),
        action: "press".to_string(),
        args: vec![json!("confirm")],
        confirm: Some("Confirm dangerous action".to_string()),
    };
    let key = b"fuzz-confirm-key-32-bytes-000000";

    for (path, data) in seeds {
        let _ = sha256(&data);
        let _ = hmac_sha256(key, &data);

        if let Ok(token) = std::str::from_utf8(&data) {
            // None of the untrusted corpus seeds may verify as a valid token under `key`.
            assert!(
                verify_confirm_token_at_claims(token, &req, 1_700_000_000, key).is_err(),
                "untrusted seed {} unexpectedly verified as valid confirmToken",
                path.display()
            );

            if data.len() >= 16 {
                let mut nonce = String::with_capacity(32);
                for &b in &data[..16] {
                    use std::fmt::Write as _;
                    let _ = write!(&mut nonce, "{b:02x}");
                }
                let minted = mint_confirm_token_with_nonce(
                    &req,
                    1_700_000_000,
                    Duration::from_secs(60),
                    key,
                    &nonce,
                );
                assert!(
                    verify_confirm_token_at_claims(&minted, &req, 1_700_000_000, key).is_ok(),
                    "minted token from seed {} must verify",
                    path.display()
                );
            }
        }
    }
}
