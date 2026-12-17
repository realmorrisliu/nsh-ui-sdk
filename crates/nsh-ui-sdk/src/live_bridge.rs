//! Non-intrusive live window Agent bridge and background-launch guards.
//!
//! Enables external agents to inspect and drive any `nsh-ui-sdk` application
//! purely in-process over semantic controls — without ever moving the OS cursor
//! or stealing foreground window focus.
//!
//! Built-in safety invariants learned from production desktop apps (`cadio`,
//! `m3`, `alan-gui`, `slowpage`):
//! - **Unified background launch**: [`is_background_launch_requested`] checks
//!   `NSH_AGENT_BACKGROUND` (plus an optional app-specific env var) and
//!   [`should_apply_startup_activation`] prevents startup tray/chrome effects
//!   from calling `activateIgnoringOtherApps(true)` while launched in background.
//! - **Borrow-safe re-entrancy refusal**: [`LiveAgentBridge`] tracks in-flight
//!   execution via an RAII atomic guard and returns [`LiveBridgeError::Reentrant`]
//!   instead of panicking if an action handler calls back into the bridge.
//! - **Scoped policy propagation**: [`LiveAgentBridge::act_with_policy`] installs
//!   a request-scoped typed policy readable via [`current_bridge_policy`] inside
//!   semantic action handlers, guaranteed to pop even on unwind.
//! - **Clean unmount lifecycle**: [`use_live_agent_bridge`] attaches the window's
//!   [`AgentRegistry`] and automatically detaches it via `nsh_core::prelude::cleanup`.

use std::any::Any;
use std::cell::RefCell;
use std::fmt;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use nsh_core::prelude::cleanup;
use nsh_ui_agent::{
    ActOptions, AgentComponent, AgentRegistry, AgentSnapshotOptions, AgentStep, AgentStepResult,
    MAX_SNAPSHOT_COMPONENTS,
};

use crate::agent::use_agent_root;

/// Standard environment variable requesting non-intrusive background launch
/// (`"1"`, `"true"`, `"yes"`, or `"on"`, case-insensitive) across all NSH apps.
pub const ENV_AGENT_BACKGROUND: &str = "NSH_AGENT_BACKGROUND";

fn is_truthy_env(value: Option<&str>) -> bool {
    value.map(str::trim).is_some_and(|v| {
        v == "1"
            || v.eq_ignore_ascii_case("true")
            || v.eq_ignore_ascii_case("yes")
            || v.eq_ignore_ascii_case("on")
    })
}

/// Pure evaluator for background launch flags (`NSH_AGENT_BACKGROUND` or an
/// optional app-specific override such as `CADIO_NSH_BACKGROUND`).
pub fn eval_background_launch(global_val: Option<&str>, app_val: Option<&str>) -> bool {
    is_truthy_env(global_val) || is_truthy_env(app_val)
}

/// Returns `true` when non-intrusive background launch is requested via
/// [`ENV_AGENT_BACKGROUND`] (`NSH_AGENT_BACKGROUND`) or an optional app-specific
/// environment variable (for example `Some("CADIO_NSH_BACKGROUND")`).
pub fn is_background_launch_requested(app_env_var: Option<&str>) -> bool {
    let global = std::env::var(ENV_AGENT_BACKGROUND).ok();
    let app = app_env_var.and_then(|k| std::env::var(k).ok());
    eval_background_launch(global.as_deref(), app.as_deref())
}

/// Decides whether a startup window/tray visibility effect should activate the
/// application (for example calling `activateIgnoringOtherApps(true)` on macOS).
///
/// On initial startup in background mode (`is_initial && visible && background`),
/// returns `false` so agent-launched background windows never steal foreground
/// focus; subsequent hide/reopen transitions still return `true`.
pub fn should_apply_startup_activation(is_initial: bool, visible: bool, background: bool) -> bool {
    !(is_initial && visible && background)
}

/// Error returned by [`LiveAgentBridge`] operations.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LiveBridgeError {
    /// No live [`AgentRegistry`] is currently attached (window unmounted or not yet mounted).
    Detached,
    /// A bridge call was invoked re-entrantly while another `snapshot` or `act` call is active.
    Reentrant,
}

impl fmt::Display for LiveBridgeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Detached => write!(f, "live agent bridge is detached (no mounted window)"),
            Self::Reentrant => {
                write!(
                    f,
                    "re-entrant live agent bridge call refused while another call is in flight"
                )
            }
        }
    }
}

impl std::error::Error for LiveBridgeError {}

