#![forbid(unsafe_code)]

use std::fs::{self, DirBuilder, Permissions};
use std::io;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{DirBuilderExt, FileTypeExt, MetadataExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use super::client::IpcClient;
use super::unix_ffi::current_euid;
use crate::types::PROTOCOL_VERSION;
use crate::wire::{IpcId, IpcRequest, PingResult};

#[cfg(any(
    target_os = "macos",
    target_os = "ios",
    target_os = "freebsd",
    target_os = "openbsd",
    target_os = "netbsd",
    target_os = "dragonfly"
))]
const MAX_UNIX_SOCKET_PATH_BYTES: usize = 103;
#[cfg(not(any(
    target_os = "macos",
    target_os = "ios",
    target_os = "freebsd",
    target_os = "openbsd",
    target_os = "netbsd",
    target_os = "dragonfly"
)))]
const MAX_UNIX_SOCKET_PATH_BYTES: usize = 107;

fn try_private_socket_dir(candidate: PathBuf, euid: u32, max_dir_len: usize) -> Option<PathBuf> {
    if candidate.as_os_str().len() > max_dir_len {
        return None;
    }
    let mut builder = DirBuilder::new();
    builder.recursive(true).mode(0o700);
    if builder.create(&candidate).is_ok()
        && let Ok(meta) = fs::symlink_metadata(&candidate)
        && meta.file_type().is_dir()
        && meta.uid() == euid
    {
        let _ = fs::set_permissions(&candidate, Permissions::from_mode(0o700));
        return Some(candidate);
    }
    None
}

/// Returns the per-user directory used for `nsh-agent/0.3` Unix domain sockets:
/// `$XDG_RUNTIME_DIR` if set, otherwise a `0o700` per-UID subdirectory under
/// `$TMPDIR` / `std::env::temp_dir()`.
pub fn default_socket_dir() -> PathBuf {
    // Reserve space for `/nsh-agent-4294967295.sock` (26 bytes) so `default_socket_path()`
    // and bounded `app_socket_path()` (whose hash prefix scales to `max_prefix_len`) always
    // fit within the OS `sockaddr_un.sun_path` limit without skipping valid `XDG_RUNTIME_DIR`.
    const MAX_DIR_LEN: usize = MAX_UNIX_SOCKET_PATH_BYTES - 26;

    let euid = current_euid();
    if let Some(runtime_dir) = std::env::var_os("XDG_RUNTIME_DIR").filter(|v| !v.is_empty()) {
        let p = PathBuf::from(runtime_dir);
        if p.as_os_str().len() <= MAX_DIR_LEN {
            return p;
        }
    }

    let base = std::env::var_os("TMPDIR")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(std::env::temp_dir);
    if let Some(dir) = try_private_socket_dir(
        base.join(format!("nsh-agent-uid-{euid}")),
        euid,
        MAX_DIR_LEN,
    ) {
        return dir;
    }
    if let Some(dir) = try_private_socket_dir(
        PathBuf::from(format!("/tmp/nsh-uid-{euid}")),
        euid,
        MAX_DIR_LEN,
    ) {
        return dir;
    }
    if base.as_os_str().len() <= MAX_DIR_LEN {
        base
    } else {
        PathBuf::from("/tmp")
    }
}

/// Returns the default Unix socket path per `nsh-agent/0.3` §3.1:
/// `<default_socket_dir>/nsh-agent-<pid>.sock`.
pub fn default_socket_path() -> PathBuf {
    default_socket_dir().join(format!("nsh-agent-{}.sock", std::process::id()))
}

fn normalize_socket_dir(dir: &Path) -> PathBuf {
    use std::ffi::OsStr;
    let bytes = dir.as_os_str().as_bytes();
    let trimmed = match bytes.iter().rposition(|&b| b != b'/') {
        Some(idx) => &bytes[..=idx],
        None if !bytes.is_empty() => &bytes[..1],
        None => bytes,
    };
    PathBuf::from(OsStr::from_bytes(trimmed))
}

