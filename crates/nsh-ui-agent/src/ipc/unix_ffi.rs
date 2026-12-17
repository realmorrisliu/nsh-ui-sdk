//! Isolated raw POSIX `unsafe` FFI for Unix domain sockets, non-blocking connect,
//! same-UID peer credential checks, and process-exit `atexit` registration.

use std::io;
use std::os::fd::{AsRawFd, FromRawFd, RawFd};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::net::UnixStream;
use std::path::Path;
use std::thread;
use std::time::{Duration, Instant};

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
pub(super) fn connect_unix_nonblocking_until(
    path: &Path,
    deadline: Instant,
) -> io::Result<UnixStream> {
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
pub(super) fn connect_unix_nonblocking_until(
    path: &Path,
    deadline: Instant,
) -> io::Result<UnixStream> {
    if Instant::now() >= deadline {
        return Err(io::Error::new(
            io::ErrorKind::TimedOut,
            "IPC connect exceeded deadline",
        ));
    }
    UnixStream::connect(path)
}

pub(super) fn current_euid() -> u32 {
    // SAFETY: `geteuid()` has no preconditions and is thread-safe.
    unsafe { geteuid() }
}

pub(super) fn verify_same_uid(stream: &UnixStream) -> bool {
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

pub(super) fn register_atexit(cb: extern "C" fn()) {
    // SAFETY: `cb` has `"C"` ABI, takes no args, and the caller guarantees it only performs
    // async-exit-safe, non-panicking cleanup.
    unsafe {
        let _ = atexit(cb);
    }
}