/// Options for [`LiveAgentBridge::snapshot`].
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct LiveSnapshotOptions {
    /// Optional `AgentScope` section prefix filter (matches exact section or
    /// hierarchical descendants `"<section> > ..."`).
    pub section: Option<String>,
    /// Include unmounted `offPage` controls declared via `reveal_by`.
    pub include_off_page: bool,
    /// Optional maximum number of components returned.
    pub limit: Option<usize>,
}

impl LiveSnapshotOptions {
    pub fn with_section(mut self, section: impl Into<String>) -> Self {
        self.section = Some(section.into());
        self
    }

    pub fn include_off_page(mut self, include: bool) -> Self {
        self.include_off_page = include;
        self
    }

    pub fn with_limit(mut self, limit: usize) -> Self {
        self.limit = Some(limit);
        self
    }
}

thread_local! {
    static POLICY_STACK: RefCell<Vec<Arc<dyn Any + Send + Sync>>> = const { RefCell::new(Vec::new()) };
}

struct PolicyGuard;

impl PolicyGuard {
    fn push(policy: Arc<dyn Any + Send + Sync>) -> Self {
        POLICY_STACK.with(|stack| stack.borrow_mut().push(policy));
        Self
    }
}

impl Drop for PolicyGuard {
    fn drop(&mut self) {
        POLICY_STACK.with(|stack| {
            let _ = stack.borrow_mut().pop();
        });
    }
}

/// Returns the innermost request-scoped policy of type `P` installed by
/// [`LiveAgentBridge::act_with_policy`], if any.
pub fn current_bridge_policy<P: Any + Send + Sync + 'static>() -> Option<Arc<P>> {
    POLICY_STACK.with(|stack| {
        let borrow = stack.borrow();
        for entry in borrow.iter().rev() {
            if let Ok(typed) = Arc::clone(entry).downcast::<P>() {
                return Some(typed);
            }
        }
        None
    })
}

struct InFlightGuard<'a>(&'a AtomicBool);

impl<'a> InFlightGuard<'a> {
    fn try_acquire(flag: &'a AtomicBool) -> Result<Self, LiveBridgeError> {
        flag.compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .map(|_| Self(flag))
            .map_err(|_| LiveBridgeError::Reentrant)
    }
}

impl Drop for InFlightGuard<'_> {
    fn drop(&mut self) {
        self.0.store(false, Ordering::Release);
    }
}

#[derive(Default)]
struct LiveBridgeInner {
    registry: Mutex<Option<AgentRegistry>>,
    in_flight: AtomicBool,
}

/// Borrow-safe, lifecycle-aware handle bridging a live window's [`AgentRegistry`]
/// to out-of-process transports (Unix socket IPC, MCP, or embedded agent channels).
#[derive(Clone, Default)]
pub struct LiveAgentBridge {
    inner: Arc<LiveBridgeInner>,
}

impl fmt::Debug for LiveAgentBridge {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("LiveAgentBridge")
            .field("attached", &self.is_attached())
            .field("in_flight", &self.inner.in_flight.load(Ordering::Acquire))
            .finish()
    }
}

impl LiveAgentBridge {
    /// Creates an initially detached bridge.
    pub fn new() -> Self {
        Self::default()
    }

    /// Creates a bridge pre-attached to `registry`.
    pub fn attached(registry: AgentRegistry) -> Self {
        let bridge = Self::new();
        bridge.attach(registry);
        bridge
    }

    /// Attaches (or replaces) the live [`AgentRegistry`].
    pub fn attach(&self, registry: AgentRegistry) {
        let mut slot = self
            .inner
            .registry
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        *slot = Some(registry);
    }

    /// Detaches the live [`AgentRegistry`]; subsequent calls return [`LiveBridgeError::Detached`].
    pub fn detach(&self) {
        let mut slot = self
            .inner
            .registry
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        *slot = None;
    }

    /// Returns `true` when a live [`AgentRegistry`] is attached.
    pub fn is_attached(&self) -> bool {
        self.inner
            .registry
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .is_some()
    }

    fn current_registry(&self) -> Result<AgentRegistry, LiveBridgeError> {
        self.inner
            .registry
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
            .ok_or(LiveBridgeError::Detached)
    }

