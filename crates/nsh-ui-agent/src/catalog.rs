//! Zero-UI-dependency command catalog and transactional executor contracts.
//!
//! Host applications (desktop apps, CLI daemons, or headless engines) implement
//! [`CommandCatalog`] and [`CommandExecutor`] so `nsh-agent-mcp` can expose any
//! domain command registry through a constant-size progressive-disclosure MCP
//! facade (`cmd_catalog` + `cmd_exec`) without pulling windowing or GPU crates.

use std::collections::{BTreeMap, HashMap};

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

/// Default maximum number of command summaries returned by a catalog search.
pub const DEFAULT_CATALOG_SEARCH_LIMIT: usize = 25;

/// Default maximum number of sample command IDs included per domain overview.
pub const DEFAULT_DOMAIN_SAMPLE_IDS: usize = 3;

/// Authoritative metadata and JSON schemas for a single host domain command.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CommandDescriptor {
    pub id: String,
    pub domain: String,
    pub label: String,
    pub summary: String,
    pub params_schema: Value,
    pub result_schema: Value,
    #[serde(default)]
    pub mutating: bool,
    #[serde(default, skip_serializing_if = "is_false")]
    pub path_scoped: bool,
}

/// Compact domain-level overview entry returned when `cmd_catalog` is called with no filters.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CatalogDomainSummary {
    pub name: String,
    pub count: usize,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub sample_ids: Vec<String>,
}

/// Compact command summary row returned by domain/query searches (without full JSON schemas).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CatalogCommandSummary {
    pub id: String,
    pub domain: String,
    pub label: String,
    pub summary: String,
    #[serde(default)]
    pub mutating: bool,
}

impl From<&CommandDescriptor> for CatalogCommandSummary {
    fn from(desc: &CommandDescriptor) -> Self {
        Self {
            id: desc.id.clone(),
            domain: desc.domain.clone(),
            label: desc.label.clone(),
            summary: desc.summary.clone(),
            mutating: desc.mutating,
        }
    }
}

/// Progressive-disclosure query parameters for `cmd_catalog`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct CatalogQuery {
    /// Optional domain name filter (case-insensitive exact match).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub domain: Option<String>,
    /// Optional search query matched against command id, label, summary, and domain.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub query: Option<String>,
    /// Exact command IDs to fetch full `params_schema` and `result_schema` for.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub ids: Vec<String>,
    /// Optional cap on search results (defaults to [`DEFAULT_CATALOG_SEARCH_LIMIT`]; `0` = unlimited).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub limit: Option<usize>,
}

/// Progressive-disclosure response payload returned by `cmd_catalog`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CatalogResponse {
    /// Total number of commands registered in the host catalog.
    pub total: usize,
    /// Domain overview list (present when queried with no `ids`, `domain`, or `query`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub domains: Option<Vec<CatalogDomainSummary>>,
    /// Compact search results (present when `domain` and/or `query` is provided).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub commands: Option<Vec<CatalogCommandSummary>>,
    /// Full descriptors with exact schemas (present when `ids` is provided).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub descriptors: Option<Vec<CommandDescriptor>>,
    /// Requested IDs that were not found in the registry (present only when non-empty).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub unknown_ids: Vec<String>,
    /// True when search results were capped by `limit`.
    #[serde(default, skip_serializing_if = "is_false")]
    pub truncated: bool,
}

/// Controls how much post-execution state observation `cmd_exec` returns.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ObserveMode {
    /// Return only entities/fields changed since the pre-call revision (default).
    #[default]
    Delta,
    /// Return full post-execution observation state.
    Full,
    /// Omit observation payload.
    None,
}

/// Single command invocation step inside an [`ExecRequest`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ExecStep {
    pub id: String,
    #[serde(default = "default_empty_object")]
    pub params: Value,
}

impl ExecStep {
    pub fn new(id: impl Into<String>, params: Value) -> Self {
        Self {
            id: id.into(),
            params,
        }
    }
}

/// Request payload for `cmd_exec`, supporting either a single command (`id` + `params`)
/// or an atomic multi-step batch (`steps`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ExecRequest {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub params: Option<Value>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub steps: Vec<ExecStep>,
    /// Optional optimistic-concurrency revision guard; mismatch refuses with `stale_revision`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub if_revision: Option<u64>,
    /// When `true` (default), any refusal or invalid parameter aborts and rolls back the batch.
    #[serde(default = "default_true")]
    pub strict: bool,
    /// Controls post-execution observation verbosity (`delta`, `full`, or `none`).
    #[serde(default)]
    pub observe_mode: ObserveMode,
}

