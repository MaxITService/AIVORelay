use crate::llm_reasoning::{self, LearnedReasoningMode, OffMode, RejectionKind};
use crate::managers::provider_error::{parse_provider_error, redact_secrets};
use crate::settings::PostProcessProvider;
use crate::url_security::{canonical_llm_provider_base_url, is_loopback_host};
use futures_util::StreamExt;
use log::{debug, error, info, warn};
use reqwest::header::{HeaderMap, HeaderValue, AUTHORIZATION, CONTENT_TYPE, USER_AGENT};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use specta::Type;
use std::collections::{HashMap, HashSet};
use std::error::Error as StdError;
use std::sync::{LazyLock, Mutex, OnceLock};
use std::time::{Duration, Instant};

/// Configuration for provider-specific Extended Thinking / Reasoning controls.
#[derive(Debug, Clone, Default)]
pub struct ReasoningConfig {
    pub enabled: bool,
    pub budget: u32, // min 1024 for OpenRouter/Anthropic
    pub disable_by_default_on_compatible_providers: bool,
}

impl ReasoningConfig {
    fn new(enabled: bool, budget: u32) -> Self {
        Self {
            enabled,
            budget: if enabled { budget.max(1024) } else { budget },
            disable_by_default_on_compatible_providers: false,
        }
    }

    pub fn from_user_toggle(enabled: bool, budget: u32) -> Self {
        Self::new(enabled, budget).with_disable_by_default_on_compatible_providers(true)
    }

    fn with_disable_by_default_on_compatible_providers(mut self, disable: bool) -> Self {
        self.disable_by_default_on_compatible_providers = disable;
        self
    }
}

#[derive(Debug, Clone, Serialize)]
struct ChatMessage {
    role: String,
    content: String,
}

/// Reasoning object for OpenRouter API
#[derive(Debug, Serialize, Clone, Default)]
struct ReasoningParams {
    #[serde(skip_serializing_if = "Option::is_none")]
    max_tokens: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    effort: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    exclude: Option<bool>,
}

/// Thinking object for Anthropic OpenAI-compatibility and Z.AI APIs
#[derive(Debug, Serialize, Clone, PartialEq, Eq)]
struct ThinkingParams {
    #[serde(rename = "type")]
    thinking_type: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    budget_tokens: Option<u32>,
}

#[derive(Debug, Serialize)]
struct ChatCompletionRequest {
    model: String,
    messages: Vec<ChatMessage>,
    stream: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    max_tokens: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    max_completion_tokens: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    reasoning_effort: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    reasoning_format: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    include_reasoning: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    reasoning: Option<ReasoningParams>,
    #[serde(skip_serializing_if = "Option::is_none")]
    thinking: Option<ThinkingParams>,
}

impl ChatCompletionRequest {
    fn new(
        model: &str,
        messages: Vec<ChatMessage>,
        stream: bool,
        reasoning_options: ReasoningRequestOptions,
    ) -> Self {
        Self {
            model: model.to_string(),
            messages,
            stream,
            max_tokens: reasoning_options.max_tokens,
            max_completion_tokens: reasoning_options.max_completion_tokens,
            reasoning_effort: reasoning_options.reasoning_effort,
            reasoning_format: reasoning_options.reasoning_format,
            include_reasoning: reasoning_options.include_reasoning,
            reasoning: reasoning_options.reasoning,
            thinking: reasoning_options.thinking,
        }
    }

    fn has_reasoning_controls(&self) -> bool {
        self.reasoning.is_some()
            || self.reasoning_effort.is_some()
            || self.reasoning_format.is_some()
            || self.include_reasoning.is_some()
            || self.thinking.is_some()
    }
}

#[derive(Debug, Default)]
struct ReasoningRequestOptions {
    max_tokens: Option<u32>,
    max_completion_tokens: Option<u32>,
    reasoning_effort: Option<String>,
    reasoning_format: Option<String>,
    include_reasoning: Option<bool>,
    reasoning: Option<ReasoningParams>,
    thinking: Option<ThinkingParams>,
}

impl ReasoningRequestOptions {
    /// Effective reasoning/thinking level sent in this request, or `None` when
    /// no reasoning level control was sent.
    fn effective_reasoning(&self) -> Option<String> {
        if let Some(effort) = self.reasoning_effort.as_deref() {
            return Some(effort.to_string());
        }
        if let Some(params) = self.reasoning.as_ref() {
            if let Some(effort) = params.effort.as_deref() {
                return Some(effort.to_string());
            }
            if let Some(budget) = params.max_tokens {
                return Some(format!("budget:{budget}"));
            }
        }
        if let Some(thinking) = self.thinking.as_ref() {
            if let Some(budget) = thinking.budget_tokens {
                return Some(format!("budget:{budget}"));
            }
            return Some(thinking.thinking_type.clone());
        }
        None
    }
}

/// Map a token budget (min 1024, default 2048) to standard OpenAI-style reasoning effort levels.
fn reasoning_effort_for_budget(budget: u32) -> &'static str {
    match budget {
        ..=1536 => "low",
        1537..=4096 => "medium",
        _ => "high",
    }
}

fn is_groq_gpt_oss_model(model: &str) -> bool {
    model.eq_ignore_ascii_case("openai/gpt-oss-20b")
        || model.eq_ignore_ascii_case("openai/gpt-oss-120b")
        || model.eq_ignore_ascii_case("openai/gpt-oss-safeguard-20b")
}

fn is_groq_parsed_always_on_reasoning_model(model: &str) -> bool {
    model.eq_ignore_ascii_case("minimaxai/minimax-m2.7")
        || model.eq_ignore_ascii_case("meta-models/muse-spark-open")
}

fn groq_reasoning_effort(model: &str, enabled: bool, budget: u32) -> Option<&'static str> {
    let model = model.trim();

    if model.eq_ignore_ascii_case("qwen/qwen3.8-27b") {
        return Some(if enabled {
            reasoning_effort_for_budget(budget)
        } else {
            "none"
        });
    }

    if model.eq_ignore_ascii_case("qwen/qwen3.6-27b") {
        return Some(if enabled { "default" } else { "none" });
    }

    if enabled
        && (is_groq_gpt_oss_model(model)
            || model.eq_ignore_ascii_case("meta-models/muse-spark-open"))
    {
        return Some(reasoning_effort_for_budget(budget));
    }

    None
}

fn groq_reasoning_format(model: &str, enabled: bool) -> Option<&'static str> {
    let model = model.trim();
    if enabled {
        if model.eq_ignore_ascii_case("qwen/qwen3.8-27b")
            || model.eq_ignore_ascii_case("qwen/qwen3.6-27b")
            || is_groq_parsed_always_on_reasoning_model(model)
        {
            return Some("parsed");
        }
        return None;
    }

    if is_groq_parsed_always_on_reasoning_model(model) {
        return Some("parsed");
    }

    None
}

fn groq_include_reasoning(model: &str) -> Option<bool> {
    let model = model.trim();
    if is_groq_gpt_oss_model(model) {
        return Some(false);
    }

    None
}

fn reasoning_request_options(
    provider: &PostProcessProvider,
    model: &str,
    reasoning: &ReasoningConfig,
) -> ReasoningRequestOptions {
    let provider_id = provider.id.as_str();

    if reasoning.enabled {
        let budget = reasoning.budget.clamp(1024, u32::MAX - 2000);
        let total = (budget + 2000).max(4000);

        if is_openrouter_provider(provider) {
            debug!(
                "Extended Thinking enabled for OpenRouter: reasoning_budget={}, max_tokens={}",
                budget, total
            );
            return ReasoningRequestOptions {
                max_tokens: Some(total),
                reasoning: Some(ReasoningParams {
                    max_tokens: Some(budget),
                    ..Default::default()
                }),
                ..Default::default()
            };
        }

        return match provider_id {
            "groq" => {
                let effort = groq_reasoning_effort(model, true, budget);
                let format = groq_reasoning_format(model, true);
                let include_reasoning = groq_include_reasoning(model);
                if effort.is_some() || format.is_some() || include_reasoning.is_some() {
                    debug!(
                        "Extended Thinking enabled for Groq with effort={:?}, format={:?}, include_reasoning={:?}, max_completion_tokens={}",
                        effort, format, include_reasoning, total
                    );
                    ReasoningRequestOptions {
                        max_completion_tokens: Some(total),
                        reasoning_effort: effort.map(str::to_string),
                        reasoning_format: format.map(str::to_string),
                        include_reasoning,
                        ..Default::default()
                    }
                } else {
                    ReasoningRequestOptions::default()
                }
            }
            "cerebras" => {
                let effort = reasoning_effort_for_budget(budget);
                debug!(
                    "Extended Thinking enabled for Cerebras with reasoning_effort='{}', reasoning_format='parsed', max_completion_tokens={}",
                    effort, total
                );
                ReasoningRequestOptions {
                    max_completion_tokens: Some(total),
                    reasoning_effort: Some(effort.to_string()),
                    reasoning_format: Some("parsed".to_string()),
                    ..Default::default()
                }
            }
            "anthropic" => {
                debug!(
                    "Extended Thinking enabled for Anthropic: budget_tokens={}, max_tokens={}",
                    budget, total
                );
                ReasoningRequestOptions {
                    max_tokens: Some(total),
                    thinking: Some(ThinkingParams {
                        thinking_type: "enabled".to_string(),
                        budget_tokens: Some(budget),
                    }),
                    ..Default::default()
                }
            }
            "zai" => {
                debug!("Extended Thinking enabled for Z.AI");
                ReasoningRequestOptions {
                    thinking: Some(ThinkingParams {
                        thinking_type: "enabled".to_string(),
                        budget_tokens: None,
                    }),
                    ..Default::default()
                }
            }
            // OpenAI, AWS Bedrock (Mantle), Custom, and other OpenAI-compatible providers
            _ => {
                let effort = reasoning_effort_for_budget(budget);
                debug!(
                    "Extended Thinking enabled for '{}' with reasoning_effort='{}', max_completion_tokens={}",
                    provider_id, effort, total
                );
                ReasoningRequestOptions {
                    max_completion_tokens: Some(total),
                    reasoning_effort: Some(effort.to_string()),
                    ..Default::default()
                }
            }
        };
    }

    if !reasoning.disable_by_default_on_compatible_providers {
        return ReasoningRequestOptions::default();
    }

    if is_openrouter_provider(provider) {
        debug!(
            "Disabling default provider reasoning for post-processing on '{}'",
            provider_id
        );
        return ReasoningRequestOptions {
            reasoning: Some(ReasoningParams {
                effort: Some("none".to_string()),
                exclude: Some(true),
                ..Default::default()
            }),
            ..Default::default()
        };
    }

    match provider_id {
        "custom" | "cerebras" => {
            debug!(
                "Disabling default provider reasoning for post-processing on '{}'",
                provider_id
            );
            ReasoningRequestOptions {
                reasoning_effort: Some("none".to_string()),
                ..Default::default()
            }
        }
        "groq" => {
            let effort = groq_reasoning_effort(model, false, 0);
            let format = groq_reasoning_format(model, false);
            let include_reasoning = groq_include_reasoning(model);
            if effort.is_some() || format.is_some() || include_reasoning.is_some() {
                debug!(
                    "Configuring default provider reasoning for post-processing on '{}': effort={:?}, format={:?}, include_reasoning={:?}",
                    provider_id, effort, format, include_reasoning
                );
                ReasoningRequestOptions {
                    reasoning_effort: effort.map(str::to_string),
                    reasoning_format: format.map(str::to_string),
                    include_reasoning,
                    ..Default::default()
                }
            } else {
                ReasoningRequestOptions::default()
            }
        }
        "zai" => {
            debug!(
                "Disabling default provider reasoning for post-processing on '{}'",
                provider_id
            );
            ReasoningRequestOptions {
                thinking: Some(ThinkingParams {
                    thinking_type: "disabled".to_string(),
                    budget_tokens: None,
                }),
                ..Default::default()
            }
        }
        _ => ReasoningRequestOptions::default(),
    }
}

/// Providers whose OFF request can carry an explicit reasoning level.
fn off_wire_escalates(provider: &PostProcessProvider) -> bool {
    is_openrouter_provider(provider) || matches!(provider.id.as_str(), "custom" | "cerebras")
}

/// Request options for one OFF candidate. `OffMode::None` is the default OFF
/// request, `OffMode::Omit` sends no reasoning controls, anything else is an
/// explicit reasoning level on providers that take one.
fn reasoning_request_options_for_mode(
    provider: &PostProcessProvider,
    model: &str,
    reasoning: &ReasoningConfig,
    mode: OffMode,
) -> ReasoningRequestOptions {
    match mode {
        OffMode::Omit => ReasoningRequestOptions::default(),
        OffMode::None => reasoning_request_options(provider, model, reasoning),
        level if is_off_request(reasoning) && off_wire_escalates(provider) => {
            let effort = level.effort().map(str::to_string);
            if is_openrouter_provider(provider) {
                ReasoningRequestOptions {
                    reasoning: Some(ReasoningParams {
                        effort,
                        exclude: Some(true),
                        ..Default::default()
                    }),
                    ..Default::default()
                }
            } else {
                ReasoningRequestOptions {
                    reasoning_effort: effort,
                    ..Default::default()
                }
            }
        }
        _ => reasoning_request_options(provider, model, reasoning),
    }
}

/// Extended Thinking is off and the app should actively disable reasoning.
fn is_off_request(reasoning: &ReasoningConfig) -> bool {
    !reasoning.enabled && reasoning.disable_by_default_on_compatible_providers
}

/// Ordered reasoning requests to try for one call, plus what is needed to learn.
struct ReasoningPlan {
    candidates: Vec<OffMode>,
    /// Only OFF requests learn; Extended Thinking ON keeps its fail-soft retry.
    learns: bool,
    key: String,
    epoch: u64,
}

fn reasoning_plan(
    provider: &PostProcessProvider,
    model: &str,
    reasoning: &ReasoningConfig,
    base_url: &str,
) -> ReasoningPlan {
    let key = llm_reasoning::learned_key(&provider.id, base_url, model);
    let epoch = llm_reasoning::reset_epoch(&key);
    let default_request = ChatCompletionRequest::new(
        model,
        Vec::new(),
        false,
        reasoning_request_options(provider, model, reasoning),
    );
    let may_drop = may_retry_without_reasoning(provider, reasoning, &default_request);

    let candidates = if is_off_request(reasoning) {
        let openrouter = is_openrouter_provider(provider);
        let metadata = openrouter
            .then(|| llm_reasoning::model_metadata(base_url, model))
            .flatten();
        let learned = llm_reasoning::learned_mode(&key);
        llm_reasoning::off_candidates(&llm_reasoning::LadderInput {
            escalates: off_wire_escalates(provider),
            metadata: metadata.as_ref(),
            learned: learned.as_ref(),
            default_has_controls: may_drop,
            keep_default: default_request.has_reasoning_controls() && !may_drop,
        })
    } else if may_drop {
        vec![OffMode::None, OffMode::Omit]
    } else {
        vec![OffMode::None]
    };

    ReasoningPlan {
        candidates,
        learns: is_off_request(reasoning),
        key,
        epoch,
    }
}

/// What Extended Thinking will do for this provider and model, for the settings UI.
pub fn model_reasoning_status(
    provider: &PostProcessProvider,
    model: &str,
) -> Result<llm_reasoning::ModelReasoningStatus, String> {
    let base_url = canonical_llm_provider_base_url(provider)?;
    let off = ReasoningConfig::from_user_toggle(false, 0);
    let plan = reasoning_plan(provider, model, &off, &base_url);
    let metadata = is_openrouter_provider(provider)
        .then(|| llm_reasoning::model_metadata(&base_url, model))
        .flatten();
    let learned = llm_reasoning::learned_mode(&plan.key);
    Ok(llm_reasoning::status_from_candidates(
        &plan.candidates,
        metadata.as_ref(),
        learned.as_ref(),
    ))
}

/// Forgets the remembered OFF mode of one provider and model.
pub fn reset_learned_reasoning_mode(
    provider: &PostProcessProvider,
    model: &str,
) -> Result<(), String> {
    let base_url = canonical_llm_provider_base_url(provider)?;
    llm_reasoning::reset_learned(&llm_reasoning::learned_key(&provider.id, &base_url, model));
    Ok(())
}

/// Downloads the OpenRouter model catalog (reasoning metadata included) unless a
/// fresh copy exists or a download is already running. A failed download keeps
/// the previous snapshot.
pub async fn ensure_openrouter_metadata(provider: &PostProcessProvider, api_key: String) {
    if !is_openrouter_provider(provider) {
        return;
    }
    let Ok(base_url) = canonical_llm_provider_base_url(provider) else {
        return;
    };
    if llm_reasoning::catalog_is_fresh(&base_url) {
        return;
    }
    let Some(_guard) = llm_reasoning::begin_refresh(&base_url) else {
        return;
    };
    if let Err(error) = fetch_models_at_base_url(provider, api_key, &base_url).await {
        warn!("Could not refresh OpenRouter reasoning metadata: {error}");
    }
}

#[derive(Debug, Deserialize)]
struct ChatCompletionResponse {
    choices: Vec<ChatChoice>,
    error: Option<Value>,
}

#[derive(Debug, Deserialize)]
struct ChatChoice {
    message: ChatMessageResponse,
    error: Option<Value>,
    /// Kept loosely typed so an unexpected value cannot fail the whole response.
    #[serde(default)]
    finish_reason: Option<Value>,
}

/// True when the provider stopped because the answer hit the output token
/// limit. "max_tokens" covers nonstandard OpenAI-compatible servers.
fn is_truncation_finish_reason(reason: &str) -> bool {
    reason.eq_ignore_ascii_case("length") || reason.eq_ignore_ascii_case("max_tokens")
}

fn deserialize_message_content<'de, D>(deserializer: D) -> Result<Option<String>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let value = Option::<Value>::deserialize(deserializer)?;
    Ok(value.as_ref().and_then(content_text))
}

#[derive(Debug, Deserialize)]
struct ChatMessageResponse {
    #[serde(default, deserialize_with = "deserialize_message_content")]
    content: Option<String>,
    /// Reasoning/thinking tokens returned by OpenRouter, Groq, etc. (logged but not included in response)
    #[serde(default)]
    reasoning: Option<String>,
    /// Reasoning/thinking tokens returned by OpenAI-compatible providers (logged but not included in response)
    #[serde(default)]
    reasoning_content: Option<String>,
}

impl ChatMessageResponse {
    fn reasoning_text(&self) -> Option<&str> {
        self.reasoning
            .as_deref()
            .filter(|text| !text.is_empty())
            .or_else(|| {
                self.reasoning_content
                    .as_deref()
                    .filter(|text| !text.is_empty())
            })
    }
}

fn is_openrouter_base_url(base_url: &str) -> bool {
    reqwest::Url::parse(base_url.trim())
        .ok()
        .and_then(|url| url.host_str().map(|host| host.to_ascii_lowercase()))
        .is_some_and(|host| host == "openrouter.ai" || host.ends_with(".openrouter.ai"))
}

fn is_openrouter_provider(provider: &PostProcessProvider) -> bool {
    provider.id == "openrouter"
        || (provider.id == "custom" && is_openrouter_base_url(&provider.base_url))
}

pub(crate) fn openrouter_attribution_headers() -> HeaderMap {
    let mut headers = HeaderMap::new();
    headers.insert(
        "http-referer",
        HeaderValue::from_static("https://github.com/MaxITService/AIVORelay"),
    );
    headers.insert("x-openrouter-title", HeaderValue::from_static("AivoRelay"));
    headers
}

/// Build headers for API requests based on provider type
fn build_headers(provider: &PostProcessProvider, api_key: &str) -> Result<HeaderMap, String> {
    let mut headers = HeaderMap::new();

    // Common headers
    headers.insert(CONTENT_TYPE, HeaderValue::from_static("application/json"));
    headers.insert(
        USER_AGENT,
        HeaderValue::from_static("AivoRelay/1.0 (+https://github.com/MaxITService/AIVORelay)"),
    );

    // OpenRouter app attribution headers (scoped strictly to OpenRouter)
    if is_openrouter_provider(provider) {
        headers.extend(openrouter_attribution_headers());
    }

    // Provider-specific auth headers
    if !api_key.is_empty() {
        if provider.id == "anthropic" {
            headers.insert(
                "x-api-key",
                HeaderValue::from_str(api_key)
                    .map_err(|e| format!("Invalid API key header value: {}", e))?,
            );
            headers.insert("anthropic-version", HeaderValue::from_static("2023-06-01"));
        } else {
            headers.insert(
                AUTHORIZATION,
                HeaderValue::from_str(&format!("Bearer {}", api_key))
                    .map_err(|e| format!("Invalid authorization header value: {}", e))?,
            );
        }
    }

    Ok(headers)
}

/// Keep credentials on individual requests while reusing the connection pool.
struct ProviderClient {
    client: &'static reqwest::Client,
    headers: HeaderMap,
}

