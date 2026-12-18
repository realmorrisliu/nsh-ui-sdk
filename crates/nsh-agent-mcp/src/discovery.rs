//! Live Unix socket discovery and `--app` / `--socket` resolution for `nsh-agent-mcp`.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use nsh_ui_agent::ipc::{
    DiscoveredSocket, app_socket_prefix_in, default_discovery_dirs, default_socket_dir,
    default_socket_path, discover_sockets_in_checked, discover_sockets_in_until_checked,
};

use crate::{DISCOVERY_PROBE_TIMEOUT, ENV_SOCKET_PATH};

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

pub(crate) fn infer_app_from_socket_filename(socket_path: &Path) -> Option<String> {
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

pub(crate) fn app_identity_matches(
    advertised_app: Option<&str>,
    socket_path: &Path,
    expected_app: &str,
) -> bool {
    if let Some(advertised) = advertised_app {
        // Explicit `ping.app` metadata uses exact case-insensitive equality only.
        return advertised.eq_ignore_ascii_case(expected_app);
    }
    // Filename-inferred identity (when `ping.app` is omitted) compares the full encoded
    // filename prefix (excluding `-<pid>`) so distinct app names like `foo` and
    // `nsh-agent-foo` never collide.
    if let Some(stem) = socket_path.file_stem().and_then(|s| s.to_str()) {
        let stem_without_pid = if let Some((prefix, suffix)) = stem.rsplit_once('-')
            && !prefix.is_empty()
            && !suffix.is_empty()
            && suffix.bytes().all(|b| b.is_ascii_digit())
        {
            prefix
        } else {
            stem
        };
        if let Some(parent) = socket_path.parent() {
            let expected_prefix = app_socket_prefix_in(parent, expected_app);
            if stem_without_pid.eq_ignore_ascii_case(&expected_prefix) {
                return true;
            }
        }
        let expected_full = format!("nsh-agent-{}", normalize_app_slug(expected_app));
        if stem_without_pid.eq_ignore_ascii_case(&expected_full) {
            return true;
        }
    }
    conventional_app_control_socket(expected_app).as_deref() == Some(socket_path)
}
pub(crate) fn discover_sockets_for_dir_checked(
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

pub(crate) fn resolve_socket_path_bounded(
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
