use nsh_core::KeyEvent;
use nsh_core::element::{ClaimRequest, ResponderEvent, TouchClaim};
use nsh_ui_behaviors::{ScrubCommit, ScrubConfig, ScrubController, ScrubState};

use super::{
    RangePartsConfig, RangePartsCore, SliderOrientation, escape_key_capture, scrub_axis_coord,
};
use crate::parts::*;

struct ScrubRuntimeState {
    controller: ScrubController,
    previewed: bool,
    last_accepted: f64,
    token: u64,
}

/// Composable headless parts controller for a numeric stepper/input (`use_number_field_parts`).
#[derive(Clone)]
pub struct NumberFieldParts {
    core: RangePartsCore,
    orientation: SliderOrientation,
    scrub: Arc<Mutex<ScrubRuntimeState>>,
    scrub_revision: Signal<u64>,
    scrub_ref: Arc<Mutex<Option<ElementRef>>>,
}

impl NumberFieldParts {
    pub fn id(&self) -> &str {
        &self.core.id
    }

    pub fn handle(&self) -> Option<&AgentControlHandle> {
        self.core.handle.as_ref()
    }

    pub fn value(&self) -> f64 {
        self.core.value()
    }

    pub fn min(&self) -> f64 {
        self.core.min
    }

    pub fn max(&self) -> f64 {
        self.core.max
    }

    pub fn step(&self) -> f64 {
        self.core.step
    }

    /// Returns the configured scrub axis orientation (`Horizontal` by default).
    pub fn orientation(&self) -> SliderOrientation {
        self.orientation
    }

    pub fn set_value(&self, next: f64) -> Result<(), String> {
        self.core.set_value(next)
    }

    pub fn increment(&self, steps: f64) -> Result<(), String> {
        self.core.increment(steps)
    }

    pub fn decrement(&self, steps: f64) -> Result<(), String> {
        self.core.decrement(steps)
    }

    pub fn with_test_id(&self, test_id: impl Into<String>) -> Self {
        set_custom_test_id(&self.core.test_id_slot, &test_id.into());
        self.clone()
    }

    /// Returns the [`ElementRef`] attached to the scrub surface by
    /// [`Self::bind_scrub_area`] / [`Self::bind_scrub_responder`].
    pub fn scrub_ref(&self) -> ElementRef {
        lazy_element_ref(&self.scrub_ref)
    }

    fn bump_scrub(&self) {
        let next = untracked(|| self.scrub_revision.try_get())
            .unwrap_or(0)
            .wrapping_add(1);
        let _ = self.scrub_revision.try_set(next);
    }

    /// Returns the current drag-to-scrub state (reactive read).
    pub fn scrub_state(&self) -> ScrubState {
        let _ = self.scrub_revision.try_get();
        self.scrub
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .controller
            .state()
    }

    /// Returns `true` while a pointer scrub gesture is active (reactive read).
    pub fn is_scrubbing(&self) -> bool {
        let _ = self.scrub_revision.try_get();
        self.scrub
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .controller
            .is_scrubbing()
    }

    /// Returns the live draft value during a scrub gesture, or `None` when idle (reactive read).
    pub fn scrub_draft(&self) -> Option<f64> {
        let _ = self.scrub_revision.try_get();
        let state = self.scrub.lock().unwrap_or_else(|e| e.into_inner());
        if state.controller.is_scrubbing() {
            Some(state.last_accepted)
        } else {
            None
        }
    }

    /// Returns the original value recorded at [`Self::begin_scrub`], or `None` when idle
    /// (reactive read).
    pub fn scrub_origin(&self) -> Option<f64> {
        let _ = self.scrub_revision.try_get();
        self.scrub
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .controller
            .origin_value()
    }

    /// Returns the value to render visually: live scrub draft while scrubbing, else committed
    /// [`Self::value`] (reactive read).
    pub fn display_value(&self) -> f64 {
        self.scrub_draft().unwrap_or_else(|| self.value())
    }

    /// Starts a pointer scrub gesture from the current value at `pointer_pos`.
    pub fn begin_scrub(&self, pointer_pos: f64) {
        if self.core.is_disabled() {
            return;
        }
        let origin = self.value();
        {
            let mut state = self.scrub.lock().unwrap_or_else(|e| e.into_inner());
            state.controller.begin(origin, pointer_pos);
            state.previewed = false;
            state.last_accepted = state.controller.origin_value().unwrap_or(origin);
            state.token = state.token.wrapping_add(1);
        }
        self.bump_scrub();
    }

