//! Universal Model Context Protocol (MCP) JSON-RPC 2.0 over stdio bridge
//! forwarding tool calls (`nsh_ping`, `nsh_snapshot`, `nsh_query`, `nsh_act`, `nsh_wait`)
//! onto any live `nsh-agent/0.3` `0o600` Unix domain socket.

use std::io::{self, BufRead, Write};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use nsh_ui_agent::ipc::{
    DiscoveredSocket, IpcClient, PingResult, app_socket_prefix_in, default_discovery_dirs,
    default_socket_dir, default_socket_path, discover_sockets_in_checked,
    discover_sockets_in_until_checked,
};
use nsh_ui_agent::{IpcId, IpcRequest, PROTOCOL_VERSION, mcp_tool_definitions};
use serde_json::{Value, json};

/// Environment variable specifying the default Unix domain socket path when `--socket` is omitted.
pub const ENV_SOCKET_PATH: &str = "NSH_AGENT_SOCKET";

/// Default timeout used when probing sockets during directory discovery (300ms).
pub const DISCOVERY_PROBE_TIMEOUT: Duration = Duration::from_millis(300);

/// Default MCP <-> IPC call timeout (10 seconds).
pub const DEFAULT_TIMEOUT: Duration = Duration::from_secs(10);

/// Default `nsh_wait` timeout (5 seconds).
pub const DEFAULT_WAIT_TIMEOUT_MS: u64 = 5_000;

/// Hard upper bound for `nsh_wait` timeout (30 seconds) so tools cannot hang indefinitely.
pub const MAX_WAIT_TIMEOUT_MS: u64 = 30_000;

const SUPPORTED_MCP_PROTOCOL: &str = "2025-03-26";

/// Configuration for [`McpBridge`].
#[derive(Debug, Clone)]
pub struct BridgeConfig {
    pub socket_path: PathBuf,
    pub timeout: Duration,
    /// Optional `(app_name, discovery_dir)` retained when `--app` was used (without
    /// explicit `--socket`) so reconnects can rediscover a restarted app's new PID socket.
    pub app_selector: Option<(String, PathBuf)>,
    /// Optional discovery directory retained when the bridge auto-discovered a lone live
    /// socket (without `--socket`, `--app`, or `NSH_AGENT_SOCKET`) so reconnects can
    /// rediscover a restarted app on a new PID socket while leaving explicit paths pinned.
    pub discovery_dir: Option<PathBuf>,
}

impl BridgeConfig {
    pub fn new(socket_path: impl Into<PathBuf>) -> Self {
        Self {
            socket_path: socket_path.into(),
            timeout: DEFAULT_TIMEOUT,
            app_selector: None,
            discovery_dir: None,
        }
    }

    pub fn with_timeout(mut self, timeout: Duration) -> Self {
        self.timeout = timeout;
        self
    }

    pub fn with_app_selector(
        mut self,
        app: impl Into<String>,
        discovery_dir: impl Into<PathBuf>,
    ) -> Self {
        self.app_selector = Some((app.into(), discovery_dir.into()));
        self.discovery_dir = None;
        self
    }

    pub fn with_discovery_dir(mut self, discovery_dir: impl Into<PathBuf>) -> Self {
        self.discovery_dir = Some(discovery_dir.into());
        self
    }
}

fn normalize_app_slug(app: &str) -> String {
    app.trim()
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                c.to_ascii_lowercase()
            } else {
                '-'
            }
        })
        .collect()
}

fn infer_app_from_socket_filename(socket_path: &Path) -> Option<String> {
    let stem = socket_path.file_stem().and_then(|s| s.to_str())?;
    let (prefix, suffix) = stem.rsplit_once('-')?;
    if !prefix.is_empty()
        && !suffix.is_empty()
        && suffix.bytes().all(|b| b.is_ascii_digit())
        && !prefix.eq_ignore_ascii_case("nsh-agent")
    {
        let stripped = prefix.strip_prefix("nsh-agent-").unwrap_or(prefix);
        (!stripped.is_empty()).then(|| stripped.to_string())
    } else {
        None
    }
}

fn app_identity_matches(
    advertised_app: Option<&str>,
    socket_path: &Path,
    expected_app: &str,
) -> bool {
    if let Some(advertised) = advertised_app {
        // Explicit `ping.app` metadata uses exact case-insensitive equality only.
        return advertised.eq_ignore_ascii_case(expected_app);
    }
    // Filename-inferred identity (when `ping.app` is omitted) allows slug normalization.
    if let Some(stem) = socket_path.file_stem().and_then(|s| s.to_str()) {
        let inferred =
            infer_app_from_socket_filename(socket_path).unwrap_or_else(|| stem.to_string());
        if inferred.eq_ignore_ascii_case(expected_app)
            || inferred.eq_ignore_ascii_case(&normalize_app_slug(expected_app))
        {
            return true;
        }
        if let Some(parent) = socket_path.parent() {
            let bounded = app_socket_prefix_in(parent, expected_app);
            let bounded_stripped = bounded.strip_prefix("nsh-agent-").unwrap_or(&bounded);
            if inferred.eq_ignore_ascii_case(&bounded)
                || inferred.eq_ignore_ascii_case(bounded_stripped)
            {
                return true;
            }
        }
    }
    conventional_app_control_socket(expected_app).as_deref() == Some(socket_path)
}
fn discover_sockets_for_dir_checked(
    dir: &Path,
    overall_deadline: Option<Instant>,
    per_probe_timeout: Duration,
) -> (Vec<DiscoveredSocket>, bool) {
    let dirs = if dir == default_socket_dir() {
        default_discovery_dirs()
    } else {
        vec![dir.to_path_buf()]
    };
    let mut found = Vec::new();
    let mut seen_paths = std::collections::HashSet::<PathBuf>::new();
    let mut all_complete = true;
    for scan_dir in dirs {
        let (batch, complete) = match overall_deadline {
            Some(dl) => discover_sockets_in_until_checked(&scan_dir, dl),
            None => discover_sockets_in_checked(&scan_dir, per_probe_timeout),
        };
        if !complete {
            all_complete = false;
        }
        for sock in batch {
            if seen_paths.insert(sock.path.clone()) {
                found.push(sock);
            }
        }
    }
    found.sort_by(|a, b| {
        a.app
            .cmp(&b.app)
            .then_with(|| a.pid.cmp(&b.pid))
            .then_with(|| a.path.cmp(&b.path))
    });
    (found, all_complete)
}

/// Discovers live `nsh-agent/0.3` sockets in `dir` by sending a short-timeout `ping` probe.
pub fn list_live_sockets_in(dir: &Path) -> Vec<DiscoveredSocket> {
    discover_sockets_for_dir_checked(dir, None, DISCOVERY_PROBE_TIMEOUT).0
}

/// Resolves the target Unix domain socket path using `--socket`, `--app` (generic live
/// socket discovery in `discovery_dir`), `NSH_AGENT_SOCKET`, auto-selecting a lone live
/// socket in `discovery_dir`, or falling back to [`default_socket_path()`].
pub fn resolve_socket_path_in(
    explicit_socket: Option<&str>,
    app_name: Option<&str>,
    discovery_dir: &Path,
) -> Result<PathBuf, String> {
    resolve_socket_path_bounded(explicit_socket, app_name, discovery_dir, None)
}

