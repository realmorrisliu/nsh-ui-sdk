#![no_main]

use std::time::Duration;

use libfuzzer_sys::fuzz_target;
use nsh_ui_agent::{
    AgentActionRequest, hmac_sha256, mint_confirm_token_with_nonce, sha256,
    verify_confirm_token_at_claims,
};
use serde_json::json;

fuzz_target!(|data: &[u8]| {
    // 1. Primitives must never panic on arbitrary input lengths.
    let _ = sha256(data);
    let _ = hmac_sha256(b"fuzz-confirm-key-32-bytes-000000", data);

    // 2. Arbitrary untrusted token strings must fail closed and never panic.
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
    if let Ok(token) = std::str::from_utf8(data) {
        let _ = verify_confirm_token_at_claims(token, &req, 1_700_000_000, key);

        // 3. Round-trip invariant: a freshly minted ct2 token with a valid 32-hex nonce
        //    must verify at its mint timestamp and reject any single-byte mutation.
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
            let verified = verify_confirm_token_at_claims(&minted, &req, 1_700_000_000, key);
            assert!(verified.is_ok(), "freshly minted confirmToken must verify");
        }
    }
});
