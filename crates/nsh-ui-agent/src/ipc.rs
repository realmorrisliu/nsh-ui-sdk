use std::collections::{HashMap, HashSet, VecDeque};
use std::fs::{self, DirBuilder, Permissions};
use std::io::{self, BufRead, BufReader, Read, Write};
use std::os::fd::{AsRawFd, FromRawFd, RawFd};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{DirBuilderExt, FileTypeExt, MetadataExt, PermissionsExt};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc::{self, SyncSender, TrySendError};
use std::sync::{Arc, Mutex, OnceLock};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use crate::catalog::{CatalogQuery, CommandCatalog, CommandExecutor, ExecRequest};
use crate::guard::{AgentActionRequest, AllowDecision};
use crate::registry::{ActOptions, AgentRegistry, ObserveGuard};
use crate::types::{
    AgentComponent, AgentErrorCode, AgentQueryOptions, AgentQueryResult, AgentSnapshotOptions,
    AgentStepResult, MAX_SNAPSHOT_COMPONENTS, ObserveOptions, PROTOCOL_VERSION,
};
pub use crate::wire::{
    ActParams, ActResult, IpcError, IpcEvent, IpcId, IpcRequest, IpcResponse, ObserveResult,
    PingResult, SnapshotResult, UnobserveParams, UnobserveResult,
};

/// Maximum NDJSON line size accepted by the IPC server and client (1 MiB).
pub const MAX_LINE_BYTES: usize = 1024 * 1024;
/// Upper bound for server-to-client IPC responses (`snapshot` / `query` / large `act` results),
/// keeping responses bounded against OOM while supporting full-list `query` and large trees.
pub const MAX_RESPONSE_LINE_BYTES: usize = 64 * 1024 * 1024;
/// Upper bound on pending out-of-band observe events buffered inside an [`IpcClient`]
/// while awaiting request/response frames so high-frequency emitters cannot exhaust memory.
const MAX_BUFFERED_EVENTS: usize = 512;
const MAX_BUFFERED_EVENT_BYTES: usize = 4 * 1024 * 1024;

/// Maximum queued outbound `observe` events per IPC session before dropping a stalled subscriber.
pub const OBSERVE_CHANNEL_CAPACITY: usize = 64;

/// Maximum concurrent client connections accepted by [`IpcServer`].
pub const MAX_CONCURRENT_CONNECTIONS: usize = 32;

const CONNECTION_READ_POLL_TIMEOUT: Duration = Duration::from_millis(250);
const CONNECTION_WRITE_TIMEOUT: Duration = Duration::from_secs(2);
const DEFAULT_IDLE_TIMEOUT: Duration = Duration::from_secs(60);

#[repr(C)]
struct PollFd {
    fd: std::ffi::c_int,
    events: i16,
    revents: i16,
}

unsafe extern "C" {
    fn atexit(cb: extern "C" fn()) -> std::ffi::c_int;
    fn geteuid() -> u32;
    fn socket(
        domain: std::ffi::c_int,
        ty: std::ffi::c_int,
        protocol: std::ffi::c_int,
    ) -> std::ffi::c_int;
    fn fcntl(fd: std::ffi::c_int, cmd: std::ffi::c_int, ...) -> std::ffi::c_int;
    fn connect(
        sockfd: std::ffi::c_int,
        addr: *const std::ffi::c_void,
        addrlen: u32,
    ) -> std::ffi::c_int;
    fn poll(fds: *mut PollFd, nfds: usize, timeout: std::ffi::c_int) -> std::ffi::c_int;
    fn close(fd: std::ffi::c_int) -> std::ffi::c_int;
    fn getsockopt(
        sockfd: std::ffi::c_int,
        level: std::ffi::c_int,
        optname: std::ffi::c_int,
        optval: *mut std::ffi::c_void,
        optlen: *mut u32,
    ) -> std::ffi::c_int;
    #[cfg(any(
        target_os = "macos",
        target_os = "ios",
        target_os = "freebsd",
        target_os = "openbsd",
        target_os = "netbsd",
        target_os = "dragonfly"
    ))]
    fn getpeereid(fildes: std::ffi::c_int, euid: *mut u32, egid: *mut u32) -> std::ffi::c_int;
    #[cfg(any(
        target_os = "macos",
        target_os = "ios",
        target_os = "freebsd",
        target_os = "netbsd",
        target_os = "dragonfly"
    ))]
    fn setsockopt(
        socket: std::ffi::c_int,
        level: std::ffi::c_int,
        option_name: std::ffi::c_int,
        option_value: *const std::ffi::c_void,
        option_len: u32,
    ) -> std::ffi::c_int;
}

struct OwnedRawFd(RawFd);
impl OwnedRawFd {
    fn into_raw(self) -> RawFd {
        let fd = self.0;
        std::mem::forget(self);
        fd
    }
}
impl Drop for OwnedRawFd {
    fn drop(&mut self) {
        // SAFETY: `self.0` is an owned open socket descriptor.
        unsafe {
            close(self.0);
        }
    }
}

#[cfg(any(target_os = "linux", target_os = "android"))]
mod linux_abi {
    use std::ffi::c_int;

    #[cfg(any(
        target_arch = "mips",
        target_arch = "mips32r6",
        target_arch = "mips64",
        target_arch = "mips64r6"
    ))]
    pub const SOCK_STREAM: c_int = 2;
    #[cfg(not(any(
        target_arch = "mips",
        target_arch = "mips32r6",
        target_arch = "mips64",
        target_arch = "mips64r6"
    )))]
    pub const SOCK_STREAM: c_int = 1;

    #[cfg(any(target_arch = "sparc", target_arch = "sparc64"))]
    pub const SOCK_CLOEXEC: c_int = 0x400000;
    #[cfg(not(any(target_arch = "sparc", target_arch = "sparc64")))]
    pub const SOCK_CLOEXEC: c_int = 0x80000;

    #[cfg(any(
        target_arch = "mips",
        target_arch = "mips32r6",
        target_arch = "mips64",
        target_arch = "mips64r6"
    ))]
    pub const O_NONBLOCK: c_int = 0x0080;
    #[cfg(any(target_arch = "sparc", target_arch = "sparc64"))]
    pub const O_NONBLOCK: c_int = 0x4000;
    #[cfg(not(any(
        target_arch = "mips",
        target_arch = "mips32r6",
        target_arch = "mips64",
        target_arch = "mips64r6",
        target_arch = "sparc",
        target_arch = "sparc64"
    )))]
    pub const O_NONBLOCK: c_int = 0x0800;

    #[cfg(any(
        target_arch = "mips",
        target_arch = "mips32r6",
        target_arch = "mips64",
        target_arch = "mips64r6",
        target_arch = "sparc",
        target_arch = "sparc64"
    ))]
    pub const SOL_SOCKET: c_int = 0xffff;
    #[cfg(not(any(
        target_arch = "mips",
        target_arch = "mips32r6",
        target_arch = "mips64",
        target_arch = "mips64r6",
        target_arch = "sparc",
        target_arch = "sparc64"
    )))]
    pub const SOL_SOCKET: c_int = 1;

    #[cfg(any(
        target_arch = "mips",
        target_arch = "mips32r6",
        target_arch = "mips64",
        target_arch = "mips64r6",
        target_arch = "sparc",
        target_arch = "sparc64"
    ))]
    pub const SO_ERROR: c_int = 0x1007;
    #[cfg(not(any(
        target_arch = "mips",
        target_arch = "mips32r6",
        target_arch = "mips64",
        target_arch = "mips64r6",
        target_arch = "sparc",
        target_arch = "sparc64"
    )))]
    pub const SO_ERROR: c_int = 4;

    #[cfg(any(
        target_arch = "mips",
        target_arch = "mips32r6",
        target_arch = "mips64",
        target_arch = "mips64r6"
    ))]
    pub const SO_PEERCRED: c_int = 18;
    #[cfg(any(target_arch = "powerpc", target_arch = "powerpc64"))]
    pub const SO_PEERCRED: c_int = 21;
    #[cfg(any(target_arch = "sparc", target_arch = "sparc64"))]
    pub const SO_PEERCRED: c_int = 0x0040;
    #[cfg(not(any(
        target_arch = "mips",
        target_arch = "mips32r6",
        target_arch = "mips64",
        target_arch = "mips64r6",
        target_arch = "powerpc",
        target_arch = "powerpc64",
        target_arch = "sparc",
        target_arch = "sparc64"
    )))]
    pub const SO_PEERCRED: c_int = 17;
}