fn resolve_socket_path_bounded(
    explicit_socket: Option<&str>,
    app_name: Option<&str>,
    discovery_dir: &Path,
    overall_deadline: Option<Instant>,
) -> Result<PathBuf, String> {
    if let Some(sock) = explicit_socket.map(str::trim).filter(|s| !s.is_empty()) {
        return Ok(PathBuf::from(sock));
    }
    let discover = |dir: &Path| -> (Vec<DiscoveredSocket>, bool) {
        discover_sockets_for_dir_checked(dir, overall_deadline, Duration::from_millis(300))
    };
    if let Some(app) = app_name {
        let trimmed = app.trim();
        if trimmed.is_empty() {
            return Err("application name for `--app` cannot be empty".to_string());
        }
        let (discovered, complete) = discover(discovery_dir);
        let matches: Vec<&DiscoveredSocket> = discovered
            .iter()
            .filter(|s| {
                let advertised = if s.app_advertised {
                    s.app.as_deref()
                } else {
                    None
                };
                app_identity_matches(advertised, &s.path, trimmed)
            })
            .collect();
        if !complete && matches.len() <= 1 {
            return Err(format!(
                "timed out scanning `{}` for app `{trimmed}` before uniqueness could be verified",
                discovery_dir.display()
            ));
        }
        return match matches.as_slice() {
            [only] => Ok(only.path.clone()),
            [] => {
                // Generic convention fallback for existing desktop app installations that bind
                // `<app_data_dir>/<app>/control.sock` outside `default_socket_dir()`.
                // For the legacy `m3` preset, allow lazy startup even before the app binds.
                if discovery_dir == default_socket_dir()
                    && let Some(legacy_path) = conventional_app_control_socket(trimmed)
                    && (legacy_path.exists() || trimmed.eq_ignore_ascii_case("m3"))
                {
                    return Ok(legacy_path);
                }
                if discovered.is_empty() {
                    Err(format!(
                        "no live nsh-agent socket found for app `{trimmed}` in `{}` (pass `--socket <path>` or set `{ENV_SOCKET_PATH}`)",
                        discovery_dir.display()
                    ))
                } else {
                    let available: Vec<String> = discovered
                        .iter()
                        .map(|s| {
                            format!(
                                "{} ({})",
                                s.app.as_deref().unwrap_or("unknown"),
                                s.path.display()
                            )
                        })
                        .collect();
                    Err(format!(
                        "no live nsh-agent socket found for app `{trimmed}` (discovered: {})",
                        available.join(", ")
                    ))
                }
            }
            many => {
                let candidates: Vec<String> = many
                    .iter()
                    .map(|s| format!("pid={:?} ({})", s.pid, s.path.display()))
                    .collect();
                Err(format!(
                    "multiple live sockets matched app `{trimmed}`: {}; pass `--socket <path>` to disambiguate",
                    candidates.join(", ")
                ))
            }
        };
    }
    if let Ok(env_sock) = std::env::var(ENV_SOCKET_PATH) {
        let trimmed = env_sock.trim();
        if !trimmed.is_empty() {
            return Ok(PathBuf::from(trimmed));
        }
    }
    let (discovered, complete) = discover(discovery_dir);
    if !complete && discovered.len() <= 1 {
        return Err(format!(
            "timed out scanning `{}` before socket uniqueness could be verified",
            discovery_dir.display()
        ));
    }
    if discovered.len() == 1 {
        return Ok(discovered[0].path.clone());
    }
    if discovered.len() > 1 {
        let labels: Vec<String> = discovered
            .iter()
            .map(|s| {
                format!(
                    "{} ({})",
                    s.app.as_deref().unwrap_or("unknown"),
                    s.path.display()
                )
            })
            .collect();
        return Err(format!(
            "multiple live nsh-agent sockets found in `{}`: {}; pass `--app <name>` or `--socket <path>` (or run `--list`)",
            discovery_dir.display(),
            labels.join(", ")
        ));
    }
    Ok(default_socket_path())
}

/// Conventional desktop app-data socket path (`<app_data_dir>/<app>/control.sock`)
/// checked as a generic fallback when live directory discovery finds no match.
fn conventional_app_control_socket(app: &str) -> Option<PathBuf> {
    let sanitized: String = app
        .trim()
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_')
        .map(|c| c.to_ascii_lowercase())
        .collect();
    if sanitized.is_empty() {
        return None;
    }
    let home = std::env::var_os("HOME")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)?;
    #[cfg(target_os = "macos")]
    {
        Some(
            home.join("Library")
                .join("Application Support")
                .join(sanitized)
                .join("control.sock"),
        )
    }
    #[cfg(not(target_os = "macos"))]
    {
        let state_base = std::env::var_os("XDG_STATE_HOME")
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
            .unwrap_or_else(|| home.join(".local").join("state"));
        Some(state_base.join(sanitized).join("control.sock"))
    }
}

/// Resolves the target Unix domain socket path using [`default_socket_dir()`] for discovery.
pub fn resolve_socket_path(
    explicit_socket: Option<&str>,
    app_name: Option<&str>,
) -> Result<PathBuf, String> {
    resolve_socket_path_in(explicit_socket, app_name, &default_socket_dir())
}

/// Parsed CLI action for `nsh-agent-mcp`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CliAction {
    Run {
        socket_path: PathBuf,
        timeout: Duration,
        app_selector: Option<(String, PathBuf)>,
        discovery_dir: Option<PathBuf>,
    },
    List {
        discovery_dir: PathBuf,
    },
    Help,
    Version,
}

/// Parses CLI arguments for `nsh-agent-mcp`.
pub fn parse_cli_args<I, S>(args: I) -> Result<CliAction, String>
where
    I: IntoIterator<Item = S>,
    S: AsRef<str>,
{
    let mut socket: Option<String> = None;
    let mut app: Option<String> = None;
    let mut socket_dir: Option<PathBuf> = None;
    let mut list_only = false;
    let mut timeout_ms: u64 = DEFAULT_TIMEOUT.as_millis() as u64;

    let mut iter = args.into_iter().map(|s| s.as_ref().to_string());
    while let Some(arg) = iter.next() {
        match arg.as_str() {
            "-h" | "--help" => return Ok(CliAction::Help),
            "-V" | "--version" => return Ok(CliAction::Version),
            "--list" => {
                list_only = true;
            }
            "--socket" => {
                let val = iter
                    .next()
                    .ok_or_else(|| "missing value for `--socket`".to_string())?;
                socket = Some(val);
            }
            "--app" => {
                let val = iter
                    .next()
                    .ok_or_else(|| "missing value for `--app`".to_string())?;
                app = Some(val);
            }
            "--socket-dir" => {
                let val = iter
                    .next()
                    .ok_or_else(|| "missing value for `--socket-dir`".to_string())?;
                socket_dir = Some(PathBuf::from(val));
            }
            "--timeout-ms" => {
                let val = iter
                    .next()
                    .ok_or_else(|| "missing value for `--timeout-ms`".to_string())?;
                timeout_ms = val
                    .parse::<u64>()
                    .map_err(|err| format!("invalid `--timeout-ms` `{val}`: {err}"))?;
                if timeout_ms == 0 {
                    return Err("`--timeout-ms` must be greater than zero".to_string());
                }
            }
            other if other.starts_with("--socket=") => {
                socket = Some(other["--socket=".len()..].to_string());
            }
            other if other.starts_with("--app=") => {
                app = Some(other["--app=".len()..].to_string());
            }
            other if other.starts_with("--socket-dir=") => {
                socket_dir = Some(PathBuf::from(&other["--socket-dir=".len()..]));
            }
            other if other.starts_with("--timeout-ms=") => {
                let raw = &other["--timeout-ms=".len()..];
                timeout_ms = raw
                    .parse::<u64>()
                    .map_err(|err| format!("invalid `--timeout-ms` `{raw}`: {err}"))?;
                if timeout_ms == 0 {
                    return Err("`--timeout-ms` must be greater than zero".to_string());
                }
            }
            unknown => return Err(format!("unknown argument `{unknown}` (try `--help`)")),
        }
    }

    let discovery_dir = socket_dir.unwrap_or_else(default_socket_dir);
    if list_only {
        return Ok(CliAction::List { discovery_dir });
    }

    let has_explicit_socket = socket
        .as_deref()
        .map(str::trim)
        .is_some_and(|s| !s.is_empty());
    let has_env_socket = std::env::var(ENV_SOCKET_PATH)
        .ok()
        .is_some_and(|s| !s.trim().is_empty());
    // Reject explicitly blank `--app=` / `--app "   "` when no `--socket` is provided
    // instead of silently falling through to env or auto-discovery.
    if !has_explicit_socket
        && let Some(raw_app) = app.as_deref()
        && raw_app.trim().is_empty()
    {
        return Err("application name for `--app` cannot be empty".to_string());
    }
    let explicit_app = app
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);

    // When neither `--socket`, `--app`, nor `NSH_AGENT_SOCKET` is given, inspect the
    // discovered lone socket once so we retain its original app identity (binding reconnects
    // strictly to that app instead of silently switching to an unrelated app on exit).
    // Generic `nsh-agent-<pid>.sock` sockets without advertised `ping.app` stay pinned.
    let startup_deadline = Instant::now() + Duration::from_millis(timeout_ms);
    let (socket_path, app_selector, auto_discovery_dir) = if !has_explicit_socket
        && explicit_app.is_none()
        && !has_env_socket
    {
        let (discovered, complete) = discover_sockets_for_dir_checked(
            &discovery_dir,
            Some(startup_deadline),
            Duration::from_millis(300),
        );
        if !complete && discovered.len() <= 1 {
            // Startup scan hit `--timeout-ms` before finishing; defer discovery to the
            // first IPC tool call so `initialize` is never blocked by unresponsive sockets.
            (default_socket_path(), None, Some(discovery_dir))
        } else {
            match discovered.as_slice() {
                [only] => {
                    let bound = if only.app_advertised {
                        only.app.clone()
                    } else {
                        infer_app_from_socket_filename(&only.path)
                    };
                    let selector = bound.map(|a| (a, discovery_dir.clone()));
                    (only.path.clone(), selector, None)
                }
                [] => (default_socket_path(), None, Some(discovery_dir)),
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
                    return Err(format!(
                        "multiple live nsh-agent sockets found in `{}`: {}; pass `--app <name>` or `--socket <path>` (or run `--list`)",
                        discovery_dir.display(),
                        labels.join(", ")
                    ));
                }
            }
        }
    } else {
        let path = resolve_socket_path_bounded(
            socket.as_deref(),
            explicit_app.as_deref(),
            &discovery_dir,
            Some(startup_deadline),
        )?;
        let selector = if !has_explicit_socket {
            explicit_app.map(|a| (a, discovery_dir))
        } else {
            None
        };
        (path, selector, None)
    };
    Ok(CliAction::Run {
        socket_path,
        timeout: Duration::from_millis(timeout_ms),
        app_selector,
        discovery_dir: auto_discovery_dir,
    })
}

