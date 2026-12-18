//! Command-line argument parsing for `nsh-agent-mcp`.

use std::path::PathBuf;
use std::time::{Duration, Instant};

use nsh_ui_agent::ipc::{default_socket_dir, default_socket_path};

use crate::discovery::{
    discover_sockets_for_dir_checked, infer_app_from_socket_filename, resolve_socket_path_bounded,
};
use crate::{DEFAULT_TIMEOUT, ENV_SOCKET_PATH};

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
