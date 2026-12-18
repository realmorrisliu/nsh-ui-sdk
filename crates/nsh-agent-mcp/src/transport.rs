//! IPC socket connection, server identity verification, and auto-reconnect transport.

use std::io;
use std::path::Path;
use std::time::{Duration, Instant};

use nsh_ui_agent::ipc::{IpcClient, PingResult};
use nsh_ui_agent::{IpcId, IpcRequest, PROTOCOL_VERSION};
use serde_json::{Value, json};

use crate::discovery::{
    app_identity_matches, discover_sockets_for_dir_checked, infer_app_from_socket_filename,
    resolve_socket_path_bounded,
};
use crate::{DISCOVERY_PROBE_TIMEOUT, McpBridge};

impl McpBridge {
    pub(crate) fn probe_command_catalog_capability(&mut self) -> bool {
        if let Some(supported) = self.command_catalog_supported {
            return supported;
        }
        // Only skip probing when we have an explicit non-existent socket path and no
        // deferred discovery/app-selector configured, so offline `tools/list` never stalls
        // while late-started apps discovered via `--app` / `discovery_dir` still advertise
        // `commandCatalog`.
        if self.client.is_none()
            && !self.config.socket_path.exists()
            && self.config.app_selector.is_none()
            && self.config.discovery_dir.is_none()
        {
            return false;
        }
        if let Ok(val) = self.call_ipc("ping", json!({}))
            && let Ok(ping) = serde_json::from_value::<PingResult>(val)
        {
            let supported = ping.has_command_catalog();
            self.command_catalog_supported = Some(supported);
            return supported;
        }
        false
    }