    /// Captures a semantic snapshot of mounted controls without touching OS focus or cursor.
    ///
    /// When `options.section` is set, only controls whose `AgentScope` `section` equals
    /// that prefix or starts with `"<section> > "` are returned.
    pub fn snapshot(
        &self,
        options: LiveSnapshotOptions,
    ) -> Result<Vec<AgentComponent>, LiveBridgeError> {
        let _guard = InFlightGuard::try_acquire(&self.inner.in_flight)?;
        let registry = self.current_registry()?;
        let section_filter = options
            .section
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty());
        let raw = registry.snapshot(&AgentSnapshotOptions {
            include_off_page: Some(options.include_off_page),
            // Apply section prefix filtering below so both exact and nested
            // `"<section> > ..."` scopes match before applying `limit`.
            // Pass `Some(0)` (unlimited) so `AgentRegistry` does not truncate
            // at `MAX_SNAPSHOT_COMPONENTS` before section filtering runs.
            section: None,
            limit: if section_filter.is_some() {
                Some(0)
            } else {
                options.limit
            },
        });
        let Some(prefix) = section_filter else {
            return Ok(raw);
        };
        let nested_prefix = format!("{prefix} > ");
        let mut filtered: Vec<AgentComponent> = raw
            .into_iter()
            .filter(|c| {
                c.section
                    .as_deref()
                    .is_some_and(|s| s == prefix || s.starts_with(&nested_prefix))
            })
            .collect();
        let limit = options.limit.unwrap_or(MAX_SNAPSHOT_COMPONENTS);
        if limit > 0 {
            filtered.truncate(limit);
        }
        Ok(filtered)
    }

    /// Executes semantic steps directly against live controls without stealing focus or cursor.
    pub fn act(&self, steps: &[AgentStep]) -> Result<Vec<AgentStepResult>, LiveBridgeError> {
        self.act_with_options(steps, ActOptions::default())
    }

    /// Executes semantic steps with explicit [`ActOptions`] (confirm tokens, allow decisions, etc.).
    pub fn act_with_options(
        &self,
        steps: &[AgentStep],
        options: ActOptions,
    ) -> Result<Vec<AgentStepResult>, LiveBridgeError> {
        let _guard = InFlightGuard::try_acquire(&self.inner.in_flight)?;
        let registry = self.current_registry()?;
        Ok(registry.act_with_options(steps, options))
    }

    /// Executes semantic steps while installing a request-scoped policy accessible to
    /// action handlers via [`current_bridge_policy`].
    pub fn act_with_policy<P: Any + Send + Sync + 'static>(
        &self,
        steps: &[AgentStep],
        options: ActOptions,
        policy: Arc<P>,
    ) -> Result<Vec<AgentStepResult>, LiveBridgeError> {
        let _guard = InFlightGuard::try_acquire(&self.inner.in_flight)?;
        let registry = self.current_registry()?;
        let _policy = PolicyGuard::push(policy);
        Ok(registry.act_with_options(steps, options))
    }
}

