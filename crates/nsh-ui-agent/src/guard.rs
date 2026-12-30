use std::collections::BTreeMap;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;
#[cfg(not(target_arch = "wasm32"))]
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::types::{AgentErrorCode, AgentItem, REDACTED};

/// Authorization outcome returned by an `AllowDecision` host policy callback.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AllowDecision {
    Allow,
    Deny,
    /// Two-step intent confirmation returning a single-use `confirmToken` to the caller.
    RequireConfirmation,
    /// Out-of-band host human approval: returns `pending-approval` + `approvalId`
    /// with NO executable token until the host explicitly calls `approve_request(approval_id)`.
    RequireHostApproval,
}

/// Default time-to-live for two-phase confirmation tokens (60 seconds).
pub const DEFAULT_CONFIRM_TOKEN_TTL: Duration = Duration::from_secs(60);

/// Verification failure reason for a `confirmToken`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConfirmTokenError {
    Malformed,
    Expired,
    Mismatch,
    Replayed,
}

/// Verified claims extracted from a valid `ct2` confirmation token.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VerifiedConfirmToken {
    pub expiry_secs: u64,
    pub nonce: String,
}

const SHA256_INIT: [u32; 8] = [
    0x6a09_e667,
    0xbb67_ae85,
    0x3c6e_f372,
    0xa54f_f53a,
    0x510e_527f,
    0x9b05_688c,
    0x1f83_d9ab,
    0x5be0_cd19,
];

const SHA256_K: [u32; 64] = [
    0x428a_2f98,
    0x7137_4491,
    0xb5c0_fbcf,
    0xe9b5_dba5,
    0x3956_c25b,
    0x59f1_11f1,
    0x923f_82a4,
    0xab1c_5ed5,
    0xd807_aa98,
    0x1283_5b01,
    0x2431_85be,
    0x550c_7dc3,
    0x72be_5d74,
    0x80de_b1fe,
    0x9bdc_06a7,
    0xc19b_f174,
    0xe49b_69c1,
    0xefbe_4786,
    0x0fc1_9dc6,
    0x240c_a1cc,
    0x2de9_2c6f,
    0x4a74_84aa,
    0x5cb0_a9dc,
    0x76f9_88da,
    0x983e_5152,
    0xa831_c66d,
    0xb003_27c8,
    0xbf59_7fc7,
    0xc6e0_0bf3,
    0xd5a7_9147,
    0x06ca_6351,
    0x1429_2967,
    0x27b7_0a85,
    0x2e1b_2138,
    0x4d2c_6dfc,
    0x5338_0d13,
    0x650a_7354,
    0x766a_0abb,
    0x81c2_c92e,
    0x9272_2c85,
    0xa2bf_e8a1,
    0xa81a_664b,
    0xc24b_8b70,
    0xc76c_51a3,
    0xd192_e819,
    0xd699_0624,
    0xf40e_3585,
    0x106a_a070,
    0x19a4_c116,
    0x1e37_6c08,
    0x2748_774c,
    0x34b0_bcb5,
    0x391c_0cb3,
    0x4ed8_aa4a,
    0x5b9c_ca4f,
    0x682e_6ff3,
    0x748f_82ee,
    0x78a5_636f,
    0x84c8_7814,
    0x8cc7_0208,
    0x90be_fffa,
    0xa450_6ceb,
    0xbef9_a3f7,
    0xc671_78f2,
];

