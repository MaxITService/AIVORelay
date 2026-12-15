//! Per-model policy for "Extended Thinking off" requests (issue #20).
//!
//! Some models always reason and reject `effort: "none"`. This module decides
//! which OFF request to try first, how to escalate when a provider rejects it,
//! and remembers what finally worked so later requests succeed on the first try.

use log::{debug, warn};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use specta::Type;
use std::collections::{HashMap, HashSet};
use std::sync::{LazyLock, Mutex, OnceLock};
use std::time::{Duration, Instant};
use tauri::{AppHandle, Emitter};

use crate::settings;

/// Frontend event sent when learned modes or the model catalog change.
pub const POLICY_CHANGED_EVENT: &str = "reasoning-policy-changed";

/// How long a downloaded OpenRouter model catalog is considered fresh.
const CATALOG_TTL: Duration = Duration::from_secs(24 * 60 * 60);

/// What to send to switch a model's reasoning off.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Type)]
#[serde(rename_all = "lowercase")]
pub enum OffMode {
    /// Explicit `none` effort.
    None,
    Minimal,
    Low,
    Medium,
    High,
    Xhigh,
    Max,
    /// Send no reasoning field at all (provider default).
    Omit,
}

impl OffMode {
    /// Wire value of the effort field; `None` for [`OffMode::Omit`].
    pub fn effort(self) -> Option<&'static str> {
        match self {
            OffMode::None => Some("none"),
            OffMode::Minimal => Some("minimal"),
            OffMode::Low => Some("low"),
            OffMode::Medium => Some("medium"),
            OffMode::High => Some("high"),
            OffMode::Xhigh => Some("xhigh"),
            OffMode::Max => Some("max"),
            OffMode::Omit => Option::None,
        }
    }

    /// An actual (non-`none`) reasoning level.
    pub fn is_effort_level(self) -> bool {
        !matches!(self, OffMode::None | OffMode::Omit)
    }

    /// Rank used to order advertised efforts: minimal < low < ... < max.
    fn from_effort(effort: &str) -> Option<Self> {
        match effort.trim().to_ascii_lowercase().as_str() {
            "minimal" => Some(OffMode::Minimal),
            "low" => Some(OffMode::Low),
            "medium" => Some(OffMode::Medium),
            "high" => Some(OffMode::High),
            "xhigh" => Some(OffMode::Xhigh),
            "max" => Some(OffMode::Max),
            _ => Option::None,
        }
    }

    fn rank(self) -> u8 {
        match self {
            OffMode::None => 0,
            OffMode::Minimal => 1,
            OffMode::Low => 2,
            OffMode::Medium => 3,
            OffMode::High => 4,
            OffMode::Xhigh => 5,
            OffMode::Max => 6,
            OffMode::Omit => 7,
        }
    }
}

/// A mode remembered after the provider rejected disabling reasoning.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct LearnedReasoningMode {
    pub mode: OffMode,
    /// The provider rejected the whole reasoning parameter, not one level.
    #[serde(default)]
    pub disable_rejected: bool,
}

/// What OpenRouter's model list says about a model's reasoning.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ModelReasoningMetadata {
    pub mandatory: bool,
    pub supported_efforts: Vec<String>,
    pub default_effort: Option<String>,
}

/// Reads the `reasoning` object of one `/models` entry.
pub fn parse_reasoning_metadata(entry: &Value) -> Option<ModelReasoningMetadata> {
    let reasoning = entry.get("reasoning")?.as_object()?;
    let supported_efforts = reasoning
        .get("supported_efforts")
        .and_then(Value::as_array)
        .map(|efforts| {
            efforts
                .iter()
                .filter_map(Value::as_str)
                .map(|effort| effort.trim().to_ascii_lowercase())
                .filter(|effort| !effort.is_empty())
                .collect()
        })
        .unwrap_or_default();
    Some(ModelReasoningMetadata {
        mandatory: reasoning
            .get("mandatory")
            .and_then(Value::as_bool)
            .unwrap_or(false),
        supported_efforts,
        default_effort: reasoning
            .get("default_effort")
            .and_then(Value::as_str)
            .map(str::to_string),
    })
}

// ==================== Candidate ladder ====================