impl Default for ExecRequest {
    fn default() -> Self {
        Self {
            id: None,
            params: None,
            steps: Vec::new(),
            if_revision: None,
            strict: true,
            observe_mode: ObserveMode::Delta,
        }
    }
}

impl ExecRequest {
    /// Builds a single-command execution request with `strict = true` and `observe_mode = Delta`.
    pub fn single(id: impl Into<String>, params: Value) -> Self {
        Self {
            id: Some(id.into()),
            params: Some(params),
            ..Self::default()
        }
    }

    /// Builds a transactional multi-step batch request with `strict = true` and `observe_mode = Delta`.
    pub fn batch(steps: Vec<ExecStep>) -> Self {
        Self {
            steps,
            ..Self::default()
        }
    }

    /// Attaches an optimistic-locking revision precondition.
    pub fn with_if_revision(mut self, revision: u64) -> Self {
        self.if_revision = Some(revision);
        self
    }

    /// Overrides strict transactional rollback behavior.
    pub fn with_strict(mut self, strict: bool) -> Self {
        self.strict = strict;
        self
    }

    /// Overrides post-execution observation verbosity.
    pub fn with_observe_mode(mut self, observe_mode: ObserveMode) -> Self {
        self.observe_mode = observe_mode;
        self
    }

    /// Normalizes either single (`id`/`params`) or batch (`steps`) form into a non-empty step list.
    pub fn normalized_steps(&self) -> Result<Vec<ExecStep>, ExecRefusal> {
        if !self.steps.is_empty() && self.id.is_some() {
            return Err(ExecRefusal::new(
                "invalid_params",
                "Provide either `id` (single command) or `steps` (batch), not both",
            ));
        }
        if !self.steps.is_empty() {
            return Ok(self.steps.clone());
        }
        if let Some(id) = self.id.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
            return Ok(vec![ExecStep {
                id: id.to_string(),
                params: self.params.clone().unwrap_or_else(default_empty_object),
            }]);
        }
        Err(ExecRefusal::new(
            "invalid_params",
            "Either `id` or a non-empty `steps` array is required",
        ))
    }
}

/// Structured domain refusal returned inside [`ExecResponse`] (never a JSON-RPC protocol error).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExecRefusal {
    /// Machine-readable refusal kind (e.g. `stale_revision`, `invalid_params`, `unknown_command`).
    pub kind: String,
    /// Human-readable explanation of why the command was refused.
    pub message: String,
    /// Optional actionable recovery hint for the caller.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub suggestion: Option<String>,
}

impl ExecRefusal {
    pub fn new(kind: impl Into<String>, message: impl Into<String>) -> Self {
        Self {
            kind: kind.into(),
            message: message.into(),
            suggestion: None,
        }
    }

    pub fn with_suggestion(mut self, suggestion: impl Into<String>) -> Self {
        self.suggestion = Some(suggestion.into());
        self
    }
}

/// Per-step execution result inside [`ExecResponse::results`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ExecStepOutcome {
    pub step: usize,
    pub id: String,
    pub ok: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub result: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub refusal: Option<ExecRefusal>,
}

/// Structured response envelope returned by [`CommandExecutor::execute`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ExecResponse {
    pub ok: bool,
    pub revision: u64,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub results: Vec<ExecStepOutcome>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub failed_step: Option<usize>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub refusal: Option<ExecRefusal>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub observation: Option<Value>,
    /// Optional `sync:` staleness markers emitted by the host when cached views drifted.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub sync: Vec<String>,
}

impl ExecResponse {
    /// Constructs a successful execution response.
    pub fn ok(revision: u64, results: Vec<ExecStepOutcome>) -> Self {
        Self {
            ok: true,
            revision,
            results,
            failed_step: None,
            refusal: None,
            observation: None,
            sync: Vec::new(),
        }
    }

    /// Constructs a structured refusal response (e.g. after strict rollback or `stale_revision`).
    pub fn refused(revision: u64, failed_step: Option<usize>, refusal: ExecRefusal) -> Self {
        Self {
            ok: false,
            revision,
            results: Vec::new(),
            failed_step,
            refusal: Some(refusal),
            observation: None,
            sync: Vec::new(),
        }
    }

