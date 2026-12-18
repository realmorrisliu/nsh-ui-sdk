#![forbid(unsafe_code)]

use std::sync::Arc;
use std::time::Duration;

use super::descriptors::{
    ApprovalStatus, ConfirmRequestHook, HostApprovalHook, PendingApprovalInfo,
    PendingApprovalRecord,
};
use super::observe::now_unix_secs;
use super::{ActOptions, AgentRegistry, MAX_APPROVAL_ARGS_BYTES, MAX_PENDING_HOST_APPROVALS};
use crate::guard::{
    AgentActionRequest, AllowDecision, ConfirmTokenError, DEFAULT_CONFIRM_TOKEN_TTL,
    authorize_action, try_generate_approval_id, try_mint_confirm_token_with_key,
    verify_confirm_token_claims_with_key,
};
use crate::types::{AgentErrorCode, AgentStep, AgentStepResult};

impl AgentRegistry {
    /// Enables or disables stateless two-phase `confirmToken` issuance.
    pub fn set_two_phase_confirm(&self, enabled: bool, ttl: Duration) {
        let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        inner.two_phase_confirm = enabled;
        inner.confirm_token_ttl = if ttl.is_zero() {
            DEFAULT_CONFIRM_TOKEN_TTL
        } else {
            ttl
        };
    }

    /// Configures an optional non-blocking notification hook invoked whenever a step
    /// requires two-phase confirmation (`AgentErrorCode::ConfirmationRequired`).
    pub fn set_confirm_request_hook<F>(&self, hook: F)
    where
        F: Fn(&AgentActionRequest, &str) + Send + Sync + 'static,
    {
        let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        inner.confirm_request_hook = Some(Arc::new(hook));
    }

    /// Clears any previously installed confirmation request hook.
    pub fn clear_confirm_request_hook(&self) {
        let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        inner.confirm_request_hook = None;
    }

    /// Configures a non-blocking host notification hook invoked whenever an action
    /// requires out-of-band human approval (`AgentErrorCode::PendingApproval`).
    pub fn set_host_approval_hook<F>(&self, hook: F)
    where
        F: Fn(&str, &AgentActionRequest) + Send + Sync + 'static,
    {
        let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        inner.host_approval_hook = Some(Arc::new(hook));
    }

    /// Clears any previously installed host approval hook.
    pub fn clear_host_approval_hook(&self) {
        let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        inner.host_approval_hook = None;
    }

    /// Registers a strictly read-only probe hook invoked when [`Self::query`] is called
    /// with `closed: Some(true)` so host apps can lazily call `declare_off_page(...)` for
    /// cold-start closed panels/tabs without mutating any live UI state.
    pub fn set_closed_probe_hook<F>(&self, hook: F)
    where
        F: Fn() + Send + Sync + 'static,
    {
        // Drop any replaced hook AFTER releasing `self.inner` so a hook owning
        // `RegistrationGuard`s cannot deadlock on `remove_declared_off_page`.
        let old = {
            let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            inner.closed_probe_hook.replace(Arc::new(hook))
        };
        drop(old);
    }

    /// Clears any previously installed closed-probe hook.
    pub fn clear_closed_probe_hook(&self) {
        let old = {
            let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            inner.closed_probe_hook.take()
        };
        drop(old);
    }

    /// Approves a pending out-of-band host approval request in-process so the next
    /// matching retry with `approvalId` executes once and consumes the approval.
    pub fn approve_request(&self, approval_id: &str) -> bool {
        let now_secs = now_unix_secs();
        let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        inner.prune_expired_approvals(now_secs);
        let Some(rec) = inner.host_approvals.get_mut(approval_id) else {
            return false;
        };
        if rec.info.status != ApprovalStatus::Pending {
            return false;
        }
        rec.info.status = ApprovalStatus::Approved;
        debug_assert_eq!(rec.info.status, ApprovalStatus::Approved);
        true
    }