pub struct LadderInput<'a> {
    /// The provider accepts an explicit effort level (OpenRouter, Custom, Cerebras).
    pub escalates: bool,
    /// Catalog entry; only available for OpenRouter.
    pub metadata: Option<&'a ModelReasoningMetadata>,
    pub learned: Option<&'a LearnedReasoningMode>,
    /// Plain `none` request already carries reasoning controls that may be dropped.
    pub default_has_controls: bool,
    /// Never leave the default request (Groq Qwen: dropping `none` turns reasoning on).
    pub keep_default: bool,
}

/// Efforts a mandatory-reasoning model accepts, lowest first. Never uses the
/// order the API lists them in.
fn mandatory_ladder(metadata: &ModelReasoningMetadata) -> Vec<OffMode> {
    let mut levels: Vec<OffMode> = metadata
        .supported_efforts
        .iter()
        .filter_map(|effort| OffMode::from_effort(effort))
        .collect();
    levels.sort_by_key(|mode| mode.rank());
    levels.dedup();
    if levels.is_empty() {
        levels = vec![OffMode::Minimal, OffMode::Low];
    }
    levels.push(OffMode::Omit);
    levels
}

/// Ordered OFF requests to try. The first is the best guess; later ones are
/// used only after the provider rejects the previous one.
pub fn off_candidates(input: &LadderInput) -> Vec<OffMode> {
    if input.keep_default {
        return vec![OffMode::None];
    }

    let base = if input.escalates {
        match input.metadata {
            Some(metadata) if metadata.mandatory => mandatory_ladder(metadata),
            _ => vec![
                OffMode::None,
                OffMode::Minimal,
                OffMode::Low,
                OffMode::Omit,
            ],
        }
    } else if input.default_has_controls {
        vec![OffMode::None, OffMode::Omit]
    } else {
        vec![OffMode::None]
    };

    let Some(learned) = input.learned else {
        return base;
    };
    let first = if learned.disable_rejected {
        OffMode::Omit
    } else {
        learned.mode
    };
    let mut ordered = vec![first];
    ordered.extend(base.into_iter().filter(|mode| *mode != first));
    ordered
}

/// Whether Omit should be tried right after this rejection kind.
pub fn skip_to_omit(candidates: &[OffMode], current: usize) -> usize {
    candidates
        .iter()
        .position(|mode| *mode == OffMode::Omit)
        .filter(|position| *position > current)
        .unwrap_or(current + 1)
}

// ==================== Rejection classification ====================

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RejectionKind {
    /// Not about reasoning (auth, context length, upstream key, ...).
    Unrelated,
    /// The provider dislikes this reasoning level or request shape.
    Level,
    /// The provider does not know the reasoning parameter at all.
    WholeParameter,
}

pub fn classify_rejection(status: u16, body: &str) -> RejectionKind {
    if status != 400 && status != 422 {
        return RejectionKind::Unrelated;
    }
    let text = body.to_ascii_lowercase();
    let mentions_reasoning = ["reasoning", "thinking", "effort"]
        .iter()
        .any(|word| text.contains(word));
    if !mentions_reasoning {
        return RejectionKind::Unrelated;
    }

    let whole_parameter = [
        "unknown parameter",
        "unrecognized request argument",
        "unrecognized parameter",
        "unrecognized field",
        "unknown field",
        "extra inputs are not permitted",
        "unsupported parameter",
        "additional properties",
        "does not support reasoning",
        "reasoning is not supported",
    ]
    .iter()
    .any(|phrase| text.contains(phrase))
        || (text.contains("unsupported") && text.contains("param") && !text.contains("value"));
    if whole_parameter {
        RejectionKind::WholeParameter
    } else {
        RejectionKind::Level
    }
}

// ==================== Shared state ====================

struct Catalog {
    fetched_at: Instant,
    models: HashMap<String, ModelReasoningMetadata>,
}

static CATALOGS: LazyLock<Mutex<HashMap<String, Catalog>>> = LazyLock::new(Default::default);
static REFRESHING: LazyLock<Mutex<HashSet<String>>> = LazyLock::new(Default::default);
static LEARNED: LazyLock<Mutex<HashMap<String, LearnedReasoningMode>>> =
    LazyLock::new(Default::default);
/// Bumped when an entry is reset, so a request that started earlier cannot re-add it.
static RESET_EPOCHS: LazyLock<Mutex<HashMap<String, u64>>> = LazyLock::new(Default::default);
static APP: OnceLock<AppHandle> = OnceLock::new();

fn normalize_endpoint(base_url: &str) -> String {
    base_url.trim().trim_end_matches('/').to_ascii_lowercase()
}