    /// Updates an active scrub gesture with the latest `pointer_pos` and Shift `precise` flag,
    /// invoking `on_preview` when the snapped draft value changes.
    pub fn update_scrub(&self, pointer_pos: f64, precise: bool) -> Option<f64> {
        if self.core.is_disabled() {
            let _ = self.cancel_scrub();
            return None;
        }
        let step_info = {
            let mut state = self.scrub.lock().unwrap_or_else(|e| e.into_inner());
            let draft = state.controller.update(pointer_pos, precise)?;
            let engaged = matches!(
                state.controller.state(),
                ScrubState::Scrubbing { engaged: true, .. }
            );
            let prev_accepted = state.last_accepted;
            let changed = engaged && (draft - prev_accepted).abs() > f64::EPSILON;
            (state.token, prev_accepted, draft, changed)
        };

        let (token, prev_accepted, candidate, changed) = step_info;
        if !changed {
            self.bump_scrub();
            return Some(prev_accepted);
        }

        if self.core.invoke_preview(candidate).is_ok() {
            let mut accepted = prev_accepted;
            {
                let mut state = self.scrub.lock().unwrap_or_else(|e| e.into_inner());
                if state.token == token && state.controller.is_scrubbing() {
                    state.last_accepted = candidate;
                    if self.core.has_preview() {
                        state.previewed = true;
                    }
                    accepted = candidate;
                }
            }
            self.bump_scrub();
            return Some(accepted);
        }

        self.bump_scrub();
        Some(prev_accepted)
    }

    /// Commits the active scrub gesture, invoking the atomic commit callbacks once when
    /// the value changed.
    pub fn commit_scrub(&self) -> Result<Option<ScrubCommit>, String> {
        let (commit, accepted, was_previewed) = {
            let mut state = self.scrub.lock().unwrap_or_else(|e| e.into_inner());
            let commit = state.controller.commit();
            let accepted = state.last_accepted;
            let was_previewed = state.previewed;
            state.previewed = false;
            (commit, accepted, was_previewed)
        };
        if commit.is_some() {
            self.bump_scrub();
        }
        let Some(mut c) = commit else {
            return Ok(None);
        };
        if self.core.is_disabled() {
            if was_previewed && (accepted - c.previous).abs() > f64::EPSILON {
                let _ = self.core.invoke_preview(c.previous);
            }
            return Err("disabled".to_string());
        }
        if self.core.has_preview() {
            c.value = accepted;
            c.changed = (c.value - c.previous).abs() > f64::EPSILON;
        }
        if c.changed {
            self.core.commit_value(c.previous, c.value)?;
        }
        Ok(Some(c))
    }

    /// Cancels the active scrub gesture, rolling back `on_preview` to the pre-scrub value
    /// when a preview was emitted, and returns the original value without committing.
    pub fn cancel_scrub(&self) -> Option<f64> {
        let (origin, accepted, was_previewed) = {
            let mut state = self.scrub.lock().unwrap_or_else(|e| e.into_inner());
            let origin = state.controller.cancel();
            let accepted = state.last_accepted;
            let was_previewed = state.previewed;
            state.previewed = false;
            (origin, accepted, was_previewed)
        };
        let origin = origin?;
        self.bump_scrub();
        if was_previewed && (accepted - origin).abs() > f64::EPSILON {
            let _ = self.core.invoke_preview(origin);
        }
        Some(origin)
    }

    /// Handles keyboard input during a scrub gesture (`Escape` cancels the active scrub).
    pub fn handle_scrub_key(&self, key: &str) -> bool {
        if matches!(key, "Escape" | "escape") && untracked(|| self.is_scrubbing()) {
            let _ = self.cancel_scrub();
            return true;
        }
        false
    }

    /// Binds a scrubbable label/drag surface with `Adjustable` role, label, disabled state,
    /// and Escape cancel support while scrubbing.
    pub fn bind_scrub_area<V>(&self, view: V) -> V
    where
        V: Accessible + Interactive,
    {
        let label: SharedString = self.core.label.clone().into();
        let disabled_fn = self.core.disabled_fn.clone();
        let focus_disabled = disabled_fn.clone();
        let scrub_ref = self.scrub_ref();
        let test_id = effective_test_id_for(&self.core.test_id_slot, &self.core.id);
        let guard = Arc::new(TestIdBindingGuard::acquire(
            &self.core.test_id_slot,
            &test_id,
        ));
        crate::presence::bind_presence_element(&self.core.id, scrub_ref);
        let this_esc = self.clone();
        nsh_core::element::effect(move || {
            if !this_esc.is_scrubbing() || nsh_core::element::try_os().is_none() {
                return;
            }
            let cancel_this = this_esc.clone();
            nsh_core::element::on_key_with(
                "escape",
                nsh_core::element::KeyOptions {
                    repeat: false,
                    ..Default::default()
                },
                move |_| {
                    let _ = cancel_this.cancel_scrub();
                },
            );
        });
        let this_key = self.clone();
        let this_capture = self.clone();
        view.accessible(true)
            .role(AccessibilityRole::Adjustable)
            .label(label)
            .accessibility_orientation(Some(self.orientation.as_axis()))
            .element_ref(&scrub_ref)
            .focusable(move || !focus_disabled.as_ref().is_some_and(|f| f()))
            .accessibility_state(move || {
                guard.mark_mounted();
                AccessibilityState {
                    disabled: disabled_fn.as_ref().is_some_and(|f| f()),
                    ..Default::default()
                }
            })
            .capture_keys(move || escape_key_capture(this_capture.is_scrubbing()))
            .on_key_down(move |event: &KeyEvent| {
                if !event.is_composing && !event.modifiers.holds_shortcut() {
                    let _ = this_key.handle_scrub_key(event.key.as_str());
                }
            })
    }