/// Standard FIPS 180-4 SHA-256 digest.
pub fn sha256(data: &[u8]) -> [u8; 32] {
    let mut h = SHA256_INIT;
    let bit_len = (data.len() as u64).wrapping_mul(8);
    let pad_len = {
        let rem = (data.len() + 1) % 64;
        if rem <= 56 { 56 - rem } else { 120 - rem }
    };
    let mut padded = Vec::with_capacity(data.len() + 1 + pad_len + 8);
    padded.extend_from_slice(data);
    padded.push(0x80);
    padded.resize(data.len() + 1 + pad_len, 0);
    padded.extend_from_slice(&bit_len.to_be_bytes());

    let mut w = [0u32; 64];
    let (chunks, _) = padded.as_chunks::<64>();
    for chunk in chunks {
        for i in 0..16 {
            w[i] = u32::from_be_bytes([
                chunk[i * 4],
                chunk[i * 4 + 1],
                chunk[i * 4 + 2],
                chunk[i * 4 + 3],
            ]);
        }
        for i in 16..64 {
            let s0 = w[i - 15].rotate_right(7) ^ w[i - 15].rotate_right(18) ^ (w[i - 15] >> 3);
            let s1 = w[i - 2].rotate_right(17) ^ w[i - 2].rotate_right(19) ^ (w[i - 2] >> 10);
            w[i] = w[i - 16]
                .wrapping_add(s0)
                .wrapping_add(w[i - 7])
                .wrapping_add(s1);
        }
        let [mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut hh] = h;
        for i in 0..64 {
            let s1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
            let ch = (e & f) ^ ((!e) & g);
            let temp1 = hh
                .wrapping_add(s1)
                .wrapping_add(ch)
                .wrapping_add(SHA256_K[i])
                .wrapping_add(w[i]);
            let s0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
            let maj = (a & b) ^ (a & c) ^ (b & c);
            let temp2 = s0.wrapping_add(maj);

            hh = g;
            g = f;
            f = e;
            e = d.wrapping_add(temp1);
            d = c;
            c = b;
            b = a;
            a = temp1.wrapping_add(temp2);
        }
        h[0] = h[0].wrapping_add(a);
        h[1] = h[1].wrapping_add(b);
        h[2] = h[2].wrapping_add(c);
        h[3] = h[3].wrapping_add(d);
        h[4] = h[4].wrapping_add(e);
        h[5] = h[5].wrapping_add(f);
        h[6] = h[6].wrapping_add(g);
        h[7] = h[7].wrapping_add(hh);
    }

    let mut out = [0u8; 32];
    for (i, word) in h.iter().enumerate() {
        out[i * 4..i * 4 + 4].copy_from_slice(&word.to_be_bytes());
    }
    out
}

/// Standard RFC 2104 HMAC-SHA256 authentication tag.
pub fn hmac_sha256(key: &[u8], data: &[u8]) -> [u8; 32] {
    let mut k_block = [0u8; 64];
    if key.len() > 64 {
        let digest = sha256(key);
        k_block[..32].copy_from_slice(&digest);
    } else {
        k_block[..key.len()].copy_from_slice(key);
    }

    let mut ipad = Vec::with_capacity(64 + data.len());
    for b in k_block {
        ipad.push(b ^ 0x36);
    }
    ipad.extend_from_slice(data);
    let inner = sha256(&ipad);

    let mut opad = [0u8; 64 + 32];
    for (i, b) in k_block.iter().enumerate() {
        opad[i] = b ^ 0x5c;
    }
    opad[64..].copy_from_slice(&inner);
    sha256(&opad)
}

static MONOTONIC_WALL_SECS: AtomicU64 = AtomicU64::new(0);

/// Returns a monotonic wall-clock Unix timestamp in seconds that never moves backward
/// on NTP clock steps, shared across confirmToken minting, verification, and approvals.
pub(crate) fn monotonic_unix_secs() -> u64 {
    #[cfg(not(target_arch = "wasm32"))]
    let wall = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs();
    #[cfg(target_arch = "wasm32")]
    let wall = MONOTONIC_WALL_SECS
        .load(Ordering::Relaxed)
        .saturating_add(1);
    MONOTONIC_WALL_SECS
        .fetch_max(wall, Ordering::Relaxed)
        .max(wall)
}

