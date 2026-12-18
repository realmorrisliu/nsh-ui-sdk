//! Bounded `nsh_wait` streaming observation handler and target matchers.

use std::io;
use std::time::{Duration, Instant};

use nsh_ui_agent::ipc::IpcClient;
use nsh_ui_agent::{IpcId, IpcRequest};
use serde_json::{Value, json};

use crate::{DEFAULT_WAIT_TIMEOUT_MS, MAX_WAIT_TIMEOUT_MS, McpBridge};

impl McpBridge {
    pub(crate) fn handle_wait(&mut self, arguments: Value) -> Result<Value, String> {
        let target_ref = arguments
            .get("ref")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string);
        let component = arguments
            .get("component")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string);
        let section = arguments
            .get("section")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string);
        let expected = arguments.get("expect").cloned().filter(|v| !v.is_null());

        if let Some(ref exp) = expected {
            let Some(obj) = exp.as_object() else {
                return Err(
                    "`expect` must be a JSON object of expected state key/value pairs".to_string(),
                );
            };
            if obj.is_empty() {
                return Err("`expect` object cannot be empty".to_string());
            }
            if target_ref.is_none() {
                return Err("`ref` is required when `expect` is provided to `nsh_wait`".to_string());
            }
        }

        let timeout_ms = arguments
            .get("timeoutMs")
            .and_then(Value::as_u64)
            .unwrap_or(DEFAULT_WAIT_TIMEOUT_MS)
            .clamp(1, MAX_WAIT_TIMEOUT_MS);
        let deadline = Instant::now() + Duration::from_millis(timeout_ms);
        let remaining_budget = |dl: Instant| -> Option<Duration> {
            let rem = dl.saturating_duration_since(Instant::now());
            (!rem.is_zero()).then_some(rem)
        };

        // Dedicated connection bounded strictly by `deadline` so observe never blocks RPCs.
        let (mut wait_client, pre_probed) = match self.connect_client(Some(deadline)) {
            Ok(pair) => pair,
            Err(err)
                if matches!(
                    err.kind(),
                    io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut
                ) =>
            {
                return Ok(json!({ "matched": false, "timedOut": true, "changes": [] }));
            }
            Err(err) => return Err(format!("Failed to connect for `nsh_wait`: {err}")),
        };
        let wait_instance = match pre_probed {
            Some(inst) => inst,
            None => match remaining_budget(deadline) {
                Some(rem) => match Self::probe_server_instance_optional(
                    &mut wait_client,
                    Instant::now() + rem.min(Duration::from_millis(100)),
                ) {
                    Ok(inst) => inst,
                    Err(_) => {
                        // A timed-out or errored ping leaves a potentially late reply on the
                        // stream; discard and open a clean stream within remaining budget.
                        let Some(_) = remaining_budget(deadline) else {
                            return Ok(
                                json!({ "matched": false, "timedOut": true, "changes": [] }),
                            );
                        };
                        let (fresh, fresh_probed) = match self.connect_client(Some(deadline)) {
                            Ok(pair) => pair,
                            Err(err)
                                if matches!(
                                    err.kind(),
                                    io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut
                                ) =>
                            {
                                return Ok(
                                    json!({ "matched": false, "timedOut": true, "changes": [] }),
                                );
                            }
                            Err(err) => {
                                return Err(format!("Failed to reconnect for `nsh_wait`: {err}"));
                            }
                        };
                        wait_client = fresh;
                        fresh_probed.flatten()
                    }
                },
                None => None,
            },
        };
        // Drop the cached RPC stream if the server rebound, while preserving
        // `self.connected_instance` so `call_ipc` still rejects stale-ref `nsh_act` retries.
        if self.client.is_some()
            && (wait_instance.is_none() || self.connected_instance != wait_instance)
        {
            self.client = None;
            self.command_catalog_supported = None;
        }

        let mut next_id = 1i64;
        let mut next_req_id = || {
            let id = IpcId::Number(next_id);
            next_id += 1;
            id
        };

        // Resolve initial target ref (catching `ambiguous` early).
        let mut resolved_ref: Option<String> = None;
        if let Some(ref raw) = target_ref {
            match wait_client.send_until(
                &IpcRequest::new(
                    next_req_id(),
                    "act",
                    json!({ "steps": [{ "ref": raw, "action": "expect", "args": [{ "visible": true }] }] }),
                ),
                deadline,
            ) {
                Ok(resp) if resp.ok => {
                    let step = resp
                        .result
                        .as_ref()
                        .and_then(|v| v.get("results"))
                        .and_then(Value::as_array)
                        .and_then(|a| a.first());
                    if step.and_then(|s| s.get("error")).and_then(Value::as_str)
                        == Some("ambiguous")
                    {
                        let detail = step
                            .and_then(|s| s.get("detail"))
                            .and_then(Value::as_str)
                            .unwrap_or("multiple controls matched target");
                        return Err(format!("Ambiguous `nsh_wait` target `{raw}`: {detail}"));
                    }
                    if step.and_then(|s| s.get("error")).and_then(Value::as_str)
                        != Some("not-found")
                    {
                        resolved_ref = step
                            .and_then(|s| s.get("ref"))
                            .and_then(Value::as_str)
                            .filter(|r| is_runtime_ref(r))
                            .map(str::to_string);
                    }
                }
                Err(err)
                    if matches!(
                        err.kind(),
                        io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut
                    ) =>
                {
                    return Ok(json!({ "matched": false, "timedOut": true, "changes": [] }));
                }
                Err(err) => return Err(format!("IPC target resolution failed: {err}")),
                Ok(_) => {}
            }
        }
        let target_is_literal_ref = target_ref
            .as_deref()
            .is_some_and(|raw| is_runtime_ref(raw) && resolved_ref.as_deref() == Some(raw));

        // Subscribe to `observe` BEFORE checking initial `expect` so no transition is missed.
        let mut obs_params = serde_json::Map::new();
        if target_is_literal_ref && let Some(ref r) = resolved_ref {
            obs_params.insert("ref".to_string(), json!(r));
        }
        if let Some(ref c) = component {
            obs_params.insert("component".to_string(), json!(c));
        }
        if let Some(ref s) = section {
            obs_params.insert("section".to_string(), json!(s));
        }
        let sub_resp = match wait_client.send_until(
            &IpcRequest::new(next_req_id(), "observe", Value::Object(obs_params)),
            deadline,
        ) {
            Ok(r) => r,
            Err(err)
                if matches!(
                    err.kind(),
                    io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut
                ) =>
            {
                return Ok(json!({ "matched": false, "timedOut": true, "changes": [] }));
            }
            Err(err) => return Err(format!("IPC `observe` failed: {err}")),
        };
        if !sub_resp.ok {
            return Err(format!("IPC `observe` rejected: {:?}", sub_resp.error));
        }
        let sub_id = sub_resp
            .result
            .as_ref()
            .and_then(|v| v.get("subscriptionId"))
            .and_then(Value::as_str)
            .ok_or_else(|| "IPC `observe` missing subscriptionId".to_string())?
            .to_string();

        let matches_event = |ev: &nsh_ui_agent::ObservedChange, cur_ref: Option<&str>| -> bool {
            match (target_ref.as_deref(), cur_ref) {
                (None, _) => true,
                (Some(_), Some(c)) => ev.r#ref == c,
                (Some(raw), None) => matches_change_target(ev, raw),
            }
        };

        const MAX_WAIT_CHANGES_BYTES: usize = 256 * 1024;
        let mut changes: Vec<nsh_ui_agent::ObservedChange> = Vec::new();
        let mut changes_bytes: usize = 0;
        let mut changes_truncated = false;
        let push_change = |list: &mut Vec<nsh_ui_agent::ObservedChange>,
                           bytes: &mut usize,
                           truncated: &mut bool,
                           ev: nsh_ui_agent::ObservedChange| {
            let len = serde_json::to_vec(&ev).map(|v| v.len() + 1).unwrap_or(0);
            if *bytes + len <= MAX_WAIT_CHANGES_BYTES {
                *bytes += len;
                list.push(ev);
            } else {
                *truncated = true;
            }
        };

        let check_expect = |client: &mut IpcClient,
                            req_id: IpcId,
                            selector: &str,
                            exp: &Value,
                            dl: Instant|
         -> Result<Option<(bool, Option<String>)>, String> {
            let resp = match client.send_until(
                &IpcRequest::new(
                    req_id,
                    "act",
                    json!({ "steps": [{ "ref": selector, "action": "expect", "args": [exp] }] }),
                ),
                dl,
            ) {
                Ok(r) => r,
                Err(err)
                    if matches!(
                        err.kind(),
                        io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut
                    ) =>
                {
                    return Ok(None);
                }
                Err(err) => return Err(format!("IPC `act` expect check failed: {err}")),
            };
            if !resp.ok {
                return Err(format!("IPC `act` expect check rejected: {:?}", resp.error));
            }
            let step = resp
                .result
                .as_ref()
                .and_then(|v| v.get("results"))
                .and_then(Value::as_array)
                .and_then(|a| a.first());
            let err_code = step.and_then(|s| s.get("error")).and_then(Value::as_str);
            if err_code == Some("ambiguous") {
                let detail = step
                    .and_then(|s| s.get("detail"))
                    .and_then(Value::as_str)
                    .unwrap_or("multiple controls matched target");
                return Err(format!(
                    "Ambiguous `nsh_wait` target `{selector}`: {detail}"
                ));
            }
            let ok = resp
                .result
                .as_ref()
                .and_then(|v| v.get("ok"))
                .and_then(Value::as_bool)
                .unwrap_or(false);
            let canon = if matches!(err_code, Some("not-found") | Some("ambiguous")) {
                None
            } else {
                step.and_then(|s| s.get("ref"))
                    .and_then(Value::as_str)
                    .filter(|r| is_runtime_ref(r))
                    .map(str::to_string)
            };
            Ok(Some((ok, canon)))
        };

        // Single unified exit path: unobserve (FIFO drain barrier), drain buffered events,
        // surface overflow, and build the response payload.
        let finish_wait = |client: &mut IpcClient,
                           req_id: IpcId,
                           matched: bool,
                           timed_out: bool,
                           already_satisfied: bool,
                           cur_ref: Option<&str>,
                           list: &mut Vec<nsh_ui_agent::ObservedChange>,
                           bytes: &mut usize,
                           truncated: &mut bool|
         -> Result<Value, String> {
            if let Some(rem) = remaining_budget(deadline) {
                let unsub_dl = Instant::now() + rem.min(Duration::from_millis(200));
                match client.send_until(
                    &IpcRequest::new(req_id, "unobserve", json!({ "subscriptionId": sub_id })),
                    unsub_dl,
                ) {
                    Ok(resp)
                        if resp.ok
                            && resp
                                .result
                                .as_ref()
                                .and_then(|v| v.get("drained"))
                                .and_then(Value::as_bool)
                                == Some(false) =>
                    {
                        *truncated = true;
                    }
                    Ok(_) => {}
                    Err(_) => *truncated = true,
                }
            }
            for ev in client.drain_buffered_events() {
                if ev.subscription_id == sub_id && matches_event(&ev.data, cur_ref) {
                    push_change(list, bytes, truncated, ev.data);
                }
            }
            if client.is_subscription_dropped(&sub_id) {
                return Err(format!(
                    "IPC observe subscription `{sub_id}` was dropped by server due to event overflow while waiting"
                ));
            }
            let any_truncated = *truncated || client.take_dropped_events_flag();
            let mut obj = serde_json::Map::new();
            obj.insert("matched".to_string(), json!(matched));
            if timed_out {
                obj.insert("timedOut".to_string(), json!(true));
            }
            if already_satisfied && list.is_empty() && !any_truncated {
                obj.insert("alreadySatisfied".to_string(), json!(true));
            }
            if matched && let Some(last) = list.last() {
                obj.insert("change".to_string(), json!(last));
            }
            obj.insert("changes".to_string(), json!(list));
            if any_truncated {
                obj.insert("changesTruncated".to_string(), json!(true));
            }
            Ok(Value::Object(obj))
        };

        let expect_selector = if target_is_literal_ref {
            resolved_ref.clone().or_else(|| target_ref.clone())
        } else {
            target_ref.clone()
        };

        // Initial predicate evaluation right after subscribing.
        if let (Some(sel), Some(exp)) = (expect_selector.as_deref(), expected.as_ref()) {
            match check_expect(&mut wait_client, next_req_id(), sel, exp, deadline)? {
                Some((true, canon)) => {
                    let cur = canon.as_deref().or(resolved_ref.as_deref());
                    return finish_wait(
                        &mut wait_client,
                        next_req_id(),
                        true,
                        false,
                        true,
                        cur,
                        &mut changes,
                        &mut changes_bytes,
                        &mut changes_truncated,
                    );
                }
                Some((false, canon)) => {
                    if canon.is_some() {
                        resolved_ref = canon;
                    }
                }
                None => {
                    return finish_wait(
                        &mut wait_client,
                        next_req_id(),
                        false,
                        true,
                        false,
                        resolved_ref.as_deref(),
                        &mut changes,
                        &mut changes_bytes,
                        &mut changes_truncated,
                    );
                }
            }
        }

        const POLL_INTERVAL: Duration = Duration::from_millis(25);
        let mut next_poll = Instant::now() + POLL_INTERVAL;

        loop {
            let Some(rem) = remaining_budget(deadline) else {
                return finish_wait(
                    &mut wait_client,
                    next_req_id(),
                    false,
                    true,
                    false,
                    resolved_ref.as_deref(),
                    &mut changes,
                    &mut changes_bytes,
                    &mut changes_truncated,
                );
            };

            let slice_dl = if expected.is_some() {
                next_poll.min(deadline)
            } else {
                Instant::now() + rem
            };

            match wait_client.read_event_until(slice_dl) {
                Ok(ev) => {
                    if ev.subscription_id != sub_id {
                        continue;
                    }
                    let is_match = matches_event(&ev.data, resolved_ref.as_deref());
                    if let (Some(sel), Some(exp)) = (expect_selector.as_deref(), expected.as_ref())
                    {
                        if is_match {
                            push_change(
                                &mut changes,
                                &mut changes_bytes,
                                &mut changes_truncated,
                                ev.data,
                            );
                        }
                        if is_match || Instant::now() >= next_poll {
                            next_poll = Instant::now() + POLL_INTERVAL;
                            match check_expect(&mut wait_client, next_req_id(), sel, exp, deadline)?
                            {
                                Some((true, canon)) => {
                                    let cur = canon.as_deref().or(resolved_ref.as_deref());
                                    return finish_wait(
                                        &mut wait_client,
                                        next_req_id(),
                                        true,
                                        false,
                                        false,
                                        cur,
                                        &mut changes,
                                        &mut changes_bytes,
                                        &mut changes_truncated,
                                    );
                                }
                                Some((false, canon)) => {
                                    if canon.is_some() {
                                        resolved_ref = canon;
                                    }
                                }
                                None => {
                                    return finish_wait(
                                        &mut wait_client,
                                        next_req_id(),
                                        false,
                                        true,
                                        false,
                                        resolved_ref.as_deref(),
                                        &mut changes,
                                        &mut changes_bytes,
                                        &mut changes_truncated,
                                    );
                                }
                            }
                        }
                    } else if is_match {
                        push_change(
                            &mut changes,
                            &mut changes_bytes,
                            &mut changes_truncated,
                            ev.data,
                        );
                        return finish_wait(
                            &mut wait_client,
                            next_req_id(),
                            true,
                            false,
                            false,
                            resolved_ref.as_deref(),
                            &mut changes,
                            &mut changes_bytes,
                            &mut changes_truncated,
                        );
                    }
                }
                Err(err)
                    if matches!(
                        err.kind(),
                        io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut
                    ) =>
                {
                    if let (Some(sel), Some(exp)) = (expect_selector.as_deref(), expected.as_ref())
                        && remaining_budget(deadline).is_some()
                    {
                        next_poll = Instant::now() + POLL_INTERVAL;
                        if let Some((true, canon)) =
                            check_expect(&mut wait_client, next_req_id(), sel, exp, deadline)?
                        {
                            let cur = canon.as_deref().or(resolved_ref.as_deref());
                            return finish_wait(
                                &mut wait_client,
                                next_req_id(),
                                true,
                                false,
                                false,
                                cur,
                                &mut changes,
                                &mut changes_bytes,
                                &mut changes_truncated,
                            );
                        }
                    }
                }
                Err(err) => {
                    return Err(format!("IPC `observe` stream failed while waiting: {err}"));
                }
            }
        }
    }
}

fn is_runtime_ref(s: &str) -> bool {
    let Some(rest) = s.strip_prefix('c') else {
        return false;
    };
    !rest.is_empty() && rest.bytes().all(|b| b.is_ascii_digit())
}

fn matches_change_target(change: &nsh_ui_agent::ObservedChange, raw_target: &str) -> bool {
    if change.r#ref == raw_target || change.id == raw_target {
        return true;
    }
    if let Some((sec_part, label_part)) = raw_target.rsplit_once(" > ") {
        let sec_needle = sec_part.trim().to_lowercase();
        let label_needle = label_part.trim().to_lowercase();
        if !sec_needle.is_empty() && !label_needle.is_empty() {
            let label_ok = change
                .label
                .as_deref()
                .is_some_and(|l| l.trim().to_lowercase() == label_needle);
            let sec_ok = change
                .section
                .as_deref()
                .is_some_and(|s| s.to_lowercase().contains(&sec_needle));
            if label_ok && sec_ok {
                return true;
            }
        }
    }
    let target_lower = raw_target.trim().to_lowercase();
    change
        .label
        .as_deref()
        .is_some_and(|l| l.trim().to_lowercase() == target_lower)
}
