use std::collections::{HashMap, VecDeque};
use std::fs::{self, Permissions};
use std::io::{self, BufRead, BufReader, Read, Write};
use std::os::unix::fs::{FileTypeExt, PermissionsExt};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::Duration;

use serde_json::{Value, json};

use crate::guard::AgentActionRequest;
use crate::registry::{AgentRegistry, ObserveGuard};
use crate::types::{AgentQueryOptions, AgentSnapshotOptions, ObserveOptions};
pub use crate::wire::{
    ActParams, ActResult, IpcError, IpcEvent, IpcId, IpcRequest, IpcResponse, ObserveResult,
    PingResult, SnapshotResult, UnobserveParams, UnobserveResult,
};

/// Maximum NDJSON line size accepted by the IPC server and client (1 MiB).
pub const MAX_LINE_BYTES: usize = 1024 * 1024;

/// Thread-safe request dispatcher callback (e.g. for marshaling onto an NSH engine thread).
pub type IpcDispatcher = Arc<dyn Fn(IpcRequest) -> IpcResponse + Send + Sync>;

/// Thread-safe host authorization policy for IPC `act` requests.
pub type AllowPolicy = Arc<dyn Fn(&AgentActionRequest) -> bool + Send + Sync>;

/// Returns the default Unix socket path per `nsh-agent/0.2` §3.1:
/// `$XDG_RUNTIME_DIR/nsh-agent-<pid>.sock`, falling back to `$TMPDIR` or `std::env::temp_dir()`.
pub fn default_socket_path() -> PathBuf {
    let dir = std::env::var_os("XDG_RUNTIME_DIR")
        .filter(|v| !v.is_empty())
        .or_else(|| std::env::var_os("TMPDIR").filter(|v| !v.is_empty()))
        .map(PathBuf::from)
        .unwrap_or_else(std::env::temp_dir);
    dir.join(format!("nsh-agent-{}.sock", std::process::id()))
}

/// Dispatches a non-streaming `nsh-agent/0.2` [`IpcRequest`] (`ping`, `snapshot`, `query`, `act`)
/// against `registry`.
///
/// `confirm`-gated actions remain fail-closed when `allow` is `None`.
pub fn dispatch_request(
    registry: &AgentRegistry,
    req: &IpcRequest,
    allow: Option<&dyn Fn(&AgentActionRequest) -> bool>,
) -> IpcResponse {
    match req.method.as_str() {
        "ping" => match serde_json::to_value(PingResult::current_rust()) {
            Ok(val) => IpcResponse::ok(req.id.clone(), val),
            Err(err) => IpcResponse::err(req.id.clone(), "internal-error", err.to_string()),
        },
        "snapshot" => {
            let params: AgentSnapshotOptions = match serde_json::from_value(req.params.clone()) {
                Ok(p) => p,
                Err(err) => {
                    return IpcResponse::err(
                        req.id.clone(),
                        "invalid-request",
                        format!("Invalid snapshot params: {err}"),
                    );
                }
            };
            let components = registry.snapshot(&params);
            match serde_json::to_value(SnapshotResult { components }) {
                Ok(val) => IpcResponse::ok(req.id.clone(), val),
                Err(err) => IpcResponse::err(req.id.clone(), "internal-error", err.to_string()),
            }
        }
        "query" => {
            let params: AgentQueryOptions = match serde_json::from_value(req.params.clone()) {
                Ok(p) => p,
                Err(err) => {
                    return IpcResponse::err(
                        req.id.clone(),
                        "invalid-request",
                        format!("Invalid query params: {err}"),
                    );
                }
            };
            let result = registry.query(&params);
            match serde_json::to_value(result) {
                Ok(val) => IpcResponse::ok(req.id.clone(), val),
                Err(err) => IpcResponse::err(req.id.clone(), "internal-error", err.to_string()),
            }
        }
        "act" => {
            let params: ActParams = match serde_json::from_value(req.params.clone()) {
                Ok(p) => p,
                Err(err) => {
                    return IpcResponse::err(
                        req.id.clone(),
                        "invalid-request",
                        format!("Invalid act params: {err}"),
                    );
                }
            };
            let results = registry.act(&params.steps, allow);
            match serde_json::to_value(ActResult { results }) {
                Ok(val) => IpcResponse::ok(req.id.clone(), val),
                Err(err) => IpcResponse::err(req.id.clone(), "internal-error", err.to_string()),
            }
        }
        other => IpcResponse::err(
            req.id.clone(),
            "unknown-method",
            format!("Unknown method: {other}"),
        ),
    }
}