/// Stateful MCP-to-IPC bridge managing lazy connect and transparent auto-reconnect.
pub struct McpBridge {
    config: BridgeConfig,
    client: Option<IpcClient>,
    /// `(pid, instance_id)` read directly over the connected IPC stream via `ping` so
    /// zero-byte `act` reconnects ONLY retry against the exact same live `AgentRegistry`
    /// instance (eliminating pathname/symlink/inode TOCTOU races).
    connected_instance: Option<(u32, String)>,
    next_ipc_id: i64,
}

impl McpBridge {
    pub fn new(config: BridgeConfig) -> Self {
        Self {
            config,
            client: None,
            connected_instance: None,
            next_ipc_id: 1,
        }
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
    fn probe_server_instance_optional(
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
    fn connect_client(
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
    fn call_ipc(&mut self, method: &str, params: Value) -> Result<Value, String> {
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
                let prev_instance = self.connected_instance.take();
                // Never replay an `act` mutation when any bytes were already written (the
                // server may have executed it); only reconnect & send when 0 bytes left the
                // client (e.g. idle server closed socket) AND the reconnected server reports
                // the exact same `(pid, instanceId)` over the connected IPC stream.
                if method == "act" && !wrote_zero_bytes {
                    return Err(format!(
                        "Lost IPC connection during in-flight `act` ({first_err}); refusing to replay mutation automatically — inspect state via `nsh_snapshot` before retrying"
                    ));
                }
                let (mut fresh, pre_probed) =
                    self.connect_client(Some(deadline)).map_err(|conn_err| {
                        format!(
                            "Lost IPC connection ({first_err}) and failed to reconnect to `{}`: {conn_err}",
                            self.config.socket_path.display()
                        )
                    })?;
                if method == "act" {
                    let fresh_instance = match pre_probed {
                        Some(Some(inst)) => inst,
                        Some(None) => {
                            self.connected_instance = None;
                            self.client = Some(fresh);
                            return Err(format!(
                                "Lost IPC connection before sending `act` ({first_err}) and reconnected server omitted `instanceId`; refusing unverified `act` retry"
                            ));
                        }
                        None => Self::probe_server_instance(&mut fresh, deadline).map_err(|err| {
                            format!(
                                "Lost IPC connection before sending `act` ({first_err}) and failed to verify reconnected server instance: {err}"
                            )
                        })?,
                    };
                    if prev_instance.as_ref() != Some(&fresh_instance) {
                        let pid = fresh_instance.0;
                        self.connected_instance = Some(fresh_instance);
                        self.client = Some(fresh);
                        return Err(format!(
                            "App or registry instance changed (pid={pid}) before `act` was sent; refusing to send stale refs — inspect state via `nsh_snapshot` first"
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

    /// Processes a single incoming MCP JSON-RPC 2.0 request or notification.
    ///
    /// Returns `None` for notifications (no `"id"`), or `Some(response)` for requests.
    pub fn handle_message(&mut self, msg: Value) -> Option<Value> {
        let Some(obj) = msg.as_object() else {
            return Some(jsonrpc_error(Value::Null, -32600, "Invalid Request"));
        };

        let id = obj.get("id").cloned();
        let Some(method) = obj.get("method").and_then(Value::as_str) else {
            let reply_id = id.unwrap_or(Value::Null);
            return Some(jsonrpc_error(reply_id, -32600, "Missing JSON-RPC `method`"));
        };
        let params = obj.get("params").cloned().unwrap_or_else(|| json!({}));

        // JSON-RPC notifications omit `id` and expect no reply.
        let req_id = id?;

        let resp = match method {
            "initialize" => {
                let requested = params
                    .get("protocolVersion")
                    .and_then(Value::as_str)
                    .filter(|s| !s.is_empty())
                    .unwrap_or(SUPPORTED_MCP_PROTOCOL);
                jsonrpc_ok(
                    req_id,
                    json!({
                        "protocolVersion": requested,
                        "capabilities": {
                            "tools": {
                                "listChanged": false
                            }
                        },
                        "serverInfo": {
                            "name": "nsh-agent-mcp",
                            "version": env!("CARGO_PKG_VERSION")
                        }
                    }),
                )
            }
            "ping" => jsonrpc_ok(req_id, json!({})),
            "tools/list" => jsonrpc_ok(req_id, json!({ "tools": mcp_tool_definitions() })),
            "tools/call" => self.handle_tool_call(req_id, &params),
            other => jsonrpc_error(req_id, -32601, &format!("Method not found: {other}")),
        };
        Some(resp)
    }

    fn handle_wait(&mut self, arguments: Value) -> Result<Value, String> {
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
        let budget = Duration::from_millis(timeout_ms);
        let deadline = Instant::now() + budget;

        let remaining_budget = |deadline: Instant| -> Option<Duration> {
            let rem = deadline.saturating_duration_since(Instant::now());
            if rem.is_zero() { None } else { Some(rem) }
        };

        // Use a dedicated IPC connection bounded strictly by the wait deadline
        // (including socket connect + app validation) so slow/saturated servers cannot exceed `timeoutMs`.
        let (mut wait_client, pre_probed) = match self.connect_client(Some(deadline)) {
            Ok(pair) => pair,
            Err(err)
                if matches!(
                    err.kind(),
                    io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut
                ) =>
            {
                return Ok(json!({
                    "matched": false,
                    "timedOut": true,
                    "changes": []
                }));
            }
            Err(err) => {
                return Err(format!(
                    "Failed to connect to NSH agent socket `{}`: {err}",
                    self.config.socket_path.display()
                ));
            }
        };
        // Verify that the wait connection targets the same live registry instance as any
        // cached `self.client`. If the app rebound its socket to a new instance, drop the
        // stale `self.client` immediately so a subsequent `nsh_act` using refs returned by
        // `nsh_wait` never routes to the old registry instance.
        let wait_instance = match pre_probed {
            Some(inst) => inst,
            None => match Self::probe_server_instance_optional(&mut wait_client, deadline) {
                Ok(inst) => inst,
                Err(_) => {
                    drop(wait_client);
                    match IpcClient::connect_until(&self.config.socket_path, deadline) {
                        Ok(c) => {
                            wait_client = c;
                            None
                        }
                        Err(err)
                            if matches!(
                                err.kind(),
                                io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut
                            ) =>
                        {
                            return Ok(json!({
                                "matched": false,
                                "timedOut": true,
                                "changes": []
                            }));
                        }
                        Err(err) => {
                            return Err(format!(
                                "Failed to reconnect to NSH agent socket `{}` after identity probe failure: {err}",
                                self.config.socket_path.display()
                            ));
                        }
                    }
                }
            },
        };
        if self.client.is_some()
            && (wait_instance.is_none() || self.connected_instance != wait_instance)
        {
            self.client = None;
            self.connected_instance = None;
        }

        let mut next_id = 1i64;
        let mut next_req_id = || {
            let id = IpcId::Number(next_id);
            next_id += 1;
            id
        };

        // Resolve target (`cN`, `"Section > Label"`, label, or ref-shaped id like `"c42"`)
        // through the server's canonical precedence & ambiguity rules before subscribing.
        let mut resolved_runtime_ref: Option<String> = None;
        if let Some(ref r) = target_ref {
            match wait_client.send_until(
                &IpcRequest::new(
                    next_req_id(),
                    "act",
                    json!({
                        "steps": [{
                            "ref": r,
                            "action": "expect",
                            "args": [{ "visible": true }]
                        }]
                    }),
                ),
                deadline,
            ) {
                Ok(resp) if resp.ok => {
                    if let Some(step_res) = resp
                        .result
                        .as_ref()
                        .and_then(|v| v.get("results"))
                        .and_then(Value::as_array)
                        .and_then(|arr| arr.first())
                    {
                        let err_code = step_res.get("error").and_then(Value::as_str);
                        if err_code == Some("ambiguous") {
                            let detail = step_res
                                .get("detail")
                                .and_then(Value::as_str)
                                .unwrap_or("multiple controls matched target");
                            return Err(format!("Ambiguous `nsh_wait` target `{r}`: {detail}"));
                        }
                        if err_code != Some("not-found")
                            && let Some(canon_ref) = step_res.get("ref").and_then(Value::as_str)
                            && is_runtime_ref(canon_ref)
                        {
                            resolved_runtime_ref = Some(canon_ref.to_string());
                        }
                    }
                }
                Ok(_) => {}
                Err(err)
                    if matches!(
                        err.kind(),
                        io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut
                    ) =>
                {
                    return Ok(json!({
                        "matched": false,
                        "timedOut": true,
                        "changes": []
                    }));
                }
                Err(err) => {
                    return Err(format!("IPC target resolution failed: {err}"));
                }
            }
        }

        let mut obs_params = serde_json::Map::new();
        // Pin the `observe` subscription and `expect` selector to an ephemeral ref ONLY when
        // canonical resolution confirmed the supplied selector was itself the runtime ref;
        // ref-shaped instance IDs/labels (e.g. id="c42" on ref="c1") stay remount-aware.
        let target_is_literal_ref = target_ref
            .as_deref()
            .is_some_and(|r| is_runtime_ref(r) && resolved_runtime_ref.as_deref() == Some(r));
        if target_is_literal_ref && let Some(ref r) = resolved_runtime_ref {
            obs_params.insert("ref".to_string(), Value::String(r.clone()));
        }
        if let Some(ref c) = component {
            obs_params.insert("component".to_string(), Value::String(c.clone()));
        }
        if let Some(ref s) = section {
            obs_params.insert("section".to_string(), Value::String(s.clone()));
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
                return Ok(json!({
                    "matched": false,
                    "timedOut": true,
                    "changes": []
                }));
            }
            Err(err) => return Err(format!("IPC `observe` failed: {err}")),
        };
        if !sub_resp.ok {
            return Err(format!("IPC `observe` rejected: {:?}", sub_resp.error));
        }
        let sub_id = sub_resp
            .result
            .as_ref()
            .and_then(|r| r.get("subscriptionId"))
            .and_then(Value::as_str)
            .ok_or_else(|| "IPC `observe` response missing `subscriptionId`".to_string())?
            .to_string();

        let pinned_runtime_ref: Option<String> = if target_is_literal_ref {
            resolved_runtime_ref.clone()
        } else {
            None
        };

        let check_expect = |client: &mut IpcClient,
                            req_id: IpcId,
                            r: &str,
                            exp: &Value,
                            deadline: Instant|
         -> Result<Option<(bool, Option<String>)>, String> {
            let resp = match client.send_until(
                &IpcRequest::new(
                    req_id,
                    "act",
                    json!({
                        "steps": [{
                            "ref": r,
                            "action": "expect",
                            "args": [exp]
                        }]
                    }),
                ),
                deadline,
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
            if Instant::now() > deadline {
                return Ok(None);
            }
            if !resp.ok {
                return Err(format!("IPC `act` expect check rejected: {:?}", resp.error));
            }
            let step_res = resp
                .result
                .as_ref()
                .and_then(|v| v.get("results"))
                .and_then(Value::as_array)
                .and_then(|arr| arr.first());
            let err_code = step_res
                .and_then(|s| s.get("error"))
                .and_then(Value::as_str);
            let matched = resp
                .result
                .as_ref()
                .and_then(|v| v.get("ok"))
                .and_then(Value::as_bool)
                .unwrap_or(false);
            let expects_absent = exp.as_object().is_some_and(|obj| {
                obj.len() == 1 && obj.get("visible") == Some(&Value::Bool(false))
            });
            // Only treat the returned `ref` as a canonical resolved target when resolution
            // actually resolved to a single control (never on echoed unresolved `not-found`
            // / `ambiguous` errors, and never on an absent `{ "visible": false }` echo of a
            // ref-shaped named selector like `id = "c42"`).
            let step_canon_ref = if matches!(err_code, Some("not-found") | Some("ambiguous"))
                || (matched
                    && expects_absent
                    && !target_is_literal_ref
                    && step_res.and_then(|s| s.get("ref")).and_then(Value::as_str) == Some(r))
            {
                None
            } else {
                step_res
                    .and_then(|s| s.get("ref"))
                    .and_then(Value::as_str)
                    .filter(|r| is_runtime_ref(r))
                    .map(str::to_string)
            };
            if let Some(expected_ref) = pinned_runtime_ref.as_deref()
                && step_canon_ref.as_deref() != Some(expected_ref)
            {
                // Because exact runtime refs have highest priority in `resolve_target`, any
                // non-matching ref (or `not-found` / `ambiguous` / label-id fallback) means
                // the pinned control itself is absent. Evaluate absent directly so
                // `{ "visible": false }` succeeds without falling back to unrelated controls.
                return Ok(Some((expects_absent, None)));
            }
            if !matched
                && let Some(step_res) = step_res
                && let Some(err_code) = err_code
                && !matches!(err_code, "not-found" | "expectation-failed")
            {
                let detail = step_res
                    .get("detail")
                    .and_then(Value::as_str)
                    .unwrap_or(err_code);
                return Err(format!("`nsh_wait` predicate error ({err_code}): {detail}"));
            }
            Ok(Some((matched, step_canon_ref)))
        };

        // Only send `unobserve` if time remains inside the deadline; otherwise dropping
        // the dedicated `wait_client` closes the socket and triggers server cleanup immediately.
        let unobserve_within_budget =
            |client: &mut IpcClient, req_id: IpcId, deadline: Instant| -> bool {
                let Some(rem) = remaining_budget(deadline) else {
                    return false;
                };
                let cleanup_deadline = Instant::now() + rem.min(Duration::from_millis(200));
                match client.send_until(
                    &IpcRequest::new(req_id, "unobserve", json!({ "subscriptionId": sub_id })),
                    cleanup_deadline,
                ) {
                    Ok(resp) if resp.ok => {
                        resp.result
                            .as_ref()
                            .and_then(|v| v.get("drained"))
                            .and_then(Value::as_bool)
                            != Some(false)
                    }
                    _ => false,
                }
            };

        // For named selectors, pass the original selector to `expect` so remounted controls
        // under a new ephemeral ref are resolved automatically on every check.
        let expect_selector: Option<String> = if target_is_literal_ref {
            resolved_runtime_ref.clone().or_else(|| target_ref.clone())
        } else {
            target_ref.clone()
        };
        let mut changes = Vec::new();
        let mut changes_bytes: usize = 0;
        let mut changes_truncated = false;
        const MAX_WAIT_CHANGES_BYTES: usize = 256 * 1024;
        let push_wait_change = |list: &mut Vec<nsh_ui_agent::ObservedChange>,
                                bytes: &mut usize,
                                truncated: &mut bool,
                                ev: nsh_ui_agent::ObservedChange| {
            let ev_len = serde_json::to_vec(&ev).map(|v| v.len() + 1).unwrap_or(0);
            if *bytes + ev_len <= MAX_WAIT_CHANGES_BYTES {
                *bytes += ev_len;
                list.push(ev);
            } else {
                *truncated = true;
            }
        };
        // Track every runtime `ref` canonically verified for a named wait selector so
        // buffered changes emitted before a remount are retained across the remount boundary.
        let mut verified_named_refs = std::collections::HashSet::<String>::new();
        if !target_is_literal_ref && let Some(ref initial_ref) = resolved_runtime_ref {
            verified_named_refs.insert(initial_ref.clone());
        }
        let drain_buffered_matching = |client: &mut IpcClient,
                                       canon_ref: Option<&str>,
                                       verified_refs: &std::collections::HashSet<String>,
                                       list: &mut Vec<nsh_ui_agent::ObservedChange>,
                                       bytes: &mut usize,
                                       truncated: &mut bool| {
            for ev in client.drain_buffered_events() {
                if ev.subscription_id != sub_id {
                    continue;
                }
                let matches = match (canon_ref, target_ref.as_deref()) {
                    (Some(c), _) if ev.data.r#ref == c => true,
                    (Some(_), Some(raw_target)) => {
                        !target_is_literal_ref
                            && verified_refs.contains(&ev.data.r#ref)
                            && matches_change_target(&ev.data, raw_target)
                    }
                    (Some(_), None) => false,
                    (None, None) => true,
                    (None, Some(raw_target)) => {
                        !target_is_literal_ref && matches_change_target(&ev.data, raw_target)
                    }
                };
                if matches {
                    push_wait_change(list, bytes, truncated, ev.data);
                }
            }
        };
        let build_wait_payload = |client: &mut IpcClient,
                                  matched: bool,
                                  timed_out: bool,
                                  mut change: Option<nsh_ui_agent::ObservedChange>,
                                  canon_ref: Option<&str>,
                                  verified_refs: &std::collections::HashSet<String>,
                                  list: &mut Vec<nsh_ui_agent::ObservedChange>,
                                  bytes: &mut usize,
                                  truncated: &mut bool|
         -> Result<Value, String> {
            drain_buffered_matching(client, canon_ref, verified_refs, list, bytes, truncated);
            if client.is_subscription_dropped(&sub_id) {
                return Err(format!(
                    "IPC observe subscription `{sub_id}` was dropped by server due to event overflow while waiting"
                ));
            }
            // For named waits resolved to a live `canon_ref`, exclude events from any prior
            // verified ref that is still live & visible (i.e. shadowed by a higher-precedence
            // label match rather than genuinely unmounted/remounted).
            if !target_is_literal_ref && let Some(c) = canon_ref {
                let candidate_old_refs: Vec<String> = list
                    .iter()
                    .map(|ev| ev.r#ref.as_str())
                    .filter(|r| *r != c && verified_refs.contains(*r))
                    .map(str::to_string)
                    .collect::<std::collections::HashSet<_>>()
                    .into_iter()
                    .collect();
                if !candidate_old_refs.is_empty() {
                    let mut shadowed_refs = std::collections::HashSet::<String>::new();
                    if let Some(rem) = remaining_budget(deadline) {
                        let probe_deadline = Instant::now() + rem.min(Duration::from_millis(200));
                        for (offset, old_ref) in candidate_old_refs.into_iter().enumerate() {
                            if Instant::now() >= probe_deadline {
                                shadowed_refs.insert(old_ref);
                                *truncated = true;
                                continue;
                            }
                            let req_id = IpcId::Number(1_000_000 + offset as i64);
                            match client.send_until(
                                &IpcRequest::new(
                                    req_id,
                                    "act",
                                    json!({
                                        "steps": [{
                                            "ref": &old_ref,
                                            "action": "expect",
                                            "args": [{ "visible": false }]
                                        }]
                                    }),
                                ),
                                probe_deadline,
                            ) {
                                Ok(r)
                                    if r.ok
                                        && r.result
                                            .as_ref()
                                            .and_then(|v| v.get("ok"))
                                            .and_then(Value::as_bool)
                                            == Some(true) => {}
                                Ok(_) => {
                                    shadowed_refs.insert(old_ref);
                                }
                                Err(_) => {
                                    // Could not verify within caller's deadline: drop
                                    // unverified older-ref events and report truncation.
                                    shadowed_refs.insert(old_ref);
                                    *truncated = true;
                                }
                            }
                        }
                    } else {
                        // Caller's deadline already expired before we could verify whether
                        // prior refs were shadowed or unmounted: drop unverified events and
                        // mark truncated without exceeding `timeoutMs`.
                        for old_ref in candidate_old_refs {
                            shadowed_refs.insert(old_ref);
                        }
                        *truncated = true;
                    }
                    if !shadowed_refs.is_empty() {
                        list.retain(|ev| !shadowed_refs.contains(&ev.r#ref));
                        if change
                            .as_ref()
                            .is_some_and(|ch| shadowed_refs.contains(&ch.r#ref))
                        {
                            change = None;
                        }
                    }
                }
            }
            if matched && change.is_none() {
                change = match canon_ref {
                    Some(c) => list.iter().rev().find(|ev| ev.r#ref == c).cloned(),
                    None => list.last().cloned(),
                };
            }
            if let Some(ch) = change.as_ref() {
                let ch_len = serde_json::to_vec(ch)
                    .map(|v| v.len())
                    .unwrap_or(usize::MAX);
                if ch_len > MAX_WAIT_CHANGES_BYTES {
                    change = None;
                    *truncated = true;
                }
            }
            let final_truncated = *truncated || client.take_dropped_events_flag();
            let mut obj = serde_json::Map::new();
            obj.insert("matched".to_string(), json!(matched));
            if timed_out {
                obj.insert("timedOut".to_string(), json!(true));
            }
            if let Some(ch) = change {
                obj.insert("change".to_string(), json!(ch));
            }
            obj.insert("changes".to_string(), json!(list));
            if final_truncated {
                obj.insert("changesTruncated".to_string(), json!(true));
            }
            Ok(Value::Object(obj))
        };

        // Check immediately after subscribing to close subscribe-before-event races.
        if let (Some(r), Some(exp)) = (expect_selector.as_deref(), expected.as_ref()) {
            let id = next_req_id();
            match check_expect(&mut wait_client, id, r, exp, deadline) {
                Ok(Some((true, canon))) => {
                    if !target_is_literal_ref && let Some(ref c) = canon {
                        verified_named_refs.insert(c.clone());
                    }
                    let unsub_id = next_req_id();
                    if !unobserve_within_budget(&mut wait_client, unsub_id, deadline) {
                        changes_truncated = true;
                    }
                    // For named waits where the target is absent (`canon == None`, e.g.
                    // `expect: { visible: false }`), pass `None` so buffered events are
                    // filtered by emit-time selector metadata rather than a stale cached ref.
                    let payload_canon = if target_is_literal_ref {
                        canon.as_deref().or(resolved_runtime_ref.as_deref())
                    } else {
                        canon.as_deref()
                    };
                    let mut payload = build_wait_payload(
                        &mut wait_client,
                        true,
                        false,
                        None,
                        payload_canon,
                        &verified_named_refs,
                        &mut changes,
                        &mut changes_bytes,
                        &mut changes_truncated,
                    )?;
                    if changes.is_empty()
                        && payload.get("changesTruncated").and_then(Value::as_bool) != Some(true)
                        && let Some(obj) = payload.as_object_mut()
                    {
                        obj.insert("alreadySatisfied".to_string(), json!(true));
                    }
                    return Ok(payload);
                }
                Ok(None) => {
                    return build_wait_payload(
                        &mut wait_client,
                        false,
                        true,
                        None,
                        resolved_runtime_ref.as_deref(),
                        &verified_named_refs,
                        &mut changes,
                        &mut changes_bytes,
                        &mut changes_truncated,
                    );
                }
                Ok(Some((false, Some(canon)))) if !target_is_literal_ref => {
                    verified_named_refs.insert(canon.clone());
                    resolved_runtime_ref = Some(canon);
                }
                Ok(Some((false, _))) => {}
                Err(err) => {
                    let unsub_id = next_req_id();
                    unobserve_within_budget(&mut wait_client, unsub_id, deadline);
                    return Err(err);
                }
            }
        }
        const PREDICATE_RESERVE: Duration = Duration::from_millis(25);
        const PREDICATE_POLL_INTERVAL: Duration = Duration::from_millis(50);
        let mut next_predicate_poll = Instant::now() + PREDICATE_POLL_INTERVAL;
        loop {
            if wait_client.is_subscription_dropped(&sub_id) {
                return Err(
                    "IPC observe subscription was dropped by server due to event overflow"
                        .to_string(),
                );
            }
            if wait_client.take_dropped_events_flag() {
                changes_truncated = true;
            }
            let Some(rem) = remaining_budget(deadline) else {
                // Deadline expired: drop connection immediately (server prunes subscription).
                return build_wait_payload(
                    &mut wait_client,
                    false,
                    true,
                    None,
                    resolved_runtime_ref.as_deref(),
                    &verified_named_refs,
                    &mut changes,
                    &mut changes_bytes,
                    &mut changes_truncated,
                );
            };
            // Re-evaluate `expect` predicates on a fixed cadence independently of unrelated
            // event traffic so busy streams cannot starve non-emitting status checks.
            if let (Some(r), Some(exp)) = (expect_selector.as_deref(), expected.as_ref())
                && rem > PREDICATE_RESERVE
                && Instant::now() >= next_predicate_poll
            {
                next_predicate_poll = Instant::now() + PREDICATE_POLL_INTERVAL;
                let id = next_req_id();
                match check_expect(&mut wait_client, id, r, exp, deadline) {
                    Ok(Some((true, canon))) => {
                        if !target_is_literal_ref && let Some(ref c) = canon {
                            verified_named_refs.insert(c.clone());
                        }
                        let unsub_id = next_req_id();
                        if !unobserve_within_budget(&mut wait_client, unsub_id, deadline) {
                            changes_truncated = true;
                        }
                        let payload_canon = if target_is_literal_ref {
                            canon.as_deref().or(resolved_runtime_ref.as_deref())
                        } else {
                            canon.as_deref()
                        };
                        return build_wait_payload(
                            &mut wait_client,
                            true,
                            false,
                            None,
                            payload_canon,
                            &verified_named_refs,
                            &mut changes,
                            &mut changes_bytes,
                            &mut changes_truncated,
                        );
                    }
                    Ok(None) => {
                        return build_wait_payload(
                            &mut wait_client,
                            false,
                            true,
                            None,
                            resolved_runtime_ref.as_deref(),
                            &verified_named_refs,
                            &mut changes,
                            &mut changes_bytes,
                            &mut changes_truncated,
                        );
                    }
                    Ok(Some((false, canon))) => {
                        if !target_is_literal_ref {
                            if let Some(ref c) = canon {
                                verified_named_refs.insert(c.clone());
                            }
                            resolved_runtime_ref = canon;
                        }
                    }
                    Err(e) => {
                        let unsub_id = next_req_id();
                        unobserve_within_budget(&mut wait_client, unsub_id, deadline);
                        return Err(e);
                    }
                }
                continue;
            }
            // When waiting on an `expect` predicate in the tail window, check the predicate
            // without returning early on false; keep waiting for events or rechecks until
            // the actual deadline expires.
            if let (Some(r), Some(exp)) = (expect_selector.as_deref(), expected.as_ref())
                && rem <= PREDICATE_RESERVE
            {
                let id = next_req_id();
                match check_expect(&mut wait_client, id, r, exp, deadline) {
                    Ok(Some((true, canon))) => {
                        if !target_is_literal_ref && let Some(ref c) = canon {
                            verified_named_refs.insert(c.clone());
                        }
                        let unsub_id = next_req_id();
                        if !unobserve_within_budget(&mut wait_client, unsub_id, deadline) {
                            changes_truncated = true;
                        }
                        let payload_canon = if target_is_literal_ref {
                            canon.as_deref().or(resolved_runtime_ref.as_deref())
                        } else {
                            canon.as_deref()
                        };
                        return build_wait_payload(
                            &mut wait_client,
                            true,
                            false,
                            None,
                            payload_canon,
                            &verified_named_refs,
                            &mut changes,
                            &mut changes_bytes,
                            &mut changes_truncated,
                        );
                    }
                    Ok(None) => {
                        return build_wait_payload(
                            &mut wait_client,
                            false,
                            true,
                            None,
                            resolved_runtime_ref.as_deref(),
                            &verified_named_refs,
                            &mut changes,
                            &mut changes_bytes,
                            &mut changes_truncated,
                        );
                    }
                    Ok(Some((false, canon))) => {
                        if !target_is_literal_ref {
                            if let Some(ref c) = canon {
                                verified_named_refs.insert(c.clone());
                            }
                            resolved_runtime_ref = canon;
                        }
                        let Some(tail_rem) = remaining_budget(deadline) else {
                            return build_wait_payload(
                                &mut wait_client,
                                false,
                                true,
                                None,
                                resolved_runtime_ref.as_deref(),
                                &verified_named_refs,
                                &mut changes,
                                &mut changes_bytes,
                                &mut changes_truncated,
                            );
                        };
                        let poll_slice = tail_rem.min(Duration::from_millis(5));
                        match wait_client.read_event_until(Instant::now() + poll_slice) {
                            Ok(ev) if ev.subscription_id == sub_id => {
                                let matches_exact_canon = match (
                                    resolved_runtime_ref.as_deref(),
                                    target_ref.as_deref(),
                                ) {
                                    (Some(canon_ref), _) => ev.data.r#ref == canon_ref,
                                    (None, None) => true,
                                    (None, Some(raw_target)) => {
                                        !target_is_literal_ref
                                            && matches_change_target(&ev.data, raw_target)
                                    }
                                };
                                if matches_exact_canon {
                                    push_wait_change(
                                        &mut changes,
                                        &mut changes_bytes,
                                        &mut changes_truncated,
                                        ev.data,
                                    );
                                } else if !target_is_literal_ref
                                    && let Some(raw_target) = target_ref.as_deref()
                                    && matches_change_target(&ev.data, raw_target)
                                {
                                    // A different ref matched by metadata (e.g. control remounted
                                    // OR an ID-matched control emitted while a label-matched
                                    // control holds canonical resolution): re-resolve canonically
                                    // before retaining so the wrong control never enters `changes`.
                                    let recheck_id = next_req_id();
                                    match check_expect(
                                        &mut wait_client,
                                        recheck_id,
                                        r,
                                        exp,
                                        deadline,
                                    ) {
                                        Ok(Some((is_ok, new_canon))) => {
                                            let prev_verified_tail =
                                                verified_named_refs.contains(&ev.data.r#ref);
                                            if let Some(ref c) = new_canon {
                                                verified_named_refs.insert(c.clone());
                                            }
                                            resolved_runtime_ref = new_canon.clone();
                                            let is_canon_event = match new_canon.as_deref() {
                                                Some(c) => c == ev.data.r#ref || prev_verified_tail,
                                                // Remounted control emitted a matching event and
                                                // unmounted before canonical recheck: retain by
                                                // emit-time metadata (already verified above).
                                                None => true,
                                            };
                                            if is_canon_event {
                                                push_wait_change(
                                                    &mut changes,
                                                    &mut changes_bytes,
                                                    &mut changes_truncated,
                                                    ev.data.clone(),
                                                );
                                            }
                                            if is_ok {
                                                let unsub_id = next_req_id();
                                                if !unobserve_within_budget(
                                                    &mut wait_client,
                                                    unsub_id,
                                                    deadline,
                                                ) {
                                                    changes_truncated = true;
                                                }
                                                let payload_canon = if target_is_literal_ref {
                                                    new_canon
                                                        .as_deref()
                                                        .or(resolved_runtime_ref.as_deref())
                                                } else {
                                                    new_canon.as_deref()
                                                };
                                                let singular_change = match new_canon.as_deref() {
                                                    Some(c) => {
                                                        (c == ev.data.r#ref).then_some(ev.data)
                                                    }
                                                    None => is_canon_event.then_some(ev.data),
                                                };
                                                return build_wait_payload(
                                                    &mut wait_client,
                                                    true,
                                                    false,
                                                    singular_change,
                                                    payload_canon,
                                                    &verified_named_refs,
                                                    &mut changes,
                                                    &mut changes_bytes,
                                                    &mut changes_truncated,
                                                );
                                            }
                                        }
                                        Ok(None) => {
                                            // Deadline expired before canonical verification of
                                            // this candidate remount event could complete.
                                            changes_truncated = true;
                                        }
                                        Err(e) => {
                                            let unsub_id = next_req_id();
                                            unobserve_within_budget(
                                                &mut wait_client,
                                                unsub_id,
                                                deadline,
                                            );
                                            return Err(e);
                                        }
                                    }
                                }
                            }
                            Ok(_) => {}
                            Err(err)
                                if matches!(
                                    err.kind(),
                                    io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut
                                ) => {}
                            Err(err) => {
                                let unsub_id = next_req_id();
                                unobserve_within_budget(&mut wait_client, unsub_id, deadline);
                                return Err(format!(
                                    "IPC `observe` stream failed while waiting: {err}"
                                ));
                            }
                        }
                        continue;
                    }
                    Err(e) => {
                        let unsub_id = next_req_id();
                        unobserve_within_budget(&mut wait_client, unsub_id, deadline);
                        return Err(e);
                    }
                }
            }
            let now = Instant::now();
            let slice_deadline = if expected.is_some() {
                let tail_start = deadline
                    .checked_sub(PREDICATE_RESERVE)
                    .unwrap_or(deadline)
                    .max(now + Duration::from_millis(1));
                next_predicate_poll.min(tail_start).min(deadline)
            } else {
                now + rem.min(Duration::from_millis(100))
            };
            match wait_client.read_event_until(slice_deadline) {
                Ok(ev) => {
                    if ev.subscription_id != sub_id {
                        continue;
                    }
                    if Instant::now() > deadline {
                        return build_wait_payload(
                            &mut wait_client,
                            false,
                            true,
                            None,
                            resolved_runtime_ref.as_deref(),
                            &verified_named_refs,
                            &mut changes,
                            &mut changes_bytes,
                            &mut changes_truncated,
                        );
                    }
                    let change_data = ev.data;
                    let matches_target = match (
                        target_is_literal_ref,
                        resolved_runtime_ref.as_deref(),
                        target_ref.as_deref(),
                    ) {
                        (true, Some(canon), _) => change_data.r#ref == canon,
                        (false, Some(canon), Some(raw_target)) => {
                            change_data.r#ref == canon
                                || matches_change_target(&change_data, raw_target)
                        }
                        (_, None, None) => true,
                        (_, None, Some(raw_target)) => {
                            matches_change_target(&change_data, raw_target)
                        }
                        _ => true,
                    };
                    if !matches_target {
                        continue;
                    }
                    if let (Some(r), Some(exp)) = (expect_selector.as_deref(), expected.as_ref()) {
                        let id = next_req_id();
                        match check_expect(&mut wait_client, id, r, exp, deadline) {
                            Ok(Some((true, canon_ref))) => {
                                if !target_is_literal_ref && let Some(ref c) = canon_ref {
                                    verified_named_refs.insert(c.clone());
                                }
                                let event_matches_canon = match canon_ref.as_deref() {
                                    Some(canon) => {
                                        change_data.r#ref == canon
                                            || (!target_is_literal_ref
                                                && verified_named_refs.contains(&change_data.r#ref)
                                                && target_ref.as_deref().is_some_and(|raw| {
                                                    matches_change_target(&change_data, raw)
                                                }))
                                    }
                                    // For absence predicates (e.g. `expect: { "visible": false }`)
                                    // where the target emitted a final event and unmounted before
                                    // the check, retain the triggering event if it matches the
                                    // pinned ref or emit-time named selector metadata.
                                    None if target_is_literal_ref => {
                                        resolved_runtime_ref.as_deref()
                                            == Some(change_data.r#ref.as_str())
                                    }
                                    None => target_ref.as_deref().is_some_and(|raw| {
                                        matches_change_target(&change_data, raw)
                                    }),
                                };
                                let unsub_id = next_req_id();
                                if !unobserve_within_budget(&mut wait_client, unsub_id, deadline) {
                                    changes_truncated = true;
                                }
                                let payload_canon = if target_is_literal_ref {
                                    canon_ref.as_deref().or(resolved_runtime_ref.as_deref())
                                } else {
                                    canon_ref.as_deref()
                                };
                                if event_matches_canon {
                                    push_wait_change(
                                        &mut changes,
                                        &mut changes_bytes,
                                        &mut changes_truncated,
                                        change_data.clone(),
                                    );
                                    let singular_change = match canon_ref.as_deref() {
                                        Some(c) => (c == change_data.r#ref).then_some(change_data),
                                        None => Some(change_data),
                                    };
                                    return build_wait_payload(
                                        &mut wait_client,
                                        true,
                                        false,
                                        singular_change,
                                        payload_canon,
                                        &verified_named_refs,
                                        &mut changes,
                                        &mut changes_bytes,
                                        &mut changes_truncated,
                                    );
                                }
                                return build_wait_payload(
                                    &mut wait_client,
                                    true,
                                    false,
                                    None,
                                    payload_canon,
                                    &verified_named_refs,
                                    &mut changes,
                                    &mut changes_bytes,
                                    &mut changes_truncated,
                                );
                            }
                            Ok(None) => {
                                if target_is_literal_ref
                                    || target_ref.is_none()
                                    || resolved_runtime_ref.as_deref()
                                        == Some(change_data.r#ref.as_str())
                                {
                                    push_wait_change(
                                        &mut changes,
                                        &mut changes_bytes,
                                        &mut changes_truncated,
                                        change_data,
                                    );
                                }
                                return build_wait_payload(
                                    &mut wait_client,
                                    false,
                                    true,
                                    None,
                                    resolved_runtime_ref.as_deref(),
                                    &verified_named_refs,
                                    &mut changes,
                                    &mut changes_bytes,
                                    &mut changes_truncated,
                                );
                            }
                            Ok(Some((false, canon_ref))) => {
                                if !target_is_literal_ref {
                                    if let Some(ref c) = canon_ref {
                                        verified_named_refs.insert(c.clone());
                                    }
                                    resolved_runtime_ref = canon_ref.clone();
                                }
                                let retain_event = match canon_ref.as_deref() {
                                    Some(canon) => {
                                        change_data.r#ref == canon
                                            || (!target_is_literal_ref
                                                && verified_named_refs.contains(&change_data.r#ref)
                                                && target_ref.as_deref().is_some_and(|raw| {
                                                    matches_change_target(&change_data, raw)
                                                }))
                                    }
                                    // If the target emitted a matching event and unmounted
                                    // before the follow-up `expect` check, retain the event in
                                    // `changes` (both for pinned literal refs and for named
                                    // selectors whose metadata matched at emit time) without
                                    // marking the predicate satisfied.
                                    None if target_is_literal_ref => {
                                        resolved_runtime_ref.as_deref()
                                            == Some(change_data.r#ref.as_str())
                                    }
                                    None => target_ref.as_deref().is_some_and(|raw| {
                                        matches_change_target(&change_data, raw)
                                    }),
                                };
                                if retain_event {
                                    push_wait_change(
                                        &mut changes,
                                        &mut changes_bytes,
                                        &mut changes_truncated,
                                        change_data.clone(),
                                    );
                                }
                            }
                            Err(err) => {
                                let unsub_id = next_req_id();
                                unobserve_within_budget(&mut wait_client, unsub_id, deadline);
                                return Err(err);
                            }
                        }
                    } else if matches_target {
                        // For named selectors, always re-verify canonical resolution before
                        // accepting an event so newly mounted duplicate labels are caught as
                        // ambiguous and renamed/unmounted targets are rejected.
                        if !target_is_literal_ref && let Some(raw_target) = target_ref.as_deref() {
                            let resolve_id = next_req_id();
                            match wait_client.send_until(
                                &IpcRequest::new(
                                    resolve_id,
                                    "act",
                                    json!({
                                        "steps": [{
                                            "ref": raw_target,
                                            "action": "expect",
                                            "args": [{ "visible": true }]
                                        }]
                                    }),
                                ),
                                deadline,
                            ) {
                                Ok(resp) if resp.ok => {
                                    let step_res = resp
                                        .result
                                        .as_ref()
                                        .and_then(|v| v.get("results"))
                                        .and_then(Value::as_array)
                                        .and_then(|arr| arr.first());
                                    let err_code = step_res
                                        .and_then(|s| s.get("error"))
                                        .and_then(Value::as_str);
                                    if err_code == Some("ambiguous") {
                                        let detail = step_res
                                            .and_then(|s| s.get("detail"))
                                            .and_then(Value::as_str)
                                            .unwrap_or("multiple controls matched target");
                                        let unsub_id = next_req_id();
                                        unobserve_within_budget(
                                            &mut wait_client,
                                            unsub_id,
                                            deadline,
                                        );
                                        return Err(format!(
                                            "Ambiguous `nsh_wait` target `{raw_target}`: {detail}"
                                        ));
                                    }
                                    if err_code == Some("not-found") {
                                        // Accept an event after the control unmounted/closed ONLY
                                        // when the event itself matched the named selector at
                                        // emit time (so both already-resolved and late-mounted
                                        // controls that emit and immediately unmount succeed,
                                        // while renamed controls whose label no longer matches
                                        // `raw_target` are rejected).
                                        if !matches_change_target(&change_data, raw_target) {
                                            resolved_runtime_ref = None;
                                            continue;
                                        }
                                    } else {
                                        match step_res
                                            .and_then(|s| s.get("ref"))
                                            .and_then(Value::as_str)
                                            .filter(|r| is_runtime_ref(r))
                                        {
                                            Some(canon_ref) => {
                                                let prev_verified_match = verified_named_refs
                                                    .contains(&change_data.r#ref)
                                                    && matches_change_target(
                                                        &change_data,
                                                        raw_target,
                                                    );
                                                verified_named_refs.insert(canon_ref.to_string());
                                                resolved_runtime_ref = Some(canon_ref.to_string());
                                                if change_data.r#ref != canon_ref {
                                                    if !prev_verified_match {
                                                        continue;
                                                    }
                                                    // Only accept a prior verified ref when it
                                                    // genuinely unmounted/remounted (NOT while it
                                                    // is still live and shadowed by a higher-precedence
                                                    // canonical match like a newly mounted label).
                                                    let live_id = next_req_id();
                                                    let old_is_absent = wait_client
                                                        .send_until(
                                                            &IpcRequest::new(
                                                                live_id,
                                                                "act",
                                                                json!({
                                                                    "steps": [{
                                                                        "ref": &change_data.r#ref,
                                                                        "action": "expect",
                                                                        "args": [{ "visible": false }]
                                                                    }]
                                                                }),
                                                            ),
                                                            deadline,
                                                        )
                                                        .ok()
                                                        .is_some_and(|r| {
                                                            r.ok && r
                                                                .result
                                                                .as_ref()
                                                                .and_then(|v| v.get("ok"))
                                                                .and_then(Value::as_bool)
                                                                == Some(true)
                                                        });
                                                    if !old_is_absent {
                                                        verified_named_refs
                                                            .remove(&change_data.r#ref);
                                                        continue;
                                                    }
                                                }
                                            }
                                            None => {
                                                resolved_runtime_ref = None;
                                                continue;
                                            }
                                        }
                                    }
                                }
                                Ok(_) => {
                                    continue;
                                }
                                Err(err)
                                    if matches!(
                                        err.kind(),
                                        io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut
                                    ) =>
                                {
                                    return build_wait_payload(
                                        &mut wait_client,
                                        false,
                                        true,
                                        None,
                                        resolved_runtime_ref.as_deref(),
                                        &verified_named_refs,
                                        &mut changes,
                                        &mut changes_bytes,
                                        &mut changes_truncated,
                                    );
                                }
                                Err(err) => {
                                    let unsub_id = next_req_id();
                                    unobserve_within_budget(&mut wait_client, unsub_id, deadline);
                                    return Err(format!("IPC target resolution failed: {err}"));
                                }
                            }
                        }
                        push_wait_change(
                            &mut changes,
                            &mut changes_bytes,
                            &mut changes_truncated,
                            change_data.clone(),
                        );
                        let unsub_id = next_req_id();
                        if !unobserve_within_budget(&mut wait_client, unsub_id, deadline) {
                            changes_truncated = true;
                        }
                        return build_wait_payload(
                            &mut wait_client,
                            true,
                            false,
                            Some(change_data),
                            resolved_runtime_ref.as_deref(),
                            &verified_named_refs,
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
                    // Idle read slice ended; top of loop handles the scheduled predicate poll
                    // and tail window without double-polling.
                    continue;
                }
                Err(err) => {
                    let unsub_id = next_req_id();
                    unobserve_within_budget(&mut wait_client, unsub_id, deadline);
                    return Err(format!("IPC `observe` stream failed while waiting: {err}"));
                }
            }
        }
    }

    fn handle_tool_call(&mut self, req_id: Value, params: &Value) -> Value {
        let Some(tool_name) = params.get("name").and_then(Value::as_str) else {
            return jsonrpc_error(req_id, -32602, "Missing `params.name`");
        };
        let arguments = params
            .get("arguments")
            .cloned()
            .filter(|v| !v.is_null())
            .unwrap_or_else(|| json!({}));

        let outcome = if tool_name == "nsh_wait" {
            self.handle_wait(arguments)
        } else {
            let ipc_method = match tool_name {
                "nsh_ping" => "ping",
                "nsh_snapshot" => "snapshot",
                "nsh_query" => "query",
                "nsh_act" => "act",
                unknown => {
                    return jsonrpc_error(req_id, -32602, &format!("Unknown MCP tool `{unknown}`"));
                }
            };
            self.call_ipc(ipc_method, arguments)
        };

        match outcome {
            Ok(result) => {
                let text =
                    serde_json::to_string_pretty(&result).unwrap_or_else(|_| result.to_string());
                jsonrpc_ok(
                    req_id,
                    json!({
                        "content": [{ "type": "text", "text": text }],
                        "isError": false
                    }),
                )
            }
            Err(err_text) => jsonrpc_ok(
                req_id,
                json!({
                    "content": [{ "type": "text", "text": err_text }],
                    "isError": true
                }),
            ),
        }
    }

    /// Runs the blocking newline-delimited MCP JSON-RPC 2.0 loop until EOF.
    pub fn run_stdio<R: BufRead, W: Write>(
        &mut self,
        reader: &mut R,
        writer: &mut W,
    ) -> io::Result<()> {
        let mut line = String::new();
        loop {
            line.clear();
            let n = reader.read_line(&mut line)?;
            if n == 0 {
                break;
            }
            let trimmed = line.trim();
            if trimmed.is_empty() {
                continue;
            }
            let reply = match serde_json::from_str::<Value>(trimmed) {
                Ok(val) => self.handle_message(val),
                Err(err) => Some(jsonrpc_error(
                    Value::Null,
                    -32700,
                    &format!("Parse error: {err}"),
                )),
            };
            if let Some(resp) = reply {
                let encoded = serde_json::to_string(&resp)
                    .map_err(|err| io::Error::new(io::ErrorKind::InvalidData, err))?;
                writer.write_all(encoded.as_bytes())?;
                writer.write_all(b"\n")?;
                writer.flush()?;
            }
        }
        Ok(())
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

fn jsonrpc_ok(id: Value, result: Value) -> Value {
    json!({
        "jsonrpc": "2.0",
        "id": id,
        "result": result
    })
}

fn jsonrpc_error(id: Value, code: i64, message: &str) -> Value {
    json!({
        "jsonrpc": "2.0",
        "id": id,
        "error": {
            "code": code,
            "message": message
        }
    })
}