    pub fn with_observation(mut self, observation: Option<Value>) -> Self {
        self.observation = observation;
        self
    }

    pub fn with_sync(mut self, sync: Vec<String>) -> Self {
        self.sync = sync;
        self
    }
}

/// Host-implemented authoritative registry of domain commands.
pub trait CommandCatalog: Send + Sync {
    /// Returns all registered command descriptors from the host registry.
    fn descriptors(&self) -> Vec<CommandDescriptor>;

    /// Fetches exact [`CommandDescriptor`] entries for the requested `ids` in caller order.
    fn describe_ids(&self, ids: &[String]) -> Vec<CommandDescriptor> {
        let all = self.descriptors();
        let by_id: HashMap<&str, &CommandDescriptor> =
            all.iter().map(|d| (d.id.as_str(), d)).collect();
        ids.iter()
            .filter_map(|id| by_id.get(id.as_str()).copied().cloned())
            .collect()
    }

    /// Evaluates a progressive-disclosure [`CatalogQuery`] against this catalog.
    fn query_catalog(&self, query: &CatalogQuery) -> CatalogResponse {
        execute_catalog_query(&self.descriptors(), query)
    }
}

/// Host-implemented transactional command executor.
pub trait CommandExecutor: Send + Sync {
    /// Executes a single command or atomic batch against host state.
    fn execute(&self, request: &ExecRequest) -> ExecResponse;
}

/// Optional semantic UI bridge hook enabling MCP servers (such as `CatalogMcpServer`)
/// to expose non-intrusive `ui_snapshot` (with `AgentScope` `section` filtering) and
/// `ui_act` tools alongside the domain command catalog — without moving the OS cursor
/// or stealing foreground window focus.
pub trait UiBridgeExecutor: Send + Sync {
    fn ui_snapshot(&self, arguments: Value) -> Result<Value, String>;
    fn ui_act(&self, arguments: Value) -> Result<Value, String>;
}

/// Evaluates a [`CatalogQuery`] deterministically against a slice of [`CommandDescriptor`]s.
pub fn execute_catalog_query(all: &[CommandDescriptor], query: &CatalogQuery) -> CatalogResponse {
    let total = all.len();

    // Mode 1: On-demand exact schema lookup for requested IDs.
    if !query.ids.is_empty() {
        let by_id: HashMap<&str, &CommandDescriptor> =
            all.iter().map(|d| (d.id.as_str(), d)).collect();
        let mut descriptors = Vec::with_capacity(query.ids.len());
        let mut unknown_ids = Vec::new();
        for id in &query.ids {
            if let Some(desc) = by_id.get(id.as_str()) {
                descriptors.push((*desc).clone());
            } else {
                unknown_ids.push(id.clone());
            }
        }
        return CatalogResponse {
            total,
            domains: None,
            commands: None,
            descriptors: Some(descriptors),
            unknown_ids,
            truncated: false,
        };
    }

    let domain_filter = query
        .domain
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let query_filter = query
        .query
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty());

    // Mode 2: Domain overview with counts and sample IDs (no filters).
    if domain_filter.is_none() && query_filter.is_none() {
        let mut grouped: BTreeMap<String, Vec<&str>> = BTreeMap::new();
        for desc in all {
            grouped
                .entry(desc.domain.clone())
                .or_default()
                .push(desc.id.as_str());
        }
        let domains = grouped
            .into_iter()
            .map(|(name, mut ids)| {
                ids.sort_unstable();
                let count = ids.len();
                let sample_ids = ids
                    .into_iter()
                    .take(DEFAULT_DOMAIN_SAMPLE_IDS)
                    .map(str::to_string)
                    .collect();
                CatalogDomainSummary {
                    name,
                    count,
                    sample_ids,
                }
            })
            .collect();
        return CatalogResponse {
            total,
            domains: Some(domains),
            commands: None,
            descriptors: None,
            unknown_ids: Vec::new(),
            truncated: false,
        };
    }

    // Mode 3: Filtered search returning compact summaries capped by `limit`.
    let mut scored: Vec<(u32, &CommandDescriptor)> = all
        .iter()
        .filter(|desc| domain_filter.is_none_or(|dom| desc.domain.eq_ignore_ascii_case(dom)))
        .filter_map(|desc| match query_filter {
            None => Some((1, desc)),
            Some(needle) => {
                let score = score_descriptor(desc, needle);
                (score > 0).then_some((score, desc))
            }
        })
        .collect();

    scored.sort_by(|(sa, da), (sb, db)| sb.cmp(sa).then_with(|| da.id.cmp(&db.id)));

    let cap = match query.limit {
        Some(0) => scored.len(),
        Some(n) => n,
        None => DEFAULT_CATALOG_SEARCH_LIMIT,
    };
    let truncated = scored.len() > cap;
    let commands = scored
        .into_iter()
        .take(cap)
        .map(|(_, desc)| CatalogCommandSummary::from(desc))
        .collect();

    CatalogResponse {
        total,
        domains: None,
        commands: Some(commands),
        descriptors: None,
        unknown_ids: Vec::new(),
        truncated,
    }
}