fn fill_csprng(out: &mut [u8]) -> Result<(), &'static str> {
    #[cfg(any(
        target_os = "macos",
        target_os = "ios",
        target_os = "freebsd",
        target_os = "openbsd",
        target_os = "netbsd"
    ))]
    {
        unsafe extern "C" {
            fn arc4random_buf(buf: *mut std::ffi::c_void, nbytes: usize);
        }
        // SAFETY: `out` is a valid mutable byte slice of length `out.len()`.
        unsafe {
            arc4random_buf(out.as_mut_ptr().cast(), out.len());
        }
        Ok(())
    }

    #[cfg(all(
        unix,
        not(any(
            target_os = "macos",
            target_os = "ios",
            target_os = "freebsd",
            target_os = "openbsd",
            target_os = "netbsd"
        ))
    ))]
    {
        use std::io::Read;
        let mut f = std::fs::File::open("/dev/urandom")
            .map_err(|_| "OS CSPRNG (/dev/urandom) unavailable")?;
        f.read_exact(out)
            .map_err(|_| "failed to read secure random bytes from /dev/urandom")?;
        Ok(())
    }

    #[cfg(windows)]
    {
        const BCRYPT_USE_SYSTEM_PREFERRED_RNG: u32 = 0x0000_0002;
        #[link(name = "bcrypt")]
        unsafe extern "system" {
            fn BCryptGenRandom(
                h_algorithm: *mut std::ffi::c_void,
                pb_buffer: *mut u8,
                cb_buffer: u32,
                dw_flags: u32,
            ) -> i32;
        }
        let len = u32::try_from(out.len()).map_err(|_| "CSPRNG buffer too large")?;
        // SAFETY: `out` is a valid mutable byte buffer of `len` bytes.
        let status = unsafe {
            BCryptGenRandom(
                std::ptr::null_mut(),
                out.as_mut_ptr(),
                len,
                BCRYPT_USE_SYSTEM_PREFERRED_RNG,
            )
        };
        if status == 0 {
            Ok(())
        } else {
            Err("Windows BCryptGenRandom failed")
        }
    }

    #[cfg(not(any(unix, windows)))]
    {
        let _ = out;
        Err("OS CSPRNG is unavailable on this target platform")
    }
}

pub(crate) fn try_generate_confirm_key() -> Result<[u8; 32], &'static str> {
    let mut key = [0u8; 32];
    fill_csprng(&mut key)?;
    Ok(key)
}

pub(crate) fn try_next_confirm_nonce_hex() -> Result<String, &'static str> {
    static NONCE_COUNTER: AtomicU64 = AtomicU64::new(1);
    let seq = NONCE_COUNTER.fetch_add(1, Ordering::Relaxed);
    let mut raw = [0u8; 16];
    fill_csprng(&mut raw)?;
    // Mix monotonic counter into the last 8 bytes so even simultaneous calls cannot collide.
    let seq_bytes = seq.to_be_bytes();
    for i in 0..8 {
        raw[8 + i] ^= seq_bytes[i];
    }
    Ok(encode_hex(&raw))
}

pub(crate) fn try_generate_approval_id() -> Result<String, &'static str> {
    Ok(format!("apr_{}", try_next_confirm_nonce_hex()?))
}

pub(crate) fn try_mint_confirm_token_with_key(
    request: &AgentActionRequest,
    ttl: Duration,
    key: &[u8],
) -> Result<String, &'static str> {
    let nonce = try_next_confirm_nonce_hex()?;
    Ok(mint_confirm_token_with_nonce(
        request,
        monotonic_unix_secs(),
        ttl,
        key,
        &nonce,
    ))
}

pub(crate) fn verify_confirm_token_claims_with_key(
    token: &str,
    request: &AgentActionRequest,
    key: &[u8],
) -> Result<VerifiedConfirmToken, ConfirmTokenError> {
    verify_confirm_token_at_claims(token, request, monotonic_unix_secs(), key)
}

fn encode_hex(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut s = String::with_capacity(bytes.len() * 2);
    for &b in bytes {
        s.push(HEX[(b >> 4) as usize] as char);
        s.push(HEX[(b & 0x0f) as usize] as char);
    }
    s
}