/// Computes the sanitized, `SUN_LEN`-bounded socket filename prefix for `app` inside `dir`
/// (shared between [`app_socket_path`] and app discovery so shortened hash-suffixed names
/// match the original app name even when optional `ping.app` is omitted).
pub fn app_socket_prefix_in(dir: &Path, app: &str) -> String {
    let dir = normalize_socket_dir(dir);
    let sanitized: String = app
        .trim()
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                c.to_ascii_lowercase()
            } else {
                '-'
            }
        })
        .collect();
    let prefix = if sanitized.is_empty() {
        "nsh-agent".to_string()
    } else {
        format!("nsh-agent-{sanitized}")
    };
    // Reserve space for `-4294967295.sock` (16 bytes) and measure the normalized directory
    // so `XDG_RUNTIME_DIR=/tmp/foo/` and `socket_path.parent() == /tmp/foo` compute the
    // exact same prefix length budget and final joined path length.
    const MAX_PID_SUFFIX_LEN: usize = 16;
    let dir_len = dir.as_os_str().as_bytes().len();
    let sep_len = usize::from(dir_len > 0 && dir.as_os_str().as_bytes() != b"/");
    let max_prefix_len =
        MAX_UNIX_SOCKET_PATH_BYTES.saturating_sub(dir_len + sep_len + MAX_PID_SUFFIX_LEN);
    if prefix.len() <= max_prefix_len {
        prefix
    } else {
        // Stable FNV-1a 32-bit suffix so long app names always fit within `SUN_LEN`
        // without colliding in `dir` while preserving the `nsh-agent-` namespace prefix.
        let mut h: u32 = 0x811c_9dc5;
        for b in prefix.as_bytes() {
            h ^= u32::from(*b);
            h = h.wrapping_mul(0x0100_0193);
        }
        let hash_suffix = format!("-{h:08x}");
        let keep = max_prefix_len.saturating_sub(hash_suffix.len());
        if keep >= "nsh-agent".len() {
            let trimmed = prefix[..keep].trim_end_matches('-');
            if trimmed.starts_with("nsh-agent") {
                format!("{trimmed}{hash_suffix}")
            } else {
                format!("nsh-agent{hash_suffix}")
            }
        } else if max_prefix_len >= "nsh-agent".len() {
            let hash_hex = format!("{h:08x}");
            let suffix_keep = max_prefix_len.saturating_sub("nsh-agent-".len());
            if suffix_keep > 0 {
                format!("nsh-agent-{}", &hash_hex[..suffix_keep.min(8)])
            } else {
                "nsh-agent".to_string()
            }
        } else {
            let hash_hex = format!("{h:08x}");
            hash_hex[..max_prefix_len.min(8)].to_string()
        }
    }
}

/// Returns the socket directory used by [`app_socket_path`], choosing [`default_socket_dir`]
/// when it leaves enough room in `sockaddr_un.sun_path` for `/nsh-agent-<8hex>-<pid>.sock`
/// (preserving an app identifier in the filename) and falling back to a shorter private dir
/// otherwise.
pub fn app_socket_dir() -> PathBuf {
    const MAX_APP_DIR_LEN: usize = MAX_UNIX_SOCKET_PATH_BYTES - 35;
    let default_dir = normalize_socket_dir(&default_socket_dir());
    if default_dir.as_os_str().as_bytes().len() <= MAX_APP_DIR_LEN {
        return default_dir;
    }
    let euid = current_euid();
    if let Some(dir) = try_private_socket_dir(
        PathBuf::from(format!("/tmp/nsh-uid-{euid}")),
        euid,
        MAX_APP_DIR_LEN,
    ) {
        return dir;
    }
    PathBuf::from("/tmp")
}