/// Key of one remembered mode: provider id + endpoint + exact model id.
pub fn learned_key(provider_id: &str, base_url: &str, model: &str) -> String {
    format!(
        "{}|{}|{}",
        provider_id,
        normalize_endpoint(base_url),
        model.trim()
    )
}

/// Loads remembered modes from settings and keeps the handle for saving and events.
pub fn init(app: &AppHandle) {
    let stored = settings::get_settings(app).learned_reasoning_modes;
    if let Ok(mut learned) = LEARNED.lock() {
        *learned = stored;
    }
    let _ = APP.set(app.clone());
}

fn notify_policy_changed() {
    if let Some(app) = APP.get() {
        let _ = app.emit(POLICY_CHANGED_EVENT, ());
    }
}

pub fn learned_mode(key: &str) -> Option<LearnedReasoningMode> {
    LEARNED.lock().ok()?.get(key).cloned()
}

pub fn reset_epoch(key: &str) -> u64 {
    RESET_EPOCHS
        .lock()
        .ok()
        .and_then(|epochs| epochs.get(key).copied())
        .unwrap_or(0)
}

/// Returns whether `entries` changed.
pub fn apply_learned_change(
    entries: &mut HashMap<String, LearnedReasoningMode>,
    key: &str,
    entry: Option<LearnedReasoningMode>,
) -> bool {
    match entry {
        Some(entry) => {
            if entries.get(key) == Some(&entry) {
                return false;
            }
            entries.insert(key.to_string(), entry);
            true
        }
        None => entries.remove(key).is_some(),
    }
}

fn persist_learned(key: &str, entry: Option<LearnedReasoningMode>) {
    let Some(app) = APP.get() else {
        return;
    };
    let _guard = match settings::lock_settings_mutation("saving a learned reasoning mode") {
        Ok(guard) => guard,
        Err(error) => {
            warn!("{error}");
            return;
        }
    };
    let mut current = settings::get_settings(app);
    if !apply_learned_change(&mut current.learned_reasoning_modes, key, entry) {
        return;
    }
    if let Err(error) = settings::write_settings_checked(app, current) {
        warn!("Could not save the learned reasoning mode: {error}");
    }
}

/// Remembers a mode that worked after the provider rejected a simpler OFF request.
/// `epoch` is [`reset_epoch`] taken when the request started.
pub fn learn(key: &str, entry: LearnedReasoningMode, epoch: u64) {
    if reset_epoch(key) != epoch {
        debug!("Not remembering a reasoning mode that was reset while the request ran");
        return;
    }
    let changed = match LEARNED.lock() {
        Ok(mut learned) => apply_learned_change(&mut learned, key, Some(entry.clone())),
        Err(_) => false,
    };
    if changed {
        persist_learned(key, Some(entry));
        notify_policy_changed();
    }
}

/// Forgets one remembered mode.
pub fn reset_learned(key: &str) -> bool {
    if let Ok(mut epochs) = RESET_EPOCHS.lock() {
        *epochs.entry(key.to_string()).or_insert(0) += 1;
    }
    let changed = match LEARNED.lock() {
        Ok(mut learned) => apply_learned_change(&mut learned, key, None),
        Err(_) => false,
    };
    persist_learned(key, None);
    notify_policy_changed();
    changed
}

/// Stores a downloaded catalog snapshot, replacing the previous one.
pub fn store_catalog(base_url: &str, models: HashMap<String, ModelReasoningMetadata>) {
    let endpoint = normalize_endpoint(base_url);
    let changed = match CATALOGS.lock() {
        Ok(mut catalogs) => {
            let changed = catalogs
                .get(&endpoint)
                .map_or(true, |previous| previous.models != models);
            catalogs.insert(
                endpoint,
                Catalog {
                    fetched_at: Instant::now(),
                    models,
                },
            );
            changed
        }
        Err(_) => false,
    };
    if changed {
        notify_policy_changed();
    }
}

/// Catalog data for one model; stale snapshots still count.
pub fn model_metadata(base_url: &str, model: &str) -> Option<ModelReasoningMetadata> {
    let catalogs = CATALOGS.lock().ok()?;
    catalogs
        .get(&normalize_endpoint(base_url))?
        .models
        .get(model.trim())
        .cloned()
}

pub fn catalog_is_fresh(base_url: &str) -> bool {
    CATALOGS.lock().ok().is_some_and(|catalogs| {
        catalogs
            .get(&normalize_endpoint(base_url))
            .is_some_and(|catalog| catalog.fetched_at.elapsed() < CATALOG_TTL)
    })
}

