#![forbid(unsafe_code)]

use std::fs::{self, Permissions};
use std::io::{self, BufRead, BufReader, Read, Write};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{FileTypeExt, MetadataExt, PermissionsExt};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use super::dispatch::CommandCatalogBackend;
use super::session::IpcSession;
use super::unix_ffi::{register_atexit, verify_same_uid};
use super::{
    AllowPolicy, CONNECTION_READ_POLL_TIMEOUT, CONNECTION_WRITE_TIMEOUT, ChannelPolicy,
    DEFAULT_IDLE_TIMEOUT, IpcDispatcher, MAX_CONCURRENT_CONNECTIONS,
};
use crate::catalog::{CommandCatalog, CommandExecutor};
use crate::registry::AgentRegistry;
use crate::wire::{IpcRequest, IpcResponse};

pub(super) enum ServerBackend {
    Direct {
        registry: AgentRegistry,
        allow: Option<AllowPolicy>,
        command_catalog: Option<CommandCatalogBackend>,
        policy: ChannelPolicy,
    },
    Dispatched {
        registry: Option<AgentRegistry>,
        dispatcher: IpcDispatcher,
        policy: ChannelPolicy,
    },
}

struct RegisteredSocket {
    token: u64,
    path: PathBuf,
    dev: u64,
    ino: u64,
}

static EXIT_SOCKETS: OnceLock<Mutex<(u64, Vec<RegisteredSocket>)>> = OnceLock::new();
static ATEXIT_INSTALLED: OnceLock<()> = OnceLock::new();

fn unlink_if_same_inode(path: &Path, expected_dev: u64, expected_ino: u64) {
    if let Ok(meta) = fs::symlink_metadata(path)
        && meta.file_type().is_socket()
        && meta.dev() == expected_dev
        && meta.ino() == expected_ino
    {
        let _ = fs::remove_file(path);
    }
}

extern "C" fn unlink_registered_sockets_at_exit() {
    let Some(lock) = EXIT_SOCKETS.get() else {
        return;
    };
    let entries = {
        let Ok(mut guard) = lock.try_lock() else {
            return;
        };
        std::mem::take(&mut guard.1)
    };
    for entry in entries {
        unlink_if_same_inode(&entry.path, entry.dev, entry.ino);
    }
}

/// RAII cleanup handle for a bound Unix domain socket that also unlinks on
/// normal process exit (`atexit`), guarded by `(dev, ino)` equality so an
/// older instance can never delete a replacement socket bound by a newer one.
pub struct SocketCleanupGuard {
    token: u64,
    path: PathBuf,
    dev: u64,
    ino: u64,
    active: bool,
}

impl SocketCleanupGuard {
    /// Deregisters exit cleanup and unlinks the socket now if its `(dev, ino)`
    /// still matches what was registered.
    pub fn unlink_now(&mut self) {
        if !self.active {
            return;
        }
        self.active = false;
        if let Some(lock) = EXIT_SOCKETS.get() {
            let mut guard = lock.lock().unwrap_or_else(|e| e.into_inner());
            guard.1.retain(|entry| entry.token != self.token);
        }
        unlink_if_same_inode(&self.path, self.dev, self.ino);
    }
}

impl Drop for SocketCleanupGuard {
    fn drop(&mut self) {
        self.unlink_now();
    }
}

/// Registers an already-bound Unix domain socket at `path` for automatic
/// `(dev, ino)`-verified cleanup both when the returned [`SocketCleanupGuard`]
/// drops and when the process terminates normally (`atexit`).
pub fn register_socket_cleanup(path: impl Into<PathBuf>) -> io::Result<SocketCleanupGuard> {
    let path = path.into();
    let meta = fs::symlink_metadata(&path)?;
    if !meta.file_type().is_socket() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            format!("Path is not a Unix socket: {}", path.display()),
        ));
    }
    let dev = meta.dev();
    let ino = meta.ino();

    let lock = EXIT_SOCKETS.get_or_init(|| Mutex::new((1, Vec::new())));
    ATEXIT_INSTALLED.get_or_init(|| {
        register_atexit(unlink_registered_sockets_at_exit);
    });

    let token = {
        let mut guard = lock.lock().unwrap_or_else(|e| e.into_inner());
        let token = guard.0;
        guard.0 = guard.0.saturating_add(1);
        guard.1.push(RegisteredSocket {
            token,
            path: path.clone(),
            dev,
            ino,
        });
        token
    };

    Ok(SocketCleanupGuard {
        token,
        path,
        dev,
        ino,
        active: true,
    })
}