#[cfg(any(
    target_os = "macos",
    target_os = "ios",
    target_os = "freebsd",
    target_os = "openbsd",
    target_os = "netbsd",
    target_os = "dragonfly",
    target_os = "linux",
    target_os = "android"
))]
fn connect_unix_nonblocking_until(path: &Path, deadline: Instant) -> io::Result<UnixStream> {
    const AF_UNIX: std::ffi::c_int = 1;
    #[cfg(any(target_os = "linux", target_os = "android"))]
    const SOCK_STREAM: std::ffi::c_int = linux_abi::SOCK_STREAM;
    #[cfg(not(any(target_os = "linux", target_os = "android")))]
    const SOCK_STREAM: std::ffi::c_int = 1;
    const F_SETFD: std::ffi::c_int = 2;
    const FD_CLOEXEC: std::ffi::c_int = 1;
    const F_GETFL: std::ffi::c_int = 3;
    const F_SETFL: std::ffi::c_int = 4;
    const POLLOUT: i16 = 0x0004;
    #[cfg(any(
        target_os = "macos",
        target_os = "ios",
        target_os = "freebsd",
        target_os = "openbsd",
        target_os = "netbsd",
        target_os = "dragonfly"
    ))]
    const O_NONBLOCK: std::ffi::c_int = 0x0004;
    #[cfg(any(target_os = "linux", target_os = "android"))]
    const O_NONBLOCK: std::ffi::c_int = linux_abi::O_NONBLOCK;

    #[cfg(any(
        target_os = "macos",
        target_os = "ios",
        target_os = "freebsd",
        target_os = "openbsd",
        target_os = "netbsd",
        target_os = "dragonfly"
    ))]
    const SOL_SOCKET: std::ffi::c_int = 0xffff;
    #[cfg(any(target_os = "linux", target_os = "android"))]
    const SOL_SOCKET: std::ffi::c_int = linux_abi::SOL_SOCKET;

    #[cfg(any(
        target_os = "macos",
        target_os = "ios",
        target_os = "freebsd",
        target_os = "openbsd",
        target_os = "netbsd",
        target_os = "dragonfly"
    ))]
    const SO_ERROR: std::ffi::c_int = 0x1007;
    #[cfg(any(target_os = "linux", target_os = "android"))]
    const SO_ERROR: std::ffi::c_int = linux_abi::SO_ERROR;

    #[cfg(any(
        target_os = "macos",
        target_os = "ios",
        target_os = "freebsd",
        target_os = "openbsd",
        target_os = "netbsd",
        target_os = "dragonfly"
    ))]
    #[repr(C)]
    struct SockAddrUn {
        sun_len: u8,
        sun_family: u8,
        sun_path: [u8; 104],
    }

    #[cfg(any(target_os = "linux", target_os = "android"))]
    #[repr(C)]
    struct SockAddrUn {
        sun_family: u16,
        sun_path: [u8; 108],
    }

    let path_bytes = path.as_os_str().as_bytes();
    if path_bytes.is_empty() || path_bytes.contains(&0) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "invalid Unix socket path",
        ));
    }

    #[cfg(any(
        target_os = "macos",
        target_os = "ios",
        target_os = "freebsd",
        target_os = "openbsd",
        target_os = "netbsd",
        target_os = "dragonfly"
    ))]
    let (addr, addr_len) = {
        if path_bytes.len() >= 104 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "path must be shorter than SUN_LEN",
            ));
        }
        let mut sun_path = [0u8; 104];
        sun_path[..path_bytes.len()].copy_from_slice(path_bytes);
        let len = (2 + path_bytes.len() + 1) as u8;
        (
            SockAddrUn {
                sun_len: len,
                sun_family: AF_UNIX as u8,
                sun_path,
            },
            u32::from(len),
        )
    };

    #[cfg(any(target_os = "linux", target_os = "android"))]
    let (addr, addr_len) = {
        if path_bytes.len() >= 108 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "path must be shorter than SUN_LEN",
            ));
        }
        let mut sun_path = [0u8; 108];
        sun_path[..path_bytes.len()].copy_from_slice(path_bytes);
        let len = (2 + path_bytes.len() + 1) as u32;
        (
            SockAddrUn {
                sun_family: AF_UNIX as u16,
                sun_path,
            },
            len,
        )
    };

    // SAFETY: Standard POSIX AF_UNIX stream socket creation with FD_CLOEXEC and non-blocking connect.
    #[cfg(any(target_os = "linux", target_os = "android"))]
    let raw_fd = unsafe { socket(AF_UNIX, SOCK_STREAM | linux_abi::SOCK_CLOEXEC, 0) };
    #[cfg(not(any(target_os = "linux", target_os = "android")))]
    let raw_fd = unsafe { socket(AF_UNIX, SOCK_STREAM, 0) };
    if raw_fd < 0 {
        return Err(io::Error::last_os_error());
    }
    let fd = OwnedRawFd(raw_fd);
    if unsafe { fcntl(fd.0, F_SETFD, FD_CLOEXEC) } < 0 {
        return Err(io::Error::last_os_error());
    }
    // Match `std::os::unix::net::UnixStream::connect`: suppress SIGPIPE on platforms that
    // use `SO_NOSIGPIPE` instead of per-send `MSG_NOSIGNAL` so closed peers yield `BrokenPipe`.
    #[cfg(any(
        target_os = "macos",
        target_os = "ios",
        target_os = "freebsd",
        target_os = "netbsd",
        target_os = "dragonfly"
    ))]
    {
        #[cfg(any(target_os = "macos", target_os = "ios"))]
        const SO_NOSIGPIPE: std::ffi::c_int = 0x1022;
        #[cfg(any(target_os = "freebsd", target_os = "netbsd", target_os = "dragonfly"))]
        const SO_NOSIGPIPE: std::ffi::c_int = 0x0800;
        let yes: std::ffi::c_int = 1;
        if unsafe {
            setsockopt(
                fd.0,
                SOL_SOCKET,
                SO_NOSIGPIPE,
                (&yes as *const std::ffi::c_int).cast(),
                std::mem::size_of::<std::ffi::c_int>() as u32,
            )
        } < 0
        {
            return Err(io::Error::last_os_error());
        }
    }

    let orig_flags = unsafe { fcntl(fd.0, F_GETFL, 0) };
    if orig_flags < 0 {
        return Err(io::Error::last_os_error());
    }
    if unsafe { fcntl(fd.0, F_SETFL, orig_flags | O_NONBLOCK) } < 0 {
        return Err(io::Error::last_os_error());
    }

    loop {
        let rc = unsafe { connect(fd.0, (&addr as *const SockAddrUn).cast(), addr_len) };
        if rc == 0 {
            break;
        }
        let err = io::Error::last_os_error();
        if err.kind() == io::ErrorKind::Interrupted {
            continue;
        }
        // On Linux, a full AF_UNIX listen backlog yields EAGAIN/EWOULDBLOCK and does NOT
        // queue the connect attempt; retry connect() until the deadline expires rather than
        // polling an unqueued socket.
        let backlog_full =
            err.kind() == io::ErrorKind::WouldBlock || matches!(err.raw_os_error(), Some(11 | 35));
        if backlog_full {
            let rem = deadline.saturating_duration_since(Instant::now());
            if rem.is_zero() {
                return Err(io::Error::new(
                    io::ErrorKind::TimedOut,
                    "IPC connect exceeded deadline (listener backlog full)",
                ));
            }
            thread::sleep(rem.min(Duration::from_millis(5)));
            continue;
        }
        let in_progress = matches!(err.raw_os_error(), Some(36 | 115));
        if !in_progress {
            return Err(err);
        }
        loop {
            let rem = deadline.saturating_duration_since(Instant::now());
            if rem.is_zero() {
                return Err(io::Error::new(
                    io::ErrorKind::TimedOut,
                    "IPC connect exceeded deadline",
                ));
            }
            let timeout_ms = rem.as_millis().min(i32::MAX as u128).max(1) as std::ffi::c_int;
            let mut pfd = PollFd {
                fd: fd.0,
                events: POLLOUT,
                revents: 0,
            };
            let prc = unsafe { poll(&mut pfd, 1, timeout_ms) };
            if prc < 0 {
                let perr = io::Error::last_os_error();
                if perr.kind() == io::ErrorKind::Interrupted {
                    continue;
                }
                return Err(perr);
            }
            if prc == 0 {
                return Err(io::Error::new(
                    io::ErrorKind::TimedOut,
                    "IPC connect exceeded deadline",
                ));
            }
            let mut so_err: std::ffi::c_int = 0;
            let mut so_len = std::mem::size_of::<std::ffi::c_int>() as u32;
            if unsafe {
                getsockopt(
                    fd.0,
                    SOL_SOCKET,
                    SO_ERROR,
                    (&mut so_err as *mut std::ffi::c_int).cast(),
                    &mut so_len,
                )
            } < 0
            {
                return Err(io::Error::last_os_error());
            }
            if so_err != 0 {
                return Err(io::Error::from_raw_os_error(so_err));
            }
            break;
        }
        break;
    }

    if unsafe { fcntl(fd.0, F_SETFL, orig_flags) } < 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: `fd` is now a connected blocking AF_UNIX stream socket transferred exclusively to `UnixStream`.
    Ok(unsafe { UnixStream::from_raw_fd(fd.into_raw()) })
}

#[cfg(not(any(
    target_os = "macos",
    target_os = "ios",
    target_os = "freebsd",
    target_os = "openbsd",
    target_os = "netbsd",
    target_os = "dragonfly",
    target_os = "linux",
    target_os = "android"
)))]
fn connect_unix_nonblocking_until(path: &Path, deadline: Instant) -> io::Result<UnixStream> {
    if Instant::now() >= deadline {
        return Err(io::Error::new(
            io::ErrorKind::TimedOut,
            "IPC connect exceeded deadline",
        ));
    }
    UnixStream::connect(path)
}

fn current_euid() -> u32 {
    // SAFETY: `geteuid()` has no preconditions and is thread-safe.
    unsafe { geteuid() }
}

fn verify_same_uid(stream: &UnixStream) -> bool {
    let expected = current_euid();
    #[cfg(any(
        target_os = "macos",
        target_os = "ios",
        target_os = "freebsd",
        target_os = "openbsd",
        target_os = "netbsd",
        target_os = "dragonfly"
    ))]
    {
        let mut peer_uid = u32::MAX;
        let mut peer_gid = u32::MAX;
        // SAFETY: `as_raw_fd()` returns a valid open socket descriptor for `stream`.
        let rc = unsafe { getpeereid(stream.as_raw_fd(), &mut peer_uid, &mut peer_gid) };
        rc == 0 && peer_uid == expected
    }
    #[cfg(any(target_os = "linux", target_os = "android"))]
    {
        #[repr(C)]
        struct UCred {
            pid: i32,
            uid: u32,
            gid: u32,
        }
        const SOL_SOCKET: std::ffi::c_int = linux_abi::SOL_SOCKET;
        const SO_PEERCRED: std::ffi::c_int = linux_abi::SO_PEERCRED;
        let mut cred = UCred {
            pid: 0,
            uid: u32::MAX,
            gid: u32::MAX,
        };
        let mut len = std::mem::size_of::<UCred>() as u32;
        // SAFETY: `cred` is properly aligned and `len` matches its byte size.
        let rc = unsafe {
            getsockopt(
                stream.as_raw_fd(),
                SOL_SOCKET,
                SO_PEERCRED,
                (&mut cred as *mut UCred).cast(),
                &mut len,
            )
        };
        rc == 0 && cred.uid == expected
    }
    #[cfg(not(any(
        target_os = "macos",
        target_os = "ios",
        target_os = "freebsd",
        target_os = "openbsd",
        target_os = "netbsd",
        target_os = "dragonfly",
        target_os = "linux",
        target_os = "android"
    )))]
    {
        let _ = (stream, expected);
        // Fail closed on Unix targets without an implemented peer-UID credential check.
        false
    }
}

