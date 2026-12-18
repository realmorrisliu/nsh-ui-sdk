#![forbid(unsafe_code)]

use std::fs::{self, DirBuilder, OpenOptions, Permissions};
use std::io::{self, Write};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{DirBuilderExt, FileTypeExt, MetadataExt, OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::client::IpcClient;
use super::discovery::{DiscoveredSocket, app_socket_path};
use super::unix_ffi::{current_euid, register_atexit};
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

/// Standard `app.json` discovery manifest written alongside a live `0o600` same-UID
/// `control.sock` so external agents can attach to human-launched NSH apps by default.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AppDiscoveryManifest {
    pub protocol: String,
    pub app: String,
    pub pid: u32,
    #[serde(
        default,
        rename = "instanceId",
        skip_serializing_if = "Option::is_none"
    )]
    pub instance_id: Option<String>,
    #[serde(rename = "socketPath")]
    pub socket_path: PathBuf,
    #[serde(rename = "startedAtMs")]
    pub started_at_ms: u64,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub capabilities: Vec<String>,
}

impl AppDiscoveryManifest {
    /// Builds a manifest for the current process pointing at `socket_path`.
    pub fn for_current_process(
        app: impl Into<String>,
        socket_path: impl Into<PathBuf>,
        instance_id: Option<String>,
    ) -> Self {
        let ping = PingResult::current_rust();
        let started_at_ms = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_millis() as u64)
            .unwrap_or(0);
        Self {
            protocol: PROTOCOL_VERSION.to_string(),
            app: app.into(),
            pid: std::process::id(),
            instance_id: instance_id.filter(|s| !s.trim().is_empty()),
            socket_path: socket_path.into(),
            started_at_ms,
            capabilities: ping.capabilities,
        }
    }
}

fn sanitize_app_slug(app: &str) -> Option<String> {
    let slug: String = app
        .trim()
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_')
        .map(|c| c.to_ascii_lowercase())
        .collect();
    (!slug.is_empty()).then_some(slug)
}

/// Returns the per-user application data directory for `app`:
/// - macOS: `~/Library/Application Support/<app>`
/// - Other Unix: `$XDG_STATE_HOME/<app>` (or `~/.local/state/<app>`)
pub fn app_data_dir(app: &str) -> Option<PathBuf> {
    let slug = sanitize_app_slug(app)?;
    let home = std::env::var_os("HOME")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)?;
    #[cfg(target_os = "macos")]
    {
        Some(home.join("Library").join("Application Support").join(slug))
    }
    #[cfg(not(target_os = "macos"))]
    {
        let state_base = std::env::var_os("XDG_STATE_HOME")
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
            .unwrap_or_else(|| home.join(".local").join("state"));
        Some(state_base.join(slug))
    }
}

/// Returns the conventional `app.json` discovery manifest path for `app`
/// (`<app_data_dir>/<app>/app.json`).
pub fn app_manifest_path(app: &str) -> Option<PathBuf> {
    app_data_dir(app).map(|dir| dir.join("app.json"))
}

/// Returns the conventional `control.sock` path for `app` (`<app_data_dir>/<app>/control.sock`)
/// when it fits within the OS `sockaddr_un.sun_path` limit, falling back to
/// [`app_socket_path`] otherwise.
pub fn app_control_socket_path(app: &str) -> PathBuf {
    if let Some(dir) = app_data_dir(app) {
        let candidate = dir.join("control.sock");
        if candidate.as_os_str().as_bytes().len() <= MAX_UNIX_SOCKET_PATH_BYTES {
            return candidate;
        }
    }
    app_socket_path(app)
}

struct RegisteredManifest {
    token: u64,
    path: PathBuf,
    pid: u32,
    instance_id: Option<String>,
}

static EXIT_MANIFESTS: OnceLock<Mutex<(u64, Vec<RegisteredManifest>)>> = OnceLock::new();
static MANIFEST_ATEXIT_INSTALLED: OnceLock<()> = OnceLock::new();
static TMP_NONCE: AtomicU64 = AtomicU64::new(1);

fn remove_manifest_if_owned(path: &Path, expected_pid: u32, expected_instance: Option<&str>) {
    let Ok(bytes) = fs::read(path) else {
        return;
    };
    let Ok(parsed) = serde_json::from_slice::<AppDiscoveryManifest>(&bytes) else {
        return;
    };
    if parsed.pid == expected_pid && parsed.instance_id.as_deref() == expected_instance {
        let _ = fs::remove_file(path);
    }
}