/// Returns the ordered set of default directories scanned for automatic socket discovery
/// (`default_socket_dir()` plus `app_socket_dir()` when a long `XDG_RUNTIME_DIR` caused
/// named app sockets to fall back to a shorter private directory).
pub fn default_discovery_dirs() -> Vec<PathBuf> {
    let default_dir = normalize_socket_dir(&default_socket_dir());
    let app_dir = app_socket_dir();
    if app_dir == default_dir {
        vec![default_dir]
    } else {
        vec![default_dir, app_dir]
    }
}

/// Returns a convention-based Unix socket path for a named application:
/// `<app_socket_dir>/nsh-agent-<sanitized_app>-<pid>.sock` (bounded to fit `SUN_LEN`
/// while preserving an app identifier).
pub fn app_socket_path(app: &str) -> PathBuf {
    let dir = app_socket_dir();
    let bounded_prefix = app_socket_prefix_in(&dir, app);
    dir.join(format!("{bounded_prefix}-{}.sock", std::process::id()))
}

/// Live `nsh-agent/0.3` Unix domain socket discovered by probing a socket directory.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct DiscoveredSocket {
    pub path: PathBuf,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub app: Option<String>,
    /// True when `app` was explicitly advertised in `ping.app` rather than inferred from filename.
    #[serde(skip)]
    pub app_advertised: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pid: Option<u32>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub windows: Vec<String>,
}

fn is_nsh_socket_filename(path: &Path) -> bool {
    let Some(stem) = path.file_stem().and_then(|s| s.to_str()) else {
        return false;
    };
    stem.eq_ignore_ascii_case("nsh-agent") || stem.starts_with("nsh-agent-")
}

fn infer_app_from_filename(path: &Path) -> Option<String> {
    let stem = path.file_stem()?.to_str()?;
    if stem.is_empty() {
        return None;
    }
    let without_pid = if let Some((prefix, suffix)) = stem.rsplit_once('-')
        && !prefix.is_empty()
        && !suffix.is_empty()
        && suffix.bytes().all(|b| b.is_ascii_digit())
    {
        prefix
    } else {
        stem
    };
    if without_pid.eq_ignore_ascii_case("nsh-agent") {
        return None;
    }
    let stripped = without_pid
        .strip_prefix("nsh-agent-")
        .unwrap_or(without_pid);
    if stripped.is_empty() {
        None
    } else {
        Some(stripped.to_string())
    }
}

/// Scans `dir` for live `nsh-agent/0.3` `.sock` Unix domain sockets by sending a
/// short-timeout `ping` probe to each candidate, skipping stale or unresponsive files.
pub fn discover_sockets_in(dir: &Path, probe_timeout: Duration) -> Vec<DiscoveredSocket> {
    discover_sockets_in_bounded(dir, probe_timeout, None).0
}

/// Scans `dir` for live `nsh-agent/0.3` sockets while enforcing a single overall `deadline`
/// across all candidate probes (stopping immediately once `deadline` expires).
pub fn discover_sockets_in_until(dir: &Path, deadline: Instant) -> Vec<DiscoveredSocket> {
    discover_sockets_in_until_checked(dir, deadline).0
}

/// Scans `dir` for live `nsh-agent/0.3` sockets within `deadline`, returning
/// Scans `dir` for live `nsh-agent/0.3` sockets using `per_probe_timeout` per candidate
/// and returns `(discovered, scan_complete)`. When `scan_complete` is `false`, at least
/// one candidate socket timed out during probing so uniqueness cannot be assumed.
pub fn discover_sockets_in_checked(
    dir: &Path,
    per_probe_timeout: Duration,
) -> (Vec<DiscoveredSocket>, bool) {
    discover_sockets_in_bounded(dir, per_probe_timeout, None)
}

/// `(discovered, scan_complete)`. When `scan_complete` is `false`, `deadline` expired
/// before all candidate entries were probed so uniqueness cannot be assumed.
pub fn discover_sockets_in_until_checked(
    dir: &Path,
    deadline: Instant,
) -> (Vec<DiscoveredSocket>, bool) {
    discover_sockets_in_bounded(dir, Duration::from_millis(300), Some(deadline))
}