/// Registers an already-bound Unix domain socket at `path` to be unlinked when
/// the current process exits normally (`atexit`), verified by `(dev, ino)`.
pub fn register_process_exit_socket_cleanup(path: impl Into<PathBuf>) -> io::Result<()> {
    let guard = register_socket_cleanup(path)?;
    std::mem::forget(guard);
    Ok(())
}

/// NDJSON Unix Domain Socket server implementing `nsh-agent/0.3`.
///
/// The socket is created with `0o600` (owner read/write only) permissions, verifies
/// peer effective UID on every accepted connection, bounds concurrent connections,
/// and automatically shuts down and unlinks when dropped or at normal process exit.
pub struct IpcServer {
    path: PathBuf,
    shutdown: Arc<AtomicBool>,
    active_connections: Arc<AtomicUsize>,
    accept_thread: Option<JoinHandle<()>>,
    cleanup_guard: Option<SocketCleanupGuard>,
}

impl IpcServer {
    /// Binds a Unix socket server directly backed by `registry` with fail-closed `confirm` policy.
    pub fn bind(path: impl Into<PathBuf>, registry: AgentRegistry) -> io::Result<Self> {
        Self::bind_with_policy(path, registry, None, ChannelPolicy::AllowAll)
    }

    /// Binds a Unix socket server backed by `registry` with a host-side `allow` policy callback.
    pub fn bind_with_allow(
        path: impl Into<PathBuf>,
        registry: AgentRegistry,
        allow: AllowPolicy,
    ) -> io::Result<Self> {
        Self::bind_with_policy(path, registry, Some(allow), ChannelPolicy::AllowAll)
    }

    /// Binds a Unix socket server directly backed by `registry` with an optional host-side `allow`
    /// callback and a [`ChannelPolicy`] filtering `ping`/`snapshot`/`query`/`act`/`observe`.
    pub fn bind_with_policy(
        path: impl Into<PathBuf>,
        registry: AgentRegistry,
        allow: Option<AllowPolicy>,
        policy: ChannelPolicy,
    ) -> io::Result<Self> {
        Self::bind_backend(
            path.into(),
            Arc::new(ServerBackend::Direct {
                registry,
                allow,
                command_catalog: None,
                policy,
            }),
        )
    }

    /// Binds a Unix socket server backed by `registry` and an optional domain [`CommandCatalog`]
    /// and [`CommandExecutor`], advertising `"commandCatalog": true` on `ping` and serving
    /// `command.catalog` and `command.exec` alongside UI controls.
    pub fn bind_with_command_catalog(
        path: impl Into<PathBuf>,
        registry: AgentRegistry,
        catalog: Arc<dyn CommandCatalog>,
        executor: Arc<dyn CommandExecutor>,
    ) -> io::Result<Self> {
        Self::bind_backend(
            path.into(),
            Arc::new(ServerBackend::Direct {
                registry,
                allow: None,
                command_catalog: Some(CommandCatalogBackend::new(catalog, executor)),
                policy: ChannelPolicy::AllowAll,
            }),
        )
    }

    /// Binds a Unix socket server backed by `registry`, a host-side `allow` policy, and a
    /// domain [`CommandCatalog`] + [`CommandExecutor`].
    pub fn bind_with_allow_and_command_catalog(
        path: impl Into<PathBuf>,
        registry: AgentRegistry,
        allow: AllowPolicy,
        catalog: Arc<dyn CommandCatalog>,
        executor: Arc<dyn CommandExecutor>,
    ) -> io::Result<Self> {
        Self::bind_backend(
            path.into(),
            Arc::new(ServerBackend::Direct {
                registry,
                allow: Some(allow),
                command_catalog: Some(CommandCatalogBackend::new(catalog, executor)),
                policy: ChannelPolicy::AllowAll,
            }),
        )
    }

    /// Binds a Unix socket server that marshals every incoming [`IpcRequest`] through `dispatcher`.
    ///
    /// Useful for NSH Rust applications that marshal requests onto the UI engine thread.
    pub fn bind_with_dispatcher<F>(path: impl Into<PathBuf>, dispatcher: F) -> io::Result<Self>
    where
        F: Fn(IpcRequest) -> IpcResponse + Send + Sync + 'static,
    {
        Self::bind_backend(
            path.into(),
            Arc::new(ServerBackend::Dispatched {
                registry: None,
                dispatcher: Arc::new(dispatcher),
                policy: ChannelPolicy::AllowAll,
            }),
        )
    }

    /// Binds a Unix socket server that marshals `ping`/`snapshot`/`query`/`act` through
    /// `dispatcher` while handling streaming `observe`/`unobserve` subscriptions via `registry`.
    pub fn bind_with_registry_and_dispatcher<F>(
        path: impl Into<PathBuf>,
        registry: AgentRegistry,
        dispatcher: F,
    ) -> io::Result<Self>
    where
        F: Fn(IpcRequest) -> IpcResponse + Send + Sync + 'static,
    {
        Self::bind_with_registry_policy_and_dispatcher(
            path,
            registry,
            ChannelPolicy::AllowAll,
            dispatcher,
        )
    }