fn decode_hex_fixed<const N: usize>(hex: &str) -> Option<[u8; N]> {
    if hex.len() != N * 2 {
        return None;
    }
    let bytes = hex.as_bytes();
    let hex_val = |c: u8| -> Option<u8> {
        match c {
            b'0'..=b'9' => Some(c - b'0'),
            b'a'..=b'f' => Some(c - b'a' + 10),
            b'A'..=b'F' => Some(c - b'A' + 10),
            _ => None,
        }
    };
    let mut out = [0u8; N];
    let (chunks, _) = bytes.as_chunks::<2>();
    for (i, chunk) in chunks.iter().enumerate() {
        let hi = hex_val(chunk[0])?;
        let lo = hex_val(chunk[1])?;
        out[i] = (hi << 4) | lo;
    }
    Some(out)
}

fn write_canonical_json(value: &Value, out: &mut String) {
    match value {
        Value::Array(items) => {
            out.push('[');
            for (idx, item) in items.iter().enumerate() {
                if idx > 0 {
                    out.push(',');
                }
                write_canonical_json(item, out);
            }
            out.push(']');
        }
        Value::Object(map) => {
            let mut entries: Vec<(&String, &Value)> = map.iter().collect();
            entries.sort_by_key(|(a, _)| *a);
            out.push('{');
            for (idx, (k, v)) in entries.into_iter().enumerate() {
                if idx > 0 {
                    out.push(',');
                }
                if let Ok(key_json) = serde_json::to_string(k) {
                    out.push_str(&key_json);
                }
                out.push(':');
                write_canonical_json(v, out);
            }
            out.push('}');
        }
        _ => {
            if let Ok(s) = serde_json::to_string(value) {
                out.push_str(&s);
            }
        }
    }
}

fn canonical_json_args(args: &[Value]) -> String {
    let mut out = String::from("[");
    for (idx, item) in args.iter().enumerate() {
        if idx > 0 {
            out.push(',');
        }
        write_canonical_json(item, &mut out);
    }
    out.push(']');
    out
}

fn canonical_confirm_payload(
    expiry_secs: u64,
    nonce_hex: &str,
    request: &AgentActionRequest,
) -> Vec<u8> {
    let args_json = canonical_json_args(&request.args);
    let prompt = request.confirm.as_deref().unwrap_or("");
    serde_json::to_vec(&(
        "ct2",
        expiry_secs,
        nonce_hex,
        &request.r#ref,
        &request.action,
        &args_json,
        prompt,
    ))
    .unwrap_or_default()
}

fn try_process_confirm_key() -> Result<&'static [u8; 32], &'static str> {
    static KEY: OnceLock<Result<[u8; 32], &'static str>> = OnceLock::new();
    match KEY.get_or_init(|| {
        let mut key = [0u8; 32];
        fill_csprng(&mut key)?;
        Ok(key)
    }) {
        Ok(k) => Ok(k),
        Err(err) => Err(err),
    }
}

/// Fallibly mints a short-lived two-phase `ct2` HMAC-SHA256 confirmation token using the
/// process-wide CSPRNG key (verified by the standalone [`verify_confirm_token`] helper).
///
/// For tokens submitted to a specific [`crate::AgentRegistry`] instance (which isolates
/// tokens with a per-registry HMAC key), use [`crate::AgentRegistry::mint_confirm_token`].
pub fn try_mint_confirm_token(
    request: &AgentActionRequest,
    ttl: Duration,
) -> Result<String, &'static str> {
    let key = try_process_confirm_key()?;
    let nonce = try_next_confirm_nonce_hex()?;
    Ok(mint_confirm_token_with_nonce(
        request,
        monotonic_unix_secs(),
        ttl,
        key,
        &nonce,
    ))
}

/// Mints a short-lived two-phase `ct2` HMAC-SHA256 confirmation token signed with the
/// process-wide key (for standalone verification with [`verify_confirm_token`]).
///
/// For tokens submitted to a specific [`crate::AgentRegistry`] instance, use
/// [`crate::AgentRegistry::mint_confirm_token`].
///
/// # Panics
///
/// Panics if the OS CSPRNG is unavailable. Prefer [`try_mint_confirm_token`] for
/// fallible handling.
pub fn mint_confirm_token(request: &AgentActionRequest, ttl: Duration) -> String {
    match try_mint_confirm_token(request, ttl) {
        Ok(token) => token,
        Err(err) => panic!("OS CSPRNG unavailable: {err}"),
    }
}