extern "C" fn unlink_registered_manifests_at_exit() {
    let Some(lock) = EXIT_MANIFESTS.get() else {
        return;
    };
    let entries = {
        let Ok(mut guard) = lock.try_lock() else {
            return;
        };
        std::mem::take(&mut guard.1)
    };
    for entry in entries {
        remove_manifest_if_owned(&entry.path, entry.pid, entry.instance_id.as_deref());
    }
}

/// RAII guard for a written `app.json` discovery manifest that removes the file
/// on drop and on normal process exit (`atexit`), only if the on-disk manifest
/// still belongs to the same `(pid, instance_id)`.
pub struct AppManifestGuard {
    token: u64,
    path: PathBuf,
    pid: u32,
    instance_id: Option<String>,
    active: bool,
}

impl AppManifestGuard {
    /// Returns the filesystem path of the managed `app.json` manifest.
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Removes the manifest immediately if it still matches this instance's `(pid, instance_id)`.
    pub fn remove_now(&mut self) {
        if !self.active {
            return;
        }
        self.active = false;
        if let Some(lock) = EXIT_MANIFESTS.get() {
            let mut guard = lock.lock().unwrap_or_else(|e| e.into_inner());
            guard.1.retain(|entry| entry.token != self.token);
        }
        remove_manifest_if_owned(&self.path, self.pid, self.instance_id.as_deref());
    }
}

impl Drop for AppManifestGuard {
    fn drop(&mut self) {
        self.remove_now();
    }
}

/// Atomically writes `manifest` to `path` with `0o600` permissions (creating parent
/// directories with `0o700` if needed) and returns an [`AppManifestGuard`] that
/// cleans it up on drop or process exit.
pub fn write_app_manifest(
    path: impl Into<PathBuf>,
    manifest: &AppDiscoveryManifest,
) -> io::Result<AppManifestGuard> {
    let path = path.into();
    let Some(parent) = path.parent() else {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            format!("manifest path has no parent directory: {}", path.display()),
        ));
    };

    let mut dir_builder = DirBuilder::new();
    dir_builder.recursive(true).mode(0o700);
    dir_builder.create(parent)?;

    let bytes = serde_json::to_vec_pretty(manifest)
        .map_err(|err| io::Error::new(io::ErrorKind::InvalidData, err))?;

    let base_name = path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("app.json");
    let pid = std::process::id();
    let mut created: Option<(PathBuf, fs::File)> = None;
    for _ in 0..32 {
        let nonce = TMP_NONCE.fetch_add(1, Ordering::Relaxed);
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let candidate = parent.join(format!(".{base_name}.tmp.{pid}.{nanos:x}.{nonce:x}"));
        match OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&candidate)
        {
            Ok(file) => {
                created = Some((candidate, file));
                break;
            }
            Err(err) if err.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(err) => return Err(err),
        }
    }
    let (tmp_path, mut file) = created.ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::AlreadyExists,
            format!(
                "failed to create unique temp manifest in {}",
                parent.display()
            ),
        )
    })?;
    if let Err(err) = file.write_all(&bytes).and_then(|()| file.sync_all()) {
        drop(file);
        let _ = fs::remove_file(&tmp_path);
        return Err(err);
    }
    drop(file);
    let _ = fs::set_permissions(&tmp_path, Permissions::from_mode(0o600));
    if let Err(err) = fs::rename(&tmp_path, &path) {
        let _ = fs::remove_file(&tmp_path);
        return Err(err);
    }

    let lock = EXIT_MANIFESTS.get_or_init(|| Mutex::new((1, Vec::new())));
    MANIFEST_ATEXIT_INSTALLED.get_or_init(|| {
        register_atexit(unlink_registered_manifests_at_exit);
    });
    let token = {
        let mut guard = lock.lock().unwrap_or_else(|e| e.into_inner());
        let token = guard.0;
        guard.0 = guard.0.saturating_add(1);
        guard.1.push(RegisteredManifest {
            token,
            path: path.clone(),
            pid: manifest.pid,
            instance_id: manifest.instance_id.clone(),
        });
        token
    };

    Ok(AppManifestGuard {
        token,
        path,
        pid: manifest.pid,
        instance_id: manifest.instance_id.clone(),
        active: true,
    })
}