    /// Binds a scrub surface with full pointer drag responder wiring (`claim_touches`,
    /// `keep_touches`, `on_responder_{grant,move,release,terminate}`) driving this control's
    /// [`ScrubController`], including `Shift` fine precision, `on_preview` / `on_commit`
    /// lifecycle, and `Escape` / responder-terminate rollback.
    pub fn bind_scrub_responder<V>(&self, view: V) -> V
    where
        V: Accessible + Interactive,
    {
        let orientation = self.orientation;
        let disabled_for_claim = self.core.disabled_fn.clone();
        let this_grant = self.clone();
        let this_move = self.clone();
        let this_release = self.clone();
        let this_terminate = self.clone();

        self.bind_scrub_area(view)
            .claim_touches(TouchClaim::on_start().ask(move |request: &ClaimRequest| {
                if !disabled_for_claim.as_ref().is_some_and(|f| f()) {
                    request.claim();
                }
            }))
            .keep_touches(true)
            .on_responder_grant(move |e: &ResponderEvent| {
                this_grant.begin_scrub(scrub_axis_coord(orientation, e));
            })
            .on_responder_move(move |e: &ResponderEvent| {
                let _ = this_move.update_scrub(scrub_axis_coord(orientation, e), e.modifiers.shift);
            })
            .on_responder_release(move |_: &ResponderEvent| {
                let _ = this_release.commit_scrub();
            })
            .on_responder_terminate(move |_: &ResponderEvent| {
                let _ = this_terminate.cancel_scrub();
            })
    }

    /// Like [`Self::bind_scrub_responder`], also attaching the control's effective `test_id`.
    pub fn bind_scrub_responder_with_test_id<V>(&self, view: V) -> V
    where
        V: Accessible + Interactive,
    {
        let tid = effective_test_id_for(&self.core.test_id_slot, &self.core.id);
        self.bind_scrub_responder(view).test_id(&tid)
    }

    pub fn bind_input<V>(&self, view: V) -> V
    where
        V: Accessible + Interactive,
    {
        let label: SharedString = self.core.label.clone().into();
        let disabled_fn = self.core.disabled_fn.clone();
        let disabled_for_focus = disabled_fn.clone();
        let test_id = effective_test_id_for(&self.core.test_id_slot, &self.core.id);
        let guard = Arc::new(TestIdBindingGuard::acquire(
            &self.core.test_id_slot,
            &test_id,
        ));
        view.role(AccessibilityRole::Spinbutton)
            .label(label)
            .focusable(move || !disabled_for_focus.as_ref().is_some_and(|f| f()))
            .accessibility_state(move || {
                guard.mark_mounted();
                AccessibilityState {
                    disabled: disabled_fn.as_ref().is_some_and(|f| f()),
                    ..Default::default()
                }
            })
    }

    pub fn bind_increment<V>(&self, view: V) -> V
    where
        V: Accessible + Interactive,
    {
        let this = self.clone();
        let disabled_fn = self.core.disabled_fn.clone();
        view.role(AccessibilityRole::Button)
            .label(SharedString::from("Increment"))
            .focusable(move || !disabled_fn.as_ref().is_some_and(|f| f()))
            .on_press(move || {
                let _ = this.increment(1.0);
            })
    }

    pub fn bind_decrement<V>(&self, view: V) -> V
    where
        V: Accessible + Interactive,
    {
        let this = self.clone();
        let disabled_fn = self.core.disabled_fn.clone();
        view.role(AccessibilityRole::Button)
            .label(SharedString::from("Decrement"))
            .focusable(move || !disabled_fn.as_ref().is_some_and(|f| f()))
            .on_press(move || {
                let _ = this.decrement(1.0);
            })
    }
}

/// Registers a [`NumberFieldParts`] controller in the ambient `AgentRegistry` and `PartsStore`.
pub fn use_number_field_parts(config: RangePartsConfig) -> NumberFieldParts {
    let orientation = config.orientation;
    let mut scrub_cfg = config.scrub_config.unwrap_or_else(|| {
        ScrubConfig::new()
            .range(config.min, config.max)
            .step(config.step)
    });
    if let Some(sensitivity) = config.scrub_sensitivity {
        scrub_cfg = scrub_cfg.sensitivity(sensitivity);
    }
    if let Some(fine) = config.fine_step_multiplier
        && fine.is_finite()
        && fine > 0.0
    {
        scrub_cfg = scrub_cfg.precision_multiplier(fine);
    }
    let core = RangePartsCore::build("number-field", config);
    let initial = core.value();
    let parts = NumberFieldParts {
        core,
        orientation,
        scrub: Arc::new(Mutex::new(ScrubRuntimeState {
            controller: ScrubController::new(scrub_cfg),
            previewed: false,
            last_accepted: initial,
            token: 0,
        })),
        scrub_revision: nsh_core::element::signal(0),
        scrub_ref: Arc::new(Mutex::new(None)),
    };
    register_part_handle(parts.id(), parts.clone());
    parts
}