    /// Denies a pending out-of-band host approval request in-process so a retry with
    /// `approvalId` fails closed with `confirmation-denied`.
    pub fn deny_request(&self, approval_id: &str) -> bool {
        let now_secs = now_unix_secs();
        let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        inner.prune_expired_approvals(now_secs);
        let Some(rec) = inner.host_approvals.get_mut(approval_id) else {
            return false;
        };
        if rec.info.status != ApprovalStatus::Pending {
            return false;
        }
        rec.info.status = ApprovalStatus::Denied;
        debug_assert_eq!(rec.info.status, ApprovalStatus::Denied);
        true
    }

    /// Lists all non-expired pending out-of-band host approval requests.
    pub fn pending_approvals(&self) -> Vec<PendingApprovalInfo> {
        let now_secs = now_unix_secs();
        let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        inner.prune_expired_approvals(now_secs);
        let pending: Vec<PendingApprovalInfo> = inner
            .host_approvals
            .values()
            .filter(|rec| rec.info.status == ApprovalStatus::Pending)
            .map(|rec| rec.info.clone())
            .collect();
        debug_assert!(
            pending.iter().all(|p| p.status == ApprovalStatus::Pending),
            "pending_approvals must only return Pending records"
        );
        pending
    }

    /// Mints a single-use HMAC-SHA256 `confirmToken` (`ct2`) bound to this registry's
    /// CSPRNG HMAC key and `req`.
    ///
    /// # Panics
    ///
    /// Panics if the OS CSPRNG is unavailable. Prefer [`Self::try_mint_confirm_token`]
    /// for fallible handling.
    pub fn mint_confirm_token(&self, req: &AgentActionRequest, ttl: Duration) -> String {
        match self.try_mint_confirm_token(req, ttl) {
            Ok(token) => token,
            Err(err) => panic!("OS CSPRNG unavailable for confirmToken minting: {err}"),
        }
    }