/// Thread-safe request dispatcher callback (e.g. for marshaling onto an NSH engine thread).
pub type IpcDispatcher = Arc<dyn Fn(IpcRequest) -> IpcResponse + Send + Sync>;

/// Thread-safe host authorization policy for IPC `act` requests.
pub type AllowPolicy = Arc<dyn Fn(&AgentActionRequest) -> bool + Send + Sync>;

/// Predicate testing whether a control (`control_id`) is readable (`snapshot`, `query`,
/// `observe`, and `act` `"expect"`) on an IPC channel.
pub type ReadControlPredicate = Arc<dyn Fn(&str) -> bool + Send + Sync>;

/// Predicate testing whether a mutating `act` request on `control_id` is permitted on an IPC channel.
pub type ActControlPredicate = Arc<dyn Fn(&str, &AgentActionRequest) -> bool + Send + Sync>;

/// Pluggable per-channel visibility and action filter for `nsh-agent/0.3` IPC servers.
///
/// Enables dual-tier IPC architectures (for example a full-access `control.sock` alongside a
/// restricted presentation-only `viewport.sock`) without reimplementing socket framing,
/// peer-UID verification, or `observe`/`act` dispatch.
#[derive(Clone, Default)]
pub enum ChannelPolicy {
    /// Full unrestricted access (default, backwards-compatible behavior).
    #[default]
    AllowAll,
    /// Restricts visibility (`snapshot`/`query`/`observe`/`expect`) and mutations (`act`)
    /// to explicit allowlists of control IDs.
    AllowList {
        /// Optional channel tag attached to `ping` responses as `"channel": "<name>"`.
        channel: Option<String>,
        /// Control IDs visible to `snapshot`, `query`, `observe`, and `act` `"expect"`.
        readable: Arc<HashSet<String>>,
        /// Control IDs permitted to execute mutating `act` actions.
        mutable: Arc<HashSet<String>>,
    },
    /// Restricts visibility and mutations using arbitrary thread-safe predicates.
    Custom {
        /// Optional channel tag attached to `ping` responses as `"channel": "<name>"`.
        channel: Option<String>,
        /// Returns `true` if `control_id` is visible in `snapshot`, `query`, `observe`,
        /// and `act` `"expect"` steps.
        can_read: ReadControlPredicate,
        /// Returns `true` if `req` targeting `control_id` is permitted to execute in `act`.
        can_act: ActControlPredicate,
    },
}

impl std::fmt::Debug for ChannelPolicy {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::AllowAll => f.write_str("ChannelPolicy::AllowAll"),
            Self::AllowList {
                channel,
                readable,
                mutable,
            } => f
                .debug_struct("ChannelPolicy::AllowList")
                .field("channel", channel)
                .field("readable_count", &readable.len())
                .field("mutable_count", &mutable.len())
                .finish(),
            Self::Custom { channel, .. } => f
                .debug_struct("ChannelPolicy::Custom")
                .field("channel", channel)
                .finish_non_exhaustive(),
        }
    }
}

impl ChannelPolicy {
    /// Unrestricted channel policy (equivalent to [`Self::AllowAll`]).
    pub fn allow_all() -> Self {
        Self::AllowAll
    }

    /// Creates an allowlist policy where every ID in `control_ids` is both readable and mutable.
    pub fn allow_list<I, S>(control_ids: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        let set: Arc<HashSet<String>> = Arc::new(control_ids.into_iter().map(Into::into).collect());
        Self::AllowList {
            channel: None,
            readable: Arc::clone(&set),
            mutable: set,
        }
    }

    /// Creates an allowlist policy with separate read-only and mutable control ID sets.
    ///
    /// Every ID in `mutable` is automatically included in `readable` so mutable controls
    /// remain inspectable via `snapshot`/`query`/`observe`/`expect`.
    pub fn allow_list_split<R, M, SR, SM>(readable: R, mutable: M) -> Self
    where
        R: IntoIterator<Item = SR>,
        M: IntoIterator<Item = SM>,
        SR: Into<String>,
        SM: Into<String>,
    {
        let mutable_set: HashSet<String> = mutable.into_iter().map(Into::into).collect();
        let mut readable_set: HashSet<String> = readable.into_iter().map(Into::into).collect();
        readable_set.extend(mutable_set.iter().cloned());
        Self::AllowList {
            channel: None,
            readable: Arc::new(readable_set),
            mutable: Arc::new(mutable_set),
        }
    }

    /// Creates a custom predicate-driven channel policy.
    pub fn custom<R, A>(can_read: R, can_act: A) -> Self
    where
        R: Fn(&str) -> bool + Send + Sync + 'static,
        A: Fn(&str, &AgentActionRequest) -> bool + Send + Sync + 'static,
    {
        Self::Custom {
            channel: None,
            can_read: Arc::new(can_read),
            can_act: Arc::new(can_act),
        }
    }

    /// Attaches an optional `"channel"` tag reported in `ping` responses.
    ///
    /// For [`Self::AllowAll`], this converts the policy into a named pass-through policy so
    /// the tag is preserved on `ping` without restricting access.
    pub fn with_channel_name(self, name: impl Into<String>) -> Self {
        let trimmed = name.into().trim().to_string();
        let channel = (!trimmed.is_empty()).then_some(trimmed);
        match self {
            Self::AllowAll => match channel {
                Some(ch) => Self::Custom {
                    channel: Some(ch),
                    can_read: Arc::new(|_| true),
                    can_act: Arc::new(|_, _| true),
                },
                None => Self::AllowAll,
            },
            Self::AllowList {
                readable, mutable, ..
            } => Self::AllowList {
                channel,
                readable,
                mutable,
            },
            Self::Custom {
                can_read, can_act, ..
            } => Self::Custom {
                channel,
                can_read,
                can_act,
            },
        }
    }

    /// Returns `true` when this policy is [`Self::AllowAll`].
    pub fn is_allow_all(&self) -> bool {
        matches!(self, Self::AllowAll)
    }

    /// Returns the configured `"channel"` tag for `ping`, if any.
    pub fn channel_name(&self) -> Option<&str> {
        match self {
            Self::AllowAll => None,
            Self::AllowList { channel, .. } | Self::Custom { channel, .. } => channel.as_deref(),
        }
    }

    /// Returns `true` if `control_id` is visible to `snapshot`, `query`, `observe`, and `expect`.
    pub fn allows_read(&self, control_id: &str) -> bool {
        match self {
            Self::AllowAll => true,
            Self::AllowList { readable, .. } => readable.contains(control_id),
            Self::Custom { can_read, .. } => can_read(control_id),
        }
    }

    /// Returns `true` if `req` targeting `control_id` is permitted to execute in `act`.
    pub fn allows_act(&self, control_id: &str, req: &AgentActionRequest) -> bool {
        match self {
            Self::AllowAll => true,
            Self::AllowList { mutable, .. } => mutable.contains(control_id),
            Self::Custom { can_act, .. } => can_act(control_id, req),
        }
    }
}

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

/// Maximum number of steps permitted in a single IPC `act` batch so that one-to-one step
/// outcomes (`results.len() == executed_steps`) are mathematically guaranteed to fit within
/// the 1 MiB [`MAX_LINE_BYTES`] response frame even under `continueOnError: true`.
pub const MAX_IPC_ACT_STEPS: usize = 512;