    /// Binds a Unix socket server that marshals `ping`/`snapshot`/`query`/`act` through
    /// `dispatcher` while handling streaming `observe`/`unobserve` subscriptions via `registry`
    /// filtered by `policy`.
    pub fn bind_with_registry_policy_and_dispatcher<F>(
        path: impl Into<PathBuf>,
        registry: AgentRegistry,
        policy: ChannelPolicy,
        dispatcher: F,
    ) -> io::Result<Self>
    where
        F: Fn(IpcRequest) -> IpcResponse + Send + Sync + 'static,
    {
        Self::bind_backend(
            path.into(),
            Arc::new(ServerBackend::Dispatched {
                registry: Some(registry),
                dispatcher: Arc::new(dispatcher),
                policy,
            }),
        )
    }

    fn bind_backend(path: PathBuf, backend: Arc<ServerBackend>) -> io::Result<Self> {
        if let Ok(meta) = fs::symlink_metadata(&path) {
            if meta.file_type().is_socket() {
                if UnixStream::connect(&path).is_ok() {
                    return Err(io::Error::new(
                        io::ErrorKind::AddrInUse,
                        format!("Unix socket is already active: {}", path.display()),
                    ));
                }
            } else {
                return Err(io::Error::new(
                    io::ErrorKind::AlreadyExists,
                    format!("Refusing to overwrite non-socket file: {}", path.display()),
                ));
            }
        }

        let listener = bind_socket_0600(&path)?;
        let cleanup_guard = register_socket_cleanup(&path)?;

        let shutdown = Arc::new(AtomicBool::new(false));
        let active_connections = Arc::new(AtomicUsize::new(0));
        let shutdown_flag = Arc::clone(&shutdown);
        let active_flag = Arc::clone(&active_connections);
        let accept_thread = thread::Builder::new()
            .name("nsh-agent-ipc-accept".to_string())
            .spawn(move || {
                accept_loop(listener, backend, shutdown_flag, active_flag);
            })?;

        Ok(Self {
            path,
            shutdown,
            active_connections,
            accept_thread: Some(accept_thread),
            cleanup_guard: Some(cleanup_guard),
        })
    }

    /// Returns the filesystem path of the bound Unix socket.
    pub fn socket_path(&self) -> &Path {
        &self.path
    }

    /// Stops accepting new connections, signals active handlers to exit, joins the
    /// accept thread, and removes the socket file.
    pub fn shutdown(mut self) {
        self.stop_inner();
    }

    fn stop_inner(&mut self) {
        if !self.shutdown.swap(true, Ordering::SeqCst) {
            // Wake the blocking `accept()` call cleanly.
            let _ = UnixStream::connect(&self.path);
        }
        if let Some(handle) = self.accept_thread.take() {
            let _ = handle.join();
        }
        let deadline = Instant::now() + Duration::from_secs(1);
        while self.active_connections.load(Ordering::SeqCst) > 0 && Instant::now() < deadline {
            thread::sleep(Duration::from_millis(10));
        }
        if let Some(mut guard) = self.cleanup_guard.take() {
            guard.unlink_now();
        }
    }
}

impl Drop for IpcServer {
    fn drop(&mut self) {
        self.stop_inner();
    }
}

static BIND_TMP_SEQ: AtomicU64 = AtomicU64::new(1);

/// Binds a Unix socket with `0o600` permissions before publishing it at `path` via
/// atomic sibling rename whenever the sibling path fits within `SUN_LEN` (103 bytes),
/// avoiding any window where `path` exists with default process `umask` permissions.
fn bind_socket_0600(path: &Path) -> io::Result<UnixListener> {
    let seq = BIND_TMP_SEQ.fetch_add(1, Ordering::Relaxed);
    let tmp_candidate = path.parent().and_then(|parent| {
        let name = path.file_name()?.to_string_lossy();
        let candidate = parent.join(format!(".{name}.tmp.{}.{seq}", std::process::id()));
        (candidate.as_os_str().as_bytes().len() < 103).then_some(candidate)
    });

    if let Some(tmp_path) = tmp_candidate {
        let listener = UnixListener::bind(&tmp_path)?;
        if let Err(err) = fs::set_permissions(&tmp_path, Permissions::from_mode(0o600)) {
            let _ = fs::remove_file(&tmp_path);
            return Err(err);
        }
        if let Err(err) = fs::rename(&tmp_path, path) {
            let _ = fs::remove_file(&tmp_path);
            return Err(err);
        }
        return Ok(listener);
    }

    if let Ok(meta) = fs::symlink_metadata(path)
        && meta.file_type().is_socket()
    {
        fs::remove_file(path)?;
    }
    let listener = UnixListener::bind(path)?;
    if let Err(err) = fs::set_permissions(path, Permissions::from_mode(0o600)) {
        let _ = fs::remove_file(path);
        return Err(err);
    }
    Ok(listener)
}