/// Installs (or reuses) the ambient [`AgentRegistry`] via [`use_agent_root`],
/// binds it to a [`LiveAgentBridge`], and automatically detaches on owner cleanup.
pub fn use_live_agent_bridge() -> LiveAgentBridge {
    let registry = use_agent_root();
    let bridge = LiveAgentBridge::attached(registry);
    let detach_handle = bridge.clone();
    cleanup(move || detach_handle.detach());
    bridge
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agent::{AgentScope, with_agent_scope};
    use crate::parts::{ButtonPartsConfig, use_button_parts};
    use nsh_core::element::create_root;

    #[test]
    fn background_launch_eval_honors_global_and_app_override() {
        assert!(!eval_background_launch(None, None));
        assert!(!eval_background_launch(Some("0"), Some("false")));
        assert!(eval_background_launch(Some("1"), None));
        assert!(eval_background_launch(Some("TRUE"), None));
        assert!(eval_background_launch(None, Some("1")));
        assert!(eval_background_launch(Some("0"), Some("yes")));
    }

    #[test]
    fn startup_activation_skips_initial_background_launch_only() {
        assert!(!should_apply_startup_activation(true, true, true));
        assert!(should_apply_startup_activation(true, true, false));
        assert!(should_apply_startup_activation(false, true, true));
        assert!(should_apply_startup_activation(false, false, true));
    }

    #[test]
    fn live_bridge_filters_sections_and_detaches_on_unmount() {
        let rt = nsh_core::element::Runtime::default();
        let _guard = rt.enter();
        let mut bridge_out: Option<LiveAgentBridge> = None;
        let root = create_root(|| {
            let bridge = use_live_agent_bridge();
            with_agent_scope(AgentScope::section("Patch Review"), || {
                let _ =
                    use_button_parts(ButtonPartsConfig::new("patch:accept", "Accept", || Ok(())));
            });
            with_agent_scope(AgentScope::section("Inspector"), || {
                let _ = use_button_parts(ButtonPartsConfig::new("inspector:fit", "Fit", || Ok(())));
            });
            bridge_out = Some(bridge);
        });
        let bridge = bridge_out.expect("bridge initialized");
        assert!(bridge.is_attached());

        let all = bridge
            .snapshot(LiveSnapshotOptions::default())
            .expect("snapshot all");
        assert_eq!(all.len(), 2);

        let patch_only = bridge
            .snapshot(LiveSnapshotOptions::default().with_section("Patch Review"))
            .expect("snapshot section");
        assert_eq!(patch_only.len(), 1);
        assert_eq!(patch_only[0].label.as_deref(), Some("Accept"));
        assert_eq!(patch_only[0].section.as_deref(), Some("Patch Review"));

        root.0.dispose();
        assert!(!bridge.is_attached());
        assert_eq!(
            bridge.snapshot(LiveSnapshotOptions::default()),
            Err(LiveBridgeError::Detached)
        );
    }

    #[test]
    fn live_bridge_propagates_scoped_policy_and_refuses_reentrancy() {
        let rt = nsh_core::element::Runtime::default();
        let _guard = rt.enter();
        #[derive(Debug, PartialEq, Eq)]
        struct TestPolicy {
            allow_write: bool,
        }

        let observed_policy = Arc::new(Mutex::new(None::<bool>));
        let reentrant_err = Arc::new(Mutex::new(None::<LiveBridgeError>));
        let mut bridge_out: Option<LiveAgentBridge> = None;

        let _root = create_root(|| {
            let bridge = use_live_agent_bridge();
            let bridge_for_btn = bridge.clone();
            let observed = Arc::clone(&observed_policy);
            let reentrant = Arc::clone(&reentrant_err);
            let _ = use_button_parts(ButtonPartsConfig::new("action:save", "Save", move || {
                let allowed = current_bridge_policy::<TestPolicy>().map(|p| p.allow_write);
                *observed.lock().unwrap() = allowed;
                // Re-entrant call into the bridge must be refused, never panic.
                let err = bridge_for_btn
                    .snapshot(LiveSnapshotOptions::default())
                    .err();
                *reentrant.lock().unwrap() = err;
                Ok(())
            }));
            bridge_out = Some(bridge);
        });

        let bridge = bridge_out.expect("bridge initialized");
        let policy = Arc::new(TestPolicy { allow_write: true });
        let results = bridge
            .act_with_policy(
                &[AgentStep::new("action:save", "press")],
                ActOptions::default(),
                policy,
            )
            .expect("act succeeds");
        assert_eq!(results.len(), 1);
        assert!(results[0].ok, "{results:?}");
        assert_eq!(*observed_policy.lock().unwrap(), Some(true));
        assert_eq!(
            *reentrant_err.lock().unwrap(),
            Some(LiveBridgeError::Reentrant)
        );
        // Policy stack must be cleanly popped after act_with_policy returns.
        assert!(current_bridge_policy::<TestPolicy>().is_none());
    }

    #[test]
    fn live_bridge_section_filter_survives_more_than_100_prior_controls() {
        let rt = nsh_core::element::Runtime::default();
        let _guard = rt.enter();
        let mut bridge_out: Option<LiveAgentBridge> = None;
        let _root = create_root(|| {
            let bridge = use_live_agent_bridge();
            with_agent_scope(AgentScope::section("Bulk"), || {
                for idx in 0..(MAX_SNAPSHOT_COMPONENTS + 15) {
                    let id = format!("bulk:{idx}");
                    let label = format!("Bulk {idx}");
                    let _ = use_button_parts(ButtonPartsConfig::new(id, label, || Ok(())));
                }
            });
            with_agent_scope(AgentScope::section("Patch Review"), || {
                let _ =
                    use_button_parts(ButtonPartsConfig::new("patch:accept", "Accept", || Ok(())));
                let _ =
                    use_button_parts(ButtonPartsConfig::new("patch:reject", "Reject", || Ok(())));
            });
            bridge_out = Some(bridge);
        });
        let bridge = bridge_out.expect("bridge initialized");

        let patch_all = bridge
            .snapshot(LiveSnapshotOptions::default().with_section("Patch Review"))
            .expect("section snapshot beyond 100 controls");
        assert_eq!(patch_all.len(), 2);
        assert_eq!(patch_all[0].label.as_deref(), Some("Accept"));
        assert_eq!(patch_all[1].label.as_deref(), Some("Reject"));

        let patch_one = bridge
            .snapshot(
                LiveSnapshotOptions::default()
                    .with_section("Patch Review")
                    .with_limit(1),
            )
            .expect("section snapshot with limit=1");
        assert_eq!(patch_one.len(), 1);

        let bulk_unlimited = bridge
            .snapshot(
                LiveSnapshotOptions::default()
                    .with_section("Bulk")
                    .with_limit(0),
            )
            .expect("section snapshot with limit=0 (unlimited)");
        assert_eq!(bulk_unlimited.len(), MAX_SNAPSHOT_COMPONENTS + 15);
    }
}