/// Validates an inbound IPC `act` request BEFORE executing any step by budgeting the exact
/// JSON-serialized response envelope (including `req_id`) plus worst-case mandatory step
/// outcome bytes (JSON-escaped `ref`, `action`, `error`, `confirmToken`, `approvalId`) so
/// every accepted batch is mathematically guaranteed to fit 1-to-1 within `MAX_LINE_BYTES`.
pub fn validate_ipc_act_params(req_id: &IpcId, params: &ActParams) -> Result<(), String> {
    if params.steps.len() > MAX_IPC_ACT_STEPS {
        return Err(format!(
            "act batch has {} steps, exceeding maximum IPC batch size of {MAX_IPC_ACT_STEPS}",
            params.steps.len()
        ));
    }
    let id_json_len = serde_json::to_vec(req_id)
        .map(|b| b.len())
        .unwrap_or(MAX_LINE_BYTES);
    // Reserve envelope wrapper (`{"id":...,"ok":true,"result":{...}}\n` + `ActResult` fields).
    let mut worst_bytes = id_json_len.saturating_add(256);
    // Worst-case mandatory per-step JSON bytes beyond `ref` & `action` once optional `state`
    // and `detail` are stripped and custom `Other(msg)` errors are bounded to <= 256 JSON bytes:
    // keys (~120 B) + bounded `error` (<= 256 B) + `confirmToken` (<= 140 B) + `approvalId` (<= 64 B) <= 640 B.
    const STEP_MANDATORY_OVERHEAD_BYTES: usize = 640;
    for (idx, step) in params.steps.iter().enumerate() {
        let ref_json_len = serde_json::to_vec(&step.r#ref)
            .map(|b| b.len())
            .unwrap_or(MAX_LINE_BYTES);
        let action_json_len = serde_json::to_vec(&step.action)
            .map(|b| b.len())
            .unwrap_or(MAX_LINE_BYTES);
        if ref_json_len.saturating_add(action_json_len) > 1024 {
            return Err(format!(
                "act step {idx} JSON-serialized ref + action exceeds maximum of 1024 bytes"
            ));
        }
        worst_bytes = worst_bytes
            .saturating_add(ref_json_len)
            .saturating_add(action_json_len)
            .saturating_add(STEP_MANDATORY_OVERHEAD_BYTES);
        if worst_bytes > MAX_LINE_BYTES {
            return Err(format!(
                "act batch worst-case serialized reply exceeds {MAX_LINE_BYTES}-byte IPC frame limit"
            ));
        }
    }
    Ok(())
}

/// Truncates a string so its JSON-serialized representation fits within `max_json_bytes`.
fn truncate_str_to_json_bytes(s: &mut String, max_json_bytes: usize) {
    if serde_json::to_vec(s).is_ok_and(|b| b.len() <= max_json_bytes) {
        return;
    }
    // Binary search on UTF-8 char boundaries for the longest prefix whose JSON encoding fits.
    let mut lo = 0usize;
    let mut hi = s.len();
    while lo < hi {
        let mut mid = lo + (hi - lo).div_ceil(2);
        while mid < hi && !s.is_char_boundary(mid) {
            mid += 1;
        }
        if mid == hi {
            // Step down to previous char boundary so `lo < hi` strictly shrinks.
            mid = lo + (hi - lo) / 2;
            while mid > lo && !s.is_char_boundary(mid) {
                mid -= 1;
            }
            if mid == lo {
                break;
            }
        }
        if serde_json::to_vec(&s[..mid]).is_ok_and(|b| b.len() <= max_json_bytes) {
            lo = mid;
        } else {
            hi = mid.saturating_sub(1);
            while hi > lo && !s.is_char_boundary(hi) {
                hi -= 1;
            }
        }
    }
    s.truncate(lo);
}

/// Ensures an [`ActResult`] (together with its [`IpcResponse`] envelope for `req_id`) fits
/// within the `nsh-agent/0.3` default [`MAX_LINE_BYTES`] (1 MiB) frame limit in linear O(N)
/// time while preserving 1-to-1 step outcomes for every executed step.
pub fn fit_act_result_to_ipc_frame_for_id(req_id: &IpcId, mut act_result: ActResult) -> ActResult {
    let id_json_len = serde_json::to_vec(req_id).map(|b| b.len()).unwrap_or(64);
    // `{"id":...,"ok":true,"result":}\n` is 32 bytes; reserve 128 bytes of envelope headroom.
    let max_act_payload_bytes = MAX_LINE_BYTES.saturating_sub(id_json_len.saturating_add(128));
    if serde_json::to_vec(&act_result)
        .map(|b| b.len() <= max_act_payload_bytes)
        .unwrap_or(true)
    {
        return act_result;
    }
    let all_changes = std::mem::take(&mut act_result.changes);
    let total_changes = all_changes.len();
    let mut base_len = serde_json::to_vec(&act_result)
        .map(|b| b.len())
        .unwrap_or(max_act_payload_bytes);
    // If `results[].state` alone exceeds the frame cap, omit per-step state payloads so
    // the client still receives every step's exact `ok` / `error` / `confirmToken` outcome.
    if base_len > max_act_payload_bytes {
        for step in &mut act_result.results {
            step.state = None;
        }
        base_len = serde_json::to_vec(&act_result)
            .map(|b| b.len())
            .unwrap_or(max_act_payload_bytes);
    }
    // If STILL oversized (e.g. bulky `detail` strings, huge/heavily-escaped `Other(...)`
    // or `InvalidOption(...)` error messages, or large `appeared` lists), strip optional
    // diagnostics and cap JSON-serialized error strings while keeping 1-to-1 step outcomes.
    if base_len > max_act_payload_bytes {
        for step in &mut act_result.results {
            step.detail = None;
            match step.error {
                Some(crate::types::AgentErrorCode::Other(ref mut msg)) => {
                    truncate_str_to_json_bytes(msg, 256);
                }
                Some(crate::types::AgentErrorCode::InvalidOption(ref mut msg)) => {
                    // `"invalid-option:"` adds 15 bytes inside the serialized JSON string.
                    truncate_str_to_json_bytes(msg, 240);
                }
                _ => {}
            }
        }
        act_result.appeared.clear();
        base_len = serde_json::to_vec(&act_result)
            .map(|b| b.len())
            .unwrap_or(max_act_payload_bytes);
    }
    if all_changes.is_empty() {
        return act_result;
    }
    if base_len >= max_act_payload_bytes {
        act_result.changes_truncated = Some(true);
        return act_result;
    }
    // Reserve overhead for `"changes":[...],"changesTruncated":true,` (40 bytes).
    let mut budget = max_act_payload_bytes.saturating_sub(base_len.saturating_add(40));
    let mut kept = Vec::new();
    for ch in all_changes {
        let item_len = serde_json::to_vec(&ch)
            .map(|b| b.len() + 1)
            .unwrap_or(usize::MAX);
        if item_len > budget {
            break;
        }
        budget -= item_len;
        kept.push(ch);
    }
    // Only set `changes_truncated = Some(true)` if at least one change was actually dropped
    // (preserving any existing `Some(true)` flag).
    if kept.len() < total_changes {
        act_result.changes_truncated = Some(true);
    }
    act_result.changes = kept;
    act_result
}

/// Ensures an [`ActResult`] fits within the `nsh-agent/0.3` default [`MAX_LINE_BYTES`] (1 MiB)
/// frame limit (using a default envelope reservation).
pub fn fit_act_result_to_ipc_frame(act_result: ActResult) -> ActResult {
    fit_act_result_to_ipc_frame_for_id(&IpcId::Number(0), act_result)
}

/// Optional domain command catalog + executor attached to an [`IpcServer`] / [`IpcSession`].
#[derive(Clone)]
pub struct CommandCatalogBackend {
    pub catalog: Arc<dyn CommandCatalog>,
    pub executor: Arc<dyn CommandExecutor>,
}

impl CommandCatalogBackend {
    pub fn new(catalog: Arc<dyn CommandCatalog>, executor: Arc<dyn CommandExecutor>) -> Self {
        Self { catalog, executor }
    }
}

/// Dispatches a non-streaming `nsh-agent/0.3` [`IpcRequest`] (`ping`, `snapshot`, `query`, `act`)
/// against `registry`.
///
/// `confirm`-gated actions remain fail-closed when `allow` is `None`.
pub fn dispatch_request(
    registry: &AgentRegistry,
    req: &IpcRequest,
    allow: Option<&dyn Fn(&AgentActionRequest) -> bool>,
) -> IpcResponse {
    dispatch_request_with_catalog_and_options(
        registry,
        None,
        req,
        allow,
        None,
        None,
        &ChannelPolicy::AllowAll,
    )
}

/// Dispatches a non-streaming `nsh-agent/0.3` [`IpcRequest`] (`ping`, `snapshot`, `query`, `act`,
/// plus optional `command.catalog` and `command.exec`) against `registry` and an optional
/// [`CommandCatalogBackend`].
pub fn dispatch_request_with_catalog(
    registry: &AgentRegistry,
    command_catalog: Option<&CommandCatalogBackend>,
    req: &IpcRequest,
    allow: Option<&dyn Fn(&AgentActionRequest) -> bool>,
) -> IpcResponse {
    dispatch_request_with_catalog_and_options(
        registry,
        command_catalog,
        req,
        allow,
        None,
        None,
        &ChannelPolicy::AllowAll,
    )
}

/// Dispatches a non-streaming `nsh-agent/0.3` [`IpcRequest`] against `registry` while
/// enforcing a [`ChannelPolicy`] across `ping`, `snapshot`, `query`, and `act`.
pub fn dispatch_request_with_policy(
    registry: &AgentRegistry,
    req: &IpcRequest,
    allow: Option<&dyn Fn(&AgentActionRequest) -> bool>,
    policy: &ChannelPolicy,
) -> IpcResponse {
    dispatch_request_with_catalog_and_options(registry, None, req, allow, None, None, policy)
}

/// Dispatches a non-streaming `nsh-agent/0.3` [`IpcRequest`] against `registry` with full
/// authorization (`allow` / `allow_decision`), cooperative cancellation (`cancel`), and
/// per-channel visibility/action filtering (`policy`).
pub fn dispatch_request_with_options(
    registry: &AgentRegistry,
    req: &IpcRequest,
    allow: Option<&dyn Fn(&AgentActionRequest) -> bool>,
    allow_decision: Option<&dyn Fn(&AgentActionRequest) -> AllowDecision>,
    cancel: Option<&AtomicBool>,
    policy: &ChannelPolicy,
) -> IpcResponse {
    dispatch_request_with_catalog_and_options(
        registry,
        None,
        req,
        allow,
        allow_decision,
        cancel,
        policy,
    )
}

/// Dispatches a non-streaming `nsh-agent/0.3` [`IpcRequest`] against `registry` and an optional
/// [`CommandCatalogBackend`] with full authorization, cancellation, and [`ChannelPolicy`] filtering.
pub fn dispatch_request_with_catalog_and_options(
    registry: &AgentRegistry,
    command_catalog: Option<&CommandCatalogBackend>,
    req: &IpcRequest,
    allow: Option<&dyn Fn(&AgentActionRequest) -> bool>,
    allow_decision: Option<&dyn Fn(&AgentActionRequest) -> AllowDecision>,
    cancel: Option<&AtomicBool>,
    policy: &ChannelPolicy,
) -> IpcResponse {
    match req.method.as_str() {
        "ping" => {
            let mut ping = PingResult::current_rust()
                .with_instance_id(registry.wire_instance_id())
                .with_app(registry.app_name())
                .with_windows(registry.windows());
            if command_catalog.is_some() {
                ping = ping.with_command_catalog(true);
            }
            match serde_json::to_value(ping) {
                Ok(mut val) => {
                    if let Some(channel) = policy.channel_name()
                        && let Some(obj) = val.as_object_mut()
                    {
                        obj.insert("channel".to_string(), json!(channel));
                    }
                    IpcResponse::ok(req.id.clone(), val)
                }
                Err(err) => IpcResponse::err(req.id.clone(), "internal-error", err.to_string()),
            }
        }
        "command.catalog" => {
            let Some(backend) = command_catalog else {
                return IpcResponse::err(
                    req.id.clone(),
                    "unknown-method",
                    "Unknown method: command.catalog (commandCatalog capability not enabled)",
                );
            };
            let query: CatalogQuery = match serde_json::from_value(req.params.clone()) {
                Ok(q) => q,
                Err(err) => {
                    return IpcResponse::err(
                        req.id.clone(),
                        "invalid-request",
                        format!("Invalid command.catalog params: {err}"),
                    );
                }
            };
            let result = backend.catalog.query_catalog(&query);
            match serde_json::to_value(result) {
                Ok(val) => IpcResponse::ok(req.id.clone(), val),
                Err(err) => IpcResponse::err(req.id.clone(), "internal-error", err.to_string()),
            }
        }
        "command.exec" => {
            let Some(backend) = command_catalog else {
                return IpcResponse::err(
                    req.id.clone(),
                    "unknown-method",
                    "Unknown method: command.exec (commandCatalog capability not enabled)",
                );
            };
            let exec_req: ExecRequest = match serde_json::from_value(req.params.clone()) {
                Ok(r) => r,
                Err(err) => {
                    return IpcResponse::err(
                        req.id.clone(),
                        "invalid-request",
                        format!("Invalid command.exec params: {err}"),
                    );
                }
            };
            let result = backend.executor.execute(&exec_req);
            match serde_json::to_value(result) {
                Ok(val) => IpcResponse::ok(req.id.clone(), val),
                Err(err) => IpcResponse::err(req.id.clone(), "internal-error", err.to_string()),
            }
        }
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
            let result = if policy.is_allow_all() {
                registry.snapshot_page(&params)
            } else {
                let full = registry.snapshot_page(&AgentSnapshotOptions {
                    section: params.section.clone(),
                    include_off_page: params.include_off_page,
                    limit: Some(0),
                });
                let mut filtered: Vec<AgentComponent> = full
                    .components
                    .into_iter()
                    .filter(|c| {
                        registry
                            .control_id_by_ref(&c.r#ref)
                            .is_some_and(|id| policy.allows_read(&id))
                    })
                    .collect();
                let limit = params.limit.unwrap_or(MAX_SNAPSHOT_COMPONENTS);
                let more = (limit > 0 && filtered.len() > limit).then(|| {
                    let omitted = filtered.len() - limit;
                    filtered.truncate(limit);
                    omitted
                });
                SnapshotResult {
                    components: filtered,
                    more,
                }
            };
            match serde_json::to_value(result) {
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
            let result = if policy.is_allow_all() {
                registry.query(&params)
            } else {
                let raw = registry.query(&params);
                let components: Vec<AgentComponent> = raw
                    .components
                    .into_iter()
                    .filter(|c| {
                        registry
                            .control_id_by_ref(&c.r#ref)
                            .is_some_and(|id| policy.allows_read(&id))
                    })
                    .collect();
                let items = if components.is_empty() {
                    raw.items.map(|_| Vec::new())
                } else {
                    raw.items
                };
                AgentQueryResult { components, items }
            };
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
            if let Err(msg) = validate_ipc_act_params(&req.id, &params) {
                return IpcResponse::err(req.id.clone(), "invalid-request", msg);
            }
            let act_result = if policy.is_allow_all() {
                fit_act_result_to_ipc_frame_for_id(
                    &req.id,
                    registry.act_batch(
                        &params.steps,
                        ActOptions {
                            allow: if allow_decision.is_some() {
                                None
                            } else {
                                allow
                            },
                            allow_decision,
                            cancel,
                            continue_on_error: params.continue_on_error,
                            ..Default::default()
                        },
                    ),
                )
            } else {
                execute_act_with_policy(
                    registry,
                    &req.id,
                    &params,
                    allow,
                    allow_decision,
                    cancel,
                    policy,
                )
            };
            match serde_json::to_value(act_result) {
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

fn execute_act_with_policy(
    registry: &AgentRegistry,
    req_id: &IpcId,
    params: &ActParams,
    allow: Option<&dyn Fn(&AgentActionRequest) -> bool>,
    allow_decision: Option<&dyn Fn(&AgentActionRequest) -> AllowDecision>,
    cancel: Option<&AtomicBool>,
    policy: &ChannelPolicy,
) -> ActResult {
    let policy_decider = |auth_req: &AgentActionRequest| -> AllowDecision {
        let Some(control_id) = registry.control_id_by_ref(&auth_req.r#ref) else {
            return AllowDecision::Deny;
        };
        if !policy.allows_act(&control_id, auth_req) {
            return AllowDecision::Deny;
        }
        if let Some(decider) = allow_decision {
            decider(auth_req)
        } else if let Some(allow_fn) = allow {
            if allow_fn(auth_req) {
                AllowDecision::Allow
            } else {
                AllowDecision::Deny
            }
        } else if auth_req.confirm.is_some() {
            if registry.two_phase_confirm_enabled() {
                AllowDecision::RequireConfirmation
            } else {
                AllowDecision::Deny
            }
        } else {
            AllowDecision::Allow
        }
    };

    let has_expect = params.steps.iter().any(|step| step.action == "expect");
    let mut act_result = if !has_expect {
        registry.act_batch(
            &params.steps,
            ActOptions {
                allow: None,
                allow_decision: Some(&policy_decider),
                cancel,
                continue_on_error: params.continue_on_error,
                ..Default::default()
            },
        )
    } else {
        let mut results = Vec::with_capacity(params.steps.len());
        let mut appeared = Vec::new();
        let mut changes = Vec::new();
        let mut stopped_at = None;
        for (idx, step) in params.steps.iter().enumerate() {
            if cancel.is_some_and(|c| c.load(Ordering::Acquire)) {
                results.push(
                    AgentStepResult::failure(&step.r#ref, &step.action, AgentErrorCode::Canceled)
                        .with_detail("Canceled"),
                );
                stopped_at = Some(idx);
                break;
            }
            let step_res = if step.action == "expect" {
                let readable =
                    match registry.resolve_target_control_id(&step.r#ref, step.row.as_deref()) {
                        Some(id) => policy.allows_read(&id),
                        None => policy.allows_read(&step.r#ref),
                    };
                if !readable {
                    AgentStepResult::failure(&step.r#ref, &step.action, AgentErrorCode::Denied)
                } else {
                    let batch = registry.act_batch(
                        std::slice::from_ref(step),
                        ActOptions {
                            allow: None,
                            allow_decision: Some(&policy_decider),
                            cancel,
                            continue_on_error: false,
                            ..Default::default()
                        },
                    );
                    batch.results.into_iter().next().unwrap_or_else(|| {
                        AgentStepResult::failure(&step.r#ref, &step.action, AgentErrorCode::Denied)
                    })
                }
            } else {
                let batch = registry.act_batch(
                    std::slice::from_ref(step),
                    ActOptions {
                        allow: None,
                        allow_decision: Some(&policy_decider),
                        cancel,
                        continue_on_error: false,
                        ..Default::default()
                    },
                );
                for r in batch.appeared {
                    if !appeared.contains(&r) {
                        appeared.push(r);
                    }
                }
                changes.extend(batch.changes);
                batch.results.into_iter().next().unwrap_or_else(|| {
                    AgentStepResult::failure(&step.r#ref, &step.action, AgentErrorCode::Denied)
                })
            };
            let failed = !step_res.ok;
            results.push(step_res);
            if failed && !params.continue_on_error {
                stopped_at = Some(idx);
                break;
            }
        }
        ActResult {
            ok: results.iter().all(|r| r.ok),
            stopped_at,
            appeared,
            changes,
            changes_truncated: None,
            results,
        }
    };

    // Never leak non-readable controls in `results[i].state`, `appeared`, or `changes`.
    for (idx, res) in act_result.results.iter_mut().enumerate() {
        if res.state.is_some() {
            let row = params.steps.get(idx).and_then(|s| s.row.as_deref());
            let readable = registry
                .resolve_target_control_id(&res.r#ref, row)
                .or_else(|| {
                    params
                        .steps
                        .get(idx)
                        .and_then(|s| registry.resolve_target_control_id(&s.r#ref, row))
                })
                .is_some_and(|id| policy.allows_read(&id));
            if !readable {
                res.state = None;
            }
        }
    }
    act_result.appeared.retain(|r| {
        registry
            .control_id_by_ref(r)
            .is_some_and(|id| policy.allows_read(&id))
    });
    act_result.changes.retain(|ch| policy.allows_read(&ch.id));

    fit_act_result_to_ipc_frame_for_id(req_id, act_result)
}

enum ServerBackend {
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
        // SAFETY: `unlink_registered_sockets_at_exit` has `"C"` ABI, takes no args, and only
        // performs `try_lock` + non-panicking `symlink_metadata`/`remove_file` calls.
        unsafe {
            let _ = atexit(unlink_registered_sockets_at_exit);
        }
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
                fs::remove_file(&path)?;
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

struct SubscriptionState {
    active: bool,
    overflowed: bool,
}

struct SubscriptionEntry {
    guard: ObserveGuard,
    /// Synchronizes subscription closure and overflow reporting with the observe callback's
    /// `try_send` so `unobserve` cannot insert a flush barrier ahead of an in-flight enqueue
    /// or lose an overflow flag that fired just before unsubscribe.
    state: Arc<Mutex<SubscriptionState>>,
}

enum EventWriterItem {
    Event(Box<IpcEvent>),
    Barrier(SyncSender<()>),
}

/// Reusable per-connection `nsh-agent/0.2` NDJSON session manager.
///
/// Tracks streaming `observe`/`unobserve` subscriptions (automatically dropping all
/// [`ObserveGuard`] handles when the session ends), decouples outbound `observe`
/// frame serialization onto a bounded per-session writer thread so stalled clients
/// never block the NSH UI engine thread, dispatches `ping`/`snapshot`/`query`/`act`
/// directly or via an engine-thread dispatcher, and handles read-timeout survival while
/// subscriptions are active.
///
/// Designed both for standalone [`IpcServer`] connections and for apps multiplexing
/// `nsh-agent/0.2` frames onto an existing Unix domain socket alongside legacy protocols.
pub struct IpcSession<W: Write + Send + 'static = UnixStream> {
    writer: Arc<Mutex<W>>,
    backend: Arc<ServerBackend>,
    subscriptions: HashMap<String, SubscriptionEntry>,
    event_tx: Option<SyncSender<EventWriterItem>>,
    event_writer_thread: Option<JoinHandle<()>>,
    dead_subs: Arc<Mutex<Vec<String>>>,
    writer_broken: Arc<AtomicBool>,
    next_sub_num: u64,
}

impl<W: Write + Send + 'static> IpcSession<W> {
    /// Creates a session backed directly by `registry` with fail-closed `confirm` policy.
    pub fn new(writer: Arc<Mutex<W>>, registry: AgentRegistry) -> Self {
        Self::with_policy(writer, registry, None, ChannelPolicy::AllowAll)
    }

    /// Creates a session backed directly by `registry` with a host-side `allow` policy callback.
    pub fn with_allow(writer: Arc<Mutex<W>>, registry: AgentRegistry, allow: AllowPolicy) -> Self {
        Self::with_policy(writer, registry, Some(allow), ChannelPolicy::AllowAll)
    }

    /// Creates a session backed directly by `registry` with an optional `allow` callback and a
    /// [`ChannelPolicy`] filtering `ping`/`snapshot`/`query`/`act`/`observe`.
    pub fn with_policy(
        writer: Arc<Mutex<W>>,
        registry: AgentRegistry,
        allow: Option<AllowPolicy>,
        policy: ChannelPolicy,
    ) -> Self {
        Self::from_backend(
            writer,
            Arc::new(ServerBackend::Direct {
                registry,
                allow,
                command_catalog: None,
                policy,
            }),
        )
    }

    /// Creates a session backed by `registry` and a domain [`CommandCatalog`] + [`CommandExecutor`].
    pub fn with_command_catalog(
        writer: Arc<Mutex<W>>,
        registry: AgentRegistry,
        catalog: Arc<dyn CommandCatalog>,
        executor: Arc<dyn CommandExecutor>,
    ) -> Self {
        Self::from_backend(
            writer,
            Arc::new(ServerBackend::Direct {
                registry,
                allow: None,
                command_catalog: Some(CommandCatalogBackend::new(catalog, executor)),
                policy: ChannelPolicy::AllowAll,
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
                policy: ChannelPolicy::AllowAll,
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
        Self::with_registry_policy_and_dispatcher(
            writer,
            registry,
            ChannelPolicy::AllowAll,
            dispatcher,
        )
    }

    /// Creates a session that marshals `ping`/`snapshot`/`query`/`act` through `dispatcher`
    /// while handling streaming `observe`/`unobserve` subscriptions via `registry` filtered
    /// by `policy`.
    pub fn with_registry_policy_and_dispatcher<F>(
        writer: Arc<Mutex<W>>,
        registry: AgentRegistry,
        policy: ChannelPolicy,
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
                policy,
            }),
        )
    }

    fn from_backend(writer: Arc<Mutex<W>>, backend: Arc<ServerBackend>) -> Self {
        Self {
            writer,
            backend,
            subscriptions: HashMap::new(),
            event_tx: None,
            event_writer_thread: None,
            dead_subs: Arc::new(Mutex::new(Vec::new())),
            writer_broken: Arc::new(AtomicBool::new(false)),
            next_sub_num: 1,
        }
    }

    fn ensure_event_tx(&mut self) -> io::Result<SyncSender<EventWriterItem>> {
        if self.writer_broken.load(Ordering::SeqCst) {
            return Err(io::Error::new(
                io::ErrorKind::BrokenPipe,
                "IPC event writer closed",
            ));
        }
        if let Some(tx) = &self.event_tx {
            return Ok(tx.clone());
        }
        let (tx, rx) = mpsc::sync_channel::<EventWriterItem>(OBSERVE_CHANNEL_CAPACITY);
        let writer = Arc::clone(&self.writer);
        let broken = Arc::clone(&self.writer_broken);
        let handle = thread::Builder::new()
            .name("nsh-agent-ipc-writer".to_string())
            .spawn(move || {
                for item in rx {
                    match item {
                        EventWriterItem::Event(ev) => {
                            if write_json_line(&writer, &ev).is_err() {
                                broken.store(true, Ordering::SeqCst);
                                break;
                            }
                        }
                        EventWriterItem::Barrier(ack) => {
                            let _ = ack.send(());
                        }
                    }
                }
            })?;
        self.event_tx = Some(tx.clone());
        self.event_writer_thread = Some(handle);
        Ok(tx)
    }

    /// Flushes all previously queued observe frames through the event-writer thread before
    /// returning so an `unobserve` acknowledgement acts as a FIFO drain barrier.
    /// Returns `true` ONLY when the writer confirmed all prior frames were flushed.
    fn flush_event_writer_barrier(&self) -> bool {
        if self.writer_broken.load(Ordering::SeqCst) {
            return false;
        }
        let Some(tx) = &self.event_tx else {
            return true;
        };
        let deadline = Instant::now() + Duration::from_millis(50);
        let (ack_tx, ack_rx) = mpsc::sync_channel::<()>(1);
        let mut pending = EventWriterItem::Barrier(ack_tx);
        loop {
            match tx.try_send(pending) {
                Ok(()) => break,
                Err(TrySendError::Full(item)) => {
                    if self.writer_broken.load(Ordering::SeqCst) || Instant::now() >= deadline {
                        return false;
                    }
                    pending = item;
                    thread::sleep(Duration::from_millis(1));
                }
                Err(TrySendError::Disconnected(_)) => return false,
            }
        }
        let rem = deadline.saturating_duration_since(Instant::now());
        if rem.is_zero() {
            return ack_rx.try_recv().is_ok();
        }
        ack_rx.recv_timeout(rem).is_ok()
    }

    /// Removes any `observe` subscriptions that overflowed the bounded event buffer
    /// or failed while writing to the peer socket, dropping their [`ObserveGuard`]s and
    /// notifying the peer when a subscription was dropped due to overflow.
    pub fn prune_dead_subscriptions(&mut self) {
        let dead = {
            let mut lock = self.dead_subs.lock().unwrap_or_else(|e| e.into_inner());
            std::mem::take(&mut *lock)
        };
        let broken = self.writer_broken.load(Ordering::SeqCst);
        for sub_id in dead {
            if self.subscriptions.remove(&sub_id).is_some() && !broken {
                let notice = json!({
                    "event": "observe-dropped",
                    "subscriptionId": sub_id,
                    "reason": "overflow"
                });
                if write_json_line(&self.writer, &notice).is_err() {
                    self.writer_broken.store(true, Ordering::SeqCst);
                }
            }
        }
        if self.writer_broken.load(Ordering::SeqCst) {
            self.subscriptions.clear();
        }
    }

    /// Returns the synchronized writer shared between RPC responses and streaming `observe` events.
    pub fn writer(&self) -> &Arc<Mutex<W>> {
        &self.writer
    }

    /// Returns `true` while at least one streaming `observe` subscription is active.
    pub fn has_subscriptions(&self) -> bool {
        !self.writer_broken.load(Ordering::SeqCst)
            && self
                .subscriptions
                .values()
                .any(|entry| entry.state.lock().unwrap_or_else(|e| e.into_inner()).active)
    }

    /// Returns the number of active streaming `observe` subscriptions.
    pub fn subscription_count(&self) -> usize {
        if self.writer_broken.load(Ordering::SeqCst) {
            return 0;
        }
        self.subscriptions
            .values()
            .filter(|entry| entry.state.lock().unwrap_or_else(|e| e.into_inner()).active)
            .count()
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
        self.prune_dead_subscriptions();

        enum ObserveBackend {
            Direct(AgentRegistry, ChannelPolicy),
            DispatchedWithRegistry(AgentRegistry, ChannelPolicy),
            None,
        }

        let observe_backend = match self.backend.as_ref() {
            ServerBackend::Direct {
                registry, policy, ..
            } => ObserveBackend::Direct(registry.clone(), policy.clone()),
            ServerBackend::Dispatched {
                registry: Some(registry),
                policy,
                ..
            } => ObserveBackend::DispatchedWithRegistry(registry.clone(), policy.clone()),
            ServerBackend::Dispatched { registry: None, .. } => ObserveBackend::None,
        };

        match (req.method.as_str(), observe_backend) {
            (
                "observe",
                ObserveBackend::Direct(registry, policy)
                | ObserveBackend::DispatchedWithRegistry(registry, policy),
            ) => match serde_json::from_value::<ObserveOptions>(req.params.clone()) {
                Ok(opts) => match self.ensure_event_tx() {
                    Ok(tx) => {
                        let sub_id = format!("sub-{}", self.next_sub_num);
                        self.next_sub_num += 1;
                        let event_sub_id = sub_id.clone();
                        let state = Arc::new(Mutex::new(SubscriptionState {
                            active: true,
                            overflowed: false,
                        }));
                        let state_cb = Arc::clone(&state);
                        let broken_cb = Arc::clone(&self.writer_broken);
                        let dead_subs_cb = Arc::clone(&self.dead_subs);
                        let guard = registry.observe(
                            move |change| {
                                if !policy.allows_read(&change.id) {
                                    return;
                                }
                                let mut st = state_cb.lock().unwrap_or_else(|e| e.into_inner());
                                if !st.active || broken_cb.load(Ordering::SeqCst) {
                                    return;
                                }
                                let frame = IpcEvent::change(&event_sub_id, change.clone());
                                match tx.try_send(EventWriterItem::Event(Box::new(frame))) {
                                    Ok(()) => {}
                                    Err(TrySendError::Full(_))
                                    | Err(TrySendError::Disconnected(_)) => {
                                        st.active = false;
                                        st.overflowed = true;
                                        let mut dead =
                                            dead_subs_cb.lock().unwrap_or_else(|e| e.into_inner());
                                        dead.push(event_sub_id.clone());
                                    }
                                }
                            },
                            opts,
                        );
                        self.subscriptions
                            .insert(sub_id.clone(), SubscriptionEntry { guard, state });
                        IpcResponse::ok(req.id.clone(), json!({ "subscriptionId": sub_id }))
                    }
                    Err(err) => IpcResponse::err(
                        req.id.clone(),
                        "internal-error",
                        format!("Failed to start observe writer: {err}"),
                    ),
                },
                Err(err) => IpcResponse::err(
                    req.id.clone(),
                    "invalid-request",
                    format!("Invalid observe params: {err}"),
                ),
            },
            (
                "unobserve",
                ObserveBackend::Direct(_, _) | ObserveBackend::DispatchedWithRegistry(_, _),
            ) => match serde_json::from_value::<UnobserveParams>(req.params.clone()) {
                Ok(params) => {
                    if let Some(removed) = self.subscriptions.remove(&params.subscription_id) {
                        drop(removed.guard);
                        // Synchronize closure and overflow inspection with any in-flight
                        // listener callback BEFORE inserting the flush barrier so no event can
                        // enqueue after the barrier and an overflow racing with `unobserve`
                        // is never silently swallowed.
                        let overflowed = {
                            let mut st = removed.state.lock().unwrap_or_else(|e| e.into_inner());
                            st.active = false;
                            st.overflowed
                        };
                        // Drain queued event frames on the writer thread BEFORE writing the
                        // `unobserve` reply so clients can rely on `unobserve` as a barrier.
                        // Report `"drained": false` if overflow occurred or flush timed out.
                        let drained = !overflowed && self.flush_event_writer_barrier();
                        if drained {
                            IpcResponse::ok(req.id.clone(), json!({ "unsubscribed": true }))
                        } else {
                            IpcResponse::ok(
                                req.id.clone(),
                                json!({ "unsubscribed": true, "drained": false }),
                            )
                        }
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
            },
            _ => match self.backend.as_ref() {
                ServerBackend::Direct {
                    registry,
                    allow,
                    command_catalog,
                    policy,
                } => {
                    let allow_ref = allow
                        .as_ref()
                        .map(|f| f.as_ref() as &dyn Fn(&AgentActionRequest) -> bool);
                    dispatch_request_with_catalog_and_options(
                        registry,
                        command_catalog.as_ref(),
                        &req,
                        allow_ref,
                        None,
                        None,
                        policy,
                    )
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

        let response = if matches!(req_id, IpcId::Null) {
            IpcResponse::err(
                IpcId::Null,
                "invalid-request",
                "Request `id` must be a string or number",
            )
        } else {
            match serde_json::from_value::<IpcRequest>(raw_val) {
                Ok(req) => self.handle_request(req),
                Err(err) => IpcResponse::err(
                    req_id,
                    "invalid-request",
                    format!("Invalid request envelope: {err}"),
                ),
            }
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
        self.run_connection_inner(reader, None, None)
    }

    fn run_connection_inner<R: BufRead>(
        &mut self,
        reader: &mut R,
        shutdown: Option<&AtomicBool>,
        idle_timeout: Option<Duration>,
    ) -> io::Result<()> {
        let mut line_buf = Vec::new();
        let mut last_activity = Instant::now();
        loop {
            self.prune_dead_subscriptions();
            if shutdown.is_some_and(|flag| flag.load(Ordering::SeqCst))
                || self.writer_broken.load(Ordering::SeqCst)
            {
                break;
            }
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
                Ok(LineRead::Line(line)) => {
                    last_activity = Instant::now();
                    line
                }
                Err(err) if err.kind() == io::ErrorKind::Interrupted => continue,
                Err(err)
                    if matches!(
                        err.kind(),
                        io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut
                    ) =>
                {
                    if shutdown.is_some_and(|flag| flag.load(Ordering::SeqCst))
                        || self.writer_broken.load(Ordering::SeqCst)
                    {
                        break;
                    }
                    self.prune_dead_subscriptions();
                    if self.has_subscriptions() {
                        last_activity = Instant::now();
                        continue;
                    }
                    if let Some(limit) = idle_timeout
                        && last_activity.elapsed() < limit
                    {
                        continue;
                    }
                    break;
                }
                Err(err) if err.kind() == io::ErrorKind::InvalidData => {
                    let resp = IpcResponse::err(
                        IpcId::Null,
                        "invalid-json",
                        format!("Invalid UTF-8 frame: {err}"),
                    );
                    let _ = self.send_response(&resp);
                    break;
                }
                Err(err) => return Err(err),
            };

            self.handle_line(&line)?;
        }
        Ok(())
    }
}

impl<W: Write + Send + 'static> Drop for IpcSession<W> {
    fn drop(&mut self) {
        self.subscriptions.clear();
        drop(self.event_tx.take());
        if let Some(handle) = self.event_writer_thread.take() {
            let _ = handle.join();
        }
    }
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
    buffered_events: VecDeque<(IpcEvent, usize)>,
    buffered_event_bytes: usize,
    buffered_events_dropped: bool,
    dropped_subscriptions: HashSet<String>,
    last_send_wrote_zero_bytes: bool,
    partial_line: Vec<u8>,
    partial_overflow: bool,
}

impl IpcClient {
    pub fn connect(socket_path: impl AsRef<Path>, timeout: Duration) -> io::Result<Self> {
        let stream = UnixStream::connect(socket_path)?;
        if !verify_same_uid(&stream) {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "IPC server peer UID does not match current user",
            ));
        }
        stream.set_read_timeout(Some(timeout))?;
        stream.set_write_timeout(Some(timeout))?;
        let writer = stream.try_clone()?;
        Ok(Self {
            reader: BufReader::new(stream),
            writer,
            buffered_events: VecDeque::new(),
            buffered_event_bytes: 0,
            buffered_events_dropped: false,
            dropped_subscriptions: HashSet::new(),
            last_send_wrote_zero_bytes: false,
            partial_line: Vec::new(),
            partial_overflow: false,
        })
    }

    /// Connects to `socket_path` using a cancellable non-blocking socket + `poll()` bounded
    /// by an absolute `deadline`, verifying same-UID peer credentials and closing the socket
    /// immediately on timeout or UID mismatch with zero leaked threads.
    pub fn connect_until(socket_path: impl AsRef<Path>, deadline: Instant) -> io::Result<Self> {
        let stream = connect_unix_nonblocking_until(socket_path.as_ref(), deadline)?;
        if !verify_same_uid(&stream) {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "IPC server peer UID does not match current user",
            ));
        }
        let post_rem = deadline.saturating_duration_since(Instant::now());
        if post_rem.is_zero() {
            return Err(io::Error::new(
                io::ErrorKind::TimedOut,
                "IPC connect exceeded deadline",
            ));
        }
        stream.set_read_timeout(Some(post_rem))?;
        stream.set_write_timeout(Some(post_rem))?;
        let writer = stream.try_clone()?;
        Ok(Self {
            reader: BufReader::new(stream),
            writer,
            buffered_events: VecDeque::new(),
            buffered_event_bytes: 0,
            buffered_events_dropped: false,
            dropped_subscriptions: HashSet::new(),
            last_send_wrote_zero_bytes: false,
            partial_line: Vec::new(),
            partial_overflow: false,
        })
    }

    /// Returns `true` if the immediately preceding [`Self::send`] / [`Self::send_until`]
    /// failed before writing a single byte to the socket (e.g. peer closed an idle socket).
    pub fn last_send_wrote_zero_bytes(&self) -> bool {
        self.last_send_wrote_zero_bytes
    }

    /// Returns `true` (and clears the flag) if one or more buffered observe events were
    /// dropped due to buffer count or byte limits while awaiting a response.
    pub fn take_dropped_events_flag(&mut self) -> bool {
        std::mem::take(&mut self.buffered_events_dropped)
    }

    /// Returns `true` if the server reported that subscription `sub_id` was dropped due to
    /// server-side event overflow.
    pub fn is_subscription_dropped(&self, sub_id: &str) -> bool {
        self.dropped_subscriptions.contains(sub_id)
    }

    /// Drains all currently buffered out-of-band observe events in FIFO order without
    /// performing socket I/O.
    pub fn drain_buffered_events(&mut self) -> Vec<IpcEvent> {
        self.buffered_event_bytes = 0;
        self.buffered_events.drain(..).map(|(ev, _)| ev).collect()
    }

    /// Updates the socket read timeout (useful for bounded event-wait loops).
    pub fn set_read_timeout(&mut self, timeout: Option<Duration>) -> io::Result<()> {
        self.reader.get_ref().set_read_timeout(timeout)
    }

    /// Reads one newline-delimited frame while preserving partial bytes in `self.partial_line`
    /// across `WouldBlock`/`TimedOut` retries and enforcing an optional absolute `deadline`
    /// before every underlying blocking socket read.
    fn read_line_framed(&mut self, deadline: Option<Instant>) -> io::Result<LineRead> {
        // Once an oversized frame poisons this connection, reject immediately without
        // waiting indefinitely for a peer to terminate a malformed frame.
        if self.partial_overflow {
            return Ok(LineRead::TooLong);
        }
        loop {
            if let Some(dl) = deadline {
                let rem = dl.saturating_duration_since(Instant::now());
                if rem.is_zero() {
                    return Err(io::Error::new(
                        io::ErrorKind::TimedOut,
                        "IPC read exceeded deadline",
                    ));
                }
                self.reader.get_ref().set_read_timeout(Some(rem))?;
            }
            let available = self.reader.fill_buf()?;
            if available.is_empty() {
                if self.partial_line.is_empty() {
                    return Ok(LineRead::Eof);
                }
                let raw = std::mem::take(&mut self.partial_line);
                let line = String::from_utf8(raw).map_err(|err| {
                    io::Error::new(io::ErrorKind::InvalidData, format!("Invalid UTF-8: {err}"))
                })?;
                return Ok(LineRead::Line(line));
            }

            if let Some(pos) = available.iter().position(|&b| b == b'\n') {
                let slice = &available[..pos];
                if self.partial_line.len() + slice.len() > MAX_RESPONSE_LINE_BYTES {
                    self.partial_overflow = true;
                    self.partial_line.clear();
                    self.reader.consume(pos + 1);
                    return Ok(LineRead::TooLong);
                }
                self.partial_line.extend_from_slice(slice);
                self.reader.consume(pos + 1);
                let mut raw = std::mem::take(&mut self.partial_line);
                if raw.last() == Some(&b'\r') {
                    raw.pop();
                }
                let line = String::from_utf8(raw).map_err(|err| {
                    io::Error::new(io::ErrorKind::InvalidData, format!("Invalid UTF-8: {err}"))
                })?;
                return Ok(LineRead::Line(line));
            }

            let avail_len = available.len();
            if self.partial_line.len() + avail_len > MAX_RESPONSE_LINE_BYTES {
                self.partial_overflow = true;
                self.partial_line.clear();
                self.reader.consume(avail_len);
                return Ok(LineRead::TooLong);
            }
            self.partial_line.extend_from_slice(available);
            self.reader.consume(avail_len);
        }
    }

    /// Sends `req` and reads lines until the matching [`IpcResponse`] arrives.
    /// Any streaming [`IpcEvent`] frames arriving beforehand are buffered for [`Self::read_event`].
    pub fn send(&mut self, req: &IpcRequest) -> io::Result<IpcResponse> {
        self.send_inner(req, None)
    }

    /// Sends `req` and waits for the matching [`IpcResponse`], enforcing an absolute
    /// `deadline` across socket writes and every individual read chunk/frame, and restoring
    /// the client's original read/write timeouts on exit.
    pub fn send_until(&mut self, req: &IpcRequest, deadline: Instant) -> io::Result<IpcResponse> {
        let orig_read = self.reader.get_ref().read_timeout().ok().flatten();
        let orig_write = self.writer.write_timeout().ok().flatten();
        let res = self.send_inner(req, Some(deadline));
        let _ = self.reader.get_ref().set_read_timeout(orig_read);
        let _ = self.writer.set_write_timeout(orig_write);
        res
    }

    fn send_inner(
        &mut self,
        req: &IpcRequest,
        deadline: Option<Instant>,
    ) -> io::Result<IpcResponse> {
        self.last_send_wrote_zero_bytes = false;
        let mut bytes = serde_json::to_vec(req)
            .map_err(|err| io::Error::new(io::ErrorKind::InvalidData, err))?;
        bytes.push(b'\n');
        let mut written = 0usize;
        while written < bytes.len() {
            if let Some(dl) = deadline {
                let rem = dl.saturating_duration_since(Instant::now());
                if rem.is_zero() {
                    if written == 0 {
                        self.last_send_wrote_zero_bytes = true;
                    }
                    return Err(io::Error::new(
                        io::ErrorKind::TimedOut,
                        "IPC request exceeded deadline during write",
                    ));
                }
                self.writer.set_write_timeout(Some(rem))?;
            }
            match self.writer.write(&bytes[written..]) {
                Ok(0) => {
                    if written == 0 {
                        self.last_send_wrote_zero_bytes = true;
                    }
                    return Err(io::Error::new(
                        io::ErrorKind::WriteZero,
                        "IPC socket closed during write",
                    ));
                }
                Ok(n) => written += n,
                Err(err) if err.kind() == io::ErrorKind::Interrupted => continue,
                Err(err) => {
                    if written == 0 {
                        self.last_send_wrote_zero_bytes = true;
                    }
                    return Err(err);
                }
            }
        }
        self.writer.flush()?;

        loop {
            match self.read_line_framed(deadline)? {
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
                        if val.get("event").and_then(Value::as_str) == Some("observe-dropped") {
                            if let Some(sub_id) = val.get("subscriptionId").and_then(Value::as_str)
                            {
                                self.dropped_subscriptions.insert(sub_id.to_string());
                            }
                            self.buffered_events_dropped = true;
                            continue;
                        }
                        let ev: IpcEvent = serde_json::from_value(val)
                            .map_err(|err| io::Error::new(io::ErrorKind::InvalidData, err))?;
                        let ev_bytes = line.len();
                        if ev_bytes > MAX_BUFFERED_EVENT_BYTES {
                            self.buffered_events_dropped = true;
                        } else {
                            while self.buffered_events.len() >= MAX_BUFFERED_EVENTS
                                || self.buffered_event_bytes + ev_bytes > MAX_BUFFERED_EVENT_BYTES
                            {
                                if let Some((_, dropped_bytes)) = self.buffered_events.pop_front() {
                                    self.buffered_event_bytes =
                                        self.buffered_event_bytes.saturating_sub(dropped_bytes);
                                    self.buffered_events_dropped = true;
                                } else {
                                    break;
                                }
                            }
                            self.buffered_event_bytes += ev_bytes;
                            self.buffered_events.push_back((ev, ev_bytes));
                        }
                        continue;
                    }
                    let resp: IpcResponse = serde_json::from_value(val)
                        .map_err(|err| io::Error::new(io::ErrorKind::InvalidData, err))?;
                    if resp.id != req.id {
                        return Err(io::Error::new(
                            io::ErrorKind::InvalidData,
                            format!(
                                "IPC response id mismatch: expected {:?}, got {:?}",
                                req.id, resp.id
                            ),
                        ));
                    }
                    if let Some(dl) = deadline
                        && Instant::now() > dl
                    {
                        return Err(io::Error::new(
                            io::ErrorKind::TimedOut,
                            "IPC response arrived after deadline",
                        ));
                    }
                    return Ok(resp);
                }
            }
        }
    }

    /// Reads the next streaming [`IpcEvent`] frame (draining buffered events first).
    pub fn read_event(&mut self) -> io::Result<IpcEvent> {
        self.read_event_inner(None)
    }

    /// Reads the next streaming [`IpcEvent`] frame bounded by an absolute `deadline`,
    /// preserving any partial frame bytes if the read times out mid-frame and restoring
    /// the client's original read timeout on exit.
    pub fn read_event_until(&mut self, deadline: Instant) -> io::Result<IpcEvent> {
        let orig_read = self.reader.get_ref().read_timeout().ok().flatten();
        let res = self.read_event_inner(Some(deadline));
        let _ = self.reader.get_ref().set_read_timeout(orig_read);
        res
    }

    fn read_event_inner(&mut self, deadline: Option<Instant>) -> io::Result<IpcEvent> {
        if let Some((ev, ev_bytes)) = self.buffered_events.pop_front() {
            self.buffered_event_bytes = self.buffered_event_bytes.saturating_sub(ev_bytes);
            return Ok(ev);
        }
        match self.read_line_framed(deadline)? {
            LineRead::Eof => Err(io::Error::new(
                io::ErrorKind::UnexpectedEof,
                "IPC stream ended while waiting for event",
            )),
            LineRead::TooLong => Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "IPC event line exceeded maximum size",
            )),
            LineRead::Line(line) => {
                let val: Value = serde_json::from_str(&line)
                    .map_err(|err| io::Error::new(io::ErrorKind::InvalidData, err))?;
                if val.get("event").and_then(Value::as_str) == Some("observe-dropped") {
                    let sub_id = val
                        .get("subscriptionId")
                        .and_then(Value::as_str)
                        .map(str::to_string);
                    if let Some(ref id) = sub_id {
                        self.dropped_subscriptions.insert(id.clone());
                    }
                    self.buffered_events_dropped = true;
                    // Surface as a subscription-level `ErrorKind::Other` (not `ConnectionReset`)
                    // with the affected subscription ID so multiplexed clients know the transport
                    // and other subscriptions on this socket remain healthy.
                    let msg = match sub_id {
                        Some(id) => format!(
                            "IPC observe subscription `{id}` was dropped by server due to event overflow"
                        ),
                        None => {
                            "IPC observe subscription was dropped by server due to event overflow"
                                .to_string()
                        }
                    };
                    return Err(io::Error::other(msg));
                }
                if val.get("event").is_none() {
                    return Err(io::Error::new(
                        io::ErrorKind::InvalidData,
                        "Received unexpected non-event frame while reading observe stream",
                    ));
                }
                serde_json::from_value(val)
                    .map_err(|err| io::Error::new(io::ErrorKind::InvalidData, err))
            }
        }
    }
}