fn discover_sockets_in_bounded(
    dir: &Path,
    per_probe_timeout: Duration,
    overall_deadline: Option<Instant>,
) -> (Vec<DiscoveredSocket>, bool) {
    let Ok(entries) = fs::read_dir(dir) else {
        return (Vec::new(), true);
    };
    let mut found = Vec::new();
    let mut complete = true;
    let mut candidate_paths: Vec<PathBuf> = Vec::new();
    for entry in entries.flatten() {
        if overall_deadline.is_some_and(|dl| Instant::now() >= dl) {
            complete = false;
            break;
        }
        let path = entry.path();
        if path.extension().and_then(|e| e.to_str()) != Some("sock") {
            continue;
        }
        // Require the NSH socket naming convention (`nsh-agent.sock`, `nsh-agent-<pid>.sock`,
        // or `<app>-<pid>.sock`) for automatic directory discovery so unrelated daemon sockets
        // in shared runtime directories (e.g. `XDG_RUNTIME_DIR`) are never probed and every
        // eligible candidate participates equally in timeout/uniqueness checks. Custom paths
        // remain directly accessible via `--socket <path>` / `NSH_AGENT_SOCKET`.
        if !is_nsh_socket_filename(&path) {
            continue;
        }
        let Ok(meta) = fs::symlink_metadata(&path) else {
            continue;
        };
        if !meta.file_type().is_socket() || meta.uid() != current_euid() {
            continue;
        }
        candidate_paths.push(path);
    }
    candidate_paths.sort();

    for path in candidate_paths {
        let now = Instant::now();
        let deadline = match overall_deadline {
            Some(dl) => {
                if now >= dl {
                    complete = false;
                    break;
                }
                (now + per_probe_timeout).min(dl)
            }
            None => now + per_probe_timeout,
        };
        let req = IpcRequest::new(IpcId::Number(1), "ping", json!({}));
        let mut client = match IpcClient::connect_until(&path, deadline) {
            Ok(c) => c,
            Err(err) => {
                // Any timed-out eligible NSH socket probe leaves uniqueness unresolved.
                if matches!(
                    err.kind(),
                    io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut
                ) {
                    complete = false;
                }
                if overall_deadline.is_some_and(|dl| Instant::now() >= dl) {
                    complete = false;
                    break;
                }
                continue;
            }
        };
        let resp = match client.send_until(&req, deadline) {
            Ok(r) => r,
            Err(err) => {
                if matches!(
                    err.kind(),
                    io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut
                ) {
                    complete = false;
                }
                if overall_deadline.is_some_and(|dl| Instant::now() >= dl) {
                    complete = false;
                    break;
                }
                continue;
            }
        };
        if !resp.ok {
            continue;
        }
        let ping: Result<PingResult, _> =
            serde_json::from_value(resp.result.unwrap_or(Value::Null));
        let Ok(ping) = ping else {
            continue;
        };
        if ping.protocol != PROTOCOL_VERSION {
            continue;
        }
        let app_advertised = ping.app.is_some();
        let app = ping.app.or_else(|| infer_app_from_filename(&path));
        found.push(DiscoveredSocket {
            path,
            app,
            app_advertised,
            pid: Some(ping.pid),
            windows: ping.windows,
        });
    }
    found.sort_by(|a, b| {
        a.app
            .cmp(&b.app)
            .then_with(|| a.pid.cmp(&b.pid))
            .then_with(|| a.path.cmp(&b.path))
    });
    (found, complete)
}

/// Scans [`default_discovery_dirs()`] for live `nsh-agent/0.3` Unix domain sockets.
pub fn discover_sockets(probe_timeout: Duration) -> Vec<DiscoveredSocket> {
    let mut found = Vec::new();
    let mut seen_paths = std::collections::HashSet::<PathBuf>::new();
    for dir in default_discovery_dirs() {
        for sock in discover_sockets_in(&dir, probe_timeout) {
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
    found
}