/// Marks a catalog download as running. `None` while one is already in flight.
pub fn begin_refresh(base_url: &str) -> Option<RefreshGuard> {
    let endpoint = normalize_endpoint(base_url);
    let mut refreshing = REFRESHING.lock().ok()?;
    refreshing
        .insert(endpoint.clone())
        .then(|| RefreshGuard { endpoint })
}

pub struct RefreshGuard {
    endpoint: String,
}

impl Drop for RefreshGuard {
    fn drop(&mut self) {
        if let Ok(mut refreshing) = REFRESHING.lock() {
            refreshing.remove(&self.endpoint);
        }
    }
}

// ==================== Status for the UI ====================

/// What Extended Thinking does for a provider and model.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct ModelReasoningStatus {
    /// Reasoning cannot be switched off for this model.
    pub mandatory: bool,
    /// Effort sent when Extended Thinking is off: `none`, a level, or absent
    /// when the provider decides.
    pub effective_effort: Option<String>,
    /// `metadata`, `learned` or `default`.
    pub source: String,
    pub learned: bool,
    pub disable_rejected: bool,
}

pub fn status_from_candidates(
    candidates: &[OffMode],
    metadata: Option<&ModelReasoningMetadata>,
    learned: Option<&LearnedReasoningMode>,
) -> ModelReasoningStatus {
    let first = candidates.first().copied().unwrap_or(OffMode::None);
    let metadata_mandatory = metadata.is_some_and(|metadata| metadata.mandatory);
    let learned_level = learned.is_some_and(|learned| learned.mode.is_effort_level());
    ModelReasoningStatus {
        mandatory: metadata_mandatory || learned_level,
        effective_effort: first.effort().map(str::to_string),
        source: if learned.is_some() {
            "learned"
        } else if metadata_mandatory {
            "metadata"
        } else {
            "default"
        }
        .to_string(),
        learned: learned.is_some(),
        disable_rejected: learned.is_some_and(|learned| learned.disable_rejected),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn metadata(mandatory: bool, efforts: &[&str]) -> ModelReasoningMetadata {
        ModelReasoningMetadata {
            mandatory,
            supported_efforts: efforts.iter().map(|e| e.to_string()).collect(),
            default_effort: None,
        }
    }

    fn escalating<'a>(
        metadata: Option<&'a ModelReasoningMetadata>,
        learned: Option<&'a LearnedReasoningMode>,
    ) -> LadderInput<'a> {
        LadderInput {
            escalates: true,
            metadata,
            learned,
            default_has_controls: true,
            keep_default: false,
        }
    }

    #[test]
    fn mandatory_models_start_with_the_lowest_advertised_effort() {
        // The API lists efforts from high to low; the order must not matter.
        let flash35 = metadata(true, &["high", "medium", "low", "minimal"]);
        assert_eq!(
            off_candidates(&escalating(Some(&flash35), None)),
            vec![
                OffMode::Minimal,
                OffMode::Low,
                OffMode::Medium,
                OffMode::High,
                OffMode::Omit
            ]
        );
        let flash37 = metadata(true, &["high", "medium", "low"]);
        assert_eq!(
            off_candidates(&escalating(Some(&flash37), None))[0],
            OffMode::Low
        );
        let sonnet = metadata(true, &["max", "xhigh", "high", "medium", "low"]);
        assert_eq!(
            off_candidates(&escalating(Some(&sonnet), None))[0],
            OffMode::Low
        );
        let omni = metadata(true, &["high", "low"]);
        assert_eq!(
            off_candidates(&escalating(Some(&omni), None))[0],
            OffMode::Low
        );
    }

    #[test]
    fn mandatory_with_unknown_efforts_tries_minimal_then_low_then_omit() {
        for efforts in [&[][..], &["default", "weird"][..]] {
            assert_eq!(
                off_candidates(&escalating(Some(&metadata(true, efforts)), None)),
                vec![OffMode::Minimal, OffMode::Low, OffMode::Omit]
            );
        }
    }

    #[test]
    fn optional_or_unknown_models_start_with_none() {
        let optional = metadata(false, &["high", "none"]);
        let expected = vec![
            OffMode::None,
            OffMode::Minimal,
            OffMode::Low,
            OffMode::Omit,
        ];
        assert_eq!(off_candidates(&escalating(Some(&optional), None)), expected);
        assert_eq!(off_candidates(&escalating(None, None)), expected);
    }

    #[test]
    fn mandatory_metadata_wins_over_a_none_effort_entry() {
        let contradictory = metadata(true, &["none", "low"]);
        assert_eq!(
            off_candidates(&escalating(Some(&contradictory), None)),
            vec![OffMode::Low, OffMode::Omit]
        );
    }

    #[test]
    fn learned_mode_goes_first_and_is_not_repeated() {
        let learned = LearnedReasoningMode {
            mode: OffMode::Low,
            disable_rejected: false,
        };
        assert_eq!(
            off_candidates(&escalating(None, Some(&learned))),
            vec![OffMode::Low, OffMode::None, OffMode::Minimal, OffMode::Omit]
        );
        let whole = LearnedReasoningMode {
            mode: OffMode::Omit,
            disable_rejected: true,
        };
        assert_eq!(off_candidates(&escalating(None, Some(&whole)))[0], OffMode::Omit);
    }

    #[test]
    fn non_escalating_providers_only_drop_their_controls() {
        let input = |default_has_controls, keep_default| LadderInput {
            escalates: false,
            metadata: None,
            learned: None,
            default_has_controls,
            keep_default,
        };
        assert_eq!(
            off_candidates(&input(true, false)),
            vec![OffMode::None, OffMode::Omit]
        );
        assert_eq!(off_candidates(&input(false, false)), vec![OffMode::None]);
        // Groq Qwen: dropping the explicit `none` would switch reasoning on.
        assert_eq!(off_candidates(&input(true, true)), vec![OffMode::None]);
    }

    #[test]
    fn rejection_classification() {
        use RejectionKind::*;
        let mandatory = r#"{"error":{"message":"Reasoning is mandatory for this endpoint and cannot be disabled.","code":400}}"#;
        assert_eq!(classify_rejection(400, mandatory), Level);
        assert_eq!(
            classify_rejection(422, r#"{"error":"unsupported reasoning param"}"#),
            WholeParameter
        );
        assert_eq!(
            classify_rejection(400, "Unrecognized request argument supplied: reasoning_effort"),
            WholeParameter
        );
        assert_eq!(
            classify_rejection(
                400,
                "Unsupported value: reasoning_effort 'none'. Supported values are: 'low'"
            ),
            Level
        );
        // Upstream key problems and other errors never count as reasoning rejections.
        assert_eq!(
            classify_rejection(400, r#"{"error":{"message":"API key not valid"}}"#),
            Unrelated
        );
        assert_eq!(classify_rejection(400, "maximum context length exceeded"), Unrelated);
        for status in [401, 404, 429, 500, 503] {
            assert_eq!(classify_rejection(status, mandatory), Unrelated);
        }
    }

    #[test]
    fn metadata_is_parsed_from_the_models_entry() {
        let entry = json!({
            "id": "google/gemini-3.5-flash",
            "reasoning": {"mandatory": true, "supported_efforts": ["High", "low"], "default_effort": "medium"}
        });
        let parsed = parse_reasoning_metadata(&entry).unwrap();
        assert!(parsed.mandatory);
        assert_eq!(parsed.supported_efforts, vec!["high", "low"]);
        assert_eq!(parsed.default_effort.as_deref(), Some("medium"));
        assert!(parse_reasoning_metadata(&json!({"id": "x"})).is_none());
        assert!(parse_reasoning_metadata(&json!({"id": "x", "reasoning": "yes"})).is_none());
        let sparse = parse_reasoning_metadata(&json!({"reasoning": {}})).unwrap();
        assert!(!sparse.mandatory);
    }

    #[test]
    fn learned_key_separates_providers_endpoints_and_models() {
        let base = learned_key("custom", "https://a.example/v1/", " m ");
        assert_eq!(base, learned_key("custom", "https://A.example/v1", "m"));
        assert_ne!(base, learned_key("custom", "https://b.example/v1", "m"));
        assert_ne!(base, learned_key("openrouter", "https://a.example/v1", "m"));
        assert_ne!(base, learned_key("custom", "https://a.example/v1", "M"));
    }

    #[test]
    fn learned_modes_round_trip_through_json_and_default_when_missing() {
        let mut entries = HashMap::new();
        entries.insert(
            "openrouter|https://openrouter.ai/api/v1|google/gemini-3.5-flash".to_string(),
            LearnedReasoningMode {
                mode: OffMode::Minimal,
                disable_rejected: false,
            },
        );
        let json = serde_json::to_value(&entries).unwrap();
        assert_eq!(
            json["openrouter|https://openrouter.ai/api/v1|google/gemini-3.5-flash"]["mode"],
            "minimal"
        );
        let back: HashMap<String, LearnedReasoningMode> = serde_json::from_value(json).unwrap();
        assert_eq!(back, entries);
        let without_flag: LearnedReasoningMode =
            serde_json::from_value(json!({"mode": "omit"})).unwrap();
        assert!(!without_flag.disable_rejected);
    }

    #[test]
    fn apply_learned_change_reports_only_real_changes_and_resets_one_entry() {
        let mut entries = HashMap::new();
        let low = LearnedReasoningMode {
            mode: OffMode::Low,
            disable_rejected: false,
        };
        assert!(apply_learned_change(&mut entries, "a", Some(low.clone())));
        assert!(!apply_learned_change(&mut entries, "a", Some(low.clone())));
        assert!(apply_learned_change(&mut entries, "b", Some(low)));
        assert!(apply_learned_change(&mut entries, "a", None));
        assert!(!apply_learned_change(&mut entries, "a", None));
        assert!(entries.contains_key("b"));
    }

    #[test]
    fn reset_removes_only_its_entry_and_blocks_stale_requests() {
        let key_a = learned_key("custom", "http://reset-test/a", "m");
        let key_b = learned_key("custom", "http://reset-test/a", "other");
        let entry = LearnedReasoningMode {
            mode: OffMode::Minimal,
            disable_rejected: false,
        };
        let started_epoch = reset_epoch(&key_a);
        learn(&key_a, entry.clone(), started_epoch);
        learn(&key_b, entry.clone(), reset_epoch(&key_b));
        assert_eq!(learned_mode(&key_a), Some(entry.clone()));

        assert!(reset_learned(&key_a));
        assert_eq!(learned_mode(&key_a), None);
        assert_eq!(learned_mode(&key_b), Some(entry.clone()));

        // A request that began before the reset must not bring the entry back.
        learn(&key_a, entry.clone(), started_epoch);
        assert_eq!(learned_mode(&key_a), None);
        learn(&key_a, entry.clone(), reset_epoch(&key_a));
        assert_eq!(learned_mode(&key_a), Some(entry));
    }

    #[test]
    fn catalog_refresh_replaces_snapshots_and_dedupes_downloads() {
        let url = "http://catalog-test.example/v1";
        assert!(model_metadata(url, "m").is_none());
        assert!(!catalog_is_fresh(url));
        let mut models = HashMap::new();
        models.insert("m".to_string(), metadata(true, &["low"]));
        store_catalog(url, models);
        assert!(catalog_is_fresh(url));
        assert!(model_metadata("http://CATALOG-test.example/v1/", " m ").unwrap().mandatory);
        store_catalog(url, HashMap::new());
        assert!(model_metadata(url, "m").is_none());

        let first = begin_refresh(url);
        assert!(first.is_some());
        assert!(begin_refresh(url).is_none());
        drop(first);
        assert!(begin_refresh(url).is_some());
    }

    #[test]
    fn status_reports_locks_and_sources() {
        let mandatory = metadata(true, &["high", "low"]);
        let status = status_from_candidates(&[OffMode::Low, OffMode::Omit], Some(&mandatory), None);
        assert!(status.mandatory);
        assert_eq!(status.effective_effort.as_deref(), Some("low"));
        assert_eq!(status.source, "metadata");
        assert!(!status.learned);

        let learned = LearnedReasoningMode {
            mode: OffMode::Minimal,
            disable_rejected: false,
        };
        let status = status_from_candidates(&[OffMode::Minimal], None, Some(&learned));
        assert!(status.mandatory && status.learned);
        assert_eq!(status.source, "learned");

        let omit = LearnedReasoningMode {
            mode: OffMode::Omit,
            disable_rejected: true,
        };
        let status = status_from_candidates(&[OffMode::Omit], None, Some(&omit));
        assert!(!status.mandatory && status.disable_rejected);
        assert_eq!(status.effective_effort, None);

        let status = status_from_candidates(&[OffMode::None], None, None);
        assert!(!status.mandatory);
        assert_eq!(status.effective_effort.as_deref(), Some("none"));
        assert_eq!(status.source, "default");
    }
}