/// Mints a `ct2` confirmation token with an explicit timestamp and HMAC key (primarily for testing).
///
/// # Panics
///
/// Panics if the OS CSPRNG is unavailable.
pub fn mint_confirm_token_at(
    request: &AgentActionRequest,
    now_secs: u64,
    ttl: Duration,
    key: &[u8],
) -> String {
    let nonce = match try_next_confirm_nonce_hex() {
        Ok(nonce) => nonce,
        Err(err) => panic!("OS CSPRNG unavailable: {err}"),
    };
    mint_confirm_token_with_nonce(request, now_secs, ttl, key, &nonce)
}

/// Mints a deterministic `ct2` confirmation token with an explicit timestamp, key, and 32-hex nonce.
pub fn mint_confirm_token_with_nonce(
    request: &AgentActionRequest,
    now_secs: u64,
    ttl: Duration,
    key: &[u8],
    nonce_hex: &str,
) -> String {
    let expiry_secs = now_secs.saturating_add(ttl.as_secs().max(1));
    let normalized_nonce = nonce_hex.to_ascii_lowercase();
    let payload = canonical_confirm_payload(expiry_secs, &normalized_nonce, request);
    let tag = hmac_sha256(key, &payload);
    let token = format!("ct2.{expiry_secs}.{normalized_nonce}.{}", encode_hex(&tag));
    debug_assert!(
        token.starts_with("ct2.") && token.split('.').count() == 4,
        "minted confirmToken must carry canonical ct2.<exp>.<nonce>.<tag> format"
    );
    token
}

/// Verifies a `ct2` HMAC-SHA256 confirmation token against `request` using current wall clock time.
pub fn verify_confirm_token(
    token: &str,
    request: &AgentActionRequest,
) -> Result<(), ConfirmTokenError> {
    verify_confirm_token_claims(token, request).map(|_| ())
}

/// Verifies a `ct2` confirmation token and returns its `(expiry_secs, nonce)` claims.
pub fn verify_confirm_token_claims(
    token: &str,
    request: &AgentActionRequest,
) -> Result<VerifiedConfirmToken, ConfirmTokenError> {
    let key = try_process_confirm_key().map_err(|_| ConfirmTokenError::Mismatch)?;
    verify_confirm_token_at_claims(token, request, monotonic_unix_secs(), key)
}

/// Verifies a `ct2` confirmation token against an explicit timestamp and HMAC key.
pub fn verify_confirm_token_at(
    token: &str,
    request: &AgentActionRequest,
    now_secs: u64,
    key: &[u8],
) -> Result<(), ConfirmTokenError> {
    verify_confirm_token_at_claims(token, request, now_secs, key).map(|_| ())
}

/// Verifies a `ct2` confirmation token against an explicit timestamp and HMAC key, returning claims.
pub fn verify_confirm_token_at_claims(
    token: &str,
    request: &AgentActionRequest,
    now_secs: u64,
    key: &[u8],
) -> Result<VerifiedConfirmToken, ConfirmTokenError> {
    let mut parts = token.split('.');
    let Some("ct2") = parts.next() else {
        return Err(ConfirmTokenError::Malformed);
    };
    let Some(exp_str) = parts.next() else {
        return Err(ConfirmTokenError::Malformed);
    };
    let Some(nonce_str) = parts.next() else {
        return Err(ConfirmTokenError::Malformed);
    };
    let Some(hex_tag) = parts.next() else {
        return Err(ConfirmTokenError::Malformed);
    };
    if parts.next().is_some() {
        return Err(ConfirmTokenError::Malformed);
    }
    if exp_str.is_empty() || !exp_str.bytes().all(|b| b.is_ascii_digit()) {
        return Err(ConfirmTokenError::Malformed);
    }
    let expiry_secs: u64 = exp_str.parse().map_err(|_| ConfirmTokenError::Malformed)?;
    let _nonce_bytes = decode_hex_fixed::<16>(nonce_str).ok_or(ConfirmTokenError::Malformed)?;
    let provided_tag = decode_hex_fixed::<32>(hex_tag).ok_or(ConfirmTokenError::Malformed)?;
    if now_secs > expiry_secs {
        return Err(ConfirmTokenError::Expired);
    }
    let normalized_nonce = nonce_str.to_ascii_lowercase();
    let payload = canonical_confirm_payload(expiry_secs, &normalized_nonce, request);
    let expected_tag = hmac_sha256(key, &payload);
    let diff = provided_tag
        .iter()
        .zip(expected_tag.iter())
        .fold(0u8, |acc, (&a, &b)| acc | (a ^ b));
    if diff == 0 {
        let verified = VerifiedConfirmToken {
            expiry_secs,
            nonce: normalized_nonce,
        };
        debug_assert!(
            now_secs <= verified.expiry_secs,
            "verified confirmToken must not be expired"
        );
        debug_assert_eq!(
            verified.nonce.len(),
            32,
            "verified confirmToken nonce must be 32 lowercase hex characters"
        );
        Ok(verified)
    } else {
        Err(ConfirmTokenError::Mismatch)
    }
}

