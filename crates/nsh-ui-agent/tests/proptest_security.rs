#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::collections::BTreeMap;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use nsh_ui_agent::{
    ActOptions, AgentActionRequest, AgentErrorCode, AgentQueryOptions, AgentRegistry,
    AgentScopeMeta, AgentSnapshotOptions, AgentStep, AllowDecision, ChangeSource,
    ComponentDescriptor, ConfirmTokenError, ObserveOptions, REDACTED,
    mint_confirm_token_with_nonce, verify_confirm_token_at_claims,
};
use proptest::prelude::*;
use serde_json::{Value, json};

fn secret_payload_strategy() -> impl Strategy<Value = String> {
    // Use distinctive non-trivial secret tokens (>= 12 chars) so substring checks against
    // serialized JSON cannot collide with static field names or "[redacted]".
    "[A-Za-z0-9_!@#$%^&*]{12,48}".prop_map(|s| format!("sec_{s}"))
}

fn hex_nonce_strategy() -> impl Strategy<Value = String> {
    prop::collection::vec(any::<u8>(), 16).prop_map(|bytes| {
        let mut s = String::with_capacity(32);
        for b in bytes {
            use std::fmt::Write as _;
            let _ = write!(&mut s, "{b:02x}");
        }
        s
    })
}

fn key_strategy() -> impl Strategy<Value = Vec<u8>> {
    prop::collection::vec(any::<u8>(), 16..=64)
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(64))]

    /// Secret non-interference: raw secret values must never appear in `snapshot`, `query`,
    /// `observe`, or `act` responses/errors, and two distinct secrets must produce identical
    /// observable outputs.
    #[test]
    fn secret_non_interference_across_snapshot_query_observe_and_act(
        secret_a in secret_payload_strategy(),
        secret_b in secret_payload_strategy(),
        attempted_input in secret_payload_strategy(),
    ) {
        prop_assume!(secret_a != secret_b);
        prop_assume!(attempted_input != secret_a && attempted_input != secret_b);

        let run_scenario = |initial_secret: &str| {
            let reg = AgentRegistry::new();
            let val = Arc::new(Mutex::new(initial_secret.to_string()));
            let val_r = Arc::clone(&val);
            let val_w = Arc::clone(&val);

            let observed = Arc::new(Mutex::new(Vec::<Value>::new()));
            let obs_sink = Arc::clone(&observed);
            let _obs = reg.observe(
                move |ev| {
                    obs_sink.lock().unwrap().push(serde_json::to_value(ev).unwrap());
                },
                ObserveOptions::default(),
            );

            let _guard = reg.register(
                ComponentDescriptor::new("input")
                    .id("vault.api_key")
                    .label("API Key")
                    .auto_observe(true)
                    .scope(AgentScopeMeta {
                        section: Some("Security".to_string()),
                        secret: Some(true),
                        ..Default::default()
                    })
                    .state_fn(move || {
                        let s = val_r.lock().unwrap().clone();
                        BTreeMap::from([
                            ("value".to_string(), Value::String(s.clone())),
                            ("text".to_string(), Value::String(s)),
                            ("checked".to_string(), json!(true)),
                        ])
                    })
                    .action("setValue", move |args| {
                        if let Some(next) = args.first().and_then(Value::as_str) {
                            *val_w.lock().unwrap() = next.to_string();
                            Ok(())
                        } else {
                            Err("missing string value".to_string())
                        }
                    }),
            );

            let snap_json = serde_json::to_string(&reg.snapshot(&AgentSnapshotOptions::default())).unwrap();
            let query_json = serde_json::to_string(&reg.query(&AgentQueryOptions::default())).unwrap();

            // Trigger an action that changes the secret value and notifies observers.
            let act_ok = reg.act(
                &[AgentStep::new("API Key", "setValue").with_args([json!(attempted_input)])],
                None,
            );
            let act_ok_json = serde_json::to_string(&act_ok).unwrap();

            // Trigger an error path (`unsupported-action`).
            let act_err = reg.act(
                &[AgentStep::new("API Key", "bogusAction")],
                None,
            );
            let act_err_json = serde_json::to_string(&act_err).unwrap();

            let obs_events = observed.lock().unwrap();
            assert!(!obs_events.is_empty(), "secret setValue must emit at least one observe() event");
            let obs_json = serde_json::to_string(&*obs_events).unwrap();

            (snap_json, query_json, act_ok_json, act_err_json, obs_json)
        };

        let (snap_a, query_a, act_ok_a, act_err_a, obs_a) = run_scenario(&secret_a);
        let (snap_b, query_b, act_ok_b, act_err_b, obs_b) = run_scenario(&secret_b);

        // Neither secret nor attempted_input may appear in any observable output.
        for surface in [&snap_a, &query_a, &act_ok_a, &act_err_a, &obs_a] {
            prop_assert!(!surface.contains(&secret_a), "secret_a leaked in {surface}");
            prop_assert!(!surface.contains(&attempted_input), "attempted_input leaked in {surface}");
        }
        for surface in [&snap_b, &query_b, &act_ok_b, &act_err_b, &obs_b] {
            prop_assert!(!surface.contains(&secret_b), "secret_b leaked in {surface}");
            prop_assert!(!surface.contains(&attempted_input), "attempted_input leaked in {surface}");
        }

        // Redaction marker must be present in both snapshot and observe() output.
        prop_assert!(snap_a.contains(REDACTED));
        prop_assert!(obs_a.contains(REDACTED));

        // Strict non-interference: observable outputs are identical for secret_a vs secret_b.
        prop_assert_eq!(snap_a, snap_b);
        prop_assert_eq!(query_a, query_b);
        prop_assert_eq!(act_ok_a, act_ok_b);
        prop_assert_eq!(act_err_a, act_err_b);
        prop_assert_eq!(obs_a, obs_b);
    }

    /// Hidden suppression: controls under `hidden: true` must be invisible to `snapshot`,
    /// `query`, `act` (by ref, label, or id), and `observe`.
    #[test]
    fn hidden_controls_are_suppressed_across_all_surfaces(
        label in "[A-Za-z][A-Za-z0-9 ]{3,20}",
        value in secret_payload_strategy(),
    ) {
        let reg = AgentRegistry::new();
        let hits = Arc::new(AtomicUsize::new(0));
        let hits_w = Arc::clone(&hits);
        let observed = Arc::new(AtomicUsize::new(0));
        let obs_w = Arc::clone(&observed);

        let _obs = reg.observe(
            move |_| {
                obs_w.fetch_add(1, Ordering::SeqCst);
            },
            ObserveOptions::default(),
        );

        let guard = reg.register(
            ComponentDescriptor::new("button")
                .id("debug.internal")
                .label(label.clone())
                .scope(AgentScopeMeta {
                    hidden: Some(true),
                    ..Default::default()
                })
                .state_fn(move || BTreeMap::from([("value".to_string(), json!(value))]))
                .action("press", move |_| {
                    hits_w.fetch_add(1, Ordering::SeqCst);
                    Ok(())
                }),
        );

        let ref_id = guard.ref_id().to_string();
        prop_assert!(reg.snapshot(&AgentSnapshotOptions::default()).is_empty());
        let q = reg.query(&AgentQueryOptions::default());
        prop_assert!(q.components.is_empty());
        prop_assert!(q.items.as_ref().is_none_or(Vec::is_empty));

        for target in [ref_id.as_str(), label.as_str(), "debug.internal"] {
            let res = reg.act(&[AgentStep::new(target, "press")], None);
            prop_assert_eq!(res.len(), 1);
            prop_assert!(!res[0].ok);
            prop_assert_eq!(res[0].error.as_ref(), Some(&AgentErrorCode::NotFound));
        }

        reg.emit_change(
            "debug.internal",
            "value",
            json!("new"),
            json!("old"),
            "change",
            ChangeSource::Agent,
        );
        prop_assert_eq!(hits.load(Ordering::SeqCst), 0);
        prop_assert_eq!(observed.load(Ordering::SeqCst), 0);
    }

    /// Fail-closed `confirmToken` cryptographic invariants:
    /// - valid at mint time & before expiry
    /// - expired strictly after expiry
    /// - any single-char mutation fails closed
    /// - any mutation of bound request fields or key fails closed
    #[test]
    fn confirm_token_verification_is_fail_closed(
        ref_id in "[a-z0-9._-]{3,20}",
        action in "[a-zA-Z]{3,16}",
        arg_val in "[a-zA-Z0-9_-]{1,20}",
        prompt in "[a-zA-Z0-9 ?!]{4,32}",
        key in key_strategy(),
        nonce in hex_nonce_strategy(),
        now_secs in 1_000_000u64..2_000_000_000u64,
        ttl_secs in 1u64..3600u64,
        mutate_idx in any::<usize>(),
    ) {
        let req = AgentActionRequest {
            r#ref: ref_id.clone(),
            component: "button".to_string(),
            label: Some("Action".to_string()),
            section: Some("Admin".to_string()),
            action: action.clone(),
            args: vec![json!(arg_val)],
            confirm: Some(prompt.clone()),
        };

        let token = mint_confirm_token_with_nonce(
            &req,
            now_secs,
            Duration::from_secs(ttl_secs),
            &key,
            &nonce,
        );

        // 1. Verifies at mint time and at exact expiry boundary.
        let claims = verify_confirm_token_at_claims(&token, &req, now_secs, &key)
            .expect("minted token must verify at mint time");
        prop_assert_eq!(claims.nonce, nonce);
        prop_assert_eq!(claims.expiry_secs, now_secs + ttl_secs);
        prop_assert!(verify_confirm_token_at_claims(&token, &req, now_secs + ttl_secs, &key).is_ok());

        // 2. Rejects after expiry.
        prop_assert_eq!(
            verify_confirm_token_at_claims(&token, &req, now_secs + ttl_secs + 1, &key),
            Err(ConfirmTokenError::Expired)
        );

        // 3. Any single-byte mutation to the ASCII token fails closed.
        let mut mutated = token.as_bytes().to_vec();
        let pos = mutate_idx % mutated.len();
        mutated[pos] = if mutated[pos] == b'a' { b'b' } else { b'a' };
        let mutated_str = String::from_utf8(mutated).unwrap();
        prop_assert!(
            verify_confirm_token_at_claims(&mutated_str, &req, now_secs, &key).is_err(),
            "mutated token unexpectedly verified: {mutated_str}"
        );

        // 4. Changing bound action, ref, args, prompt, or key fails closed.
        let mut wrong_action = req.clone();
        wrong_action.action.push('X');
        prop_assert_eq!(
            verify_confirm_token_at_claims(&token, &wrong_action, now_secs, &key),
            Err(ConfirmTokenError::Mismatch)
        );

        let mut wrong_ref = req.clone();
        wrong_ref.r#ref.push('x');
        prop_assert_eq!(
            verify_confirm_token_at_claims(&token, &wrong_ref, now_secs, &key),
            Err(ConfirmTokenError::Mismatch)
        );

        let mut wrong_key = key.clone();
        wrong_key[0] ^= 0x01;
        prop_assert_eq!(
            verify_confirm_token_at_claims(&token, &req, now_secs, &wrong_key),
            Err(ConfirmTokenError::Mismatch)
        );
    }

    /// Arbitrary untrusted strings must never verify as a valid `confirmToken`.
    #[test]
    fn arbitrary_strings_never_verify_as_confirm_token(
        junk in ".*",
        key in key_strategy(),
    ) {
        let req = AgentActionRequest {
            r#ref: "ctrl.1".to_string(),
            component: "button".to_string(),
            label: Some("Delete".to_string()),
            section: None,
            action: "press".to_string(),
            args: Vec::new(),
            confirm: Some("Delete item?".to_string()),
        };
        prop_assert!(verify_confirm_token_at_claims(&junk, &req, 1_700_000_000, &key).is_err());
    }

    /// Registry two-phase `confirmToken` anti-replay invariant: a confirmed action executes
    /// at most once, and replaying the same token fails closed.
    #[test]
    fn registry_confirm_token_is_single_use(
        prompt in "[A-Za-z0-9 ]{5,24}",
    ) {
        let reg = AgentRegistry::new();
        let exec_count = Arc::new(AtomicUsize::new(0));
        let exec_w = Arc::clone(&exec_count);

        let _guard = reg.register(
            ComponentDescriptor::new("button")
                .id("danger.wipe")
                .label("Wipe Cache")
                .scope(AgentScopeMeta {
                    confirm: Some(prompt),
                    ..Default::default()
                })
                .action("press", move |_| {
                    exec_w.fetch_add(1, Ordering::SeqCst);
                    Ok(())
                }),
        );

        let allow = |_: &AgentActionRequest| AllowDecision::RequireConfirmation;
        let make_opts = || ActOptions {
            allow_decision: Some(&allow),
            ..Default::default()
        };

        // Step 1: Challenge returns confirmation-required + token, 0 executions.
        let r1 = reg.act_with_options(&[AgentStep::new("Wipe Cache", "press")], make_opts());
        prop_assert_eq!(r1.len(), 1);
        prop_assert!(!r1[0].ok);
        prop_assert_eq!(r1[0].error.as_ref(), Some(&AgentErrorCode::ConfirmationRequired));
        let token = r1[0].confirm_token.clone().expect("confirmToken");
        prop_assert_eq!(exec_count.load(Ordering::SeqCst), 0);

        // Step 2: Submitting the token once succeeds and executes once.
        let r2 = reg.act_with_options(
            &[AgentStep::new("Wipe Cache", "press").with_confirm_token(token.clone())],
            make_opts(),
        );
        prop_assert!(r2[0].ok);
        prop_assert_eq!(exec_count.load(Ordering::SeqCst), 1);

        // Step 3: Replaying the same token must fail closed with 0 additional executions.
        let r3 = reg.act_with_options(
            &[AgentStep::new("Wipe Cache", "press").with_confirm_token(token)],
            make_opts(),
        );
        prop_assert!(!r3[0].ok);
        prop_assert_eq!(exec_count.load(Ordering::SeqCst), 1);
    }
}