enum ServerBackend {
    Direct {
        registry: AgentRegistry,
        allow: Option<AllowPolicy>,
    },
    Dispatched {
        registry: Option<AgentRegistry>,
        dispatcher: IpcDispatcher,
    },
}

/// NDJSON Unix Domain Socket server implementing `nsh-agent/0.2` §3.
///
/// The socket is created with `0o600` (owner read/write only) permissions and
/// automatically shut down and unlinked when dropped.
pub struct IpcServer {
    path: PathBuf,
    shutdown: Arc<AtomicBool>,
    accept_thread: Option<JoinHandle<()>>,
}

impl IpcServer {
    /// Binds a Unix socket server directly backed by `registry` with fail-closed `confirm` policy.
    pub fn bind(path: impl Into<PathBuf>, registry: AgentRegistry) -> io::Result<Self> {
        Self::bind_backend(
            path.into(),
            Arc::new(ServerBackend::Direct {
                registry,
                allow: None,
            }),
        )
    }

    /// Binds a Unix socket server backed by `registry` with a host-side `allow` policy callback.
    pub fn bind_with_allow(
        path: impl Into<PathBuf>,
        registry: AgentRegistry,
        allow: AllowPolicy,
    ) -> io::Result<Self> {
        Self::bind_backend(
            path.into(),
            Arc::new(ServerBackend::Direct {
                registry,
                allow: Some(allow),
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
        Self::bind_backend(
            path.into(),
            Arc::new(ServerBackend::Dispatched {
                registry: Some(registry),
                dispatcher: Arc::new(dispatcher),
            }),
        )
    }

    fn bind_backend(path: PathBuf, backend: Arc<ServerBackend>) -> io::Result<Self> {
        if let Ok(meta) = fs::symlink_metadata(&path) {
            if meta.file_type().is_socket() {
                let _ = fs::remove_file(&path);
            } else {
                return Err(io::Error::new(
                    io::ErrorKind::AlreadyExists,
                    format!("Refusing to overwrite non-socket file: {}", path.display()),
                ));
            }
        }

        let listener = UnixListener::bind(&path)?;
        if let Err(err) = fs::set_permissions(&path, Permissions::from_mode(0o600)) {
            let _ = fs::remove_file(&path);
            return Err(err);
        }

        let shutdown = Arc::new(AtomicBool::new(false));
        let shutdown_flag = Arc::clone(&shutdown);
        let accept_thread = thread::Builder::new()
            .name("nsh-agent-ipc-accept".to_string())
            .spawn(move || {
                accept_loop(listener, backend, shutdown_flag);
            })?;

        Ok(Self {
            path,
            shutdown,
            accept_thread: Some(accept_thread),
        })
    }

    /// Returns the filesystem path of the bound Unix socket.
    pub fn socket_path(&self) -> &Path {
        &self.path
    }

    /// Stops accepting new connections, joins the accept thread, and removes the socket file.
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
        let _ = fs::remove_file(&self.path);
    }
}

impl Drop for IpcServer {
    fn drop(&mut self) {
        self.stop_inner();
    }
}

fn accept_loop(listener: UnixListener, backend: Arc<ServerBackend>, shutdown: Arc<AtomicBool>) {
    for incoming in listener.incoming() {
        if shutdown.load(Ordering::SeqCst) {
            break;
        }
        match incoming {
            Ok(stream) => {
                if shutdown.load(Ordering::SeqCst) {
                    break;
                }
                let backend = Arc::clone(&backend);
                let _ = thread::Builder::new()
                    .name("nsh-agent-ipc-conn".to_string())
                    .spawn(move || {
                        handle_connection(stream, backend);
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

enum LineRead {
    Eof,
    Line(String),
    TooLong,
}

fn read_bounded_line_into<R: BufRead>(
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

fn read_bounded_line<R: BufRead>(reader: &mut R, max_bytes: usize) -> io::Result<LineRead> {
    let mut buf = Vec::new();
    read_bounded_line_into(reader, &mut buf, max_bytes)
}

fn write_json_line<W: Write>(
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

/// Reusable per-connection `nsh-agent/0.2` NDJSON session manager.
///
/// Tracks streaming `observe`/`unobserve` subscriptions (automatically dropping all
/// [`ObserveGuard`] handles when the session ends), dispatches `ping`/`snapshot`/`query`/`act`
/// directly or via an engine-thread dispatcher, and handles read-timeout survival while
/// subscriptions are active.
///
/// Designed both for standalone [`IpcServer`] connections and for apps multiplexing
/// `nsh-agent/0.2` frames onto an existing Unix domain socket alongside legacy protocols.
pub struct IpcSession<W: Write + Send + 'static = UnixStream> {
    writer: Arc<Mutex<W>>,
    backend: Arc<ServerBackend>,
    subscriptions: HashMap<String, ObserveGuard>,
    next_sub_num: u64,
}

impl<W: Write + Send + 'static> IpcSession<W> {
    /// Creates a session backed directly by `registry` with fail-closed `confirm` policy.
    pub fn new(writer: Arc<Mutex<W>>, registry: AgentRegistry) -> Self {
        Self::from_backend(
            writer,
            Arc::new(ServerBackend::Direct {
                registry,
                allow: None,
            }),
        )
    }

    /// Creates a session backed directly by `registry` with a host-side `allow` policy callback.
    pub fn with_allow(writer: Arc<Mutex<W>>, registry: AgentRegistry, allow: AllowPolicy) -> Self {
        Self::from_backend(
            writer,
            Arc::new(ServerBackend::Direct {
                registry,
                allow: Some(allow),
            }),
        )
    }

    /// Creates a session that marshals every incoming [`IpcRequest`] through `dispatcher`.
    pub fn with_dispatcher<F>(writer: Arc<Mutex<W>>, dispatcher: F) -> Self
    where
        F: Fn(IpcRequest) -> IpcResponse + Send + Sync + 'static,
    {
        Self::from_backend(
            writer,
            Arc::new(ServerBackend::Dispatched {
                registry: None,
                dispatcher: Arc::new(dispatcher),
            }),
        )
    }

    /// Creates a session that marshals `ping`/`snapshot`/`query`/`act` through `dispatcher`
    /// while handling streaming `observe`/`unobserve` subscriptions via `registry`.
    pub fn with_registry_and_dispatcher<F>(
        writer: Arc<Mutex<W>>,
        registry: AgentRegistry,
        dispatcher: F,
    ) -> Self
    where
        F: Fn(IpcRequest) -> IpcResponse + Send + Sync + 'static,
    {
        Self::from_backend(
            writer,
            Arc::new(ServerBackend::Dispatched {
                registry: Some(registry),
                dispatcher: Arc::new(dispatcher),
            }),
        )
    }

    fn from_backend(writer: Arc<Mutex<W>>, backend: Arc<ServerBackend>) -> Self {
        Self {
            writer,
            backend,
            subscriptions: HashMap::new(),
            next_sub_num: 1,
        }
    }

    /// Returns the synchronized writer shared between RPC responses and streaming `observe` events.
    pub fn writer(&self) -> &Arc<Mutex<W>> {
        &self.writer
    }

    /// Returns `true` while at least one streaming `observe` subscription is active.
    pub fn has_subscriptions(&self) -> bool {
        !self.subscriptions.is_empty()
    }

    /// Returns the number of active streaming `observe` subscriptions.
    pub fn subscription_count(&self) -> usize {
        self.subscriptions.len()
    }

    /// Returns `true` if a connection read loop should keep waiting after `err`.
    ///
    /// Always retries on `Interrupted`, and survives `WouldBlock` / `TimedOut` while
    /// at least one `observe` subscription is active so idle read timeouts do not drop
    /// live event streams.
    pub fn should_continue_on_read_error(&self, err: &io::Error) -> bool {
        err.kind() == io::ErrorKind::Interrupted
            || (matches!(
                err.kind(),
                io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut
            ) && self.has_subscriptions())
    }

    /// Serializes and writes an [`IpcResponse`] frame to this session's writer.
    pub fn send_response(&self, resp: &IpcResponse) -> io::Result<()> {
        write_json_line(&self.writer, resp)
    }

    /// Executes a parsed [`IpcRequest`], managing `observe`/`unobserve` subscriptions locally
    /// and delegating `ping`/`snapshot`/`query`/`act` to the configured backend.
    ///
    /// Does not write the returned [`IpcResponse`]; call [`Self::send_response`] or use
    /// [`Self::handle_value`] / [`Self::handle_line`].
    pub fn handle_request(&mut self, req: IpcRequest) -> IpcResponse {
        let registry_for_observe = match self.backend.as_ref() {
            ServerBackend::Direct { registry, .. } => Some(registry),
            ServerBackend::Dispatched { registry, .. } => registry.as_ref(),
        };

        match (req.method.as_str(), registry_for_observe) {
            ("observe", Some(registry)) => {
                match serde_json::from_value::<ObserveOptions>(req.params.clone()) {
                    Ok(opts) => {
                        let sub_id = format!("sub-{}", self.next_sub_num);
                        self.next_sub_num += 1;
                        let writer_clone = Arc::clone(&self.writer);
                        let event_sub_id = sub_id.clone();
                        let guard = registry.observe(
                            move |change| {
                                let frame = IpcEvent::change(&event_sub_id, change.clone());
                                let _ = write_json_line(&writer_clone, &frame);
                            },
                            opts,
                        );
                        self.subscriptions.insert(sub_id.clone(), guard);
                        IpcResponse::ok(req.id.clone(), json!({ "subscriptionId": sub_id }))
                    }
                    Err(err) => IpcResponse::err(
                        req.id.clone(),
                        "invalid-request",
                        format!("Invalid observe params: {err}"),
                    ),
                }
            }
            ("unobserve", Some(_)) => {
                match serde_json::from_value::<UnobserveParams>(req.params.clone()) {
                    Ok(params) => {
                        if self.subscriptions.remove(&params.subscription_id).is_some() {
                            IpcResponse::ok(req.id.clone(), json!({ "unsubscribed": true }))
                        } else {
                            IpcResponse::err(
                                req.id.clone(),
                                "unknown-subscription",
                                format!("Unknown subscription: {}", params.subscription_id),
                            )
                        }
                    }
                    Err(err) => IpcResponse::err(
                        req.id.clone(),
                        "invalid-request",
                        format!("Invalid unobserve params: {err}"),
                    ),
                }
            }
            _ => match self.backend.as_ref() {
                ServerBackend::Direct { registry, allow } => {
                    let allow_ref = allow
                        .as_ref()
                        .map(|f| f.as_ref() as &dyn Fn(&AgentActionRequest) -> bool);
                    dispatch_request(registry, &req, allow_ref)
                }
                ServerBackend::Dispatched { dispatcher, .. } => dispatcher(req),
            },
        }
    }

    /// Validates a pre-parsed JSON [`Value`] as an [`IpcRequest`], handles it, writes the
    /// [`IpcResponse`] frame to the session writer, and returns the response.
    ///
    /// Useful for multiplexed sockets that parse incoming JSON once to distinguish legacy
    /// payloads from `nsh-agent/0.2` requests.
    pub fn handle_value(&mut self, raw_val: Value) -> io::Result<IpcResponse> {
        let req_id = raw_val
            .get("id")
            .and_then(|v| serde_json::from_value::<IpcId>(v.clone()).ok())
            .unwrap_or(IpcId::Null);

        let response = match serde_json::from_value::<IpcRequest>(raw_val) {
            Ok(req) => self.handle_request(req),
            Err(err) => IpcResponse::err(
                req_id,
                "invalid-request",
                format!("Invalid request envelope: {err}"),
            ),
        };
        self.send_response(&response)?;
        Ok(response)
    }

    /// Parses and handles a single NDJSON request line, writing the [`IpcResponse`] frame
    /// to the session writer.
    ///
    /// Returns `Ok(None)` for blank/whitespace-only lines, or `Ok(Some(response))` after
    /// writing the response (including `invalid-json` / `invalid-request` error envelopes).
    pub fn handle_line(&mut self, line: &str) -> io::Result<Option<IpcResponse>> {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            return Ok(None);
        }

        let raw_val: Value = match serde_json::from_str(trimmed) {
            Ok(v) => v,
            Err(err) => {
                let resp = IpcResponse::err(
                    IpcId::Null,
                    "invalid-json",
                    format!("Malformed JSON: {err}"),
                );
                self.send_response(&resp)?;
                return Ok(Some(resp));
            }
        };

        self.handle_value(raw_val).map(Some)
    }

    /// Runs a complete bounded NDJSON read loop on `reader` until EOF, oversized frame,
    /// idle timeout (when no subscriptions are active), or I/O error.
    ///
    /// Active `observe` subscriptions automatically survive `WouldBlock` / `TimedOut`
    /// read timeouts without dropping buffered partial lines or closing the connection.
    pub fn run_connection<R: BufRead>(&mut self, reader: &mut R) -> io::Result<()> {
        let mut line_buf = Vec::new();
        loop {
            let line = match read_bounded_line_into(reader, &mut line_buf, MAX_LINE_BYTES) {
                Ok(LineRead::Eof) => break,
                Ok(LineRead::TooLong) => {
                    let resp = IpcResponse::err(
                        IpcId::Null,
                        "invalid-request",
                        format!("Line exceeds maximum size of {MAX_LINE_BYTES} bytes"),
                    );
                    let _ = self.send_response(&resp);
                    break;
                }
                Ok(LineRead::Line(line)) => line,
                Err(err) if self.should_continue_on_read_error(&err) => continue,
                Err(err)
                    if matches!(
                        err.kind(),
                        io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut
                    ) =>
                {
                    break;
                }
                Err(err) => return Err(err),
            };

            self.handle_line(&line)?;
        }
        Ok(())
    }
}

fn handle_connection(stream: UnixStream, backend: Arc<ServerBackend>) {
    let Ok(writer_stream) = stream.try_clone() else {
        return;
    };
    let writer = Arc::new(Mutex::new(writer_stream));
    let mut reader = BufReader::new(stream);
    let mut session = IpcSession::from_backend(writer, backend);
    let _ = session.run_connection(&mut reader);
}

/// Sends a single synchronous NDJSON [`IpcRequest`] to `socket_path` and returns the [`IpcResponse`].
pub fn send_request(
    socket_path: impl AsRef<Path>,
    req: &IpcRequest,
    timeout: Duration,
) -> io::Result<IpcResponse> {
    let mut client = IpcClient::connect(socket_path, timeout)?;
    client.send(req)
}

/// Persistent synchronous NDJSON client supporting both request/response RPCs and
/// streaming `observe` events over a single Unix socket connection.
pub struct IpcClient {
    reader: BufReader<UnixStream>,
    writer: UnixStream,
    buffered_events: VecDeque<IpcEvent>,
}

impl IpcClient {
    pub fn connect(socket_path: impl AsRef<Path>, timeout: Duration) -> io::Result<Self> {
        let stream = UnixStream::connect(socket_path)?;
        stream.set_read_timeout(Some(timeout))?;
        stream.set_write_timeout(Some(timeout))?;
        let writer = stream.try_clone()?;
        Ok(Self {
            reader: BufReader::new(stream),
            writer,
            buffered_events: VecDeque::new(),
        })
    }

    /// Sends `req` and reads lines until the matching [`IpcResponse`] arrives.
    /// Any streaming [`IpcEvent`] frames arriving beforehand are buffered for [`Self::read_event`].
    pub fn send(&mut self, req: &IpcRequest) -> io::Result<IpcResponse> {
        let mut bytes = serde_json::to_vec(req)
            .map_err(|err| io::Error::new(io::ErrorKind::InvalidData, err))?;
        bytes.push(b'\n');
        self.writer.write_all(&bytes)?;
        self.writer.flush()?;

        loop {
            match read_bounded_line(&mut self.reader, MAX_LINE_BYTES)? {
                LineRead::Eof => {
                    return Err(io::Error::new(
                        io::ErrorKind::UnexpectedEof,
                        "IPC server closed connection before responding",
                    ));
                }
                LineRead::TooLong => {
                    return Err(io::Error::new(
                        io::ErrorKind::InvalidData,
                        "IPC response line exceeded maximum size",
                    ));
                }
                LineRead::Line(line) => {
                    let val: Value = serde_json::from_str(&line)
                        .map_err(|err| io::Error::new(io::ErrorKind::InvalidData, err))?;
                    if val.get("event").is_some() {
                        let ev: IpcEvent = serde_json::from_value(val)
                            .map_err(|err| io::Error::new(io::ErrorKind::InvalidData, err))?;
                        self.buffered_events.push_back(ev);
                        continue;
                    }
                    let resp: IpcResponse = serde_json::from_value(val)
                        .map_err(|err| io::Error::new(io::ErrorKind::InvalidData, err))?;
                    return Ok(resp);
                }
            }
        }
    }

    /// Reads the next streaming [`IpcEvent`] frame (draining buffered events first).
    pub fn read_event(&mut self) -> io::Result<IpcEvent> {
        if let Some(ev) = self.buffered_events.pop_front() {
            return Ok(ev);
        }
        match read_bounded_line(&mut self.reader, MAX_LINE_BYTES)? {
            LineRead::Eof => Err(io::Error::new(
                io::ErrorKind::UnexpectedEof,
                "IPC stream ended while waiting for event",
            )),
            LineRead::TooLong => Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "IPC event line exceeded maximum size",
            )),
            LineRead::Line(line) => serde_json::from_str(&line)
                .map_err(|err| io::Error::new(io::ErrorKind::InvalidData, err)),
        }
    }
}