/// Authorization request passed to an `allow` policy callback.
///
/// Always carries the resolved canonical `action` and canonicalized `args`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AgentActionRequest {
    #[serde(rename = "ref")]
    pub r#ref: String,
    pub component: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub section: Option<String>,
    pub action: String,
    pub args: Vec<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub confirm: Option<String>,
}

/// Canonical action and arguments produced by `resolve_action_synonym`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ResolvedAction {
    pub action: String,
    pub args: Vec<Value>,
}

/// Returns `true` when `key` must be redacted under `secret` mode.
pub fn is_redacted_field(key: &str) -> bool {
    matches!(key, "value" | "values" | "query" | "checked" | "pressed")
}

/// Replaces `value` with `"[redacted]"` when `secret` is `true`.
pub fn redact_value(value: Value, secret: bool) -> Value {
    let out = if secret {
        Value::String(REDACTED.to_string())
    } else {
        value
    };
    debug_assert!(
        !secret || out == Value::String(REDACTED.to_string()),
        "secret values must always be replaced with REDACTED"
    );
    out
}

/// JavaScript-equivalent truthiness check for synonym boolean negation.
pub(crate) fn value_is_truthy(val: Option<&Value>) -> bool {
    match val {
        None | Some(Value::Null) => false,
        Some(Value::Bool(b)) => *b,
        Some(Value::Number(n)) => n.as_f64().is_some_and(|x| x != 0.0 && !x.is_nan()),
        Some(Value::String(s)) => !s.is_empty(),
        Some(Value::Array(_) | Value::Object(_)) => true,
    }
}

/// Converts a JSON value to its string key form for closed option matching.
/// Returns `None` for `None` or `Value::Null`.
fn value_to_option_needle(val: Option<&Value>) -> Option<String> {
    match val {
        None | Some(Value::Null) => None,
        Some(Value::String(s)) => Some(s.clone()),
        Some(Value::Number(n)) => Some(n.to_string()),
        Some(Value::Bool(b)) => Some(b.to_string()),
        Some(other) => Some(other.to_string()),
    }
}