/// Reads an `app.json` manifest at `manifest_path`, verifies the referenced Unix
/// socket is owned by the current effective UID, and probes it with `ping` within
/// `probe_timeout` to confirm liveness and `(pid, instance_id)` identity.
///
/// Returns `None` if the manifest is missing, malformed, stale, or unresponsive.
pub fn discover_app_manifest_in(
    manifest_path: &Path,
    probe_timeout: Duration,
) -> Option<DiscoveredSocket> {
    let bytes = fs::read(manifest_path).ok()?;
    let manifest: AppDiscoveryManifest = serde_json::from_slice(&bytes).ok()?;
    if manifest.protocol != PROTOCOL_VERSION {
        return None;
    }
    let meta = fs::symlink_metadata(&manifest.socket_path).ok()?;
    if !meta.file_type().is_socket() || meta.uid() != current_euid() {
        return None;
    }
    let deadline = Instant::now() + probe_timeout;
    let mut client = IpcClient::connect_until(&manifest.socket_path, deadline).ok()?;
    let req = IpcRequest::new(IpcId::Number(1), "ping", json!({}));
    let resp = client.send_until(&req, deadline).ok()?;
    if !resp.ok {
        return None;
    }
    let ping: PingResult = serde_json::from_value(resp.result.unwrap_or(Value::Null)).ok()?;
    if ping.protocol != PROTOCOL_VERSION || ping.pid != manifest.pid {
        return None;
    }
    if let (Some(expected), Some(actual)) =
        (manifest.instance_id.as_deref(), ping.instance_id.as_deref())
        && expected != actual
    {
        return None;
    }
    let app_advertised = ping.app.is_some();
    let app = ping.app.or_else(|| {
        let trimmed = manifest.app.trim();
        (!trimmed.is_empty()).then(|| trimmed.to_string())
    });
    Some(DiscoveredSocket {
        path: manifest.socket_path,
        app,
        app_advertised,
        pid: Some(ping.pid),
        windows: ping.windows,
    })
}

/// Discovers a live `nsh-agent/0.3` socket from the conventional `app.json`
/// manifest at `<app_data_dir>/<app>/app.json`.
pub fn discover_app_manifest(app: &str, probe_timeout: Duration) -> Option<DiscoveredSocket> {
    let manifest_path = app_manifest_path(app)?;
    discover_app_manifest_in(&manifest_path, probe_timeout)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ipc::IpcServer;
    use crate::registry::AgentRegistry;

    #[test]
    fn app_manifest_roundtrip_verifies_liveness_and_cleans_up_safely() {
        let tmp_dir =
            std::env::temp_dir().join(format!("nsh-manifest-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&tmp_dir);
        fs::create_dir_all(&tmp_dir).expect("create temp dir");

        let sock_path = tmp_dir.join("control.sock");
        let manifest_path = tmp_dir.join("app.json");

        let registry = AgentRegistry::new();
        registry.set_app_name("cadio");
        let server = IpcServer::bind(&sock_path, registry.clone()).expect("bind ipc server");

        let manifest = AppDiscoveryManifest::for_current_process(
            "cadio",
            &sock_path,
            Some(registry.wire_instance_id()),
        );
        let guard = write_app_manifest(&manifest_path, &manifest).expect("write manifest");
        assert!(manifest_path.exists());

        let mode = fs::metadata(&manifest_path)
            .expect("manifest metadata")
            .permissions()
            .mode()
            & 0o777;
        assert_eq!(mode, 0o600);

        let discovered = discover_app_manifest_in(&manifest_path, Duration::from_secs(2))
            .expect("live manifest should discover running server");
        assert_eq!(discovered.path, sock_path);
        assert_eq!(discovered.app.as_deref(), Some("cadio"));
        assert_eq!(discovered.pid, Some(std::process::id()));

        // Stale/mismatched instance_id must not match.
        let mut stale = manifest.clone();
        stale.instance_id = Some("other-instance".to_string());
        let stale_path = tmp_dir.join("stale.json");
        let _stale_guard = write_app_manifest(&stale_path, &stale).expect("write stale");
        assert!(discover_app_manifest_in(&stale_path, Duration::from_millis(500)).is_none());

        drop(guard);
        assert!(!manifest_path.exists());

        server.shutdown();
        let _ = fs::remove_dir_all(&tmp_dir);
    }
}