impl ProviderClient {
    fn post(&self, url: &str) -> reqwest::RequestBuilder {
        note_origin_activity(url);
        self.client.post(url).headers(self.headers.clone())
    }

    fn get(&self, url: &str) -> reqwest::RequestBuilder {
        note_origin_activity(url);
        self.client.get(url).headers(self.headers.clone())
    }
}

/// Whether the URL points at this machine. reqwest has no built-in proxy
/// bypass for loopback, so a system proxy would otherwise capture requests to
/// a local server.
fn is_loopback(url: &str) -> bool {
    let Ok(url) = reqwest::Url::parse(url) else {
        return false;
    };
    is_loopback_host(&url)
        || url
            .host_str()
            .is_some_and(|host| host.to_ascii_lowercase().ends_with(".localhost"))
}

/// Process-wide clients: one follows the system proxy, the other connects
/// directly for loopback providers.
fn shared_client(base_url: &str) -> Result<&'static reqwest::Client, String> {
    static PROXIED: OnceLock<reqwest::Client> = OnceLock::new();
    static DIRECT: OnceLock<reqwest::Client> = OnceLock::new();
    let direct = is_loopback(base_url);
    let cell = if direct { &DIRECT } else { &PROXIED };
    if let Some(client) = cell.get() {
        return Ok(client);
    }
    let client = build_client(direct)
        .map_err(|e| report_reqwest_error("Failed to build HTTP client", &e))?;
    Ok(cell.get_or_init(|| client))
}

/// Requests carry API keys (Authorization, x-api-key, api-key), so a redirect
/// may only stay on the original origin.
fn build_client(direct: bool) -> reqwest::Result<reqwest::Client> {
    let mut builder = reqwest::Client::builder()
        .pool_idle_timeout(Duration::from_secs(90))
        .tcp_keepalive(Duration::from_secs(15))
        .connect_timeout(Duration::from_secs(15))
        .timeout(Duration::from_secs(600))
        .redirect(crate::managers::remote_stt::same_origin_redirect_policy());
    if direct {
        builder = builder.no_proxy();
    }
    builder.build()
}

/// Create an HTTP client with provider-specific headers.
fn create_client(provider: &PostProcessProvider, api_key: &str) -> Result<ProviderClient, String> {
    Ok(ProviderClient {
        client: shared_client(&provider.base_url)?,
        headers: build_headers(provider, api_key)?,
    })
}

// ==================== Connection warm-up ====================

/// A recently used connection is still in the pool, so a warm-up request only
/// helps once the origin has been idle for this long.
const WARMUP_COOLDOWN: Duration = Duration::from_secs(30);
const WARMUP_TIMEOUT: Duration = Duration::from_secs(5);
/// A warm-up response is read to the end so the connection can be reused, but
/// never further than this.
const WARMUP_MAX_DRAINED_BYTES: usize = 4 * 1024 * 1024;

/// When each origin (scheme, host, port) last had a request, whether real or a
/// warm-up. Holds no URL paths or credentials.
static ORIGIN_ACTIVITY: LazyLock<Mutex<HashMap<String, Instant>>> =
    LazyLock::new(Default::default);

pub(crate) fn origin_key(url: &str) -> Option<String> {
    let url = reqwest::Url::parse(url).ok()?;
    let host = url.host_str()?.to_ascii_lowercase();
    Some(format!(
        "{}://{}:{}",
        url.scheme(),
        host,
        url.port_or_known_default()?
    ))
}

fn note_origin_activity(url: &str) {
    let Some(origin) = origin_key(url) else {
        return;
    };
    if let Ok(mut activity) = ORIGIN_ACTIVITY.lock() {
        record_origin_activity(&mut activity, origin, Instant::now());
    }
}

fn record_origin_activity(activity: &mut HashMap<String, Instant>, origin: String, now: Instant) {
    activity.retain(|_, last| now.saturating_duration_since(*last) < WARMUP_COOLDOWN);
    activity.insert(origin, now);
}

/// Claims the warm-up slot for `origin`. False while the origin had a request
/// within the cooldown. The check and the claim happen under one lock, so
/// concurrent recordings send a single warm-up.
fn reserve_warmup(activity: &mut HashMap<String, Instant>, origin: &str, now: Instant) -> bool {
    activity.retain(|_, last| now.saturating_duration_since(*last) < WARMUP_COOLDOWN);
    if activity.contains_key(origin) {
        return false;
    }
    activity.insert(origin.to_string(), now);
    true
}

#[derive(Debug, PartialEq, Eq)]
pub enum WarmupOutcome {
    /// The request was sent and its response read; the HTTP status is not a failure.
    Sent { status: u16, drained_bytes: usize },
    Skipped(&'static str),
}

/// The cheap GET that opens the connection: the key check for OpenRouter, the
/// model list otherwise. Never a billable chat request.
fn warmup_url(provider: &PostProcessProvider, base_url: &str) -> Result<String, &'static str> {
    let base = base_url.trim_end_matches('/');
    if is_openrouter_provider(provider) {
        return Ok(format!("{base}/key"));
    }
    let url = resolve_models_url(base, provider.models_endpoint.as_deref());
    // The request carries the API key, so it must stay on the provider's origin.
    if origin_key(&url).is_none() || origin_key(&url) != origin_key(base) {
        return Err("models endpoint is on another origin");
    }
    if provider.id != "anthropic" {
        return Ok(url);
    }
    let mut url = reqwest::Url::parse(&url).map_err(|_| "invalid models endpoint")?;
    url.query_pairs_mut().append_pair("limit", "1");
    Ok(url.to_string())
}

/// Sends the warm-up GET to `base_url` and reads the response to the end.
/// Any HTTP status counts as sent; only transport failures are errors.
async fn warm_connection_at_base_url(
    provider: &PostProcessProvider,
    api_key: &str,
    base_url: &str,
    timeout: Duration,
) -> Result<WarmupOutcome, String> {
    let url = match warmup_url(provider, base_url) {
        Ok(url) => url,
        Err(reason) => return Ok(WarmupOutcome::Skipped(reason)),
    };
    debug!(
        "Warming up LLM connection: {}",
        sanitized_url_for_log(&url)
    );
    let client = create_client(provider, api_key)?;
    let mut response = client
        .get(&url)
        .timeout(timeout)
        .send()
        .await
        .map_err(|e| report_reqwest_error("Connection warm-up failed", &e))?;
    let status = response.status().as_u16();
    let mut drained_bytes = 0;
    while drained_bytes < WARMUP_MAX_DRAINED_BYTES {
        match response.chunk().await {
            Ok(Some(chunk)) => drained_bytes += chunk.len(),
            Ok(None) => break,
            Err(e) => return Err(report_reqwest_error("Connection warm-up failed", &e)),
        }
    }
    Ok(WarmupOutcome::Sent {
        status,
        drained_bytes,
    })
}

/// Opens (or refreshes) the pooled connection to the provider ahead of a real
/// request. Best effort: it never retries and its failure is only logged by the
/// caller. Skips Apple Intelligence, local servers, providers that need a key
/// but have none, and origins used within the cooldown.
pub async fn warm_post_process_connection(
    provider: &PostProcessProvider,
    api_key: String,
) -> Result<WarmupOutcome, String> {
    if provider.id == crate::settings::APPLE_INTELLIGENCE_PROVIDER_ID {
        return Ok(WarmupOutcome::Skipped("on-device provider"));
    }
    let base_url = canonical_llm_provider_base_url(provider)?;
    if is_loopback(&base_url) {
        return Ok(WarmupOutcome::Skipped("local server"));
    }
    if api_key.trim().is_empty() && provider.id != "custom" {
        return Ok(WarmupOutcome::Skipped("no API key"));
    }
    let Some(origin) = origin_key(&base_url) else {
        return Ok(WarmupOutcome::Skipped("invalid base URL"));
    };
    let reserved = ORIGIN_ACTIVITY
        .lock()
        .map(|mut activity| reserve_warmup(&mut activity, &origin, Instant::now()))
        .unwrap_or(false);
    if !reserved {
        return Ok(WarmupOutcome::Skipped("connection used recently"));
    }
    warm_connection_at_base_url(provider, &api_key, &base_url, WARMUP_TIMEOUT).await
}