/// Resolves a requested action name against a component's native `actions` list,
/// falling back to canonical `nsh-agent/0.2` synonyms (`open`/`show`, `close`/`hide`,
/// `toggle`, `select`) when the native action is not present.
pub fn resolve_action_synonym(
    requested_action: &str,
    raw_args: &[Value],
    available_actions: &[String],
    state: &BTreeMap<String, Value>,
) -> Option<ResolvedAction> {
    if available_actions.iter().any(|a| a == requested_action) {
        return Some(ResolvedAction {
            action: requested_action.to_string(),
            args: raw_args.to_vec(),
        });
    }

    let has = |name: &str| available_actions.iter().any(|a| a == name);

    let resolved = match requested_action {
        "open" | "show" => {
            if has("setOpen") {
                Some(ResolvedAction {
                    action: "setOpen".to_string(),
                    args: vec![Value::Bool(true)],
                })
            } else {
                None
            }
        }
        "close" | "hide" => {
            if has("setOpen") {
                Some(ResolvedAction {
                    action: "setOpen".to_string(),
                    args: vec![Value::Bool(false)],
                })
            } else {
                None
            }
        }
        "toggle" => {
            if has("setOpen") {
                Some(ResolvedAction {
                    action: "setOpen".to_string(),
                    args: vec![Value::Bool(!value_is_truthy(state.get("open")))],
                })
            } else if has("setChecked") {
                Some(ResolvedAction {
                    action: "setChecked".to_string(),
                    args: vec![Value::Bool(!value_is_truthy(state.get("checked")))],
                })
            } else if has("setPressed") {
                Some(ResolvedAction {
                    action: "setPressed".to_string(),
                    args: vec![Value::Bool(!value_is_truthy(state.get("pressed")))],
                })
            } else {
                None
            }
        }
        "select" => {
            if has("setValue") {
                Some(ResolvedAction {
                    action: "setValue".to_string(),
                    args: raw_args.to_vec(),
                })
            } else {
                None
            }
        }
        "click" => {
            if has("press") {
                Some(ResolvedAction {
                    action: "press".to_string(),
                    args: raw_args.to_vec(),
                })
            } else {
                None
            }
        }
        "press" => {
            if has("click") {
                Some(ResolvedAction {
                    action: "click".to_string(),
                    args: raw_args.to_vec(),
                })
            } else {
                None
            }
        }
        _ => None,
    };
    if let Some(ref action) = resolved {
        debug_assert!(
            available_actions.iter().any(|a| a == &action.action),
            "resolved synonym action `{}` must exist in component's available_actions",
            action.action
        );
    }
    resolved
}

/// Validates an action argument against a `closed` item list.
/// Returns `Some(AgentErrorCode::InvalidOption(arg))` when the option is missing or disabled.
pub fn validate_closed_item(
    closed: bool,
    items: Option<&[AgentItem]>,
    action: &str,
    args: &[Value],
) -> Option<AgentErrorCode> {
    if !closed {
        return None;
    }
    let items = items?;
    if action != "setValue" && action != "select" {
        return None;
    }
    let needle = value_to_option_needle(args.first())?;
    let needle_lower = needle.to_lowercase();
    let found = items.iter().any(|item| {
        !item.is_disabled() && (item.value == needle || item.label.to_lowercase() == needle_lower)
    });
    if found {
        None
    } else {
        Some(AgentErrorCode::InvalidOption(needle))
    }
}

/// Resolves an option value or case-insensitive label against enabled items to its canonical `item.value`.
pub fn resolve_closed_item_value(
    items: Option<&[AgentItem]>,
    arg: Option<&Value>,
) -> Option<String> {
    let items = items?;
    let needle = value_to_option_needle(arg)?;
    if let Some(by_value) = items
        .iter()
        .find(|item| !item.is_disabled() && item.value == needle)
    {
        return Some(by_value.value.clone());
    }
    let needle_lower = needle.to_lowercase();
    items
        .iter()
        .find(|item| !item.is_disabled() && item.label.to_lowercase() == needle_lower)
        .map(|item| item.value.clone())
}

