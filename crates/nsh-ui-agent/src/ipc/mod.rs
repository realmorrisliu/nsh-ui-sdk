#![deny(unsafe_code)]

mod client;
mod discovery;
mod dispatch;
mod manifest;
mod server;
mod session;
#[allow(unsafe_code)]
mod unix_ffi;

use std::collections::HashSet;
use std::sync::Arc;
use std::time::Duration;

use crate::guard::AgentActionRequest;
pub use crate::wire::{
    ActParams, ActResult, IpcError, IpcEvent, IpcId, IpcRequest, IpcResponse, ObserveResult,
    PingResult, SnapshotResult, UnobserveParams, UnobserveResult,
};

pub use client::{IpcClient, send_request};
pub use discovery::{
    DiscoveredSocket, app_socket_dir, app_socket_path, app_socket_prefix_in,
    default_discovery_dirs, default_socket_dir, default_socket_path, discover_sockets,
    discover_sockets_in, discover_sockets_in_checked, discover_sockets_in_until,
    discover_sockets_in_until_checked,
};
pub use dispatch::{
    CommandCatalogBackend, MAX_IPC_ACT_STEPS, dispatch_request, dispatch_request_with_catalog,
    dispatch_request_with_catalog_and_options, dispatch_request_with_options,
    dispatch_request_with_policy, fit_act_result_to_ipc_frame, fit_act_result_to_ipc_frame_for_id,
    validate_ipc_act_params,
};
pub use manifest::{
    AppDiscoveryManifest, AppManifestGuard, app_control_socket_path, app_data_dir,
    app_manifest_path, discover_app_manifest, discover_app_manifest_in, write_app_manifest,
};
pub use server::{
    IpcServer, SocketCleanupGuard, register_process_exit_socket_cleanup, register_socket_cleanup,
};
pub use session::IpcSession;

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

/// Maximum concurrent `observe` subscriptions permitted on a single [`IpcSession`].
pub const MAX_SUBSCRIPTIONS_PER_SESSION: usize = 32;

/// Maximum concurrent client connections accepted by [`IpcServer`].
pub const MAX_CONCURRENT_CONNECTIONS: usize = 32;

const CONNECTION_READ_POLL_TIMEOUT: Duration = Duration::from_millis(250);
const CONNECTION_WRITE_TIMEOUT: Duration = Duration::from_secs(2);
const DEFAULT_IDLE_TIMEOUT: Duration = Duration::from_secs(60);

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