/// Format a bounded error source chain.
///
/// `reqwest::Error`'s Display implementation intentionally gives only a short
/// summary. Nested causes contain the useful transport details, such as a
/// certificate validation failure, an HTTP/2 error, or a connection reset.
/// Callers must skip source types whose Display text can quote payload data.
fn error_source_chain(error: &(dyn StdError + 'static)) -> Vec<String> {
    let mut causes = Vec::new();
    let mut source = error.source();

    // Defensive cap in case a third-party error exposes a cyclic source chain.
    for _ in 0..16 {
        let Some(cause) = source else {
            break;
        };
        causes.push(cause.to_string());
        source = cause.source();
    }

    causes
}

fn reqwest_error_kinds(error: &reqwest::Error) -> String {
    let mut kinds = Vec::new();

    if error.is_builder() {
        kinds.push("builder");
    }
    if error.is_connect() {
        kinds.push("connect");
    }
    if error.is_request() {
        kinds.push("request");
    }
    if error.is_redirect() {
        kinds.push("redirect");
    }
    if error.is_timeout() {
        kinds.push("timeout");
    }
    if error.is_status() {
        kinds.push("status");
    }
    if error.is_body() {
        kinds.push("body");
    }
    if error.is_decode() {
        kinds.push("decode");
    }
    if error.is_upgrade() {
        kinds.push("upgrade");
    }

    if kinds.is_empty() {
        "unknown".to_string()
    } else {
        kinds.join(", ")
    }
}

fn sanitized_url(url: &reqwest::Url) -> String {
    let mut url = url.clone();

    // Custom endpoints should not contain credentials or query-string tokens,
    // but omit them from diagnostics in case one does.
    let _ = url.set_username("");
    let _ = url.set_password(None);
    url.set_query(None);
    url.set_fragment(None);

    url.to_string()
}

fn sanitized_url_for_log(url: &str) -> String {
    reqwest::Url::parse(url)
        .map(|url| sanitized_url(&url))
        // Do not echo an invalid URL: the parse failure might have been caused
        // by sensitive data entered in the custom endpoint field.
        .unwrap_or_else(|_| "<invalid URL>".to_string())
}

fn report_reqwest_error(context: &str, error: &reqwest::Error) -> String {
    let kinds = reqwest_error_kinds(error);
    let url = error
        .url()
        .map(sanitized_url)
        .map(|url| format!(", url: {url}"))
        .unwrap_or_default();

    // serde_json's error text can quote values from a malformed response. That
    // response may contain transcription content, so retain the useful decode
    // classification but never put its nested source in logs or UI errors.
    let causes = if error.is_decode() {
        Vec::new()
    } else {
        error_source_chain(error)
    };
    let cause_details = if !causes.is_empty() {
        format!(": caused by: {}", causes.join(" -> "))
    } else if error.url().is_none() {
        // Reqwest's short Display text is safe when it cannot append a raw URL.
        format!(": {error}")
    } else {
        // The sanitized URL is already included above. Avoid formatting the
        // original error because its Display implementation includes the raw URL.
        String::new()
    };

    let details = format!("{context} (kind: {kinds}{url}){cause_details}");
    error!("{details}");
    details
}

/// Result of a non-streamed chat completion including the effective reasoning level sent.
#[derive(Debug, Default)]
pub struct ChatCompletionResult {
    pub content: Option<String>,
    /// The provider cut the answer off at the output token limit.
    pub truncated: bool,
    /// Effective reasoning/thinking level sent to the provider (`None` when no reasoning control was sent).
    pub effective_reasoning: Option<String>,
}

/// Send a chat completion with Extended Thinking / Reasoning support
#[cfg(test)]
pub async fn send_chat_completion_with_reasoning(
    provider: &PostProcessProvider,
    api_key: String,
    model: &str,
    prompt: String,
    reasoning: ReasoningConfig,
) -> Result<Option<String>, String> {
    send_chat_completion_with_messages_internal(
        provider,
        api_key,
        model,
        vec![user_message(prompt)],
        reasoning,
    )
    .await
}

/// Send a chat completion with Extended Thinking / Reasoning support and return
/// both the answer text and the effective reasoning level actually sent.
pub async fn send_chat_completion_with_reasoning_details(
    provider: &PostProcessProvider,
    api_key: String,
    model: &str,
    prompt: String,
    reasoning: ReasoningConfig,
) -> Result<ChatCompletionResult, String> {
    let base_url = canonical_llm_provider_base_url(provider)?;
    send_chat_completion_resuming(
        provider,
        api_key,
        model,
        vec![user_message(prompt)],
        reasoning,
        &base_url,
        None,
    )
    .await
}

/// Send a chat completion with system/user prompts and Extended Thinking support
pub async fn send_chat_completion_with_system_details(
    provider: &PostProcessProvider,
    api_key: String,
    model: &str,
    system_prompt: String,
    user_prompt: String,
    reasoning: ReasoningConfig,
) -> Result<ChatCompletionResult, String> {
    let messages = system_and_user_messages(system_prompt, user_prompt);
    let base_url = canonical_llm_provider_base_url(provider)?;
    send_chat_completion_resuming(provider, api_key, model, messages, reasoning, &base_url, None).await
}

fn user_message(prompt: String) -> ChatMessage {
    ChatMessage {
        role: "user".to_string(),
        content: prompt,
    }
}

fn system_and_user_messages(system_prompt: String, user_prompt: String) -> Vec<ChatMessage> {
    let mut messages = Vec::new();

    if !system_prompt.trim().is_empty() {
        messages.push(ChatMessage {
            role: "system".to_string(),
            content: system_prompt,
        });
    }

    messages.push(user_message(user_prompt));
    messages
}

/// Statuses that indicate a provider rejected optional reasoning controls.
fn may_reject_reasoning(status: reqwest::StatusCode) -> bool {
    matches!(
        status,
        reqwest::StatusCode::BAD_REQUEST | reqwest::StatusCode::UNPROCESSABLE_ENTITY
    )
}

/// Whether a 400/422 answer may be retried without the optional reasoning controls.
/// Never remove Groq's explicit Qwen OFF control; omitting it enables reasoning again.
fn may_retry_without_reasoning(
    provider: &PostProcessProvider,
    reasoning: &ReasoningConfig,
    request: &ChatCompletionRequest,
) -> bool {
    let must_preserve_groq_qwen_off = provider.id == "groq"
        && !reasoning.enabled
        && request.reasoning_effort.as_deref() == Some("none");
    request.has_reasoning_controls() && !must_preserve_groq_qwen_off
}

fn extract_completion_content(completion: &ChatCompletionResponse) -> Option<String> {
    let choice = completion.choices.first()?;
    if let Some(reasoning_text) = choice.message.reasoning_text() {
        log_reasoning_preview(reasoning_text);
    }
    choice.message.content.clone()
}

/// Treats null, false, or empty error placeholders as no error, since some
/// OpenAI-compatible gateways serialize zero-value `error` fields on success.
fn has_api_error(error: &Value) -> bool {
    match error {
        Value::Null => false,
        Value::Bool(flag) => *flag,
        Value::String(text) => !text.trim().is_empty(),
        Value::Array(items) => !items.is_empty(),
        Value::Object(map) => !map.is_empty(),
        Value::Number(_) => true,
    }
}

/// A provider may return HTTP 200 with both partial text and an error.
fn completion_failed(completion: &ChatCompletionResponse) -> bool {
    completion.error.as_ref().is_some_and(has_api_error)
        || completion.choices.first().is_some_and(|choice| {
            choice.error.as_ref().is_some_and(has_api_error)
                || choice.finish_reason.as_ref().and_then(Value::as_str) == Some("error")
        })
}

fn completion_truncated(completion: &ChatCompletionResponse) -> bool {
    let truncated = completion
        .choices
        .first()
        .and_then(|choice| choice.finish_reason.as_ref())
        .and_then(Value::as_str)
        .is_some_and(is_truncation_finish_reason);
    if truncated {
        warn!("API response was cut off by the output token limit");
    }
    truncated
}

fn log_reasoning_preview(reasoning_text: &str) {
    let reasoning_preview = if reasoning_text.len() > 200 {
        let end = reasoning_text
            .char_indices()
            .map(|(i, _)| i)
            .find(|&i| i >= 200)
            .unwrap_or(reasoning_text.len());
        format!(
            "{}... ({} chars total)",
            &reasoning_text[..end],
            reasoning_text.len()
        )
    } else {
        reasoning_text.to_string()
    };
    info!("Extended Thinking reasoning tokens: {}", reasoning_preview);
}

/// Internal function that sends the actual chat completion request
/// with optional reasoning and fail-soft retry
#[cfg(test)]
async fn send_chat_completion_with_messages_internal(
    provider: &PostProcessProvider,
    api_key: String,
    model: &str,
    messages: Vec<ChatMessage>,
    reasoning: ReasoningConfig,
) -> Result<Option<String>, String> {
    let base_url = canonical_llm_provider_base_url(provider)?;
    send_chat_completion_with_messages_at_base_url(
        provider, api_key, model, messages, reasoning, &base_url,
    )
    .await
}

#[cfg(test)]
async fn send_chat_completion_with_messages_at_base_url(
    provider: &PostProcessProvider,
    api_key: String,
    model: &str,
    messages: Vec<ChatMessage>,
    reasoning: ReasoningConfig,
    base_url: &str,
) -> Result<Option<String>, String> {
    send_chat_completion_resuming(provider, api_key, model, messages, reasoning, base_url, None)
        .await
        .map(|result| result.content)
}

/// `resume_mode` carries an OFF mode a streaming attempt already found after
/// genuine reasoning rejections, so this request does not repeat them.
async fn send_chat_completion_resuming(
    provider: &PostProcessProvider,
    api_key: String,
    model: &str,
    messages: Vec<ChatMessage>,
    reasoning: ReasoningConfig,
    base_url: &str,
    resume_mode: Option<OffMode>,
) -> Result<ChatCompletionResult, String> {
    let url = format!("{}/chat/completions", base_url);

    debug!(
        "Sending chat completion request to: {}",
        sanitized_url_for_log(&url)
    );

    let client = create_client(provider, &api_key)?;
    let attempt = send_with_reasoning_fallback(
        &client,
        &url,
        provider,
        model,
        &messages,
        false,
        &reasoning,
        base_url,
        resume_mode,
    )
    .await?;

    let response = match attempt.outcome {
        AttemptOutcome::Success(response) => response,
        AttemptOutcome::Failed { status, body } => {
            return Err(format!("API request failed with status {}: {}", status, body));
        }
    };

    let completion: ChatCompletionResponse = response
        .json()
        .await
        .map_err(|e| report_reqwest_error("Failed to parse API response", &e))?;
    if completion_failed(&completion) {
        return Err("API response finished with an error".to_string());
    }

    Ok(ChatCompletionResult {
        content: extract_completion_content(&completion),
        truncated: completion_truncated(&completion),
        effective_reasoning: attempt.effective_reasoning,
    })
}

enum AttemptOutcome {
    Success(reqwest::Response),
    Failed {
        status: reqwest::StatusCode,
        body: String,
    },
}

struct ReasoningAttempt {
    outcome: AttemptOutcome,
    /// Set when earlier candidates were genuinely rejected: the mode in effect
    /// when this attempt ended.
    resolved_mode: Option<OffMode>,
    /// Effective reasoning/thinking level sent in the request that ended this attempt.
    effective_reasoning: Option<String>,
}

/// Sends one chat request, walking through the reasoning candidates for this
/// provider and model. Moves on only when the provider rejects the reasoning
/// part of the request with a 400/422. After a genuine OFF rejection, the first
/// candidate that works is remembered. Rebuilds the request from the original
/// messages for each candidate, keeping `stream`.
#[allow(clippy::too_many_arguments)]
async fn send_with_reasoning_fallback(
    client: &ProviderClient,
    url: &str,
    provider: &PostProcessProvider,
    model: &str,
    messages: &[ChatMessage],
    stream: bool,
    reasoning: &ReasoningConfig,
    base_url: &str,
    resume_mode: Option<OffMode>,
) -> Result<ReasoningAttempt, String> {
    let plan = reasoning_plan(provider, model, reasoning, base_url);
    let mut candidates = plan.candidates.clone();
    let mut rejected_any = false;
    if let Some(mode) = resume_mode {
        candidates.retain(|candidate| *candidate != mode);
        candidates.insert(0, mode);
        rejected_any = true;
    }
    let mut whole_parameter_rejected = false;
    let mut index = 0;

    loop {
        let mode = candidates[index];
        let options = reasoning_request_options_for_mode(provider, model, reasoning, mode);
        let effective_reasoning = options.effective_reasoning();
        let request = ChatCompletionRequest::new(model, messages.to_vec(), stream, options);

        let response = client
            .post(url)
            .json(&request)
            .send()
            .await
            .map_err(|e| {
                report_reqwest_error(
                    if stream {
                        "HTTP streaming request failed"
                    } else {
                        "HTTP request failed"
                    },
                    &e,
                )
            })?;
        let status = response.status();
        debug!(
            "Chat completion response received with status {} over {:?} from {}",
            status,
            response.version(),
            sanitized_url(response.url())
        );

        if status.is_success() {
            if plan.learns && rejected_any {
                info!(
                    "Reasoning mode {:?} worked after the provider rejected a simpler one; remembering it",
                    mode
                );
                llm_reasoning::learn(
                    &plan.key,
                    LearnedReasoningMode {
                        mode,
                        disable_rejected: whole_parameter_rejected && mode == OffMode::Omit,
                    },
                    plan.epoch,
                );
            }
            return Ok(ReasoningAttempt {
                outcome: AttemptOutcome::Success(response),
                resolved_mode: rejected_any.then_some(mode),
                effective_reasoning,
            });
        }

        let body = response
            .text()
            .await
            .unwrap_or_else(|e| report_reqwest_error("Failed to read API error response", &e));
        if index + 1 < candidates.len() && may_reject_reasoning(status) {
            let kind = if plan.learns {
                llm_reasoning::classify_rejection(status.as_u16(), &body)
            } else {
                RejectionKind::Level
            };
            if kind != RejectionKind::Unrelated {
                warn!(
                    "Request with reasoning mode {:?} failed with status {}: {}. Trying the next reasoning mode",
                    mode, status, body
                );
                rejected_any = true;
                if kind == RejectionKind::WholeParameter {
                    whole_parameter_rejected = true;
                    index = llm_reasoning::skip_to_omit(&candidates, index);
                } else {
                    index += 1;
                }
                continue;
            }
        }

        return Ok(ReasoningAttempt {
            outcome: AttemptOutcome::Failed { status, body },
            resolved_mode: rejected_any.then_some(mode),
            effective_reasoning,
        });
    }
}

/// Answer text from a streamed chat completion.
#[derive(Debug, Default)]
pub struct StreamedCompletion {
    pub content: Option<String>,
    /// When the first answer text arrived. `None` when the provider answered
    /// without streaming, so there is no meaningful time to first token.
    pub first_token_at: Option<Instant>,
    /// The answer arrived as an event stream rather than one regular body.
    pub streamed: bool,
    /// The caller's callback asked to stop before the answer was complete.
    pub stopped: bool,
    /// The provider cut the answer off at the output token limit.
    pub truncated: bool,
    /// Effective reasoning/thinking level sent to the provider (`None` when no reasoning control was sent).
    pub effective_reasoning: Option<String>,
}

/// Stream a chat completion with Extended Thinking / Reasoning support.
///
/// `on_content` receives each piece of answer text as it arrives and returns
/// `false` to stop. A provider or model that rejects streaming is answered by
/// a regular request instead, delivered to `on_content` as one piece.
pub async fn stream_chat_completion_with_reasoning(
    provider: &PostProcessProvider,
    api_key: String,
    model: &str,
    prompt: String,
    reasoning: ReasoningConfig,
    on_content: &mut (dyn FnMut(&str) -> bool + Send),
) -> Result<StreamedCompletion, String> {
    let base_url = canonical_llm_provider_base_url(provider)?;
    stream_chat_completion_with_messages_at_base_url(
        provider,
        api_key,
        model,
        vec![user_message(prompt)],
        reasoning,
        &base_url,
        on_content,
    )
    .await
}

/// Stream a chat completion with system/user prompts; see
/// [`stream_chat_completion_with_reasoning`].
pub async fn stream_chat_completion_with_system_and_reasoning(
    provider: &PostProcessProvider,
    api_key: String,
    model: &str,
    system_prompt: String,
    user_prompt: String,
    reasoning: ReasoningConfig,
    on_content: &mut (dyn FnMut(&str) -> bool + Send),
) -> Result<StreamedCompletion, String> {
    let base_url = canonical_llm_provider_base_url(provider)?;
    stream_chat_completion_with_messages_at_base_url(
        provider,
        api_key,
        model,
        system_and_user_messages(system_prompt, user_prompt),
        reasoning,
        &base_url,
        on_content,
    )
    .await
}

/// Endpoint/model pairs that rejected a streaming request but answered a
/// regular one. Later requests skip the doomed streaming attempt.
static STREAMING_UNSUPPORTED: LazyLock<Mutex<HashSet<String>>> =
    LazyLock::new(Default::default);

fn streaming_support_key(base_url: &str, model: &str) -> String {
    format!("{}\n{}", base_url.trim_end_matches('/'), model.trim())
}

fn streaming_known_unsupported(key: &str) -> bool {
    STREAMING_UNSUPPORTED
        .lock()
        .map(|keys| keys.contains(key))
        .unwrap_or(false)
}

fn remember_streaming_unsupported(key: String) {
    if let Ok(mut keys) = STREAMING_UNSUPPORTED.lock() {
        keys.insert(key);
    }
}

/// Statuses with which servers refuse a request they cannot stream. Auth,
/// rate-limit and server errors would fail the same way without streaming.
fn may_reject_streaming(status: reqwest::StatusCode) -> bool {
    matches!(status.as_u16(), 400 | 405 | 406 | 415 | 422 | 501)
}

async fn stream_chat_completion_with_messages_at_base_url(
    provider: &PostProcessProvider,
    api_key: String,
    model: &str,
    messages: Vec<ChatMessage>,
    reasoning: ReasoningConfig,
    base_url: &str,
    on_content: &mut (dyn FnMut(&str) -> bool + Send),
) -> Result<StreamedCompletion, String> {
    let support_key = streaming_support_key(base_url, model);
    if streaming_known_unsupported(&support_key) {
        debug!("Streaming was rejected earlier for this model; sending a regular request");
        return complete_without_streaming(
            provider, api_key, model, messages, reasoning, base_url, on_content,
        )
        .await;
    }

    let url = format!("{}/chat/completions", base_url);
    debug!(
        "Sending streaming chat completion request to: {}",
        sanitized_url_for_log(&url)
    );

    let client = create_client(provider, &api_key)?;
    let attempt = send_with_reasoning_fallback(
        &client, &url, provider, model, &messages, true, &reasoning, base_url, None,
    )
    .await?;

    let response = match attempt.outcome {
        AttemptOutcome::Success(response) => response,
        AttemptOutcome::Failed { status, body } => {
            if !may_reject_streaming(status) {
                return Err(format!(
                    "API request failed with status {}: {}",
                    status, body
                ));
            }

            warn!(
                "Streaming request failed with status {}: {}. Retrying without streaming",
                status, body
            );
            let result = send_chat_completion_resuming(
                provider,
                api_key,
                model,
                messages,
                reasoning,
                base_url,
                attempt.resolved_mode,
            )
            .await
            .map(|completion| completion_from_regular_answer(completion, on_content));
            if result.is_ok() {
                info!("Streaming is not supported for this model; later requests will not stream");
                remember_streaming_unsupported(support_key);
            }
            return result;
        }
    };

    let (mut completion, answered_without_streaming) =
        read_completion_stream(response, on_content).await?;
    completion.effective_reasoning = attempt.effective_reasoning;
    if answered_without_streaming {
        info!("Provider answered a streaming request without streaming");
        remember_streaming_unsupported(support_key);
    }
    Ok(completion)
}

async fn complete_without_streaming(
    provider: &PostProcessProvider,
    api_key: String,
    model: &str,
    messages: Vec<ChatMessage>,
    reasoning: ReasoningConfig,
    base_url: &str,
    on_content: &mut (dyn FnMut(&str) -> bool + Send),
) -> Result<StreamedCompletion, String> {
    let result = send_chat_completion_resuming(
        provider, api_key, model, messages, reasoning, base_url, None,
    )
    .await?;
    Ok(completion_from_regular_answer(result, on_content))
}

/// Delivers a regular (non-streamed) answer to the streaming callback as one piece.
fn completion_from_regular_answer(
    result: ChatCompletionResult,
    on_content: &mut (dyn FnMut(&str) -> bool + Send),
) -> StreamedCompletion {
    let stopped = match result.content.as_deref() {
        Some(text) if !text.is_empty() => !on_content(text),
        _ => false,
    };
    StreamedCompletion {
        content: result.content,
        first_token_at: None,
        streamed: false,
        stopped,
        truncated: result.truncated,
        effective_reasoning: result.effective_reasoning,
    }
}

/// Reads a response to a streaming request. Returns whether the provider
/// ignored the request and answered with one regular JSON body.
async fn read_completion_stream(
    response: reqwest::Response,
    on_content: &mut (dyn FnMut(&str) -> bool + Send),
) -> Result<(StreamedCompletion, bool), String> {
    let mut parser = CompletionStreamParser::default();
    let mut body = response.bytes_stream();

    while let Some(chunk) = body.next().await {
        let chunk =
            chunk.map_err(|e| report_reqwest_error("Failed to read streamed API response", &e))?;
        parser.push(&chunk, on_content)?;
        // Stop at [DONE] even if the server keeps the connection open, and drop
        // the connection when the caller stops so the provider stops generating.
        if parser.is_finished() {
            break;
        }
    }

    let answered_without_streaming = parser.kind == ResponseBodyKind::Json;
    let completion = parser.finish(on_content)?;
    debug!(
        "Streamed chat completion finished with {} chars{}",
        completion
            .content
            .as_deref()
            .map_or(0, |text| text.chars().count()),
        if completion.stopped {
            " (stopped by caller)"
        } else {
            ""
        }
    );
    Ok((completion, answered_without_streaming))
}

/// Upper bound for one buffered event-stream line or a regular JSON body.
const MAX_BUFFERED_RESPONSE_BYTES: usize = 16 * 1024 * 1024;
const UTF8_BOM: &[u8] = b"\xEF\xBB\xBF";

#[derive(Debug, Default, PartialEq)]
enum ResponseBodyKind {
    #[default]
    Unknown,
    EventStream,
    Json,
}

/// Incremental parser for OpenAI-compatible `text/event-stream` completions.
///
/// It also accepts a regular JSON completion, because some servers ignore
/// `stream: true`, and decides by the first non-blank byte rather than trusting
/// the Content-Type header. Errors never quote response text, which may contain
/// the user's transcription.
#[derive(Default)]
struct CompletionStreamParser {
    kind: ResponseBodyKind,
    buffer: Vec<u8>,
    pending_data: String,
    saw_data: bool,
    done: bool,
    stopped: bool,
    content: Option<String>,
    first_token_at: Option<Instant>,
    finish_reason: Option<String>,
    reasoning: String,
}

impl CompletionStreamParser {
    fn is_finished(&self) -> bool {
        self.done || self.stopped
    }

    fn push(
        &mut self,
        bytes: &[u8],
        on_content: &mut (dyn FnMut(&str) -> bool + Send),
    ) -> Result<(), String> {
        if self.is_finished() {
            return Ok(());
        }
        self.buffer.extend_from_slice(bytes);

        if self.kind == ResponseBodyKind::Unknown {
            let Some(&first) = self
                .buffer
                .iter()
                .find(|byte| !byte.is_ascii_whitespace() && !UTF8_BOM.contains(byte))
            else {
                return Ok(());
            };
            if self.buffer.starts_with(UTF8_BOM) {
                self.buffer.drain(..UTF8_BOM.len());
            }
            self.kind = if first == b'{' {
                ResponseBodyKind::Json
            } else {
                ResponseBodyKind::EventStream
            };
        }

        if self.kind == ResponseBodyKind::EventStream {
            while let Some(newline) = self.buffer.iter().position(|&byte| byte == b'\n') {
                let line: Vec<u8> = self.buffer.drain(..=newline).collect();
                self.handle_line(&line, on_content)?;
                if self.is_finished() {
                    self.buffer.clear();
                    return Ok(());
                }
            }
        }

        if self.buffer.len() > MAX_BUFFERED_RESPONSE_BYTES {
            return Err("API response is too large".to_string());
        }
        Ok(())
    }

    fn handle_line(
        &mut self,
        line: &[u8],
        on_content: &mut (dyn FnMut(&str) -> bool + Send),
    ) -> Result<(), String> {
        let line = line.strip_suffix(b"\n").unwrap_or(line);
        let line = line.strip_suffix(b"\r").unwrap_or(line);
        let line = String::from_utf8_lossy(line);

        if line.is_empty() {
            return self.dispatch_pending(on_content);
        }
        if line.starts_with(':') {
            // Comment or keep-alive, e.g. ": OPENROUTER PROCESSING".
            return Ok(());
        }
        let (field, value) = match line.split_once(':') {
            Some((field, value)) => (field, value.strip_prefix(' ').unwrap_or(value)),
            None => (line.as_ref(), ""),
        };
        if field != "data" {
            return Ok(());
        }

        self.saw_data = true;
        if !self.pending_data.is_empty() {
            self.pending_data.push('\n');
        }
        self.pending_data.push_str(value);

        // Some servers omit the blank line between events, so dispatch as soon
        // as the data is complete. Multi-line data waits for more lines.
        if self.pending_data.trim() == "[DONE]" {
            self.pending_data.clear();
            self.done = true;
        } else if let Ok(event) = serde_json::from_str::<Value>(&self.pending_data) {
            self.pending_data.clear();
            self.handle_event(&event, on_content)?;
        }
        Ok(())
    }

    fn dispatch_pending(
        &mut self,
        on_content: &mut (dyn FnMut(&str) -> bool + Send),
    ) -> Result<(), String> {
        let data = std::mem::take(&mut self.pending_data);
        let data = data.trim();
        if data.is_empty() {
            return Ok(());
        }
        if data == "[DONE]" {
            self.done = true;
            return Ok(());
        }
        let event = serde_json::from_str::<Value>(data).map_err(|_| {
            "Failed to parse streamed API response: an event was not valid JSON".to_string()
        })?;
        self.handle_event(&event, on_content)
    }

    fn handle_event(
        &mut self,
        event: &Value,
        on_content: &mut (dyn FnMut(&str) -> bool + Send),
    ) -> Result<(), String> {
        if let Some(error) = event.get("error").filter(|error| has_api_error(error)) {
            return Err(format!(
                "API stream reported an error: {}",
                api_error_message(error)
            ));
        }

        let Some(choice) = event
            .get("choices")
            .and_then(Value::as_array)
            .and_then(|choices| {
                choices
                    .iter()
                    .find(|choice| choice.get("index").and_then(Value::as_u64).unwrap_or(0) == 0)
            })
        else {
            // For example the final usage-only event.
            return Ok(());
        };

        let finish_reason = choice.get("finish_reason").and_then(Value::as_str);
        if finish_reason == Some("error") || choice.get("error").is_some_and(has_api_error) {
            return Err("API stream finished with an error".to_string());
        }

        if let Some(message) = choice.get("delta").or_else(|| choice.get("message")) {
            if let Some(reasoning) = message
                .get("reasoning")
                .and_then(Value::as_str)
                .or_else(|| message.get("reasoning_content").and_then(Value::as_str))
            {
                self.reasoning.push_str(reasoning);
            }
            if let Some(text) = message.get("content").and_then(content_text) {
                self.push_content(&text, on_content);
            }
        }

        if let Some(reason) = finish_reason {
            self.finish_reason = Some(reason.to_string());
        }
        Ok(())
    }

    fn push_content(&mut self, text: &str, on_content: &mut (dyn FnMut(&str) -> bool + Send)) {
        let content = self.content.get_or_insert_with(String::new);
        if text.is_empty() || self.stopped {
            return;
        }
        self.first_token_at.get_or_insert_with(Instant::now);
        content.push_str(text);
        if !on_content(text) {
            self.stopped = true;
        }
    }

    fn finish(
        mut self,
        on_content: &mut (dyn FnMut(&str) -> bool + Send),
    ) -> Result<StreamedCompletion, String> {
        match self.kind {
            ResponseBodyKind::Unknown => {
                return Err("API returned an empty response".to_string());
            }
            ResponseBodyKind::Json => {
                let body = std::mem::take(&mut self.buffer);
                let response = serde_json::from_slice::<Value>(&body).map_err(|_| {
                    "Failed to parse API response: the body was not valid JSON".to_string()
                })?;
                self.handle_event(&response, on_content)?;
                // The whole answer arrived at once; there was no first token.
                self.first_token_at = None;
            }
            ResponseBodyKind::EventStream => {
                if !self.is_finished() && !self.buffer.is_empty() {
                    let line = std::mem::take(&mut self.buffer);
                    self.handle_line(&line, on_content)?;
                }
                if !self.is_finished() {
                    self.dispatch_pending(on_content)?;
                }
                if !self.saw_data {
                    return Err(
                        "API returned a response that is neither JSON nor an event stream"
                            .to_string(),
                    );
                }
                if !self.is_finished() && self.finish_reason.is_none() {
                    warn!("Streamed API response ended without a completion marker");
                }
            }
        }

        // A stream that ends without a finish reason is only logged above, not truncation.
        let truncated = self
            .finish_reason
            .as_deref()
            .is_some_and(is_truncation_finish_reason);
        if truncated {
            warn!("API response was cut off by the output token limit");
        }
        if !self.reasoning.is_empty() {
            log_reasoning_preview(&self.reasoning);
        }

        Ok(StreamedCompletion {
            content: self.content,
            first_token_at: self.first_token_at,
            streamed: self.kind == ResponseBodyKind::EventStream,
            stopped: self.stopped,
            truncated,
            effective_reasoning: None,
        })
    }
}

/// Text of a message `content`, which is a string or, for some providers, a
/// list of typed parts of which only the text parts are the answer.
fn content_text(content: &Value) -> Option<String> {
    match content {
        Value::String(text) => Some(text.clone()),
        Value::Array(parts) => {
            let texts: Vec<&str> = parts
                .iter()
                .filter(|part| {
                    part.get("type")
                        .and_then(Value::as_str)
                        .map_or(true, |kind| kind == "text")
                })
                .filter_map(|part| part.get("text").and_then(Value::as_str))
                .collect();
            (!texts.is_empty()).then(|| texts.concat())
        }
        _ => None,
    }
}

fn api_error_message(error: &Value) -> String {
    if let Some(message) = error.as_str() {
        return message.to_string();
    }
    let message = error
        .get("message")
        .and_then(Value::as_str)
        .unwrap_or("unknown error");
    match error.get("code") {
        Some(Value::String(code)) => format!("{message} ({code})"),
        Some(Value::Number(code)) => format!("{message} ({code})"),
        _ => message.to_string(),
    }
}

fn resolve_models_url(base_url: &str, models_endpoint: Option<&str>) -> String {
    let base = base_url.trim_end_matches('/');
    let Some(endpoint) = models_endpoint
        .map(str::trim)
        .filter(|endpoint| !endpoint.is_empty())
    else {
        return format!("{base}/models");
    };
    let lower = endpoint.to_ascii_lowercase();
    if lower.starts_with("https://") || lower.starts_with("http://") {
        return endpoint.to_string();
    }
    format!("{base}/{}", endpoint.trim_start_matches('/'))
}

/// Fetch available models from an OpenAI-compatible API
/// Returns a list of model IDs
pub async fn fetch_models(
    provider: &PostProcessProvider,
    api_key: String,
) -> Result<Vec<String>, String> {
    let base_url = canonical_llm_provider_base_url(provider)?;
    fetch_models_at_base_url(provider, api_key, &base_url).await
}

const ANTHROPIC_MODELS_PAGE_LIMIT: usize = 1000;
const ANTHROPIC_MODELS_MAX_PAGES: usize = 20;

fn anthropic_models_page_url(
    base_models_url: &str,
    after_id: Option<&str>,
) -> Result<String, String> {
    let mut url =
        reqwest::Url::parse(base_models_url).map_err(|e| format!("Invalid models URL: {}", e))?;
    {
        let mut pairs = url.query_pairs_mut();
        pairs.append_pair("limit", &ANTHROPIC_MODELS_PAGE_LIMIT.to_string());
        if let Some(cursor) = after_id {
            pairs.append_pair("after_id", cursor);
        }
    }
    Ok(url.to_string())
}

struct ModelsPage {
    models: Vec<String>,
    next_after_id: Option<String>,
    /// OpenRouter's `reasoning` object per model id; empty for other providers.
    reasoning: HashMap<String, llm_reasoning::ModelReasoningMetadata>,
}

fn parse_models_page(parsed: &Value) -> ModelsPage {
    let mut models = Vec::new();
    let mut reasoning = HashMap::new();

    // Handle OpenAI / Anthropic format: { data: [ { id: "..." }, ... ] }
    if let Some(data) = parsed.get("data").and_then(|d| d.as_array()) {
        for entry in data {
            if let Some(id) = entry.get("id").and_then(|i| i.as_str()) {
                models.push(id.to_string());
                if let Some(metadata) = llm_reasoning::parse_reasoning_metadata(entry) {
                    reasoning.insert(id.trim().to_string(), metadata);
                }
            } else if let Some(name) = entry.get("name").and_then(|n| n.as_str()) {
                models.push(name.to_string());
            }
        }
    }
    // Handle array format: [ "model1", "model2", ... ]
    else if let Some(array) = parsed.as_array() {
        for entry in array {
            if let Some(model) = entry.as_str() {
                models.push(model.to_string());
            }
        }
    }

    let has_more = parsed
        .get("has_more")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let next_after_id = if has_more {
        parsed
            .get("last_id")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|id| !id.is_empty())
            .map(str::to_string)
    } else {
        None
    };

    ModelsPage {
        models,
        next_after_id,
        reasoning,
    }
}