/// Evaluates `confirm` (fail-closed when `allow` is `None`) and optional `allow` policy callback.
pub fn authorize_action(
    request: &AgentActionRequest,
    allow: Option<&dyn Fn(&AgentActionRequest) -> bool>,
) -> Result<(), AgentErrorCode> {
    if request.confirm.is_some() {
        match allow {
            None => Err(AgentErrorCode::ConfirmationDenied),
            Some(cb) if cb(request) => Ok(()),
            Some(_) => Err(AgentErrorCode::ConfirmationDenied),
        }
    } else if let Some(cb) = allow {
        if cb(request) {
            Ok(())
        } else {
            Err(AgentErrorCode::Denied)
        }
    } else {
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rfc4231_hmac_sha256_vectors() {
        // Test Case 1
        let k1 = [0x0bu8; 20];
        let d1 = b"Hi There";
        assert_eq!(
            encode_hex(&hmac_sha256(&k1, d1)),
            "b0344c61d8db38535ca8afceaf0bf12b881dc200c9833da726e9376c2e32cff7"
        );

        // Test Case 2
        assert_eq!(
            encode_hex(&hmac_sha256(b"Jefe", b"what do ya want for nothing?")),
            "5bdcc146bf60754e6a042426089575c75a003f089d2739839dec58b964ec3843"
        );

        // Test Case 6 (key > 64 bytes)
        let k6 = [0xaau8; 131];
        let d6 = b"Test Using Larger Than Block-Size Key - Hash Key First";
        assert_eq!(
            encode_hex(&hmac_sha256(&k6, d6)),
            "60e431591ee0b67f0d8a26aacbf5b77f8e0bc6213728c5140546040f0ee37f54"
        );
    }

    #[test]
    fn ct2_token_format_and_verification() {
        let req = AgentActionRequest {
            r#ref: "c1".to_string(),
            component: "button".to_string(),
            label: Some("Delete".to_string()),
            section: None,
            action: "press".to_string(),
            args: vec![],
            confirm: Some("Delete forever?".to_string()),
        };
        let key = b"test-hmac-key-32-bytes-012345678";
        let nonce = "0123456789abcdef0123456789abcdef";
        let tok = mint_confirm_token_with_nonce(&req, 1_000, Duration::from_secs(60), key, nonce);
        assert!(tok.starts_with("ct2.1060.0123456789abcdef0123456789abcdef."));
        let claims = verify_confirm_token_at_claims(&tok, &req, 1_059, key).unwrap();
        assert_eq!(claims.expiry_secs, 1_060);
        assert_eq!(claims.nonce, nonce);
        assert_eq!(
            verify_confirm_token_at_claims(&tok, &req, 1_061, key),
            Err(ConfirmTokenError::Expired)
        );
        // Old ct1 format must be rejected as malformed.
        assert_eq!(
            verify_confirm_token_at_claims(
                "ct1.1060.0123456789abcdef0123456789abcdef",
                &req,
                1_000,
                key
            ),
            Err(ConfirmTokenError::Malformed)
        );
    }

    #[test]
    fn ct2_token_prevents_pipe_delimiter_collision() {
        let key = b"test-hmac-key-32-bytes-012345678";
        let nonce = "0123456789abcdef0123456789abcdef";
        let req_a = AgentActionRequest {
            r#ref: "btn|delete".to_string(),
            component: "button".to_string(),
            label: None,
            section: None,
            action: "run".to_string(),
            args: vec![],
            confirm: None,
        };
        let req_b = AgentActionRequest {
            r#ref: "btn".to_string(),
            component: "button".to_string(),
            label: None,
            section: None,
            action: "delete|run".to_string(),
            args: vec![],
            confirm: None,
        };
        let tok_a =
            mint_confirm_token_with_nonce(&req_a, 1_000, Duration::from_secs(60), key, nonce);
        let tok_b =
            mint_confirm_token_with_nonce(&req_b, 1_000, Duration::from_secs(60), key, nonce);
        assert_ne!(tok_a, tok_b);
        assert_eq!(
            verify_confirm_token_at_claims(&tok_a, &req_b, 1_000, key),
            Err(ConfirmTokenError::Mismatch)
        );
    }

    #[test]
    fn canonical_json_args_sorts_nested_object_keys() {
        let a: Value = serde_json::from_str(r#"{"z":1,"a":{"d":4,"b":2}}"#).unwrap();
        let b: Value = serde_json::from_str(r#"{"a":{"b":2,"d":4},"z":1}"#).unwrap();
        assert_eq!(canonical_json_args(&[a]), canonical_json_args(&[b]));
    }

    #[test]
    fn monotonic_clock_never_steps_backward() {
        let t1 = monotonic_unix_secs();
        let t2 = monotonic_unix_secs();
        assert!(t2 >= t1);
    }
}