    fn probe_server_instance(
        client: &mut IpcClient,
        deadline: Instant,
    ) -> io::Result<(u32, String)> {
        let ping_req = IpcRequest::new(IpcId::Number(0), "ping", json!({}));
        let resp = client.send_until(&ping_req, deadline)?;
        if !resp.ok {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "IPC `ping` rejected during reconnect verification",
            ));
        }
        let ping: PingResult = serde_json::from_value(resp.result.unwrap_or(Value::Null))
            .map_err(|err| io::Error::new(io::ErrorKind::InvalidData, err))?;
        if ping.protocol != PROTOCOL_VERSION {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!("Incompatible IPC protocol `{}`", ping.protocol),
            ));
        }
        let instance_id = ping.instance_id.ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::InvalidData,
                "IPC `ping` omitted `instanceId`; refusing unverified `act` retry",
            )
        })?;
        Ok((ping.pid, instance_id))
    }

    /// Best-effort bounded identity probe used on fresh explicit-socket connections and
    /// read-only reconnects. Reserves at least 75% of the remaining call deadline for the
    /// requested RPC; returns `Err` on transport/timeout failure so the caller drops the
    /// potentially desynchronized stream and reconnects cleanly without re-probing.
    pub(crate) fn probe_server_instance_optional(
        client: &mut IpcClient,
        call_deadline: Instant,
    ) -> io::Result<Option<(u32, String)>> {
        let rem = call_deadline.saturating_duration_since(Instant::now());
        let probe_budget = (rem / 4)
            .min(Duration::from_millis(250))
            .max(Duration::from_millis(1));
        let probe_deadline = Instant::now() + probe_budget;
        let ping_req = IpcRequest::new(IpcId::Number(0), "ping", json!({}));
        let resp = client.send_until(&ping_req, probe_deadline)?;
        if !resp.ok {
            return Ok(None);
        }
        let Ok(ping) = serde_json::from_value::<PingResult>(resp.result.unwrap_or(Value::Null))
        else {
            return Ok(None);
        };
        if ping.protocol != PROTOCOL_VERSION {
            return Ok(None);
        }
        Ok(ping.instance_id.map(|id| (ping.pid, id)))
    }

    /// Validates that a freshly connected IPC client matches `expected_app`:
    /// - Rejects any incompatible protocol version.
    /// - When `ping.app` is present, requires case-insensitive equality (rejecting mismatches).
    /// - When optional `ping.app` is omitted (compatible older servers), falls back to the
    ///   same socket-path identity rules used by discovery (`<app>-<pid>.sock` or
    ///   `<app_data_dir>/<app>/control.sock`).
    #[allow(clippy::type_complexity)]
    fn verify_connected_app(
        client: &mut IpcClient,
        socket_path: &Path,
        expected_app: &str,
        deadline: Option<Instant>,
    ) -> Result<Option<Option<(u32, String)>>, io::Error> {
        let ping_req = IpcRequest::new(IpcId::Number(0), "ping", json!({}));
        let resp = match deadline {
            Some(dl) => client.send_until(&ping_req, dl)?,
            None => client.send(&ping_req)?,
        };
        if !resp.ok {
            return Ok(None);
        }
        let Ok(ping) = serde_json::from_value::<PingResult>(resp.result.unwrap_or(Value::Null))
        else {
            return Ok(None);
        };
        if ping.protocol != PROTOCOL_VERSION {
            return Ok(None);
        }
        if !app_identity_matches(ping.app.as_deref(), socket_path, expected_app) {
            return Ok(None);
        }
        Ok(Some(ping.instance_id.map(|id| (ping.pid, id))))
    }

    /// Connects a new [`IpcClient`], revalidating the target app via `ping` when `--app`
    /// is configured and returning `(client, verified_instance_opt)` where `Some(inst)`
    /// carries the already-probed instance identity from the verification `ping` so callers
    /// never spend a redundant second `ping` round-trip on the same stream.
    #[allow(clippy::type_complexity)]
    pub(crate) fn connect_client(
        &mut self,
        deadline: Option<Instant>,
    ) -> Result<(IpcClient, Option<Option<(u32, String)>>), io::Error> {
        let connect_once = |path: &Path, timeout: Duration, dl: Option<Instant>| match dl {
            Some(d) => IpcClient::connect_until(path, d),
            None => IpcClient::connect(path, timeout),
        };

        if let Some((app, dir)) = self.config.app_selector.clone() {
            // Fast path: cached path still connects AND `ping` confirms compatible identity.
            // Cap the cached-path probe to at most half the remaining deadline (<= 200ms)
            // so a hung cached socket still leaves budget for rediscovering a healthy replacement.
            let cached_deadline = deadline.map(|dl| {
                let rem = dl.saturating_duration_since(Instant::now());
                let probe_cap = (rem / 2)
                    .min(Duration::from_millis(200))
                    .max(Duration::from_millis(1));
                Instant::now() + probe_cap
            });
            if let Ok(mut client) = connect_once(
                &self.config.socket_path,
                self.config.timeout,
                cached_deadline,
            ) && let Ok(Some(verified_inst)) = Self::verify_connected_app(
                &mut client,
                &self.config.socket_path,
                &app,
                cached_deadline,
            ) {
                return Ok((client, Some(verified_inst)));
            }

            // Rediscover strictly within deadline and propagate timeouts separately from no-match.
            if let Some(dl) = deadline
                && Instant::now() >= dl
            {
                return Err(io::Error::new(
                    io::ErrorKind::TimedOut,
                    "IPC app rediscovery exceeded deadline",
                ));
            }
            // Reserve part of the remaining deadline for connecting & verifying the chosen
            // socket so probing unrelated hung sockets during discovery cannot starve connect.
            let discovery_deadline = deadline.map(|dl| {
                let rem = dl.saturating_duration_since(Instant::now());
                let connect_reserve = (rem / 4).min(Duration::from_millis(250));
                Instant::now() + rem.saturating_sub(connect_reserve)
            });
            let updated =
                match resolve_socket_path_bounded(None, Some(&app), &dir, discovery_deadline) {
                    Ok(p) => p,
                    Err(msg) => {
                        if deadline.is_some_and(|dl| Instant::now() >= dl)
                            || discovery_deadline.is_some_and(|dl| Instant::now() >= dl)
                        {
                            return Err(io::Error::new(
                                io::ErrorKind::TimedOut,
                                "IPC app rediscovery exceeded deadline",
                            ));
                        }
                        return Err(io::Error::new(io::ErrorKind::NotFound, msg));
                    }
                };
            self.config.socket_path = updated;

            let mut fresh = connect_once(&self.config.socket_path, self.config.timeout, deadline)?;
            let Some(verified_inst) =
                Self::verify_connected_app(&mut fresh, &self.config.socket_path, &app, deadline)?
            else {
                return Err(io::Error::new(
                    io::ErrorKind::PermissionDenied,
                    format!(
                        "Socket `{}` did not identify as app `{app}`",
                        self.config.socket_path.display()
                    ),
                ));
            };
            return Ok((fresh, Some(verified_inst)));
        }

        if let Some(dir) = self.config.discovery_dir.clone() {
            // Auto-discovered bridge (constructed programmatically with `with_discovery_dir`):
            // bind strictly to the original app identity (from `ping.app` or `<app>-<pid>.sock`
            // stem) so a restart of the same app reconnects cleanly, while exit + launch of a
            // DIFFERENT app never silently switches the session.
            let cached_deadline = deadline.map(|dl| {
                let rem = dl.saturating_duration_since(Instant::now());
                let probe_cap = (rem / 2)
                    .min(Duration::from_millis(200))
                    .max(Duration::from_millis(1));
                Instant::now() + probe_cap
            });
            if let Ok(mut client) = connect_once(
                &self.config.socket_path,
                self.config.timeout,
                cached_deadline,
            ) {
                let ping_req = IpcRequest::new(IpcId::Number(0), "ping", json!({}));
                let ping_res = match cached_deadline {
                    Some(dl) => client.send_until(&ping_req, dl),
                    None => client.send(&ping_req),
                };
                if let Ok(resp) = ping_res
                    && resp.ok
                    && let Ok(ping) =
                        serde_json::from_value::<PingResult>(resp.result.unwrap_or(Value::Null))
                    && ping.protocol == PROTOCOL_VERSION
                {
                    let identity = ping
                        .app
                        .as_deref()
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .map(str::to_string)
                        .or_else(|| infer_app_from_socket_filename(&self.config.socket_path));
                    if let Some(app) = identity {
                        self.config.app_selector = Some((app, dir));
                        self.config.discovery_dir = None;
                    } else {
                        // Cannot establish a stable app identity -> pin to this socket path
                        // instead of risking silently switching to a different app on reconnect.
                        self.config.discovery_dir = None;
                    }
                    let verified_inst = ping.instance_id.map(|id| (ping.pid, id));
                    return Ok((client, Some(verified_inst)));
                }
            }
            // Cached path failed before any session was bound: if the original socket path
            // had a non-generic `<app>-<pid>.sock` stem, bind strictly to that app; otherwise
            // (e.g. bridge started before the app launched in `--socket-dir`), discover a lone
            // live socket once and then bind/pin so later reconnects never switch apps silently.
            if let Some(app) = infer_app_from_socket_filename(&self.config.socket_path) {
                self.config.app_selector = Some((app, dir));
                self.config.discovery_dir = None;
                return self.connect_client(deadline);
            }
            if let Some(dl) = deadline
                && Instant::now() >= dl
            {
                return Err(io::Error::new(
                    io::ErrorKind::TimedOut,
                    "IPC socket discovery exceeded deadline",
                ));
            }
            let discovery_deadline = deadline.map(|dl| {
                let rem = dl.saturating_duration_since(Instant::now());
                let connect_reserve = (rem / 4).min(Duration::from_millis(250));
                Instant::now() + rem.saturating_sub(connect_reserve)
            });
            let (discovered, complete) =
                discover_sockets_for_dir_checked(&dir, discovery_deadline, DISCOVERY_PROBE_TIMEOUT);
            if !complete && discovered.len() <= 1 {
                return Err(io::Error::new(
                    io::ErrorKind::TimedOut,
                    "IPC socket discovery exceeded deadline before scanning all sockets",
                ));
            }
            match discovered.as_slice() {
                [only] => {
                    let mut fresh = connect_once(&only.path, self.config.timeout, deadline)?;
                    let ping_req = IpcRequest::new(IpcId::Number(0), "ping", json!({}));
                    let ping_resp = match deadline {
                        Some(dl) => fresh.send_until(&ping_req, dl)?,
                        None => fresh.send(&ping_req)?,
                    };
                    if !ping_resp.ok {
                        return Err(io::Error::new(
                            io::ErrorKind::PermissionDenied,
                            format!(
                                "Late-discovered socket `{}` rejected `ping`",
                                only.path.display()
                            ),
                        ));
                    }
                    let ping: PingResult = serde_json::from_value(
                        ping_resp.result.unwrap_or(Value::Null),
                    )
                    .map_err(|err| {
                        io::Error::new(
                            io::ErrorKind::InvalidData,
                            format!("Invalid `ping` payload on late-discovered socket: {err}"),
                        )
                    })?;
                    if ping.protocol != PROTOCOL_VERSION {
                        return Err(io::Error::new(
                            io::ErrorKind::InvalidData,
                            format!(
                                "Incompatible protocol `{}` on late-discovered socket `{}`",
                                ping.protocol,
                                only.path.display()
                            ),
                        ));
                    }
                    let probed_bound = if only.app_advertised {
                        only.app.clone()
                    } else {
                        infer_app_from_socket_filename(&only.path)
                    };
                    if let Some(ref expected_app) = probed_bound
                        && !app_identity_matches(ping.app.as_deref(), &only.path, expected_app)
                    {
                        return Err(io::Error::new(
                            io::ErrorKind::PermissionDenied,
                            format!(
                                "Late-discovered socket `{}` changed identity before connect (expected `{expected_app}`)",
                                only.path.display()
                            ),
                        ));
                    }
                    let verified_bound = ping
                        .app
                        .as_deref()
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .map(str::to_string)
                        .or(probed_bound);
                    self.config.socket_path = only.path.clone();
                    if let Some(app) = verified_bound {
                        self.config.app_selector = Some((app, dir));
                    }
                    self.config.discovery_dir = None;
                    let verified_inst = ping.instance_id.map(|id| (ping.pid, id));
                    return Ok((fresh, Some(verified_inst)));
                }
                [] => {
                    if deadline.is_some_and(|dl| Instant::now() >= dl)
                        || discovery_deadline.is_some_and(|dl| Instant::now() >= dl)
                    {
                        return Err(io::Error::new(
                            io::ErrorKind::TimedOut,
                            "IPC socket discovery exceeded deadline",
                        ));
                    }
                    return Err(io::Error::new(
                        io::ErrorKind::NotFound,
                        format!("no live nsh-agent socket found in `{}`", dir.display()),
                    ));
                }
                many => {
                    let labels: Vec<String> = many
                        .iter()
                        .map(|s| {
                            format!(
                                "{} ({})",
                                s.app.as_deref().unwrap_or("unknown"),
                                s.path.display()
                            )
                        })
                        .collect();
                    return Err(io::Error::new(
                        io::ErrorKind::InvalidInput,
                        format!(
                            "multiple live nsh-agent sockets found in `{}`: {}; pass `--app <name>` or `--socket <path>`",
                            dir.display(),
                            labels.join(", ")
                        ),
                    ));
                }
            }
        }

        let client = connect_once(&self.config.socket_path, self.config.timeout, deadline)?;
        Ok((client, None))
    }

    /// Sends one `nsh-agent/0.3` request to the Unix domain socket, transparently
    /// reconnecting once for read-only calls if an existing connection was closed by an
    /// app restart. In-flight `act` mutations are NEVER replayed automatically against a
    /// replacement process because runtime refs may differ and the original mutation may
    /// already have executed.
    pub(crate) fn call_ipc(&mut self, method: &str, params: Value) -> Result<Value, String> {
        let deadline = Instant::now() + self.config.timeout;
        let req_id = IpcId::Number(self.next_ipc_id);
        self.next_ipc_id = self.next_ipc_id.saturating_add(1);
        let req = IpcRequest::new(req_id, method, params);

        let had_existing = self.client.is_some();
        if self.client.is_none() {
            let (mut client, pre_probed) = self.connect_client(Some(deadline)).map_err(|err| {
                format!(
                    "Failed to connect to NSH agent socket `{}`: {err}",
                    self.config.socket_path.display()
                )
            })?;
            // Reuse the `ping` already exchanged by `connect_client` (when `--app` or
            // discovery verified the stream); on explicit `--socket` paths, bound the
            // optional `ping` probe so at least 75% of the call deadline remains for the
            // requested RPC, and discard+reconnect on transport failure so a late `ping`
            // reply can never desync stream framing.
            match pre_probed {
                Some(inst) => {
                    self.connected_instance = inst;
                }
                None => match Self::probe_server_instance_optional(&mut client, deadline) {
                    Ok(inst) => {
                        self.connected_instance = inst;
                    }
                    Err(_) => {
                        drop(client);
                        self.connected_instance = None;
                        client = IpcClient::connect_until(&self.config.socket_path, deadline)
                            .map_err(|err| {
                                format!(
                                    "Failed to reconnect to NSH agent socket `{}` after identity probe failure: {err}",
                                    self.config.socket_path.display()
                                )
                            })?;
                    }
                },
            }
            self.client = Some(client);
        }

        let (first_attempt, wrote_zero_bytes) = match self.client.as_mut() {
            Some(client) => {
                let res = client.send_until(&req, deadline);
                let zero = client.last_send_wrote_zero_bytes();
                (res, zero)
            }
            None => unreachable!(),
        };

        let resp = match first_attempt {
            Ok(r) => r,
            Err(first_err) if had_existing => {
                // Drop stale socket handle and capture its verified identity (if any).
                self.client = None;
                self.command_catalog_supported = None;
                let prev_instance = self.connected_instance.take();
                // Never replay an `act` or `command.exec` mutation when any bytes were already
                // written (the server may have executed it); only reconnect & send when 0 bytes
                // left the client (e.g. idle server closed socket) AND the reconnected server
                // reports the exact same `(pid, instanceId)` over the connected IPC stream.
                let is_mutating_rpc = matches!(method, "act" | "command.exec");
                if is_mutating_rpc && !wrote_zero_bytes {
                    return Err(format!(
                        "Lost IPC connection during in-flight `{method}` ({first_err}); refusing to replay mutation automatically — inspect state before retrying"
                    ));
                }
                let (mut fresh, pre_probed) =
                    self.connect_client(Some(deadline)).map_err(|conn_err| {
                        format!(
                            "Lost IPC connection ({first_err}) and failed to reconnect to `{}`: {conn_err}",
                            self.config.socket_path.display()
                        )
                    })?;
                if is_mutating_rpc {
                    let fresh_instance = match pre_probed {
                        Some(Some(inst)) => inst,
                        Some(None) => {
                            self.connected_instance = None;
                            self.client = Some(fresh);
                            return Err(format!(
                                "Lost IPC connection before sending `{method}` ({first_err}) and reconnected server omitted `instanceId`; refusing unverified retry"
                            ));
                        }
                        None => Self::probe_server_instance(&mut fresh, deadline).map_err(|err| {
                            format!(
                                "Lost IPC connection before sending `{method}` ({first_err}) and failed to verify reconnected server instance: {err}"
                            )
                        })?,
                    };
                    if prev_instance.as_ref() != Some(&fresh_instance) {
                        let pid = fresh_instance.0;
                        self.connected_instance = Some(fresh_instance);
                        self.client = Some(fresh);
                        return Err(format!(
                            "App or registry instance changed (pid={pid}) before `{method}` was sent; refusing to send stale refs — inspect state first"
                        ));
                    }
                    self.connected_instance = Some(fresh_instance);
                } else {
                    match pre_probed {
                        Some(inst) => {
                            self.connected_instance = inst;
                        }
                        None => match Self::probe_server_instance_optional(&mut fresh, deadline) {
                            Ok(inst) => {
                                self.connected_instance = inst;
                            }
                            Err(_) => {
                                drop(fresh);
                                self.connected_instance = None;
                                fresh =
                                    IpcClient::connect_until(&self.config.socket_path, deadline)
                                        .map_err(|conn_err| {
                                            format!(
                                                "Lost IPC connection ({first_err}) and failed to reconnect cleanly to `{}`: {conn_err}",
                                                self.config.socket_path.display()
                                            )
                                        })?;
                            }
                        },
                    }
                }
                let retry = fresh.send_until(&req, deadline).map_err(|retry_err| {
                    format!("IPC `{method}` failed after reconnect: {retry_err}")
                })?;
                self.client = Some(fresh);
                retry
            }
            Err(err) => {
                self.client = None;
                self.command_catalog_supported = None;
                return Err(format!("IPC `{method}` failed: {err}"));
            }
        };

        if resp.ok {
            Ok(resp.result.unwrap_or(Value::Null))
        } else {
            let err_payload = resp
                .error
                .map(|e| {
                    json!({
                        "code": e.code,
                        "message": e.message,
                    })
                })
                .unwrap_or_else(|| json!({ "code": "unknown", "message": "IPC request failed" }));
            Err(serde_json::to_string_pretty(&err_payload)
                .unwrap_or_else(|_| err_payload.to_string()))
        }
    }
}