async fn fetch_models_page_json(client: &ProviderClient, url: &str) -> Result<Value, String> {
    debug!("Fetching models from: {}", sanitized_url_for_log(url));

    let response = client
        .get(url)
        .timeout(Duration::from_secs(60))
        .send()
        .await
        .map_err(|e| report_reqwest_error("Failed to fetch models", &e))?;

    let status = response.status();
    debug!(
        "Model list response received with status {} over {:?} from {}",
        status,
        response.version(),
        sanitized_url(response.url())
    );
    if !status.is_success() {
        let error_text = response
            .text()
            .await
            .unwrap_or_else(|e| report_reqwest_error("Failed to read model list error", &e));
        return Err(format!(
            "Model list request failed ({}): {}",
            status, error_text
        ));
    }

    response
        .json()
        .await
        .map_err(|e| report_reqwest_error("Failed to parse model list response", &e))
}

async fn fetch_models_at_base_url(
    provider: &PostProcessProvider,
    api_key: String,
    base_url: &str,
) -> Result<Vec<String>, String> {
    let base_models_url = resolve_models_url(base_url, provider.models_endpoint.as_deref());
    let client = create_client(provider, &api_key)?;

    if provider.id != "anthropic" {
        let parsed = fetch_models_page_json(&client, &base_models_url).await?;
        let page = parse_models_page(&parsed);
        if is_openrouter_provider(provider) {
            llm_reasoning::store_catalog(base_url, page.reasoning);
        }
        return Ok(page.models);
    }

    let mut models = Vec::new();
    let mut seen = HashSet::new();
    let mut seen_cursors = HashSet::new();
    let mut after_id: Option<String> = None;

    for page_index in 0..ANTHROPIC_MODELS_MAX_PAGES {
        let url = anthropic_models_page_url(&base_models_url, after_id.as_deref())?;
        let parsed = fetch_models_page_json(&client, &url).await?;
        let page = parse_models_page(&parsed);

        for model in page.models {
            if seen.insert(model.clone()) {
                models.push(model);
            }
        }

        let Some(next_cursor) = page.next_after_id else {
            break;
        };
        if !seen_cursors.insert(next_cursor.clone()) {
            warn!("Anthropic models pagination repeated cursor; stopping");
            break;
        }
        if page_index + 1 == ANTHROPIC_MODELS_MAX_PAGES {
            warn!(
                "Reached Anthropic models pagination cap ({} pages); stopping",
                ANTHROPIC_MODELS_MAX_PAGES
            );
            break;
        }
        after_id = Some(next_cursor);
    }

    Ok(models)
}

