#![forbid(unsafe_code)]

use std::collections::HashMap;
use std::io::{self, BufRead, Write};
use std::os::unix::net::UnixStream;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, SyncSender, TrySendError};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use super::dispatch::{CommandCatalogBackend, dispatch_request_with_catalog_and_options};
use super::server::{LineRead, ServerBackend, read_bounded_line_into, write_json_line};
use super::{
    AllowPolicy, ChannelPolicy, MAX_LINE_BYTES, MAX_SUBSCRIPTIONS_PER_SESSION,
    OBSERVE_CHANNEL_CAPACITY,
};
use crate::catalog::{CommandCatalog, CommandExecutor};
use crate::guard::AgentActionRequest;
use crate::registry::{AgentRegistry, ObserveGuard};
use crate::types::ObserveOptions;
use crate::wire::{IpcEvent, IpcId, IpcRequest, IpcResponse, UnobserveParams};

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

    pub(super) fn from_backend(writer: Arc<Mutex<W>>, backend: Arc<ServerBackend>) -> Self {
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
                Ok(opts) => {
                    if self.subscriptions.len() >= MAX_SUBSCRIPTIONS_PER_SESSION {
                        return IpcResponse::err(
                            req.id.clone(),
                            "invalid-request",
                            format!(
                                "Maximum observe subscriptions per connection ({MAX_SUBSCRIPTIONS_PER_SESSION}) reached"
                            ),
                        );
                    }
                    match self.ensure_event_tx() {
                        Ok(tx) => {
                            let sub_id = crate::types::SubscriptionId::from_seq(self.next_sub_num)
                                .into_inner();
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
                                            let mut dead = dead_subs_cb
                                                .lock()
                                                .unwrap_or_else(|e| e.into_inner());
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
                    }
                }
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

    pub(super) fn run_connection_inner<R: BufRead>(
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
