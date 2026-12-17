#![forbid(unsafe_code)]

use std::collections::{HashSet, VecDeque};
use std::io::{self, BufRead, BufReader, Write};
use std::os::unix::net::UnixStream;
use std::path::Path;
use std::time::{Duration, Instant};

use serde_json::Value;

use super::server::LineRead;
use super::unix_ffi::{connect_unix_nonblocking_until, verify_same_uid};
use super::{MAX_BUFFERED_EVENT_BYTES, MAX_BUFFERED_EVENTS, MAX_RESPONSE_LINE_BYTES};
use crate::wire::{IpcEvent, IpcRequest, IpcResponse};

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