struct ConnectionCounterGuard(Arc<AtomicUsize>);

impl Drop for ConnectionCounterGuard {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::SeqCst);
    }
}

fn try_acquire_connection_slot(counter: &Arc<AtomicUsize>) -> Option<ConnectionCounterGuard> {
    let mut cur = counter.load(Ordering::SeqCst);
    loop {
        if cur >= MAX_CONCURRENT_CONNECTIONS {
            return None;
        }
        match counter.compare_exchange_weak(cur, cur + 1, Ordering::SeqCst, Ordering::SeqCst) {
            Ok(_) => return Some(ConnectionCounterGuard(Arc::clone(counter))),
            Err(observed) => cur = observed,
        }
    }
}

fn accept_loop(
    listener: UnixListener,
    backend: Arc<ServerBackend>,
    shutdown: Arc<AtomicBool>,
    active_connections: Arc<AtomicUsize>,
) {
    for incoming in listener.incoming() {
        if shutdown.load(Ordering::SeqCst) {
            break;
        }
        match incoming {
            Ok(stream) => {
                if shutdown.load(Ordering::SeqCst) {
                    break;
                }
                if !verify_same_uid(&stream) {
                    continue;
                }
                let Some(conn_guard) = try_acquire_connection_slot(&active_connections) else {
                    continue;
                };
                let backend = Arc::clone(&backend);
                let shutdown = Arc::clone(&shutdown);
                let _ = thread::Builder::new()
                    .name("nsh-agent-ipc-conn".to_string())
                    .spawn(move || {
                        let _guard = conn_guard;
                        handle_connection(stream, backend, shutdown);
                    });
            }
            Err(err) if err.kind() == io::ErrorKind::Interrupted => continue,
            Err(_) => {
                if shutdown.load(Ordering::SeqCst) {
                    break;
                }
            }
        }
    }
}

pub(super) enum LineRead {
    Eof,
    Line(String),
    TooLong,
}

pub(super) fn read_bounded_line_into<R: BufRead>(
    reader: &mut R,
    buf: &mut Vec<u8>,
    max_bytes: usize,
) -> io::Result<LineRead> {
    loop {
        let remaining = (max_bytes + 1).saturating_sub(buf.len());
        if remaining == 0 {
            buf.clear();
            return Ok(LineRead::TooLong);
        }
        let mut limited = reader.take(remaining as u64);
        let n = limited.read_until(b'\n', buf)?;
        if n == 0 {
            if buf.is_empty() {
                return Ok(LineRead::Eof);
            }
            break;
        }
        if buf.len() > max_bytes {
            buf.clear();
            return Ok(LineRead::TooLong);
        }
        if buf.ends_with(b"\n") {
            break;
        }
    }
    while matches!(buf.last(), Some(b'\n' | b'\r')) {
        buf.pop();
    }
    let bytes = std::mem::take(buf);
    String::from_utf8(bytes)
        .map(LineRead::Line)
        .map_err(|err| io::Error::new(io::ErrorKind::InvalidData, err))
}

pub(super) fn write_json_line<W: Write>(
    writer: &Arc<Mutex<W>>,
    value: &impl serde::Serialize,
) -> io::Result<()> {
    let mut bytes =
        serde_json::to_vec(value).map_err(|err| io::Error::new(io::ErrorKind::InvalidData, err))?;
    bytes.push(b'\n');
    let mut stream = writer.lock().unwrap_or_else(|e| e.into_inner());
    stream.write_all(&bytes)?;
    stream.flush()
}

fn handle_connection(stream: UnixStream, backend: Arc<ServerBackend>, shutdown: Arc<AtomicBool>) {
    let _ = stream.set_read_timeout(Some(CONNECTION_READ_POLL_TIMEOUT));
    let _ = stream.set_write_timeout(Some(CONNECTION_WRITE_TIMEOUT));
    let Ok(writer_stream) = stream.try_clone() else {
        return;
    };
    let writer = Arc::new(Mutex::new(writer_stream));
    let mut reader = BufReader::new(stream);
    let mut session = IpcSession::from_backend(writer, backend);
    let _ = session.run_connection_inner(&mut reader, Some(&shutdown), Some(DEFAULT_IDLE_TIMEOUT));
}
