//! Isolated POSIX `unsafe` FFI for Unix domain sockets, non-blocking connect,
//! same-UID peer credential checks, and process-exit `atexit` registration.

use std::io;
use std::os::fd::{AsRawFd, FromRawFd, RawFd};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::net::UnixStream;
use std::path::Path;
use std::thread;
use std::time::{Duration, Instant};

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
            libc::close(self.0);
        }
    }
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
    let path_bytes = path.as_os_str().as_bytes();
    if path_bytes.is_empty() || path_bytes.contains(&0) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "invalid Unix socket path",
        ));
    }

    // SAFETY: `sockaddr_un` is a plain C struct where all-zero bytes are valid.
    let mut addr: libc::sockaddr_un = unsafe { std::mem::zeroed() };
    if path_bytes.len() >= addr.sun_path.len() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "path must be shorter than SUN_LEN",
        ));
    }
    addr.sun_family = libc::AF_UNIX as libc::sa_family_t;
    for (dst, &src) in addr.sun_path.iter_mut().zip(path_bytes.iter()) {
        *dst = src as libc::c_char;
    }
    let path_offset = std::mem::offset_of!(libc::sockaddr_un, sun_path);
    let addr_len = (path_offset + path_bytes.len() + 1) as libc::socklen_t;
    #[cfg(any(
        target_os = "macos",
        target_os = "ios",
        target_os = "freebsd",
        target_os = "openbsd",
        target_os = "netbsd",
        target_os = "dragonfly"
    ))]
    {
        addr.sun_len = addr_len as u8;
    }

    // SAFETY: Standard POSIX AF_UNIX stream socket creation with FD_CLOEXEC and non-blocking connect.
    #[cfg(any(target_os = "linux", target_os = "android"))]
    let raw_fd = unsafe { libc::socket(libc::AF_UNIX, libc::SOCK_STREAM | libc::SOCK_CLOEXEC, 0) };
    #[cfg(not(any(target_os = "linux", target_os = "android")))]
    let raw_fd = unsafe { libc::socket(libc::AF_UNIX, libc::SOCK_STREAM, 0) };
    if raw_fd < 0 {
        return Err(io::Error::last_os_error());
    }
    let fd = OwnedRawFd(raw_fd);
    if unsafe { libc::fcntl(fd.0, libc::F_SETFD, libc::FD_CLOEXEC) } < 0 {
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
        let yes: libc::c_int = 1;
        if unsafe {
            libc::setsockopt(
                fd.0,
                libc::SOL_SOCKET,
                libc::SO_NOSIGPIPE,
                (&yes as *const libc::c_int).cast(),
                std::mem::size_of::<libc::c_int>() as libc::socklen_t,
            )
        } < 0
        {
            return Err(io::Error::last_os_error());
        }
    }

    let orig_flags = unsafe { libc::fcntl(fd.0, libc::F_GETFL, 0) };
    if orig_flags < 0 {
        return Err(io::Error::last_os_error());
    }
    if unsafe { libc::fcntl(fd.0, libc::F_SETFL, orig_flags | libc::O_NONBLOCK) } < 0 {
        return Err(io::Error::last_os_error());
    }

    loop {
        let rc = unsafe {
            libc::connect(
                fd.0,
                (&addr as *const libc::sockaddr_un).cast::<libc::sockaddr>(),
                addr_len,
            )
        };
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
            err.kind() == io::ErrorKind::WouldBlock || err.raw_os_error() == Some(libc::EAGAIN);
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
        if err.raw_os_error() != Some(libc::EINPROGRESS) {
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
            let timeout_ms = rem.as_millis().min(i32::MAX as u128).max(1) as libc::c_int;
            let mut pfd = libc::pollfd {
                fd: fd.0,
                events: libc::POLLOUT,
                revents: 0,
            };
            let prc = unsafe { libc::poll(&mut pfd, 1, timeout_ms) };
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
            let mut so_err: libc::c_int = 0;
            let mut so_len = std::mem::size_of::<libc::c_int>() as libc::socklen_t;
            if unsafe {
                libc::getsockopt(
                    fd.0,
                    libc::SOL_SOCKET,
                    libc::SO_ERROR,
                    (&mut so_err as *mut libc::c_int).cast(),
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

    if unsafe { libc::fcntl(fd.0, libc::F_SETFL, orig_flags) } < 0 {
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

pub(super) fn current_euid() -> libc::uid_t {
    // SAFETY: `geteuid()` has no preconditions and is thread-safe.
    unsafe { libc::geteuid() }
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
        let mut peer_uid = libc::uid_t::MAX;
        let mut peer_gid = libc::gid_t::MAX;
        // SAFETY: `as_raw_fd()` returns a valid open socket descriptor for `stream`.
        let rc = unsafe { libc::getpeereid(stream.as_raw_fd(), &mut peer_uid, &mut peer_gid) };
        rc == 0 && peer_uid == expected
    }
    #[cfg(any(target_os = "linux", target_os = "android"))]
    {
        let mut cred = libc::ucred {
            pid: 0,
            uid: libc::uid_t::MAX,
            gid: libc::gid_t::MAX,
        };
        let mut len = std::mem::size_of::<libc::ucred>() as libc::socklen_t;
        // SAFETY: `cred` is properly aligned and `len` matches its byte size.
        let rc = unsafe {
            libc::getsockopt(
                stream.as_raw_fd(),
                libc::SOL_SOCKET,
                libc::SO_PEERCRED,
                (&mut cred as *mut libc::ucred).cast(),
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
        let _ = libc::atexit(cb);
    }
}