fn score_descriptor(desc: &CommandDescriptor, needle: &str) -> u32 {
    let needle_lower = needle.to_ascii_lowercase();
    let id_lower = desc.id.to_ascii_lowercase();
    let label_lower = desc.label.to_ascii_lowercase();
    let summary_lower = desc.summary.to_ascii_lowercase();
    let domain_lower = desc.domain.to_ascii_lowercase();

    if id_lower == needle_lower {
        return 1_000;
    }
    if id_lower.starts_with(&needle_lower) {
        return 850;
    }
    if id_lower.contains(&needle_lower) {
        return 700;
    }
    if label_lower == needle_lower {
        return 650;
    }
    if label_lower.contains(&needle_lower) {
        return 500;
    }
    if summary_lower.contains(&needle_lower) {
        return 350;
    }
    if domain_lower.contains(&needle_lower) {
        return 250;
    }

    let id_fuzzy = deterministic_subsequence_score(&id_lower, &needle_lower);
    let label_fuzzy = deterministic_subsequence_score(&label_lower, &needle_lower);
    id_fuzzy.max(label_fuzzy)
}

/// Deterministic subsequence fuzzy scorer (0 when not a subsequence).
fn deterministic_subsequence_score(haystack: &str, needle: &str) -> u32 {
    if needle.is_empty() {
        return 1;
    }
    let hay: Vec<char> = haystack.chars().collect();
    let mut h_idx = 0usize;
    let mut prev_match: Option<usize> = None;
    let mut score: u32 = 0;

    for nc in needle.chars() {
        let mut found = None;
        while h_idx < hay.len() {
            if hay[h_idx] == nc {
                found = Some(h_idx);
                h_idx += 1;
                break;
            }
            h_idx += 1;
        }
        let Some(pos) = found else {
            return 0;
        };
        score += 10;
        if pos == 0 || matches!(hay[pos - 1], '.' | '_' | '-' | '/' | ' ') {
            score += 8;
        }
        if prev_match.is_some_and(|p| pos == p + 1) {
            score += 6;
        }
        prev_match = Some(pos);
    }

    score
}

fn default_true() -> bool {
    true
}

fn default_empty_object() -> Value {
    json!({})
}

fn is_false(value: &bool) -> bool {
    !*value
}

#[cfg(test)]
mod tests {
    use super::*;

    struct TestCatalog(Vec<CommandDescriptor>);

    impl CommandCatalog for TestCatalog {
        fn descriptors(&self) -> Vec<CommandDescriptor> {
            self.0.clone()
        }
    }

    fn sample_descriptor(id: &str, domain: &str, label: &str, summary: &str) -> CommandDescriptor {
        CommandDescriptor {
            id: id.to_string(),
            domain: domain.to_string(),
            label: label.to_string(),
            summary: summary.to_string(),
            params_schema: json!({
                "type": "object",
                "properties": { "name": { "type": "string" } },
                "additionalProperties": false
            }),
            result_schema: json!({
                "type": "object",
                "properties": { "ok": { "type": "boolean" } }
            }),
            mutating: true,
            path_scoped: false,
        }
    }