/// Bounded timeout for explicit "Test Connection" probes.
pub const CONNECTION_TEST_TIMEOUT: Duration = Duration::from_secs(15);
const CONNECTION_TEST_PROMPT: &str = "Reply with OK";
const CONNECTION_TEST_MAX_TOKENS: u32 = 16;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum ConnectionTestErrorKind {
    Config,
    Auth,
    NotFound,
    RateLimited,
    Timeout,
    Tls,
    Network,
    ProviderError,
    CliUnavailable,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConnectionTestOutcome {
    pub latency_ms: u64,
    pub model: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConnectionTestFailure {
    pub kind: ConnectionTestErrorKind,
    pub message: String,
    pub latency_ms: u64,
}

fn apply_test_token_cap(
    provider: &PostProcessProvider,
    options: &mut ReasoningRequestOptions,
    cap: u32,
) {
    if is_openrouter_provider(provider) || provider.id == "anthropic" {
        options.max_tokens = Some(cap);
    } else {
        options.max_completion_tokens = Some(cap);
    }
}

fn looks_like_token_cap_rejection(status: reqwest::StatusCode, body: &str) -> bool {
    if !may_reject_reasoning(status) {
        return false;
    }
    let lower = body.to_ascii_lowercase();
    lower.contains("max_completion_tokens") || lower.contains("max_tokens")
}

fn looks_like_model_not_found(detail: &str) -> bool {
    let lower = detail.to_ascii_lowercase();
    lower.contains("model")
        && (lower.contains("not found")
            || lower.contains("does not exist")
            || lower.contains("not_found")
            || lower.contains("unknown model")
            || lower.contains("invalid model")
            || lower.contains("not supported")
            || lower.contains("unavailable"))
}

const CONNECTION_TEST_REDIRECT_MESSAGE: &str = "The endpoint redirected elsewhere, which was blocked to protect your API key. Check the Base URL.";

pub(crate) fn classify_http_status_error(
    status: reqwest::StatusCode,
    body: &[u8],
    api_key: &str,
) -> (ConnectionTestErrorKind, String) {
    let detail = parse_provider_error(body, status, api_key);
    let status_code = status.as_u16();
    let default_status_text = format!("HTTP {status_code}");
    // The connection test labels each failure with its own HTTP status.
    let detail = detail.strip_prefix(&default_status_text)
        .and_then(|rest| rest.strip_prefix(": ").or_else(|| rest.strip_prefix(' ')))
        .unwrap_or(&detail);
    let has_detail = !detail.is_empty() && detail != default_status_text;

    let format_msg = |prefix: &str, fallback: &str| {
        if has_detail {
            format!("{prefix}: {detail}")
        } else {
            fallback.to_string()
        }
    };

    match status_code {
        300..=399 => (
            ConnectionTestErrorKind::Network,
            CONNECTION_TEST_REDIRECT_MESSAGE.to_string(),
        ),
        401 => (
            ConnectionTestErrorKind::Auth,
            format_msg(
                "Authentication failed (HTTP 401)",
                "Authentication failed (HTTP 401). Check your API key.",
            ),
        ),
        403 => (
            ConnectionTestErrorKind::Auth,
            format_msg(
                "Access denied (HTTP 403)",
                "Access denied (HTTP 403). Check your API key and account permissions.",
            ),
        ),
        404 => (
            ConnectionTestErrorKind::NotFound,
            format_msg(
                "Model or endpoint not found (HTTP 404)",
                "Model or endpoint not found (HTTP 404). Verify the model ID and Base URL.",
            ),
        ),
        429 => match crate::llm_dispatch::limit_kind(detail) {
            Some(
                crate::managers::subscription_cli::catalog::CliError::QuotaExceeded
                | crate::managers::subscription_cli::catalog::CliError::SpendLimit,
            ) => (
                ConnectionTestErrorKind::RateLimited,
                format_msg(
                    "Quota or billing limit reached (HTTP 429)",
                    "Quota or billing limit reached (HTTP 429). Check your account billing and usage limits.",
                ),
            ),
            _ => (
                ConnectionTestErrorKind::RateLimited,
                format_msg(
                    "Rate limit reached (HTTP 429)",
                    "Rate limit reached (HTTP 429). Wait a moment and try again.",
                ),
            ),
        },
        400 | 422 => {
            let kind = if looks_like_model_not_found(detail) {
                ConnectionTestErrorKind::NotFound
            } else {
                ConnectionTestErrorKind::ProviderError
            };
            (
                kind,
                format_msg(
                    &format!("Request rejected (HTTP {status_code})"),
                    &format!(
                        "Request rejected (HTTP {status_code}). Verify the model ID and endpoint configuration."
                    ),
                ),
            )
        }
        408 | 504 => (
            ConnectionTestErrorKind::Timeout,
            format_msg(
                &format!("Server timed out (HTTP {status_code})"),
                &format!("Server timed out (HTTP {status_code}). Try again shortly."),
            ),
        ),
        500..=599 => (
            ConnectionTestErrorKind::ProviderError,
            format_msg(
                &format!("Provider server error (HTTP {status_code})"),
                &format!("Provider server error (HTTP {status_code}). Try again shortly."),
            ),
        ),
        _ => (
            ConnectionTestErrorKind::ProviderError,
            format_msg(
                &format!("Request failed (HTTP {status_code})"),
                &format!("Request failed (HTTP {status_code})."),
            ),
        ),
    }
}

fn classify_reqwest_error(
    error: &reqwest::Error,
    base_url: &str,
    api_key: &str,
    timeout: Duration,
) -> (ConnectionTestErrorKind, String) {
    report_reqwest_error("LLM connection test failed", error);

    if error.is_timeout() {
        return (
            ConnectionTestErrorKind::Timeout,
            format!(
                "No answer within {} seconds. Check the endpoint address and network. A local model may still be loading; try again shortly.",
                timeout.as_secs().max(1)
            ),
        );
    }

    if error.is_decode() {
        return (
            ConnectionTestErrorKind::ProviderError,
            "The endpoint returned an unexpected response instead of an OpenAI-compatible chat completion. Check the Base URL."
                .to_string(),
        );
    }

    if error.is_redirect() {
        return (
            ConnectionTestErrorKind::Network,
            CONNECTION_TEST_REDIRECT_MESSAGE.to_string(),
        );
    }

    let causes = error_source_chain(error);
    let combined_causes = causes.join(" ").to_ascii_lowercase();
    if ["tls", "ssl", "certificate", "cert", "handshake", "rustls", "native-tls"]
        .iter()
        .any(|needle| combined_causes.contains(needle))
    {
        return (
            ConnectionTestErrorKind::Tls,
            "TLS/SSL connection failed. Check the HTTPS certificate and Base URL.".to_string(),
        );
    }

    if error.is_connect() {
        let message = if is_loopback(base_url) {
            "Could not connect to the local server. Make sure it is running and listening on the configured Base URL."
        } else {
            "Could not connect to the endpoint. Check your internet connection and Base URL."
        };
        return (ConnectionTestErrorKind::Network, message.to_string());
    }

    if let Some(first_cause) = causes.first().filter(|cause| !cause.trim().is_empty()) {
        let redacted = redact_secrets(first_cause, Some(api_key));
        return (
            ConnectionTestErrorKind::Network,
            format!("Network request failed: {redacted}"),
        );
    }

    (
        ConnectionTestErrorKind::Network,
        "Network request failed. Check your internet connection and Base URL.".to_string(),
    )
}

/// Sends a minimal, bounded-timeout test chat completion to verify endpoint
/// reachability, authentication, and model ID validity.
pub async fn test_chat_completion(
    provider: &PostProcessProvider,
    api_key: String,
    model: &str,
) -> Result<ConnectionTestOutcome, ConnectionTestFailure> {
    let base_url = canonical_llm_provider_base_url(provider).map_err(|message| {
        ConnectionTestFailure {
            kind: ConnectionTestErrorKind::Config,
            message: redact_secrets(&message, Some(&api_key)),
            latency_ms: 0,
        }
    })?;

    test_chat_completion_at_base_url(
        provider,
        api_key,
        model,
        &base_url,
        CONNECTION_TEST_TIMEOUT,
    )
    .await
}

async fn test_chat_completion_at_base_url(
    provider: &PostProcessProvider,
    api_key: String,
    model: &str,
    base_url: &str,
    timeout: Duration,
) -> Result<ConnectionTestOutcome, ConnectionTestFailure> {
    let started = Instant::now();
    let deadline = tokio::time::Instant::now() + timeout;
    let url = format!("{}/chat/completions", base_url.trim_end_matches('/'));
    let messages = vec![user_message(CONNECTION_TEST_PROMPT.to_string())];
    let reasoning = ReasoningConfig::from_user_toggle(false, 0);

    let client = ProviderClient {
        client: shared_client(base_url).map_err(|message| ConnectionTestFailure {
            kind: ConnectionTestErrorKind::Network,
            message: redact_secrets(&message, Some(&api_key)),
            latency_ms: started.elapsed().as_millis() as u64,
        })?,
        headers: build_headers(provider, &api_key).map_err(|message| ConnectionTestFailure {
            kind: ConnectionTestErrorKind::Config,
            message: redact_secrets(&message, Some(&api_key)),
            latency_ms: started.elapsed().as_millis() as u64,
        })?,
    };

    let run = async {
        let plan = reasoning_plan(provider, model, &reasoning, base_url);
        let mut index = 0usize;
        let mut swapped_token_cap = false;
        let mut rejected_reasoning = false;
        let mut whole_parameter_rejected = false;

        loop {
            let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
            if remaining.is_zero() {
                return Err(ConnectionTestFailure {
                    kind: ConnectionTestErrorKind::Timeout,
                    message: format!(
                        "No answer within {} seconds. Check the endpoint address and network. A local model may still be loading; try again shortly.",
                        timeout.as_secs().max(1)
                    ),
                    latency_ms: started.elapsed().as_millis() as u64,
                });
            }

            let mode = plan.candidates[index];
            let mut options =
                reasoning_request_options_for_mode(provider, model, &reasoning, mode);
            apply_test_token_cap(provider, &mut options, CONNECTION_TEST_MAX_TOKENS);
            if swapped_token_cap {
                std::mem::swap(&mut options.max_tokens, &mut options.max_completion_tokens);
            }
            let request = ChatCompletionRequest::new(model, messages.clone(), false, options);

            debug!(
                "Sending LLM connection test request to: {}",
                sanitized_url_for_log(&url)
            );

            let response = client
                .post(&url)
                .timeout(remaining)
                .json(&request)
                .send()
                .await
                .map_err(|error| {
                    let (kind, message) =
                        classify_reqwest_error(&error, base_url, &api_key, timeout);
                    ConnectionTestFailure {
                        kind,
                        message,
                        latency_ms: started.elapsed().as_millis() as u64,
                    }
                })?;

            let status = response.status();
            debug!(
                "LLM connection test response received with status {} over {:?} from {}",
                status,
                response.version(),
                sanitized_url(response.url())
            );

            if status.is_success() {
                if plan.learns && rejected_reasoning {
                    llm_reasoning::learn(
                        &plan.key,
                        LearnedReasoningMode {
                            mode,
                            disable_rejected: whole_parameter_rejected && mode == OffMode::Omit,
                        },
                        plan.epoch,
                    );
                }

                let completion: ChatCompletionResponse =
                    response.json().await.map_err(|error| {
                        let (kind, message) =
                            classify_reqwest_error(&error, base_url, &api_key, timeout);
                        ConnectionTestFailure {
                            kind,
                            message,
                            latency_ms: started.elapsed().as_millis() as u64,
                        }
                    })?;

                if completion.choices.is_empty() {
                    return Err(ConnectionTestFailure {
                        kind: ConnectionTestErrorKind::ProviderError,
                        message: "The endpoint returned an empty completion response. Verify the model ID and Base URL."
                            .to_string(),
                        latency_ms: started.elapsed().as_millis() as u64,
                    });
                }

                if completion_failed(&completion) {
                    return Err(ConnectionTestFailure {
                        kind: ConnectionTestErrorKind::ProviderError,
                        message: "The endpoint answered, but the model finished with an error."
                            .to_string(),
                        latency_ms: started.elapsed().as_millis() as u64,
                    });
                }

                return Ok(ConnectionTestOutcome {
                    latency_ms: started.elapsed().as_millis() as u64,
                    model: model.to_string(),
                });
            }

            let body = response.bytes().await.unwrap_or_default();
            let body_text = String::from_utf8_lossy(&body);

            // Never retry without a cap: a test must not run up a full-length answer.
            if looks_like_token_cap_rejection(status, &body_text) {
                if !swapped_token_cap {
                    warn!(
                        "Connection test token cap rejected with status {}; retrying with the other cap field",
                        status
                    );
                    swapped_token_cap = true;
                    continue;
                }
                let (_, detail) = classify_http_status_error(status, &body, &api_key);
                return Err(ConnectionTestFailure {
                    kind: ConnectionTestErrorKind::ProviderError,
                    message: format!(
                        "The endpoint is reachable, but it rejected the answer length limit used by this test. {detail}"
                    ),
                    latency_ms: started.elapsed().as_millis() as u64,
                });
            }

            if index + 1 < plan.candidates.len() && may_reject_reasoning(status) {
                let kind = if plan.learns {
                    llm_reasoning::classify_rejection(status.as_u16(), &body_text)
                } else {
                    RejectionKind::Level
                };
                if kind != RejectionKind::Unrelated {
                    warn!(
                        "Connection test with reasoning mode {:?} failed with status {}; trying next reasoning mode",
                        mode, status
                    );
                    rejected_reasoning = true;
                    if kind == RejectionKind::WholeParameter {
                        whole_parameter_rejected = true;
                        index = llm_reasoning::skip_to_omit(&plan.candidates, index);
                    } else {
                        index += 1;
                    }
                    continue;
                }
            }

            let (kind, message) = classify_http_status_error(status, &body, &api_key);
            return Err(ConnectionTestFailure {
                kind,
                message,
                latency_ms: started.elapsed().as_millis() as u64,
            });
        }
    };

    match tokio::time::timeout_at(deadline, run).await {
        Ok(result) => result,
        Err(_) => Err(ConnectionTestFailure {
            kind: ConnectionTestErrorKind::Timeout,
            message: format!(
                "No answer within {} seconds. Check the endpoint address and network. A local model may still be loading; try again shortly.",
                timeout.as_secs().max(1)
            ),
            latency_ms: started.elapsed().as_millis() as u64,
        }),
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use crate::llm_reasoning::ModelReasoningMetadata;
    use std::fmt;

    /// LLM keys (Authorization, x-api-key, api-key) never follow a redirect to
    /// another origin, through either shared client.
    #[test]
    fn llm_clients_do_not_follow_cross_origin_redirects() {
        for direct in [true, false] {
            for header in [
                ("x-api-key", "redirect-test-key"),
                ("api-key", "redirect-test-key"),
                ("authorization", "Bearer redirect-test-key"),
            ] {
                let (status, reached_other) =
                    crate::managers::remote_stt::cross_origin_redirect_probe(
                        build_client(direct).unwrap(),
                        header,
                    );
                assert_eq!(status, 302, "{} direct={}", header.0, direct);
                assert!(!reached_other, "{} direct={}", header.0, direct);
            }
        }
    }
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::sync::{mpsc, oneshot};

    #[derive(Debug)]
    struct TestError {
        message: &'static str,
        source: Option<Box<TestError>>,
    }

    impl fmt::Display for TestError {
        fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
            formatter.write_str(self.message)
        }
    }

    impl StdError for TestError {
        fn source(&self) -> Option<&(dyn StdError + 'static)> {
            self.source
                .as_deref()
                .map(|source| source as &(dyn StdError + 'static))
        }
    }

    fn request_json_with_reasoning_options(
        reasoning_options: ReasoningRequestOptions,
    ) -> serde_json::Value {
        let request = ChatCompletionRequest::new(
            "test-model",
            vec![ChatMessage {
                role: "user".to_string(),
                content: "hi".to_string(),
            }],
            false,
            reasoning_options,
        );
        serde_json::to_value(&request).unwrap()
    }

    fn request_json() -> serde_json::Value {
        request_json_with_reasoning_options(ReasoningRequestOptions::default())
    }

    async fn serve_one_response(status: &str, body: &str) -> String {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let response = format!(
            "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        );

        tokio::spawn(async move {
            let (mut stream, _) = listener.accept().await.unwrap();
            let mut request = [0_u8; 2048];
            let _ = stream.read(&mut request).await.unwrap();
            stream.write_all(response.as_bytes()).await.unwrap();
        });

        format!("http://{address}")
    }

    #[derive(Debug)]
    struct CapturedJsonRequest {
        request_line: String,
        body: serde_json::Value,
    }

    async fn serve_one_captured_json_response(
        status: &str,
        body: &str,
    ) -> (String, oneshot::Receiver<CapturedJsonRequest>) {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let response = format!(
            "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        );
        let (request_sender, request_receiver) = oneshot::channel();

        tokio::spawn(async move {
            let (mut stream, _) = listener.accept().await.unwrap();
            request_sender
                .send(read_captured_json_request(&mut stream).await)
                .unwrap();
            stream.write_all(response.as_bytes()).await.unwrap();
        });

        (format!("http://{address}"), request_receiver)
    }

    async fn read_captured_json_request(stream: &mut tokio::net::TcpStream) -> CapturedJsonRequest {
        let mut request = Vec::new();
        let mut chunk = [0_u8; 2048];

        let header_end = loop {
            let bytes_read = stream.read(&mut chunk).await.unwrap();
            assert!(
                bytes_read > 0,
                "mock client disconnected before sending headers"
            );
            request.extend_from_slice(&chunk[..bytes_read]);

            if let Some(position) = request.windows(4).position(|window| window == b"\r\n\r\n") {
                break position + 4;
            }
        };

        let (request_line, content_length) = {
            let headers = std::str::from_utf8(&request[..header_end]).unwrap();
            let content_length = headers
                .lines()
                .find_map(|line| {
                    let (name, value) = line.split_once(':')?;
                    name.eq_ignore_ascii_case("content-length")
                        .then(|| value.trim().parse::<usize>().unwrap())
                })
                .expect("mock request must include Content-Length");
            let request_line = headers.lines().next().unwrap().to_string();
            (request_line, content_length)
        };

        while request.len() < header_end + content_length {
            let bytes_read = stream.read(&mut chunk).await.unwrap();
            assert!(
                bytes_read > 0,
                "mock client disconnected before sending its body"
            );
            request.extend_from_slice(&chunk[..bytes_read]);
        }

        let body =
            serde_json::from_slice(&request[header_end..header_end + content_length]).unwrap();
        CapturedJsonRequest { request_line, body }
    }

    struct MockResponse {
        status: &'static str,
        content_type: &'static str,
        /// Written one piece at a time, so the client reads the body incrementally.
        body_pieces: Vec<String>,
    }

    fn mock_response(status: &'static str, content_type: &'static str, body: &str) -> MockResponse {
        MockResponse {
            status,
            content_type,
            body_pieces: vec![body.to_string()],
        }
    }

    fn mock_event_stream(events: &[&str]) -> MockResponse {
        MockResponse {
            status: "200 OK",
            content_type: "text/event-stream",
            body_pieces: events
                .iter()
                .map(|event| format!("data: {event}\n\n"))
                .collect(),
        }
    }

    /// Serves one response per connection, in order, with a close-delimited body.
    async fn serve_captured_responses(
        responses: Vec<MockResponse>,
    ) -> (String, mpsc::UnboundedReceiver<CapturedJsonRequest>) {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let (request_sender, request_receiver) = mpsc::unbounded_channel();

        tokio::spawn(async move {
            for response in responses {
                let (mut stream, _) = listener.accept().await.unwrap();
                request_sender
                    .send(read_captured_json_request(&mut stream).await)
                    .unwrap();
                let head = format!(
                    "HTTP/1.1 {}\r\nContent-Type: {}\r\nConnection: close\r\n\r\n",
                    response.status, response.content_type
                );
                stream.write_all(head.as_bytes()).await.unwrap();
                // A client that stops reading may close the connection mid-body.
                for piece in response.body_pieces {
                    if stream.write_all(piece.as_bytes()).await.is_err() {
                        break;
                    }
                    let _ = stream.flush().await;
                    tokio::time::sleep(Duration::from_millis(5)).await;
                }
                let _ = stream.shutdown().await;
            }
        });

        (format!("http://{address}"), request_receiver)
    }

    fn hello_messages() -> Vec<ChatMessage> {
        vec![user_message("hello".to_string())]
    }

    /// Runs a streaming request and collects the pieces the callback received.
    async fn stream_at(
        provider: &PostProcessProvider,
        model: &str,
        reasoning: ReasoningConfig,
        base_url: &str,
    ) -> (Result<StreamedCompletion, String>, Vec<String>) {
        let mut pieces = Vec::new();
        let result = stream_chat_completion_with_messages_at_base_url(
            provider,
            "not-a-real-key".to_string(),
            model,
            hello_messages(),
            reasoning,
            base_url,
            &mut |text: &str| {
                pieces.push(text.to_string());
                true
            },
        )
        .await;
        (result, pieces)
    }

    /// Feeds `body` to the stream parser in pieces of `piece_len` bytes.
    fn parse_stream_body(
        body: &[u8],
        piece_len: usize,
        keep_going: impl Fn(usize) -> bool + Send + Sync,
    ) -> (Result<StreamedCompletion, String>, Vec<String>) {
        let mut pieces = Vec::new();
        let result = {
            let mut on_content = |text: &str| {
                pieces.push(text.to_string());
                keep_going(pieces.len())
            };
            let mut parser = CompletionStreamParser::default();
            let mut pushed = Ok(());
            for piece in body.chunks(piece_len) {
                pushed = parser.push(piece, &mut on_content);
                if pushed.is_err() || parser.is_finished() {
                    break;
                }
            }
            pushed.and_then(|()| parser.finish(&mut on_content))
        };
        (result, pieces)
    }

    fn test_provider(id: &str) -> PostProcessProvider {
        PostProcessProvider {
            id: id.to_string(),
            label: id.to_string(),
            base_url: "https://unused.example.com/v1".to_string(),
            allow_base_url_edit: false,
            allow_insecure_http: false,
            models_endpoint: Some("/models".to_string()),
        }
    }

    #[test]
    fn loopback_base_urls_bypass_the_proxy() {
        for url in [
            "http://localhost:8080/v1",
            "http://LOCALHOST:8080/v1",
            "http://llm.localhost/v1",
            "http://127.0.0.1:8080/v1",
            "http://127.1.2.3/v1",
            "http://[::1]:8080/v1",
        ] {
            assert!(is_loopback(url), "{url} should be loopback");
        }
        for url in [
            "https://api.openai.com/v1",
            "http://192.168.1.5:8080/v1",
            "http://localhost.example.com/v1",
            "not a URL",
        ] {
            assert!(!is_loopback(url), "{url} should not be loopback");
        }
    }

    #[test]
    fn error_source_chain_includes_all_nested_causes() {
        let error = TestError {
            message: "request failed",
            source: Some(Box::new(TestError {
                message: "TLS handshake failed",
                source: Some(Box::new(TestError {
                    message: "unknown certificate authority",
                    source: None,
                })),
            })),
        };

        assert_eq!(
            error_source_chain(&error),
            vec!["TLS handshake failed", "unknown certificate authority"]
        );
    }

    #[test]
    fn log_url_sanitization_removes_credentials_and_tokens() {
        let url = "https://user:password@example.com/v1/models?api_key=secret#private";
        assert_eq!(sanitized_url_for_log(url), "https://example.com/v1/models");
    }

    #[test]
    fn invalid_log_urls_are_not_echoed() {
        assert_eq!(
            sanitized_url_for_log("not a URL containing secret"),
            "<invalid URL>"
        );
    }

    #[tokio::test]
    async fn decode_error_does_not_echo_response_values() {
        let base_url =
            serve_one_response("200 OK", r#"{"choices":"PRIVATE TRANSCRIPTION CONTENT"}"#).await;
        let error = reqwest::get(base_url)
            .await
            .unwrap()
            .json::<ChatCompletionResponse>()
            .await
            .unwrap_err();

        let details = report_reqwest_error("Failed to parse API response", &error);
        assert!(details.contains("kind: decode"));
        assert!(!details.contains("PRIVATE TRANSCRIPTION CONTENT"));
    }

    #[tokio::test]
    async fn raw_error_url_is_not_reintroduced_without_a_source() {
        let base_url = serve_one_response("400 Bad Request", "bad request").await;
        let error = reqwest::get(format!(
            "{base_url}/private?api_key=SECRET_QUERY_TOKEN#private"
        ))
        .await
        .unwrap()
        .error_for_status()
        .unwrap_err();

        let details = report_reqwest_error("Request failed", &error);
        assert!(details.contains(&format!("url: {base_url}/private")));
        assert!(!details.contains("SECRET_QUERY_TOKEN"));
        assert!(!details.contains("#private"));
    }

    #[tokio::test]
    async fn groq_qwen_off_request_reaches_mock_api_without_reasoning() {
        let response_body = r#"{"choices":[{"message":{"content":"mock answer"}}]}"#;
        let (base_url, captured_request) =
            serve_one_captured_json_response("200 OK", response_body).await;
        let provider = test_provider("groq");
        let reasoning = ReasoningConfig::from_user_toggle(false, 2048);

        let result = send_chat_completion_with_messages_at_base_url(
            &provider,
            "not-a-real-key".to_string(),
            "qwen/qwen3.6-27b",
            vec![ChatMessage {
                role: "user".to_string(),
                content: "hello".to_string(),
            }],
            reasoning,
            &base_url,
        )
        .await
        .unwrap();
        let request = captured_request.await.unwrap();

        assert_eq!(result.as_deref(), Some("mock answer"));
        assert_eq!(request.request_line, "POST /chat/completions HTTP/1.1");
        assert_eq!(request.body["model"], "qwen/qwen3.6-27b");
        assert_eq!(request.body["reasoning_effort"], "none");
        assert_eq!(request.body["stream"], false);
        assert!(request.body.get("reasoning").is_none());
        assert!(request.body.get("max_tokens").is_none());
        assert!(request.body.get("max_completion_tokens").is_none());
    }

    #[tokio::test]
    async fn groq_qwen_off_400_does_not_retry_without_none() {
        let (base_url, captured_request) =
            serve_one_captured_json_response("400 Bad Request", r#"{"error":"rejected"}"#).await;
        let provider = test_provider("groq");

        let error = send_chat_completion_with_messages_at_base_url(
            &provider,
            "not-a-real-key".to_string(),
            "qwen/qwen3.6-27b",
            vec![ChatMessage {
                role: "user".to_string(),
                content: "hello".to_string(),
            }],
            ReasoningConfig::from_user_toggle(false, 2048),
            &base_url,
        )
        .await
        .unwrap_err();
        let request = captured_request.await.unwrap();

        assert_eq!(request.body["reasoning_effort"], "none");
        assert!(error.contains("API request failed with status 400"));
        assert!(!error.contains("HTTP retry failed"));
    }

    #[test]
    fn requests_explicitly_disable_streaming() {
        let json = request_json();
        assert_eq!(json["stream"], false);
    }

    #[test]
    fn stream_parser_reassembles_events_split_at_every_byte() {
        let body = concat!(
            ": OPENROUTER PROCESSING\r\n\r\n",
            "data: {\"choices\":[{\"index\":0,\"delta\":{\"role\":\"assistant\",\"content\":null}}]}\r\n\r\n",
            "data: {\"choices\":[{\"index\":0,\"delta\":{\"content\":\"Привет\"}}]}\r\n\r\n",
            "event: message\r\nid: 7\r\nretry: 10\r\n",
            "data: {\"choices\":[{\"index\":0,\"delta\":{\"content\":\" мир 👋\"},\"finish_reason\":\"stop\"}]}\r\n\r\n",
            "data: {\"choices\":[],\"usage\":{\"total_tokens\":9}}\r\n\r\n",
            "data: [DONE]\r\n\r\n",
            "data: {\"choices\":[{\"delta\":{\"content\":\"after done\"}}]}\r\n\r\n",
        );

        for piece_len in [1, 2, 3, 7, body.len()] {
            let (result, pieces) = parse_stream_body(body.as_bytes(), piece_len, |_| true);
            let completion = result.unwrap();
            assert_eq!(completion.content.as_deref(), Some("Привет мир 👋"));
            assert_eq!(pieces, vec!["Привет", " мир 👋"]);
            assert!(completion.first_token_at.is_some());
            assert!(!completion.stopped);
        }
    }

    #[test]
    fn stream_parser_accepts_multiline_data_and_missing_blank_lines() {
        let body = concat!(
            "data: {\"choices\":[{\"delta\":\n",
            "data: {\"content\":\"one\"}}]}\n\n",
            "data: {\"choices\":[{\"delta\":{\"content\":\" two\"}}]}\n",
            "data: {\"choices\":[{\"delta\":{\"content\":\" three\"}}]}",
        );

        let (result, pieces) = parse_stream_body(body.as_bytes(), 5, |_| true);
        assert_eq!(result.unwrap().content.as_deref(), Some("one two three"));
        assert_eq!(pieces, vec!["one", " two", " three"]);
    }

    #[test]
    fn stream_parser_reports_mid_stream_error_after_partial_content() {
        let body = concat!(
            "data: {\"choices\":[{\"delta\":{\"content\":\"Hello\"}}]}\n\n",
            "data: {\"error\":{\"message\":\"Provider overloaded\",\"code\":502},",
            "\"choices\":[{\"delta\":{\"content\":\"\"},\"finish_reason\":\"error\"}]}\n\n",
        );

        let (result, pieces) = parse_stream_body(body.as_bytes(), 16, |_| true);
        let error = result.unwrap_err();
        assert!(error.contains("Provider overloaded (502)"), "{error}");
        assert_eq!(pieces, vec!["Hello"]);

        let body = "data: {\"choices\":[{\"delta\":{},\"finish_reason\":\"error\"}]}\n\n";
        let (result, _) = parse_stream_body(body.as_bytes(), 16, |_| true);
        assert!(result.unwrap_err().contains("finished with an error"));
    }

    #[test]
    fn stream_parser_reads_regular_json_body_without_first_token_time() {
        let body = "\u{FEFF}\r\n  {\"choices\":[{\"message\":{\"content\":\"Whole answer\",\"reasoning\":\"hidden\"}}]}";

        let (result, pieces) = parse_stream_body(body.as_bytes(), 4, |_| true);
        let completion = result.unwrap();
        assert_eq!(completion.content.as_deref(), Some("Whole answer"));
        assert_eq!(pieces, vec!["Whole answer"]);
        assert!(completion.first_token_at.is_none());

        let body = r#"{"error":{"message":"Model not found"}}"#;
        let (result, _) = parse_stream_body(body.as_bytes(), 4, |_| true);
        assert!(result.unwrap_err().contains("Model not found"));
    }

    #[test]
    fn stream_parser_rejects_unusable_bodies_without_quoting_them() {
        for body in [
            "",
            " \r\n ",
            "<html>PRIVATE TRANSCRIPTION CONTENT</html>",
            "{\"choices\":[{\"message\":{\"content\":\"PRIVATE TRANSCRIPTION CONTENT\"",
            "data: {\"choices\":[{\"delta\":{\"content\":\"PRIVATE TRANSCRIPTION CONTENT\"\n\n",
        ] {
            let (result, pieces) = parse_stream_body(body.as_bytes(), 3, |_| true);
            let error = result.unwrap_err();
            assert!(!error.contains("PRIVATE"), "{error}");
            assert!(pieces.is_empty());
        }
    }

    #[test]
    fn stream_parser_keeps_reasoning_out_of_the_answer() {
        let body = concat!(
            "data: {\"choices\":[{\"delta\":{\"reasoning\":\"Let me think\"}}]}\n\n",
            "data: {\"choices\":[{\"delta\":{\"reasoning_content\":\"more\",\"content\":\"\"}}]}\n\n",
            "data: {\"choices\":[{\"delta\":{\"content\":[",
            "{\"type\":\"thinking\",\"thinking\":[{\"type\":\"text\",\"text\":\"secret\"}]},",
            "{\"type\":\"text\",\"text\":\"Answer\"}]}}]}\n\n",
            "data: {\"choices\":[{\"index\":1,\"delta\":{\"content\":\"other choice\"}}]}\n\n",
            "data: [DONE]\n\n",
        );

        let (result, pieces) = parse_stream_body(body.as_bytes(), 9, |_| true);
        assert_eq!(result.unwrap().content.as_deref(), Some("Answer"));
        assert_eq!(pieces, vec!["Answer"]);
    }

    #[test]
    fn stream_parser_stops_when_the_callback_declines() {
        let body = concat!(
            "data: {\"choices\":[{\"delta\":{\"content\":\"first\"}}]}\n\n",
            "data: {\"choices\":[{\"delta\":{\"content\":\" second\"}}]}\n\n",
            "data: {\"choices\":[{\"delta\":{\"content\":\" third\"}}]}\n\n",
        );

        let (result, pieces) = parse_stream_body(body.as_bytes(), body.len(), |count| count < 2);
        let completion = result.unwrap();
        assert!(completion.stopped);
        assert_eq!(pieces, vec!["first", " second"]);
        assert_eq!(completion.content.as_deref(), Some("first second"));
    }

    #[test]
    fn stream_parser_without_answer_text_returns_none() {
        let body = "data: {\"choices\":[{\"delta\":{\"role\":\"assistant\"}}]}\n\ndata: [DONE]\n\n";
        let (result, pieces) = parse_stream_body(body.as_bytes(), 8, |_| true);
        let completion = result.unwrap();
        assert!(completion.content.is_none());
        assert!(completion.first_token_at.is_none());
        assert!(pieces.is_empty());
    }

    #[tokio::test]
    async fn streaming_request_asks_for_a_stream_and_delivers_pieces() {
        let (base_url, mut requests) = serve_captured_responses(vec![mock_event_stream(&[
            r#"{"choices":[{"delta":{"content":"Hello"}}]}"#,
            r#"{"choices":[{"delta":{"content":", world"},"finish_reason":"stop"}]}"#,
            "[DONE]",
        ])])
        .await;

        let (result, pieces) = stream_at(
            &test_provider("openrouter"),
            "openai/gpt-oss-20b",
            ReasoningConfig::from_user_toggle(false, 2048),
            &base_url,
        )
        .await;
        let completion = result.unwrap();
        let request = requests.recv().await.unwrap();

        assert_eq!(completion.content.as_deref(), Some("Hello, world"));
        assert_eq!(pieces, vec!["Hello", ", world"]);
        assert!(completion.first_token_at.is_some());
        assert!(completion.streamed);
        assert_eq!(request.request_line, "POST /chat/completions HTTP/1.1");
        assert_eq!(request.body["stream"], true);
        assert_eq!(request.body["model"], "openai/gpt-oss-20b");
        assert_eq!(request.body["reasoning"]["effort"], "none");
    }

    #[tokio::test]
    async fn streaming_retries_without_reasoning_after_400() {
        let (base_url, mut requests) = serve_captured_responses(vec![
            mock_response("400 Bad Request", "application/json", r#"{"error":"reasoning"}"#),
            mock_event_stream(&[r#"{"choices":[{"delta":{"content":"ok"}}]}"#, "[DONE]"]),
        ])
        .await;

        let (result, pieces) = stream_at(
            &test_provider("openrouter"),
            "some/model",
            ReasoningConfig::from_user_toggle(false, 2048),
            &base_url,
        )
        .await;
        let first = requests.recv().await.unwrap();
        let retry = requests.recv().await.unwrap();

        assert_eq!(result.unwrap().content.as_deref(), Some("ok"));
        assert_eq!(pieces, vec!["ok"]);
        assert_eq!(first.body["reasoning"]["effort"], "none");
        assert_eq!(retry.body["stream"], true);
        assert_eq!(retry.body["reasoning"]["effort"], "minimal");
    }

    #[tokio::test]
    async fn rejected_streaming_falls_back_to_a_regular_request_and_is_remembered() {
        let answer = r#"{"choices":[{"message":{"content":"whole answer"}}]}"#;
        let (base_url, mut requests) = serve_captured_responses(vec![
            mock_response(
                "400 Bad Request",
                "application/json",
                r#"{"error":"stream not supported"}"#,
            ),
            mock_response("200 OK", "application/json", answer),
            mock_response("200 OK", "application/json", answer),
        ])
        .await;
        let provider = test_provider("openai");
        let reasoning = || ReasoningConfig::from_user_toggle(false, 2048);

        let (result, pieces) = stream_at(&provider, "no-stream-model", reasoning(), &base_url).await;
        let completion = result.unwrap();
        assert_eq!(completion.content.as_deref(), Some("whole answer"));
        assert_eq!(pieces, vec!["whole answer"]);
        assert!(completion.first_token_at.is_none());
        assert!(!completion.streamed);
        assert_eq!(requests.recv().await.unwrap().body["stream"], true);
        assert_eq!(requests.recv().await.unwrap().body["stream"], false);

        let (result, _) = stream_at(&provider, "no-stream-model", reasoning(), &base_url).await;
        assert_eq!(result.unwrap().content.as_deref(), Some("whole answer"));
        assert_eq!(requests.recv().await.unwrap().body["stream"], false);
        assert!(requests.try_recv().is_err());
    }

    #[tokio::test]
    async fn json_answer_to_a_streaming_request_has_no_first_token_time() {
        let (base_url, mut requests) = serve_captured_responses(vec![mock_response(
            "200 OK",
            "application/json",
            r#"{"choices":[{"message":{"content":"at once"}}]}"#,
        )])
        .await;

        let (result, pieces) = stream_at(
            &test_provider("openai"),
            "json-model",
            ReasoningConfig::from_user_toggle(false, 2048),
            &base_url,
        )
        .await;
        let completion = result.unwrap();

        assert_eq!(completion.content.as_deref(), Some("at once"));
        assert_eq!(pieces, vec!["at once"]);
        assert!(completion.first_token_at.is_none());
        assert!(!completion.streamed);
        assert_eq!(requests.recv().await.unwrap().body["stream"], true);
    }

    #[tokio::test]
    async fn auth_errors_do_not_fall_back_to_a_regular_request() {
        let (base_url, mut requests) = serve_captured_responses(vec![mock_response(
            "401 Unauthorized",
            "application/json",
            r#"{"error":"bad key"}"#,
        )])
        .await;

        let (result, pieces) = stream_at(
            &test_provider("openai"),
            "auth-model",
            ReasoningConfig::from_user_toggle(false, 2048),
            &base_url,
        )
        .await;

        assert!(result.unwrap_err().contains("status 401"));
        assert!(pieces.is_empty());
        assert_eq!(requests.recv().await.unwrap().body["stream"], true);
        assert!(requests.recv().await.is_none());
    }

    #[tokio::test]
    async fn groq_qwen_off_stream_fallback_never_drops_none() {
        let (base_url, mut requests) = serve_captured_responses(vec![
            mock_response("400 Bad Request", "application/json", r#"{"error":"no"}"#),
            mock_response("400 Bad Request", "application/json", r#"{"error":"no"}"#),
        ])
        .await;

        let (result, _) = stream_at(
            &test_provider("groq"),
            "qwen/qwen3.6-27b",
            ReasoningConfig::from_user_toggle(false, 2048),
            &base_url,
        )
        .await;
        let streamed = requests.recv().await.unwrap();
        let regular = requests.recv().await.unwrap();

        assert!(result.unwrap_err().contains("status 400"));
        assert_eq!(streamed.body["stream"], true);
        assert_eq!(streamed.body["reasoning_effort"], "none");
        assert_eq!(regular.body["stream"], false);
        assert_eq!(regular.body["reasoning_effort"], "none");
        assert!(requests.recv().await.is_none());
    }

    #[tokio::test]
    async fn stopping_the_stream_returns_the_text_so_far() {
        let (base_url, _requests) = serve_captured_responses(vec![mock_event_stream(&[
            r#"{"choices":[{"delta":{"content":"keep"}}]}"#,
            r#"{"choices":[{"delta":{"content":" drop"}}]}"#,
            "[DONE]",
        ])])
        .await;

        let mut pieces = Vec::new();
        let completion = stream_chat_completion_with_messages_at_base_url(
            &test_provider("openai"),
            "not-a-real-key".to_string(),
            "stop-model",
            hello_messages(),
            ReasoningConfig::from_user_toggle(false, 2048),
            &base_url,
            &mut |text: &str| {
                pieces.push(text.to_string());
                false
            },
        )
        .await
        .unwrap();

        assert!(completion.stopped);
        assert_eq!(pieces, vec!["keep"]);
        assert_eq!(completion.content.as_deref(), Some("keep"));
    }

    #[test]
    fn groq_qwen_disables_reasoning_with_documented_effort() {
        let reasoning = ReasoningConfig::from_user_toggle(false, 2048);
        let options = reasoning_request_options(&test_provider("groq"), "qwen/qwen3.6-27b", &reasoning);
        let json = request_json_with_reasoning_options(options);

        assert_eq!(json["reasoning_effort"], "none");
        assert!(json.get("reasoning_format").is_none());
        assert!(json.get("include_reasoning").is_none());
        assert!(json.get("reasoning").is_none());
        assert!(json.get("max_tokens").is_none());
        assert!(json.get("max_completion_tokens").is_none());
    }

    #[test]
    fn groq_non_qwen_omits_unsupported_none_effort() {
        let reasoning = ReasoningConfig::from_user_toggle(false, 2048);
        for model in [
            "openai/gpt-oss-20b",
            "openai/gpt-oss-120b",
            "openai/gpt-oss-safeguard-20b",
        ] {
            let options = reasoning_request_options(&test_provider("groq"), model, &reasoning);
            let json = request_json_with_reasoning_options(options);

            assert!(json.get("reasoning_effort").is_none(), "model={model}");
            assert!(json.get("reasoning_format").is_none(), "model={model}");
            assert_eq!(json["include_reasoning"], false, "model={model}");
            assert!(json.get("reasoning").is_none(), "model={model}");
            assert!(json.get("max_tokens").is_none(), "model={model}");
            assert!(json.get("max_completion_tokens").is_none(), "model={model}");
        }
    }

    #[test]
    fn groq_qwen_enables_reasoning_with_documented_effort() {
        let reasoning = ReasoningConfig::new(true, 1024);
        let options = reasoning_request_options(&test_provider("groq"), "qwen/qwen3.6-27b", &reasoning);
        let json = request_json_with_reasoning_options(options);

        assert_eq!(json["reasoning_effort"], "default");
        assert_eq!(json["reasoning_format"], "parsed");
        assert!(json.get("include_reasoning").is_none());
        assert_eq!(json["max_completion_tokens"], 4000);
        assert!(json.get("max_tokens").is_none());
        assert!(json.get("reasoning").is_none());
    }

    #[test]
    fn groq_gpt_oss_uses_documented_reasoning_effort() {
        let provider = test_provider("groq");

        let low = request_json_with_reasoning_options(reasoning_request_options(
            &provider,
            "openai/gpt-oss-120b",
            &ReasoningConfig::new(true, 1024),
        ));
        assert_eq!(low["reasoning_effort"], "low");
        assert!(low.get("reasoning_format").is_none());
        assert_eq!(low["include_reasoning"], false);
        assert_eq!(low["max_completion_tokens"], 4000);
        assert!(low.get("max_tokens").is_none());
        assert!(low.get("reasoning").is_none());

        let medium = request_json_with_reasoning_options(reasoning_request_options(
            &provider,
            "openai/gpt-oss-safeguard-20b",
            &ReasoningConfig::new(true, 2048),
        ));
        assert_eq!(medium["reasoning_effort"], "medium");
        assert!(medium.get("reasoning_format").is_none());
        assert_eq!(medium["include_reasoning"], false);
        assert_eq!(medium["max_completion_tokens"], 4048);

        let high = request_json_with_reasoning_options(reasoning_request_options(
            &provider,
            "openai/gpt-oss-20b",
            &ReasoningConfig::new(true, 8192),
        ));
        assert_eq!(high["reasoning_effort"], "high");
        assert!(high.get("reasoning_format").is_none());
        assert_eq!(high["include_reasoning"], false);
        assert_eq!(high["max_completion_tokens"], 10192);
    }

    #[test]
    fn undocumented_groq_qwen_variant_omits_reasoning_controls() {
        let reasoning = ReasoningConfig::from_user_toggle(false, 2048);
        let options = reasoning_request_options(&test_provider("groq"), "qwen/qwen3-future", &reasoning);
        let json = request_json_with_reasoning_options(options);

        assert!(json.get("reasoning_effort").is_none());
        assert!(json.get("reasoning_format").is_none());
        assert!(json.get("include_reasoning").is_none());
        assert!(json.get("reasoning").is_none());
    }

    async fn read_captured_get_request_line(stream: &mut tokio::net::TcpStream) -> String {
        let mut request = Vec::new();
        let mut chunk = [0_u8; 2048];
        let header_end = loop {
            let bytes_read = stream.read(&mut chunk).await.unwrap();
            assert!(
                bytes_read > 0,
                "mock client disconnected before sending headers"
            );
            request.extend_from_slice(&chunk[..bytes_read]);
            if let Some(position) = request.windows(4).position(|window| window == b"\r\n\r\n") {
                break position + 4;
            }
        };
        let headers = std::str::from_utf8(&request[..header_end]).unwrap();
        headers.lines().next().unwrap().to_string()
    }

    async fn serve_get_responses(
        responses: Vec<(&'static str, String)>,
    ) -> (String, mpsc::UnboundedReceiver<String>) {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let (request_sender, request_receiver) = mpsc::unbounded_channel();

        tokio::spawn(async move {
            for (status, body) in responses {
                let (mut stream, _) = listener.accept().await.unwrap();
                request_sender
                    .send(read_captured_get_request_line(&mut stream).await)
                    .unwrap();
                let response = format!(
                    "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                stream.write_all(response.as_bytes()).await.unwrap();
                let _ = stream.shutdown().await;
            }
        });

        (format!("http://{address}"), request_receiver)
    }

    #[tokio::test]
    async fn failed_completion_never_returns_partial_text_or_passes_the_connection_test() {
        for body in [
            r#"{"choices":[{"message":{"content":"partial"},"finish_reason":"error"}]}"#,
            r#"{"error":{"code":502},"choices":[{"message":{"content":"partial"}}]}"#,
            r#"{"choices":[{"error":{"code":502},"message":{"content":"partial"}}]}"#,
        ] {
            assert_failed_completion(body).await;
        }
    }

    async fn assert_failed_completion(body: &str) {
        let provider = test_provider("openai");
        let base_url = serve_one_response("200 OK", body).await;
        let result = send_chat_completion_with_messages_at_base_url(
            &provider, "test-key".into(), "test-model", hello_messages(),
            ReasoningConfig::from_user_toggle(false, 0), &base_url,
        ).await;
        assert!(result.unwrap_err().contains("finished with an error"));

        let (result, pieces) = parse_stream_body(body.as_bytes(), 8, |_| true);
        assert!(result.is_err());
        assert!(pieces.is_empty());

        let base_url = serve_one_response("200 OK", body).await;
        let failure = test_chat_completion_at_base_url(
            &provider, "test-key".into(), "test-model", &base_url, Duration::from_secs(5),
        ).await.unwrap_err();
        assert_eq!(failure.kind, ConnectionTestErrorKind::ProviderError);
    }

    #[tokio::test]
    async fn empty_or_null_error_fields_do_not_reject_successful_completions() {
        let provider = test_provider("openai");
        for body in [
            r#"{"error":null,"choices":[{"error":null,"message":{"content":"ok"},"finish_reason":"stop"}]}"#,
            r#"{"error":"","choices":[{"error":"   ","message":{"content":"ok"},"finish_reason":"stop"}]}"#,
            r#"{"error":{},"choices":[{"error":{},"message":{"content":"ok"},"finish_reason":"stop"}]}"#,
            r#"{"error":false,"choices":[{"error":false,"message":{"content":"ok"},"finish_reason":"stop"}]}"#,
            r#"{"error":[],"choices":[{"error":[],"message":{"content":"ok"},"finish_reason":"stop"}]}"#,
        ] {
            let base_url = serve_one_response("200 OK", body).await;
            let result = send_chat_completion_with_messages_at_base_url(
                &provider, "test-key".into(), "test-model", hello_messages(),
                ReasoningConfig::from_user_toggle(false, 0), &base_url,
            ).await.unwrap();
            assert_eq!(result.as_deref(), Some("ok"), "{body}");

            let (stream_result, pieces) = parse_stream_body(body.as_bytes(), 8, |_| true);
            assert_eq!(stream_result.unwrap().content.as_deref(), Some("ok"), "{body}");
            assert_eq!(pieces, vec!["ok"], "{body}");

            let sse = format!("data: {body}\n\ndata: [DONE]\n\n");
            let (sse_result, sse_pieces) = parse_stream_body(sse.as_bytes(), 8, |_| true);
            assert_eq!(sse_result.unwrap().content.as_deref(), Some("ok"), "{body}");
            assert_eq!(sse_pieces, vec!["ok"], "{body}");

            let base_url = serve_one_response("200 OK", body).await;
            test_chat_completion_at_base_url(
                &provider, "test-key".into(), "test-model", &base_url, Duration::from_secs(5),
            ).await.unwrap();
        }
    }

    #[tokio::test]
    async fn non_streaming_retries_without_reasoning_after_422() {
        let (base_url, mut requests) = serve_captured_responses(vec![
            mock_response(
                "422 Unprocessable Entity",
                "application/json",
                r#"{"error":"unsupported reasoning param"}"#,
            ),
            mock_response(
                "200 OK",
                "application/json",
                r#"{"choices":[{"message":{"content":"ok after 422"}}]}"#,
            ),
        ])
        .await;

        let result = send_chat_completion_with_messages_at_base_url(
            &test_provider("openrouter"),
            "not-a-real-key".to_string(),
            "some/model",
            hello_messages(),
            ReasoningConfig::from_user_toggle(false, 2048),
            &base_url,
        )
        .await
        .unwrap();

        let first = requests.recv().await.unwrap();
        let retry = requests.recv().await.unwrap();

        assert_eq!(result.as_deref(), Some("ok after 422"));
        assert!(first.body.get("reasoning").is_some());
        assert!(retry.body.get("reasoning").is_none());
        assert!(retry.body.get("reasoning_effort").is_none());
        assert!(retry.body.get("max_tokens").is_none());
        assert!(retry.body.get("max_completion_tokens").is_none());
    }

    #[tokio::test]
    async fn streaming_retries_without_reasoning_after_422() {
        let (base_url, mut requests) = serve_captured_responses(vec![
            mock_response(
                "422 Unprocessable Entity",
                "application/json",
                r#"{"error":"unsupported reasoning param"}"#,
            ),
            mock_event_stream(&[r#"{"choices":[{"delta":{"content":"stream ok"}}]}"#, "[DONE]"]),
        ])
        .await;

        let (result, pieces) = stream_at(
            &test_provider("openrouter"),
            "some/model",
            ReasoningConfig::from_user_toggle(false, 2048),
            &base_url,
        )
        .await;
        let first = requests.recv().await.unwrap();
        let retry = requests.recv().await.unwrap();

        assert_eq!(result.unwrap().content.as_deref(), Some("stream ok"));
        assert_eq!(pieces, vec!["stream ok"]);
        assert!(first.body.get("reasoning").is_some());
        assert_eq!(retry.body["stream"], true);
        assert!(retry.body.get("reasoning").is_none());
    }

    #[test]
    fn stream_parser_reports_output_token_limit_truncation() {
        for reason in ["length", "max_tokens", "MAX_TOKENS"] {
            let body = format!(
                "data: {{\"choices\":[{{\"delta\":{{\"content\":\"Cut\"}},\"finish_reason\":\"{reason}\"}}]}}\n\ndata: [DONE]\n\n"
            );
            let (result, _) = parse_stream_body(body.as_bytes(), 7, |_| true);
            let completion = result.unwrap();
            assert_eq!(completion.content.as_deref(), Some("Cut"));
            assert!(completion.truncated, "{reason}");

            let body = format!(
                "{{\"choices\":[{{\"message\":{{\"content\":\"Cut\"}},\"finish_reason\":\"{reason}\"}}]}}"
            );
            let (result, _) = parse_stream_body(body.as_bytes(), 7, |_| true);
            assert!(result.unwrap().truncated, "{reason}");
        }

        let body = "data: {\"choices\":[{\"delta\":{\"content\":\"Done\"},\"finish_reason\":\"stop\"}]}\n\ndata: [DONE]\n\n";
        let (result, _) = parse_stream_body(body.as_bytes(), 7, |_| true);
        assert!(!result.unwrap().truncated);

        // A stream that just ends without a finish reason is not truncation.
        let body = "data: {\"choices\":[{\"delta\":{\"content\":\"Partial\"}}]}\n\n";
        let (result, _) = parse_stream_body(body.as_bytes(), 7, |_| true);
        assert!(!result.unwrap().truncated);
    }

    #[test]
    fn non_streaming_response_reports_output_token_limit_truncation() {
        let parse = |json: &str| -> ChatCompletionResponse { serde_json::from_str(json).unwrap() };
        for reason in ["length", "max_tokens", "Max_Tokens"] {
            let completion = parse(&format!(
                r#"{{"choices":[{{"message":{{"content":"Cut"}},"finish_reason":"{reason}"}}]}}"#
            ));
            assert!(completion_truncated(&completion), "{reason}");
        }
        for json in [
            r#"{"choices":[{"message":{"content":"Done"},"finish_reason":"stop"}]}"#,
            r#"{"choices":[{"message":{"content":"Done"},"finish_reason":null}]}"#,
            r#"{"choices":[{"message":{"content":"Done"},"finish_reason":7}]}"#,
            r#"{"choices":[{"message":{"content":"Done"}}]}"#,
        ] {
            assert!(!completion_truncated(&parse(json)), "{json}");
        }
    }

    #[test]
    fn non_streaming_response_supports_array_content_and_ignores_reasoning_content() {
        let with_reasoning_content: ChatCompletionResponse = serde_json::from_str(
            r#"{"choices":[{"message":{"content":"Final answer","reasoning_content":"private chain of thought"}}]}"#,
        )
        .unwrap();
        assert_eq!(
            extract_completion_content(&with_reasoning_content).as_deref(),
            Some("Final answer")
        );
        assert_eq!(
            with_reasoning_content.choices[0].message.reasoning_text(),
            Some("private chain of thought")
        );

        let with_array_content: ChatCompletionResponse = serde_json::from_str(
            r#"{"choices":[{"message":{"content":[{"type":"thinking","text":"secret"},{"type":"text","text":"Hello"},{"type":"text","text":", world"}],"reasoning":"hidden"}}]}"#,
        )
        .unwrap();
        assert_eq!(
            extract_completion_content(&with_array_content).as_deref(),
            Some("Hello, world")
        );
        assert_eq!(
            with_array_content.choices[0].message.reasoning_text(),
            Some("hidden")
        );

        let thinking_only: ChatCompletionResponse = serde_json::from_str(
            r#"{"choices":[{"message":{"content":[{"type":"thinking","text":"secret only"}]}}]}"#,
        )
        .unwrap();
        assert_eq!(extract_completion_content(&thinking_only), None);
    }

    #[test]
    fn openrouter_attribution_headers_are_scoped_to_openrouter() {
        let openrouter_headers = build_headers(&test_provider("openrouter"), "key").unwrap();
        assert_eq!(
            openrouter_headers.get("http-referer").unwrap(),
            "https://github.com/MaxITService/AIVORelay"
        );
        assert_eq!(
            openrouter_headers.get("x-openrouter-title").unwrap(),
            "AivoRelay"
        );
        assert!(openrouter_headers.get("referer").is_none());

        let mut custom_openrouter = test_provider("custom");
        custom_openrouter.base_url = "https://openrouter.ai/api/v1".to_string();
        let custom_openrouter_headers = build_headers(&custom_openrouter, "key").unwrap();
        assert!(custom_openrouter_headers.get("http-referer").is_some());
        assert!(custom_openrouter_headers.get("x-openrouter-title").is_some());
        assert!(custom_openrouter_headers.get("referer").is_none());

        for provider_id in [
            "openai",
            "anthropic",
            "groq",
            "cerebras",
            "zai",
            "bedrock_mantle",
            "custom",
        ] {
            let headers = build_headers(&test_provider(provider_id), "key").unwrap();
            assert!(
                headers.get("http-referer").is_none(),
                "unexpected HTTP-Referer for {provider_id}"
            );
            assert!(
                headers.get("referer").is_none(),
                "unexpected Referer for {provider_id}"
            );
            assert!(
                headers.get("x-openrouter-title").is_none(),
                "unexpected X-OpenRouter-Title for {provider_id}"
            );
            assert!(
                headers.get("x-title").is_none(),
                "unexpected X-Title for {provider_id}"
            );
        }
    }

    #[test]
    fn resolve_models_url_respects_custom_and_fallback_endpoints() {
        assert_eq!(
            resolve_models_url("https://api.example.com/v1", None),
            "https://api.example.com/v1/models"
        );
        assert_eq!(
            resolve_models_url("https://api.example.com/v1/", Some("   ")),
            "https://api.example.com/v1/models"
        );
        assert_eq!(
            resolve_models_url("https://api.example.com/v1/", Some("/models")),
            "https://api.example.com/v1/models"
        );
        assert_eq!(
            resolve_models_url("https://api.example.com/v1", Some("custom/models")),
            "https://api.example.com/v1/custom/models"
        );
        assert_eq!(
            resolve_models_url(
                "https://api.example.com/v1",
                Some("https://models.example.com/catalog")
            ),
            "https://models.example.com/catalog"
        );
    }

    #[tokio::test]
    async fn fetch_models_uses_provider_models_endpoint() {
        let (base_url, mut requests) = serve_get_responses(vec![(
            "200 OK",
            r#"{"data":[{"id":"model-a"},{"id":"model-b"}]}"#.to_string(),
        )])
        .await;
        let mut provider = test_provider("custom");
        provider.models_endpoint = Some("/v2/catalog".to_string());

        let models = fetch_models_at_base_url(&provider, "not-a-real-key".to_string(), &base_url)
            .await
            .unwrap();

        assert_eq!(models, vec!["model-a", "model-b"]);
        assert_eq!(
            requests.recv().await.unwrap(),
            "GET /v2/catalog HTTP/1.1"
        );
    }

    #[test]
    fn openrouter_reasoning_schema_for_on_and_off() {
        let mut custom_openrouter = test_provider("custom");
        custom_openrouter.base_url = "https://openrouter.ai/api/v1".to_string();

        for provider in [test_provider("openrouter"), custom_openrouter] {
            let on = request_json_with_reasoning_options(reasoning_request_options(
                &provider,
                "anthropic/claude-sonnet-4",
                &ReasoningConfig::from_user_toggle(true, 2048),
            ));
            assert_eq!(on["reasoning"]["max_tokens"], 2048);
            assert_eq!(on["max_tokens"], 4048);
            assert!(on.get("max_completion_tokens").is_none());
            assert!(on.get("reasoning_effort").is_none());
            assert!(on.get("thinking").is_none());

            let off = request_json_with_reasoning_options(reasoning_request_options(
                &provider,
                "anthropic/claude-sonnet-4",
                &ReasoningConfig::from_user_toggle(false, 2048),
            ));
            assert_eq!(off["reasoning"]["effort"], "none");
            assert_eq!(off["reasoning"]["exclude"], true);
            assert!(off.get("max_tokens").is_none());
            assert!(off.get("max_completion_tokens").is_none());
            assert!(off.get("reasoning_effort").is_none());
            assert!(off.get("thinking").is_none());
        }
    }

    #[test]
    fn openai_reasoning_schema_for_on_and_off() {
        let provider = test_provider("openai");

        let on_low = request_json_with_reasoning_options(reasoning_request_options(
            &provider,
            "o4-mini",
            &ReasoningConfig::from_user_toggle(true, 1024),
        ));
        assert_eq!(on_low["reasoning_effort"], "low");
        assert_eq!(on_low["max_completion_tokens"], 4000);
        assert!(on_low.get("max_tokens").is_none());
        assert!(on_low.get("reasoning").is_none());
        assert!(on_low.get("thinking").is_none());

        let on_medium = request_json_with_reasoning_options(reasoning_request_options(
            &provider,
            "o4-mini",
            &ReasoningConfig::from_user_toggle(true, 2048),
        ));
        assert_eq!(on_medium["reasoning_effort"], "medium");
        assert_eq!(on_medium["max_completion_tokens"], 4048);

        let on_high = request_json_with_reasoning_options(reasoning_request_options(
            &provider,
            "o4-mini",
            &ReasoningConfig::from_user_toggle(true, 8192),
        ));
        assert_eq!(on_high["reasoning_effort"], "high");
        assert_eq!(on_high["max_completion_tokens"], 10192);

        let off = request_json_with_reasoning_options(reasoning_request_options(
            &provider,
            "gpt-4o",
            &ReasoningConfig::from_user_toggle(false, 2048),
        ));
        assert!(off.get("reasoning_effort").is_none());
        assert!(off.get("reasoning").is_none());
        assert!(off.get("thinking").is_none());
        assert!(off.get("max_tokens").is_none());
        assert!(off.get("max_completion_tokens").is_none());
    }

    #[test]
    fn anthropic_reasoning_schema_for_on_and_off() {
        let provider = test_provider("anthropic");

        let on_clamped = request_json_with_reasoning_options(reasoning_request_options(
            &provider,
            "claude-sonnet-4-5",
            &ReasoningConfig {
                enabled: true,
                budget: 512,
                disable_by_default_on_compatible_providers: true,
            },
        ));
        assert_eq!(on_clamped["thinking"]["type"], "enabled");
        assert_eq!(on_clamped["thinking"]["budget_tokens"], 1024);
        assert_eq!(on_clamped["max_tokens"], 4000);
        assert!(
            on_clamped["max_tokens"].as_u64().unwrap()
                > on_clamped["thinking"]["budget_tokens"].as_u64().unwrap()
        );
        assert!(on_clamped.get("reasoning").is_none());
        assert!(on_clamped.get("reasoning_effort").is_none());
        assert!(on_clamped.get("max_completion_tokens").is_none());

        let on_large = request_json_with_reasoning_options(reasoning_request_options(
            &provider,
            "claude-sonnet-4-5",
            &ReasoningConfig::from_user_toggle(true, 4096),
        ));
        assert_eq!(on_large["thinking"]["type"], "enabled");
        assert_eq!(on_large["thinking"]["budget_tokens"], 4096);
        assert_eq!(on_large["max_tokens"], 6096);

        let off = request_json_with_reasoning_options(reasoning_request_options(
            &provider,
            "claude-sonnet-4-5",
            &ReasoningConfig::from_user_toggle(false, 2048),
        ));
        assert!(off.get("thinking").is_none());
        assert!(off.get("reasoning").is_none());
        assert!(off.get("reasoning_effort").is_none());
        assert!(off.get("max_tokens").is_none());
    }

    #[test]
    fn zai_reasoning_schema_for_on_and_off() {
        let provider = test_provider("zai");

        let on = request_json_with_reasoning_options(reasoning_request_options(
            &provider,
            "glm-4.5",
            &ReasoningConfig::from_user_toggle(true, 2048),
        ));
        assert_eq!(on["thinking"]["type"], "enabled");
        assert!(on["thinking"].get("budget_tokens").is_none());
        assert!(on.get("reasoning").is_none());
        assert!(on.get("reasoning_effort").is_none());
        assert!(on.get("max_tokens").is_none());
        assert!(on.get("max_completion_tokens").is_none());

        let off = request_json_with_reasoning_options(reasoning_request_options(
            &provider,
            "glm-4.5",
            &ReasoningConfig::from_user_toggle(false, 2048),
        ));
        assert_eq!(off["thinking"]["type"], "disabled");
        assert!(off["thinking"].get("budget_tokens").is_none());
        assert!(off.get("reasoning").is_none());
        assert!(off.get("reasoning_effort").is_none());
    }

    #[tokio::test]
    async fn zai_off_400_retries_without_thinking_for_forced_thinking_models() {
        let (base_url, mut requests) = serve_captured_responses(vec![
            mock_response(
                "400 Bad Request",
                "application/json",
                r#"{"error":"thinking cannot be disabled for this model"}"#,
            ),
            mock_response(
                "200 OK",
                "application/json",
                r#"{"choices":[{"message":{"content":"forced thinking answer","reasoning_content":"internal"}}]}"#,
            ),
        ])
        .await;

        let result = send_chat_completion_with_messages_at_base_url(
            &test_provider("zai"),
            "not-a-real-key".to_string(),
            "glm-5.3",
            hello_messages(),
            ReasoningConfig::from_user_toggle(false, 2048),
            &base_url,
        )
        .await
        .unwrap();

        let first = requests.recv().await.unwrap();
        let retry = requests.recv().await.unwrap();

        assert_eq!(result.as_deref(), Some("forced thinking answer"));
        assert_eq!(first.body["thinking"]["type"], "disabled");
        assert!(retry.body.get("thinking").is_none());
        assert!(retry.body.get("reasoning").is_none());
        assert!(retry.body.get("reasoning_effort").is_none());
        assert!(retry.body.get("reasoning_format").is_none());
        assert!(retry.body.get("include_reasoning").is_none());
    }

    #[test]
    fn bedrock_mantle_and_cerebras_reasoning_schema_for_on_and_off() {
        for provider_id in ["bedrock_mantle", "cerebras"] {
            let provider = test_provider(provider_id);
            let on = request_json_with_reasoning_options(reasoning_request_options(
                &provider,
                "reasoning-model",
                &ReasoningConfig::from_user_toggle(true, 2048),
            ));
            assert_eq!(on["reasoning_effort"], "medium");
            assert_eq!(on["max_completion_tokens"], 4048);
            assert!(on.get("max_tokens").is_none());
            assert!(on.get("reasoning").is_none());
            assert!(on.get("thinking").is_none());
        }

        let bedrock_off = request_json_with_reasoning_options(reasoning_request_options(
            &test_provider("bedrock_mantle"),
            "reasoning-model",
            &ReasoningConfig::from_user_toggle(false, 2048),
        ));
        assert!(bedrock_off.get("reasoning_effort").is_none());
        assert!(bedrock_off.get("reasoning").is_none());
        assert!(bedrock_off.get("thinking").is_none());
    }

    #[test]
    fn custom_provider_reasoning_schema_is_symmetric_for_on_and_off() {
        let provider = test_provider("custom");

        let on = request_json_with_reasoning_options(reasoning_request_options(
            &provider,
            "my-model",
            &ReasoningConfig::from_user_toggle(true, 2048),
        ));
        assert_eq!(on["reasoning_effort"], "medium");
        assert_eq!(on["max_completion_tokens"], 4048);
        assert!(on.get("max_tokens").is_none());
        assert!(on.get("reasoning").is_none());
        assert!(on.get("thinking").is_none());

        let off = request_json_with_reasoning_options(reasoning_request_options(
            &provider,
            "my-model",
            &ReasoningConfig::from_user_toggle(false, 2048),
        ));
        assert_eq!(off["reasoning_effort"], "none");
        assert!(off.get("max_tokens").is_none());
        assert!(off.get("max_completion_tokens").is_none());
        assert!(off.get("reasoning").is_none());
        assert!(off.get("thinking").is_none());
    }

    #[test]
    fn groq_qwen38_and_new_reasoning_models_schema_for_on_and_off() {
        let provider = test_provider("groq");

        let qwen38_low = request_json_with_reasoning_options(reasoning_request_options(
            &provider,
            "qwen/qwen3.8-27b",
            &ReasoningConfig::from_user_toggle(true, 1024),
        ));
        assert_eq!(qwen38_low["reasoning_effort"], "low");
        assert_eq!(qwen38_low["reasoning_format"], "parsed");
        assert!(qwen38_low.get("include_reasoning").is_none());
        assert_eq!(qwen38_low["max_completion_tokens"], 4000);
        assert!(qwen38_low.get("max_tokens").is_none());

        let qwen38_high = request_json_with_reasoning_options(reasoning_request_options(
            &provider,
            "qwen/qwen3.8-27b",
            &ReasoningConfig::from_user_toggle(true, 8192),
        ));
        assert_eq!(qwen38_high["reasoning_effort"], "high");
        assert_eq!(qwen38_high["reasoning_format"], "parsed");
        assert!(qwen38_high.get("include_reasoning").is_none());
        assert_eq!(qwen38_high["max_completion_tokens"], 10192);

        let qwen38_off = request_json_with_reasoning_options(reasoning_request_options(
            &provider,
            "qwen/qwen3.8-27b",
            &ReasoningConfig::from_user_toggle(false, 2048),
        ));
        assert_eq!(qwen38_off["reasoning_effort"], "none");
        assert!(qwen38_off.get("reasoning_format").is_none());
        assert!(qwen38_off.get("include_reasoning").is_none());
        assert!(qwen38_off.get("max_completion_tokens").is_none());

        // GPT-OSS models reject reasoning_format and use include_reasoning instead.
        for model in [
            "openai/gpt-oss-20b",
            "openai/gpt-oss-120b",
            "openai/gpt-oss-safeguard-20b",
        ] {
            let on = request_json_with_reasoning_options(reasoning_request_options(
                &provider,
                model,
                &ReasoningConfig::from_user_toggle(true, 2048),
            ));
            assert_eq!(on["reasoning_effort"], "medium", "model={model}");
            assert!(on.get("reasoning_format").is_none(), "model={model}");
            assert_eq!(on["include_reasoning"], false, "model={model}");
            assert_eq!(on["max_completion_tokens"], 4048, "model={model}");

            let off = request_json_with_reasoning_options(reasoning_request_options(
                &provider,
                model,
                &ReasoningConfig::from_user_toggle(false, 2048),
            ));
            assert!(off.get("reasoning_effort").is_none(), "model={model}");
            assert!(off.get("reasoning_format").is_none(), "model={model}");
            assert_eq!(off["include_reasoning"], false, "model={model}");
            assert!(off.get("max_completion_tokens").is_none(), "model={model}");
        }

        // Muse Spark Open supports reasoning_effort (low/medium/high/xhigh) and reasoning_format.
        let muse_on = request_json_with_reasoning_options(reasoning_request_options(
            &provider,
            "meta-models/muse-spark-open",
            &ReasoningConfig::from_user_toggle(true, 2048),
        ));
        assert_eq!(muse_on["reasoning_effort"], "medium");
        assert_eq!(muse_on["reasoning_format"], "parsed");
        assert!(muse_on.get("include_reasoning").is_none());
        assert_eq!(muse_on["max_completion_tokens"], 4048);

        let muse_off = request_json_with_reasoning_options(reasoning_request_options(
            &provider,
            "meta-models/muse-spark-open",
            &ReasoningConfig::from_user_toggle(false, 2048),
        ));
        assert!(muse_off.get("reasoning_effort").is_none());
        assert_eq!(muse_off["reasoning_format"], "parsed");
        assert!(muse_off.get("include_reasoning").is_none());
        assert!(muse_off.get("max_completion_tokens").is_none());

        // MiniMax M2.7 uses interleaved thinking with reasoning_format, without reasoning_effort.
        let minimax_on = request_json_with_reasoning_options(reasoning_request_options(
            &provider,
            "minimaxai/minimax-m2.7",
            &ReasoningConfig::from_user_toggle(true, 2048),
        ));
        assert!(minimax_on.get("reasoning_effort").is_none());
        assert_eq!(minimax_on["reasoning_format"], "parsed");
        assert!(minimax_on.get("include_reasoning").is_none());
        assert_eq!(minimax_on["max_completion_tokens"], 4048);

        let minimax_off = request_json_with_reasoning_options(reasoning_request_options(
            &provider,
            "minimaxai/minimax-m2.7",
            &ReasoningConfig::from_user_toggle(false, 2048),
        ));
        assert!(minimax_off.get("reasoning_effort").is_none());
        assert_eq!(minimax_off["reasoning_format"], "parsed");
        assert!(minimax_off.get("include_reasoning").is_none());
        assert!(minimax_off.get("max_completion_tokens").is_none());
    }

    #[tokio::test]
    async fn groq_gpt_oss_400_retries_without_include_reasoning() {
        let (base_url, mut requests) = serve_captured_responses(vec![
            mock_response(
                "400 Bad Request",
                "application/json",
                r#"{"error":"unsupported include_reasoning"}"#,
            ),
            mock_response(
                "200 OK",
                "application/json",
                r#"{"choices":[{"message":{"content":"gpt-oss retry ok"}}]}"#,
            ),
        ])
        .await;

        let result = send_chat_completion_with_messages_at_base_url(
            &test_provider("groq"),
            "not-a-real-key".to_string(),
            "openai/gpt-oss-20b",
            hello_messages(),
            ReasoningConfig::from_user_toggle(false, 2048),
            &base_url,
        )
        .await
        .unwrap();

        let first = requests.recv().await.unwrap();
        let retry = requests.recv().await.unwrap();

        assert_eq!(result.as_deref(), Some("gpt-oss retry ok"));
        assert_eq!(first.body["include_reasoning"], false);
        assert!(first.body.get("reasoning_format").is_none());
        assert!(first.body.get("reasoning_effort").is_none());
        assert!(retry.body.get("include_reasoning").is_none());
        assert!(retry.body.get("reasoning_format").is_none());
        assert!(retry.body.get("reasoning_effort").is_none());
        assert!(retry.body.get("max_completion_tokens").is_none());
    }

    #[test]
    fn cerebras_reasoning_schema_for_on_and_off() {
        let provider = test_provider("cerebras");

        let on = request_json_with_reasoning_options(reasoning_request_options(
            &provider,
            "qwen-3.8-27b",
            &ReasoningConfig::from_user_toggle(true, 2048),
        ));
        assert_eq!(on["reasoning_effort"], "medium");
        assert_eq!(on["reasoning_format"], "parsed");
        assert_eq!(on["max_completion_tokens"], 4048);
        assert!(on.get("max_tokens").is_none());
        assert!(on.get("reasoning").is_none());
        assert!(on.get("thinking").is_none());

        let off = request_json_with_reasoning_options(reasoning_request_options(
            &provider,
            "qwen-3.8-27b",
            &ReasoningConfig::from_user_toggle(false, 2048),
        ));
        assert_eq!(off["reasoning_effort"], "none");
        assert!(off.get("reasoning_format").is_none());
        assert!(off.get("max_tokens").is_none());
        assert!(off.get("max_completion_tokens").is_none());
        assert!(off.get("reasoning").is_none());
        assert!(off.get("thinking").is_none());
    }

    #[test]
    fn anthropic_models_pagination_url_and_page_parsing() {
        assert_eq!(
            anthropic_models_page_url("https://api.anthropic.com/v1/models", None).unwrap(),
            "https://api.anthropic.com/v1/models?limit=1000"
        );
        assert_eq!(
            anthropic_models_page_url(
                "https://api.anthropic.com/v1/models",
                Some("claude-sonnet-4-5")
            )
            .unwrap(),
            "https://api.anthropic.com/v1/models?limit=1000&after_id=claude-sonnet-4-5"
        );

        let page_with_more = parse_models_page(&serde_json::json!({
            "data": [{"id": "claude-1"}, {"id": "claude-2"}],
            "has_more": true,
            "last_id": "claude-2"
        }));
        assert_eq!(page_with_more.models, vec!["claude-1", "claude-2"]);
        assert_eq!(page_with_more.next_after_id.as_deref(), Some("claude-2"));

        let final_page = parse_models_page(&serde_json::json!({
            "data": [{"id": "claude-3"}],
            "has_more": false,
            "last_id": "claude-3"
        }));
        assert_eq!(final_page.models, vec!["claude-3"]);
        assert_eq!(final_page.next_after_id, None);
    }

    #[tokio::test]
    async fn anthropic_fetch_models_follows_cursor_pagination_and_deduplicates() {
        let (base_url, mut requests) = serve_get_responses(vec![
            (
                "200 OK",
                r#"{"data":[{"id":"claude-1"},{"id":"claude-2"}],"has_more":true,"last_id":"claude-2"}"#
                    .to_string(),
            ),
            (
                "200 OK",
                r#"{"data":[{"id":"claude-2"},{"id":"claude-3"}],"has_more":true,"last_id":"claude-3"}"#
                    .to_string(),
            ),
            (
                "200 OK",
                r#"{"data":[{"id":"claude-4"}],"has_more":false,"last_id":"claude-4"}"#
                    .to_string(),
            ),
        ])
        .await;

        let models = fetch_models_at_base_url(
            &test_provider("anthropic"),
            "not-a-real-key".to_string(),
            &base_url,
        )
        .await
        .unwrap();

        assert_eq!(models, vec!["claude-1", "claude-2", "claude-3", "claude-4"]);
        assert_eq!(
            requests.recv().await.unwrap(),
            "GET /models?limit=1000 HTTP/1.1"
        );
        assert_eq!(
            requests.recv().await.unwrap(),
            "GET /models?limit=1000&after_id=claude-2 HTTP/1.1"
        );
        assert_eq!(
            requests.recv().await.unwrap(),
            "GET /models?limit=1000&after_id=claude-3 HTTP/1.1"
        );
        assert!(requests.try_recv().is_err());

        // Repeated cursor guard stops immediately without looping forever.
        let (repeat_url, mut repeat_requests) = serve_get_responses(vec![
            (
                "200 OK",
                r#"{"data":[{"id":"claude-a"}],"has_more":true,"last_id":"claude-a"}"#.to_string(),
            ),
            (
                "200 OK",
                r#"{"data":[{"id":"claude-b"}],"has_more":true,"last_id":"claude-a"}"#.to_string(),
            ),
        ])
        .await;

        let repeated = fetch_models_at_base_url(
            &test_provider("anthropic"),
            "not-a-real-key".to_string(),
            &repeat_url,
        )
        .await
        .unwrap();
        assert_eq!(repeated, vec!["claude-a", "claude-b"]);
        assert_eq!(
            repeat_requests.recv().await.unwrap(),
            "GET /models?limit=1000 HTTP/1.1"
        );
        assert_eq!(
            repeat_requests.recv().await.unwrap(),
            "GET /models?limit=1000&after_id=claude-a HTTP/1.1"
        );
        assert!(repeat_requests.try_recv().is_err());
    }
    /// Mock provider with a fixed set of accepted reasoning requests. The
    /// label is the `reasoning.effort` value, "-" when the key is absent, and
    /// "on" for any other reasoning object. Everything else answers 400
    /// "Reasoning is mandatory...". Records (reasoning object, stream).
    async fn serve_effort_mock(
        accepted: &'static [&'static str],
    ) -> (
        String,
        std::sync::Arc<std::sync::Mutex<Vec<(serde_json::Value, bool)>>>,
    ) {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let seen = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let seen_task = seen.clone();
        tokio::spawn(async move {
            loop {
                let Ok((mut stream, _)) = listener.accept().await else {
                    break;
                };
                let seen = seen_task.clone();
                tokio::spawn(async move {
                    let request = read_captured_json_request(&mut stream).await;
                    let reasoning = request
                        .body
                        .get("reasoning")
                        .cloned()
                        .unwrap_or(serde_json::Value::Null);
                    let label = match reasoning.get("effort").and_then(|v| v.as_str()) {
                        Some(effort) => effort,
                        None if reasoning.is_null() => "-",
                        None => "on",
                    };
                    let streaming = request.body["stream"] == true;
                    seen.lock().unwrap().push((reasoning.clone(), streaming));
                    let (status, content_type, body) = if !accepted.contains(&label) {
                        (
                            "400 Bad Request",
                            "application/json",
                            r#"{"error":{"message":"Reasoning is mandatory for this endpoint and cannot be disabled.","code":400}}"#.to_string(),
                        )
                    } else if streaming {
                        (
                            "200 OK",
                            "text/event-stream",
                            "data: {\"choices\":[{\"delta\":{\"content\":\"ok\"}}]}\n\ndata: [DONE]\n\n".to_string(),
                        )
                    } else {
                        (
                            "200 OK",
                            "application/json",
                            r#"{"choices":[{"message":{"content":"ok"}}]}"#.to_string(),
                        )
                    };
                    let response = format!(
                        "HTTP/1.1 {status}\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                        body.len()
                    );
                    let _ = stream.write_all(response.as_bytes()).await;
                    let _ = stream.shutdown().await;
                });
            }
        });
        (format!("http://{address}"), seen)
    }

    type EffortLog = std::sync::Arc<std::sync::Mutex<Vec<(serde_json::Value, bool)>>>;

    /// Request log reduced to (label, stream) pairs.
    fn labels(seen: &EffortLog) -> Vec<(String, bool)> {
        seen.lock()
            .unwrap()
            .iter()
            .map(|(reasoning, streaming)| {
                let label = match reasoning.get("effort").and_then(|v| v.as_str()) {
                    Some(effort) => effort.to_string(),
                    None if reasoning.is_null() => "-".to_string(),
                    None => "on".to_string(),
                };
                (label, *streaming)
            })
            .collect()
    }

    fn expected(items: &[(&str, bool)]) -> Vec<(String, bool)> {
        items.iter().map(|(l, s)| (l.to_string(), *s)).collect()
    }

    fn off_reasoning() -> ReasoningConfig {
        ReasoningConfig::from_user_toggle(false, 2048)
    }

    fn catalog_entry(mandatory: bool, efforts: &[&str]) -> ModelReasoningMetadata {
        ModelReasoningMetadata {
            mandatory,
            supported_efforts: efforts.iter().map(|e| e.to_string()).collect(),
            default_effort: None,
        }
    }

    async fn send_at(
        provider: &PostProcessProvider,
        model: &str,
        reasoning: ReasoningConfig,
        base_url: &str,
    ) -> Option<String> {
        send_chat_completion_with_messages_at_base_url(
            provider,
            "not-a-real-key".to_string(),
            model,
            hello_messages(),
            reasoning,
            base_url,
        )
        .await
        .unwrap()
    }

    #[test]
    fn models_page_collects_reasoning_metadata_and_skips_malformed_entries() {
        let page = parse_models_page(&serde_json::json!({"data": [
            {"id": "google/gemini-3.5-flash",
             "reasoning": {"mandatory": true, "supported_efforts": ["high", "minimal"]}},
            {"id": "qwen/qwen3", "reasoning": {"mandatory": false}},
            {"id": "plain/model"},
            {"id": "broken/model", "reasoning": "yes"}
        ]}));
        assert_eq!(page.models.len(), 4);
        assert!(page.reasoning["google/gemini-3.5-flash"].mandatory);
        assert!(!page.reasoning["qwen/qwen3"].mandatory);
        assert!(!page.reasoning.contains_key("plain/model"));
        assert!(!page.reasoning.contains_key("broken/model"));
    }

    #[tokio::test]
    async fn fetching_openrouter_models_fills_the_reasoning_catalog() {
        let body = r#"{"data":[{"id":"google/gemini-3.5-flash","reasoning":{"mandatory":true,"supported_efforts":["low","minimal"]}}]}"#;
        let (base_url, _requests) = serve_get_responses(vec![("200 OK", body.to_string())]).await;
        let models = fetch_models_at_base_url(
            &test_provider("openrouter"),
            "not-a-real-key".to_string(),
            &base_url,
        )
        .await
        .unwrap();
        assert_eq!(models, vec!["google/gemini-3.5-flash"]);
        let metadata = llm_reasoning::model_metadata(&base_url, "google/gemini-3.5-flash").unwrap();
        assert!(metadata.mandatory);
        assert!(llm_reasoning::catalog_is_fresh(&base_url));
    }

    #[tokio::test]
    async fn off_walks_none_minimal_low_and_remembers_the_first_level_that_works() {
        let provider = test_provider("openrouter");
        for (accepted, model, first, later) in [
            (
                &["minimal"][..],
                "ladder/minimal",
                vec!["none", "minimal"],
                vec!["minimal"],
            ),
            (
                &["low"][..],
                "ladder/low",
                vec!["none", "minimal", "low"],
                vec!["low"],
            ),
            (
                &["-"][..],
                "ladder/omit",
                vec!["none", "minimal", "low", "-"],
                vec!["-"],
            ),
        ] {
            let (base_url, seen) = serve_effort_mock(accepted).await;
            assert_eq!(
                send_at(&provider, model, off_reasoning(), &base_url).await.as_deref(),
                Some("ok")
            );
            assert_eq!(
                labels(&seen),
                first.iter().map(|l| (l.to_string(), false)).collect::<Vec<_>>()
            );
            seen.lock().unwrap().clear();
            send_at(&provider, model, off_reasoning(), &base_url).await;
            assert_eq!(
                labels(&seen),
                later.iter().map(|l| (l.to_string(), false)).collect::<Vec<_>>()
            );
        }
    }

    #[tokio::test]
    async fn a_model_that_accepts_none_is_asked_once() {
        let (base_url, seen) = serve_effort_mock(&["none"]).await;
        let provider = test_provider("openrouter");
        send_at(&provider, "ladder/optional", off_reasoning(), &base_url).await;
        assert_eq!(labels(&seen), expected(&[("none", false)]));
        let key = llm_reasoning::learned_key("openrouter", &base_url, "ladder/optional");
        assert!(llm_reasoning::learned_mode(&key).is_none());
    }

    #[tokio::test]
    async fn streaming_walks_the_same_ladder_and_shares_the_result_with_regular_requests() {
        let (base_url, seen) = serve_effort_mock(&["low"]).await;
        let provider = test_provider("openrouter");
        let model = "ladder/shared";
        let (result, pieces) = stream_at(&provider, model, off_reasoning(), &base_url).await;
        assert_eq!(result.unwrap().content.as_deref(), Some("ok"));
        assert_eq!(pieces, vec!["ok"]);
        send_at(&provider, model, off_reasoning(), &base_url).await;
        let (result, _) = stream_at(&provider, model, off_reasoning(), &base_url).await;
        result.unwrap();
        assert_eq!(
            labels(&seen),
            expected(&[
                ("none", true),
                ("minimal", true),
                ("low", true),
                ("low", false),
                ("low", true),
            ])
        );
    }

    #[tokio::test]
    async fn catalog_metadata_picks_the_lowest_allowed_level_without_probing() {
        let provider = test_provider("openrouter");
        for (efforts, accepted, model, level) in [
            (
                &["low", "medium", "high", "minimal"][..],
                &["minimal"][..],
                "google/gemini-3.5-flash",
                "minimal",
            ),
            (
                &["high", "low", "medium"][..],
                &["low"][..],
                "google/gemini-3.7-flash",
                "low",
            ),
        ] {
            let (base_url, seen) = serve_effort_mock(accepted).await;
            let mut models = HashMap::new();
            models.insert(model.to_string(), catalog_entry(true, efforts));
            llm_reasoning::store_catalog(&base_url, models);
            send_at(&provider, model, off_reasoning(), &base_url).await;
            let log = seen.lock().unwrap().clone();
            assert_eq!(
                log,
                vec![(serde_json::json!({"effort": level, "exclude": true}), false)]
            );
            let key = llm_reasoning::learned_key("openrouter", &base_url, model);
            assert!(llm_reasoning::learned_mode(&key).is_none());
        }
    }

    #[tokio::test]
    async fn optional_catalog_entry_sends_none_with_exclude() {
        let (base_url, seen) = serve_effort_mock(&["none"]).await;
        let provider = test_provider("openrouter");
        let mut models = HashMap::new();
        models.insert("qwen/qwen3-next".to_string(), catalog_entry(false, &["low", "high"]));
        llm_reasoning::store_catalog(&base_url, models);
        send_at(&provider, "qwen/qwen3-next", off_reasoning(), &base_url).await;
        assert_eq!(
            seen.lock().unwrap().clone(),
            vec![(serde_json::json!({"effort": "none", "exclude": true}), false)]
        );
    }

    #[tokio::test]
    async fn contradicting_catalog_falls_through_to_omit_and_is_learned() {
        let (base_url, seen) = serve_effort_mock(&["-"]).await;
        let provider = test_provider("openrouter");
        let model = "ladder/contradiction";
        let mut models = HashMap::new();
        models.insert(model.to_string(), catalog_entry(true, &["low"]));
        llm_reasoning::store_catalog(&base_url, models);
        send_at(&provider, model, off_reasoning(), &base_url).await;
        assert_eq!(labels(&seen), expected(&[("low", false), ("-", false)]));
        let key = llm_reasoning::learned_key("openrouter", &base_url, model);
        assert_eq!(llm_reasoning::learned_mode(&key).unwrap().mode, OffMode::Omit);
    }

    #[tokio::test]
    async fn unrelated_failures_stop_at_once_and_learn_nothing() {
        let provider = test_provider("openrouter");
        for (status, body) in [
            ("400 Bad Request", r#"{"error":{"message":"API key not valid. Please pass a valid API key."}}"#),
            ("400 Bad Request", r#"{"error":"messages must not be empty"}"#),
            ("429 Too Many Requests", r#"{"error":"slow down"}"#),
            ("500 Internal Server Error", r#"{"error":"boom"}"#),
        ] {
            let (base_url, mut requests) =
                serve_captured_responses(vec![mock_response(status, "application/json", body)]).await;
            let result = send_chat_completion_with_messages_at_base_url(
                &provider,
                "not-a-real-key".to_string(),
                "ladder/unrelated",
                hello_messages(),
                off_reasoning(),
                &base_url,
            )
            .await;
            assert!(result.is_err(), "{status} {body}");
            assert!(requests.recv().await.is_some());
            assert!(requests.try_recv().is_err());
            let key = llm_reasoning::learned_key("openrouter", &base_url, "ladder/unrelated");
            assert!(llm_reasoning::learned_mode(&key).is_none());
        }
    }

    #[tokio::test]
    async fn when_nothing_works_the_error_is_returned_and_nothing_is_learned() {
        let (base_url, seen) = serve_effort_mock(&[]).await;
        let provider = test_provider("openrouter");
        let result = send_chat_completion_with_messages_at_base_url(
            &provider,
            "not-a-real-key".to_string(),
            "ladder/all-fail",
            hello_messages(),
            off_reasoning(),
            &base_url,
        )
        .await;
        assert!(result.is_err());
        assert_eq!(
            labels(&seen),
            expected(&[("none", false), ("minimal", false), ("low", false), ("-", false)])
        );
        let key = llm_reasoning::learned_key("openrouter", &base_url, "ladder/all-fail");
        assert!(llm_reasoning::learned_mode(&key).is_none());
    }

    #[tokio::test]
    async fn learned_modes_are_separate_per_endpoint_and_model() {
        let (first_url, first_seen) = serve_effort_mock(&["low"]).await;
        let (second_url, second_seen) = serve_effort_mock(&["none"]).await;
        let provider = test_provider("openrouter");
        send_at(&provider, "ladder/separate", off_reasoning(), &first_url).await;
        send_at(&provider, "ladder/separate", off_reasoning(), &second_url).await;
        send_at(&provider, "ladder/other-model", off_reasoning(), &first_url).await;
        assert_eq!(labels(&second_seen), expected(&[("none", false)]));
        assert_eq!(
            labels(&first_seen),
            expected(&[
                ("none", false),
                ("minimal", false),
                ("low", false),
                ("none", false),
                ("minimal", false),
                ("low", false),
            ])
        );
    }

    #[tokio::test]
    async fn enabled_reasoning_still_sends_controls_after_a_learned_level() {
        let (base_url, seen) = serve_effort_mock(&["-", "on"]).await;
        let provider = test_provider("openrouter");
        let model = "ladder/enabled-after-off";
        send_at(&provider, model, off_reasoning(), &base_url).await;
        let on = ReasoningConfig::from_user_toggle(true, 2048);
        send_at(&provider, model, on, &base_url).await;
        assert_eq!(
            labels(&seen),
            expected(&[
                ("none", false),
                ("minimal", false),
                ("low", false),
                ("-", false),
                ("on", false),
            ])
        );
    }

    #[tokio::test]
    async fn a_rejected_stream_falls_back_to_the_reasoning_level_already_found() {
        let answer = r#"{"choices":[{"message":{"content":"whole"}}]}"#;
        let (base_url, mut requests) = serve_captured_responses(vec![
            mock_response(
                "400 Bad Request",
                "application/json",
                r#"{"error":"Reasoning is mandatory"}"#,
            ),
            mock_response(
                "400 Bad Request",
                "application/json",
                r#"{"error":"stream not supported"}"#,
            ),
            mock_response("200 OK", "application/json", answer),
        ])
        .await;
        let (result, pieces) = stream_at(
            &test_provider("openrouter"),
            "ladder/stream-resume",
            off_reasoning(),
            &base_url,
        )
        .await;
        assert_eq!(result.unwrap().content.as_deref(), Some("whole"));
        assert_eq!(pieces, vec!["whole"]);
        let first = requests.recv().await.unwrap();
        let second = requests.recv().await.unwrap();
        let third = requests.recv().await.unwrap();
        assert_eq!(first.body["reasoning"]["effort"], "none");
        assert_eq!(second.body["reasoning"]["effort"], "minimal");
        assert_eq!(second.body["stream"], true);
        assert_eq!(third.body["reasoning"]["effort"], "minimal");
        assert_eq!(third.body["stream"], false);
        assert!(requests.try_recv().is_err());
    }

    #[tokio::test]
    async fn connection_test_verifies_endpoint_and_uses_provider_token_cap() {
        let answer = r#"{"choices":[{"message":{"content":"OK"}}]}"#;
        let (base_url, mut requests) = serve_captured_responses(vec![
            mock_response("200 OK", "application/json", answer),
            mock_response("200 OK", "application/json", answer),
        ])
        .await;

        let openai = test_provider("openai");
        let outcome = test_chat_completion_at_base_url(
            &openai,
            "sk-test-key".to_string(),
            "gpt-4o-mini",
            &base_url,
            Duration::from_secs(5),
        )
        .await
        .unwrap();
        assert_eq!(outcome.model, "gpt-4o-mini");

        let first = requests.recv().await.unwrap();
        assert_eq!(first.request_line, "POST /chat/completions HTTP/1.1");
        assert_eq!(first.body["model"], "gpt-4o-mini");
        assert_eq!(first.body["stream"], false);
        assert_eq!(first.body["max_completion_tokens"], CONNECTION_TEST_MAX_TOKENS);
        assert!(first.body.get("max_tokens").is_none());

        let anthropic = test_provider("anthropic");
        test_chat_completion_at_base_url(
            &anthropic,
            "sk-ant-test".to_string(),
            "claude-sonnet-4-5",
            &base_url,
            Duration::from_secs(5),
        )
        .await
        .unwrap();

        let second = requests.recv().await.unwrap();
        assert_eq!(second.body["max_tokens"], CONNECTION_TEST_MAX_TOKENS);
        assert!(second.body.get("max_completion_tokens").is_none());
    }

    #[tokio::test]
    async fn connection_test_retries_with_the_other_token_cap_when_rejected() {
        let answer = r#"{"choices":[{"message":{"content":"OK"}}]}"#;
        let (base_url, mut requests) = serve_captured_responses(vec![
            mock_response(
                "400 Bad Request",
                "application/json",
                r#"{"error":{"message":"Unsupported parameter: max_completion_tokens"}}"#,
            ),
            mock_response("200 OK", "application/json", answer),
        ])
        .await;

        let provider = test_provider("openai");
        let outcome = test_chat_completion_at_base_url(
            &provider,
            "sk-test-key".to_string(),
            "legacy-model",
            &base_url,
            Duration::from_secs(5),
        )
        .await
        .unwrap();
        assert_eq!(outcome.model, "legacy-model");

        let first = requests.recv().await.unwrap();
        let second = requests.recv().await.unwrap();
        assert_eq!(first.body["max_completion_tokens"], CONNECTION_TEST_MAX_TOKENS);
        assert!(second.body.get("max_completion_tokens").is_none());
        assert_eq!(second.body["max_tokens"], CONNECTION_TEST_MAX_TOKENS);
    }

    #[tokio::test]
    async fn connection_test_stops_when_both_token_caps_are_rejected() {
        let rejection = r#"{"error":{"message":"Unsupported parameter: max_tokens"}}"#;
        let (base_url, mut requests) = serve_captured_responses(vec![
            mock_response("400 Bad Request", "application/json", rejection),
            mock_response("400 Bad Request", "application/json", rejection),
        ])
        .await;

        let failure = test_chat_completion_at_base_url(
            &test_provider("openai"),
            "sk-test-key".to_string(),
            "strict-model",
            &base_url,
            Duration::from_secs(5),
        )
        .await
        .unwrap_err();
        assert_eq!(failure.kind, ConnectionTestErrorKind::ProviderError);
        assert!(failure.message.contains("is reachable"));
        for _ in 0..2 {
            let body = requests.recv().await.unwrap().body;
            assert!(body.get("max_tokens").is_some() || body.get("max_completion_tokens").is_some());
        }
    }

    #[test]
    fn classify_http_status_error_reports_blocked_redirects() {
        let (kind, message) =
            classify_http_status_error(reqwest::StatusCode::FOUND, b"", "sk-secret");
        assert_eq!(kind, ConnectionTestErrorKind::Network);
        assert!(message.contains("redirected"));
    }

    #[tokio::test]
    async fn connection_test_rejects_non_json_200_and_classifies_http_errors() {
        let (base_url, _requests) = serve_captured_responses(vec![
            mock_response("200 OK", "text/html", "<html>not an api</html>"),
            mock_response(
                "401 Unauthorized",
                "application/json",
                r#"{"error":{"message":"Invalid API key: sk-secret-999"}}"#,
            ),
            mock_response(
                "404 Not Found",
                "application/json",
                r#"{"error":{"message":"The model 'missing-model' does not exist"}}"#,
            ),
            mock_response(
                "429 Too Many Requests",
                "application/json",
                r#"{"error":{"message":"You exceeded your current quota","code":"insufficient_quota"}}"#,
            ),
        ])
        .await;

        let provider = test_provider("openai");
        let html_err = test_chat_completion_at_base_url(
            &provider,
            "sk-secret-999".to_string(),
            "gpt-4o-mini",
            &base_url,
            Duration::from_secs(5),
        )
        .await
        .unwrap_err();
        assert_eq!(html_err.kind, ConnectionTestErrorKind::ProviderError);
        assert!(html_err.message.contains("unexpected response"));

        let auth_err = test_chat_completion_at_base_url(
            &provider,
            "sk-secret-999".to_string(),
            "gpt-4o-mini",
            &base_url,
            Duration::from_secs(5),
        )
        .await
        .unwrap_err();
        assert_eq!(auth_err.kind, ConnectionTestErrorKind::Auth);
        assert!(!auth_err.message.contains("sk-secret-999"));
        assert!(auth_err.message.contains("HTTP 401"));

        let not_found_err = test_chat_completion_at_base_url(
            &provider,
            "sk-secret-999".to_string(),
            "missing-model",
            &base_url,
            Duration::from_secs(5),
        )
        .await
        .unwrap_err();
        assert_eq!(not_found_err.kind, ConnectionTestErrorKind::NotFound);
        assert!(not_found_err.message.contains("missing-model"));

        let quota_err = test_chat_completion_at_base_url(
            &provider,
            "sk-secret-999".to_string(),
            "gpt-4o-mini",
            &base_url,
            Duration::from_secs(5),
        )
        .await
        .unwrap_err();
        assert_eq!(quota_err.kind, ConnectionTestErrorKind::RateLimited);
        assert!(quota_err.message.contains("Quota or billing limit reached"));
    }

    #[tokio::test]
    async fn connection_test_times_out_within_budget() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let _server = tokio::spawn(async move {
            if let Ok((_stream, _)) = listener.accept().await {
                tokio::time::sleep(Duration::from_secs(5)).await;
            }
        });

        let provider = test_provider("custom");
        let failure = test_chat_completion_at_base_url(
            &provider,
            String::new(),
            "local-model",
            &format!("http://{address}"),
            Duration::from_millis(120),
        )
        .await
        .unwrap_err();
        assert_eq!(failure.kind, ConnectionTestErrorKind::Timeout);
        assert!(failure.message.contains("No answer within"));
    }

    #[test]
    fn connection_error_prefix_does_not_expose_a_partial_key() {
        let key = "PRIVATE-synthetic-key";
        let body = format!("{}{key}", "x".repeat(1980));
        let (_, message) = classify_http_status_error(
            reqwest::StatusCode::UNAUTHORIZED,
            body.as_bytes(),
            key,
        );
        assert!(message.contains("HTTP 401"));
        assert!(message.contains("[redacted"));
        assert!(!message.contains("PRIVATE"));
    }

    #[test]
    fn classify_http_status_error_maps_400_bad_model_to_not_found() {
        let (kind, message) = classify_http_status_error(
            reqwest::StatusCode::BAD_REQUEST,
            br#"{"error":{"message":"Model 'gpt-bad' does not exist"}}"#,
            "sk-secret",
        );
        assert_eq!(kind, ConnectionTestErrorKind::NotFound);
        assert!(message.contains("gpt-bad"));
    }
}

#[cfg(test)]
#[path = "llm_client_openrouter_tests.rs"]
mod openrouter_paid_tests;

#[cfg(test)]
#[path = "llm_client_warmup_tests.rs"]
mod warmup_tests;