    /// Fallibly mints a single-use HMAC-SHA256 `confirmToken` (`ct2`) bound to this registry's
    /// CSPRNG HMAC key and `req`.
    pub fn try_mint_confirm_token(
        &self,
        req: &AgentActionRequest,
        ttl: Duration,
    ) -> Result<String, &'static str> {
        let key = {
            let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            inner.ensure_confirm_hmac_key()?
        };
        try_mint_confirm_token_with_key(req, ttl, &key)
    }

    fn verify_and_consume_confirm_token(
        &self,
        token: &str,
        req: &AgentActionRequest,
    ) -> Result<(), ConfirmTokenError> {
        let now_secs = now_unix_secs();
        let key = {
            let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            inner
                .ensure_confirm_hmac_key()
                .map_err(|_| ConfirmTokenError::Mismatch)?
        };
        let verified = verify_confirm_token_claims_with_key(token, req, &key)?;
        if verified.expiry_secs < now_secs {
            return Err(ConfirmTokenError::Expired);
        }
        let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        inner.prune_expired_nonces(now_secs);
        if inner.used_confirm_nonces.contains_key(&verified.nonce) {
            return Err(ConfirmTokenError::Replayed);
        }
        inner
            .used_confirm_nonces
            .insert(verified.nonce, verified.expiry_secs);
        Ok(())
    }

    #[allow(clippy::too_many_arguments, clippy::result_large_err)]
    pub(super) fn authorize_step_request(
        &self,
        target_ref: &str,
        target_row: Option<&str>,
        step: &AgentStep,
        auth_req: &AgentActionRequest,
        options: &ActOptions<'_>,
        two_phase_enabled: bool,
        confirm_ttl: Duration,
        confirm_hook: &Option<ConfirmRequestHook>,
        host_approval_hook: &Option<HostApprovalHook>,
    ) -> Result<bool, AgentStepResult> {
        let token_err_detail = |token_err: ConfirmTokenError| -> &'static str {
            match token_err {
                ConfirmTokenError::Expired => "Confirmation token expired",
                ConfirmTokenError::Malformed => "Malformed confirmation token",
                ConfirmTokenError::Mismatch => {
                    "Confirmation token does not match requested action or arguments"
                }
                ConfirmTokenError::Replayed => "Confirmation token has already been used",
            }
        };

        if let Some(decider) = options.allow_decision {
            match decider(auth_req) {
                AllowDecision::Allow => Ok(false),
                AllowDecision::Deny => {
                    let err = if auth_req.confirm.is_some() {
                        AgentErrorCode::ConfirmationDenied
                    } else {
                        AgentErrorCode::Denied
                    };
                    Err(AgentStepResult::failure(target_ref, &step.action, err))
                }
                AllowDecision::RequireConfirmation => {
                    if let Some(token) = step.confirm_token.as_deref() {
                        self.verify_and_consume_confirm_token(token, auth_req)
                            .map(|()| true)
                            .map_err(|e| {
                                AgentStepResult::failure(
                                    target_ref,
                                    &step.action,
                                    AgentErrorCode::ConfirmationDenied,
                                )
                                .with_detail(token_err_detail(e))
                            })
                    } else {
                        let token = match self.try_mint_confirm_token(auth_req, confirm_ttl) {
                            Ok(t) => t,
                            Err(msg) => {
                                return Err(AgentStepResult::failure(
                                    target_ref,
                                    &step.action,
                                    AgentErrorCode::ConfirmationDenied,
                                )
                                .with_detail(msg));
                            }
                        };
                        if let Some(hook) = confirm_hook {
                            hook(auth_req, &token);
                        }
                        let prompt = auth_req
                            .confirm
                            .clone()
                            .unwrap_or_else(|| "Confirmation required".to_string());
                        Err(AgentStepResult::failure(
                            target_ref,
                            &step.action,
                            AgentErrorCode::ConfirmationRequired,
                        )
                        .with_confirm_token(token)
                        .with_detail(prompt))
                    }
                }
                AllowDecision::RequireHostApproval => {
                    let now_secs = now_unix_secs();
                    let prompt = auth_req
                        .confirm
                        .clone()
                        .unwrap_or_else(|| "Host approval required".to_string());
                    let req_args_bytes = serde_json::to_vec(&auth_req.args).unwrap_or_default();
                    let row_owned = target_row.map(str::to_string);

                    if let Some(approval_id) = step.approval_id.as_deref() {
                        let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
                        inner.prune_expired_approvals(now_secs);
                        let Some(rec) = inner.host_approvals.get(approval_id) else {
                            return Err(AgentStepResult::failure(
                                target_ref,
                                &step.action,
                                AgentErrorCode::ConfirmationDenied,
                            )
                            .with_detail("Approval request not found, expired, or already used"));
                        };
                        if rec.info.request.r#ref != auth_req.r#ref
                            || rec.info.request.component != auth_req.component
                            || rec.info.request.label != auth_req.label
                            || rec.info.request.section != auth_req.section
                            || rec.info.row != row_owned
                            || rec.info.request.action != auth_req.action
                            || rec.canonical_args != req_args_bytes
                            || rec.info.request.confirm != auth_req.confirm
                        {
                            return Err(AgentStepResult::failure(
                                target_ref,
                                &step.action,
                                AgentErrorCode::ConfirmationDenied,
                            )
                            .with_detail(
                                "Approval request does not match reviewed target, action, or arguments",
                            ));
                        }
                        match rec.info.status {
                            ApprovalStatus::Pending => {
                                return Err(AgentStepResult::failure(
                                    target_ref,
                                    &step.action,
                                    AgentErrorCode::PendingApproval,
                                )
                                .with_approval_id(approval_id)
                                .with_detail(prompt));
                            }
                            ApprovalStatus::Denied => {
                                inner.host_approvals.remove(approval_id);
                                return Err(AgentStepResult::failure(
                                    target_ref,
                                    &step.action,
                                    AgentErrorCode::ConfirmationDenied,
                                )
                                .with_detail("Host denied approval"));
                            }
                            ApprovalStatus::Approved => {
                                inner.host_approvals.remove(approval_id);
                                return Ok(true);
                            }
                        }
                    }

                    if req_args_bytes.len() > MAX_APPROVAL_ARGS_BYTES {
                        return Err(AgentStepResult::failure(
                            target_ref,
                            &step.action,
                            AgentErrorCode::ConfirmationDenied,
                        )
                        .with_detail("Host approval request arguments exceed size limit"));
                    }

                    let (approval_id, is_new) = {
                        let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
                        inner.prune_expired_approvals(now_secs);
                        if let Some((existing_id, _)) =
                            inner.host_approvals.iter().find(|(_, r)| {
                                r.info.status == ApprovalStatus::Pending
                                    && r.info.request.r#ref == auth_req.r#ref
                                    && r.info.request.component == auth_req.component
                                    && r.info.request.label == auth_req.label
                                    && r.info.request.section == auth_req.section
                                    && r.info.row == row_owned
                                    && r.info.request.action == auth_req.action
                                    && r.canonical_args == req_args_bytes
                                    && r.info.request.confirm == auth_req.confirm
                            })
                        {
                            (existing_id.clone(), false)
                        } else {
                            let active_count = inner
                                .host_approvals
                                .values()
                                .filter(|r| r.info.status != ApprovalStatus::Denied)
                                .count();
                            if active_count >= MAX_PENDING_HOST_APPROVALS {
                                return Err(AgentStepResult::failure(
                                    target_ref,
                                    &step.action,
                                    AgentErrorCode::ConfirmationDenied,
                                )
                                .with_detail("Too many pending host approval requests"));
                            }
                            if inner.host_approvals.len() >= MAX_PENDING_HOST_APPROVALS * 2 {
                                inner
                                    .host_approvals
                                    .retain(|_, r| r.info.status != ApprovalStatus::Denied);
                            }
                            let id = match try_generate_approval_id() {
                                Ok(id) => id,
                                Err(msg) => {
                                    return Err(AgentStepResult::failure(
                                        target_ref,
                                        &step.action,
                                        AgentErrorCode::ConfirmationDenied,
                                    )
                                    .with_detail(msg));
                                }
                            };
                            let ttl_secs = confirm_ttl.as_secs().max(1);
                            let record = PendingApprovalRecord {
                                info: PendingApprovalInfo {
                                    id: id.clone(),
                                    request: auth_req.clone(),
                                    row: row_owned,
                                    expires_at_secs: now_secs.saturating_add(ttl_secs),
                                    status: ApprovalStatus::Pending,
                                },
                                canonical_args: req_args_bytes,
                            };
                            inner.host_approvals.insert(id.clone(), record);
                            (id, true)
                        }
                    };
                    if is_new && let Some(hook) = host_approval_hook {
                        hook(&approval_id, auth_req);
                    }
                    Err(AgentStepResult::failure(
                        target_ref,
                        &step.action,
                        AgentErrorCode::PendingApproval,
                    )
                    .with_approval_id(approval_id)
                    .with_detail(prompt))
                }
            }
        } else if auth_req.confirm.is_some() {
            if let Some(token) = step.confirm_token.as_deref() {
                self.verify_and_consume_confirm_token(token, auth_req)
                    .map(|()| true)
                    .map_err(|e| {
                        AgentStepResult::failure(
                            target_ref,
                            &step.action,
                            AgentErrorCode::ConfirmationDenied,
                        )
                        .with_detail(token_err_detail(e))
                    })
            } else if let Some(allow) = options.allow {
                if allow(auth_req) {
                    Ok(false)
                } else {
                    Err(AgentStepResult::failure(
                        target_ref,
                        &step.action,
                        AgentErrorCode::ConfirmationDenied,
                    ))
                }
            } else if two_phase_enabled {
                let token = match self.try_mint_confirm_token(auth_req, confirm_ttl) {
                    Ok(t) => t,
                    Err(msg) => {
                        return Err(AgentStepResult::failure(
                            target_ref,
                            &step.action,
                            AgentErrorCode::ConfirmationDenied,
                        )
                        .with_detail(msg));
                    }
                };
                if let Some(hook) = confirm_hook {
                    hook(auth_req, &token);
                }
                let prompt = auth_req
                    .confirm
                    .clone()
                    .unwrap_or_else(|| "Confirmation required".to_string());
                Err(AgentStepResult::failure(
                    target_ref,
                    &step.action,
                    AgentErrorCode::ConfirmationRequired,
                )
                .with_confirm_token(token)
                .with_detail(prompt))
            } else {
                Err(AgentStepResult::failure(
                    target_ref,
                    &step.action,
                    AgentErrorCode::ConfirmationDenied,
                ))
            }
        } else {
            authorize_action(auth_req, options.allow)
                .map(|()| false)
                .map_err(|err| AgentStepResult::failure(target_ref, &step.action, err))
        }
    }
}