    #[test]
    fn domain_overview_groups_and_sorts_deterministically() {
        let catalog = TestCatalog(vec![
            sample_descriptor("sketch.line", "sketch", "Line", "Draw a 2D line"),
            sample_descriptor("sketch.arc", "sketch", "Arc", "Draw a 2D arc"),
            sample_descriptor("sketch.circle", "sketch", "Circle", "Draw a 2D circle"),
            sample_descriptor("sketch.rect", "sketch", "Rect", "Draw a rectangle"),
            sample_descriptor("body.extrude", "body", "Extrude", "Extrude a sketch"),
        ]);

        let resp = catalog.query_catalog(&CatalogQuery::default());
        assert_eq!(resp.total, 5);
        assert!(resp.commands.is_none());
        assert!(resp.descriptors.is_none());
        let domains = resp.domains.expect("overview should include domains");
        assert_eq!(domains.len(), 2);
        assert_eq!(domains[0].name, "body");
        assert_eq!(domains[0].count, 1);
        assert_eq!(domains[0].sample_ids, vec!["body.extrude"]);
        assert_eq!(domains[1].name, "sketch");
        assert_eq!(domains[1].count, 4);
        assert_eq!(
            domains[1].sample_ids,
            vec!["sketch.arc", "sketch.circle", "sketch.line"]
        );
    }

    #[test]
    fn search_ranks_deterministically_and_respects_limit() {
        let catalog = TestCatalog(vec![
            sample_descriptor(
                "body.extrude_cut",
                "body",
                "Extrude Cut",
                "Cut material using an extruded profile",
            ),
            sample_descriptor(
                "body.extrude",
                "body",
                "Extrude",
                "Create a solid by extruding",
            ),
            sample_descriptor(
                "sketch.profile",
                "sketch",
                "Profile",
                "Define a closed loop to extrude",
            ),
            sample_descriptor("view.fit", "view", "Fit View", "Zoom to fit geometry"),
        ]);

        let resp = catalog.query_catalog(&CatalogQuery {
            query: Some("body.extrude".to_string()),
            ..Default::default()
        });
        let cmds = resp.commands.expect("search should return commands");
        assert_eq!(cmds.len(), 2);
        assert_eq!(cmds[0].id, "body.extrude");
        assert_eq!(cmds[1].id, "body.extrude_cut");
        assert!(!resp.truncated);

        // Fuzzy subsequence match + limit truncation
        let limited = catalog.query_catalog(&CatalogQuery {
            query: Some("extrude".to_string()),
            limit: Some(2),
            ..Default::default()
        });
        assert!(limited.truncated);
        assert_eq!(limited.commands.unwrap().len(), 2);
    }

    #[test]
    fn on_demand_ids_lookup_preserves_order_and_reports_unknown_ids() {
        let catalog = TestCatalog(vec![
            sample_descriptor("a.one", "a", "One", "First"),
            sample_descriptor("b.two", "b", "Two", "Second"),
        ]);

        let resp = catalog.query_catalog(&CatalogQuery {
            ids: vec![
                "b.two".to_string(),
                "missing.cmd".to_string(),
                "a.one".to_string(),
            ],
            ..Default::default()
        });
        let descs = resp
            .descriptors
            .expect("ids lookup should return descriptors");
        assert_eq!(descs.len(), 2);
        assert_eq!(descs[0].id, "b.two");
        assert_eq!(descs[1].id, "a.one");
        assert_eq!(descs[0].params_schema["additionalProperties"], json!(false));
        assert_eq!(resp.unknown_ids, vec!["missing.cmd"]);
    }

    #[test]
    fn structured_refusal_and_exec_request_normalization() {
        let refusal = ExecRefusal::new("stale_revision", "Expected rev 4, found 5")
            .with_suggestion("Re-read state and retry with if_revision: 5");
        let resp = ExecResponse::refused(5, Some(1), refusal);
        let serialized = serde_json::to_value(&resp).unwrap();
        assert_eq!(serialized["ok"], false);
        assert_eq!(serialized["revision"], 5);
        assert_eq!(serialized["failed_step"], 1);
        assert_eq!(serialized["refusal"]["kind"], "stale_revision");
        assert_eq!(
            serialized["refusal"]["suggestion"],
            "Re-read state and retry with if_revision: 5"
        );

        let single = ExecRequest::single("body.extrude", json!({ "depth": 10 }));
        let steps = single.normalized_steps().unwrap();
        assert_eq!(steps.len(), 1);
        assert_eq!(steps[0].id, "body.extrude");
        assert!(single.strict);
        assert_eq!(single.observe_mode, ObserveMode::Delta);

        let empty = ExecRequest::default();
        assert_eq!(empty.normalized_steps().unwrap_err().kind, "invalid_params");
    }
}
