use super::model_capabilities::{
    CapabilityProbe, CapabilityProber, Compatibility, GgufHeaderProber,
};
use crate::settings::{get_settings, write_settings};
use anyhow::Result;
use flate2::read::GzDecoder;
use futures_util::StreamExt;
use hf_hub::api::tokio::{ApiBuilder, ApiError, Progress};
use hf_hub::{Cache, Repo, RepoType};
use log::{debug, info, warn};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use specta::Type;
use std::collections::{HashMap, HashSet};
use std::fs;
use std::fs::File;
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use tar::Archive;
use tauri::{AppHandle, Emitter, Manager};
use tokio_util::sync::CancellationToken;

#[derive(Debug, Clone, Serialize, Deserialize, Type)]
pub enum EngineType {
    TranscribeCpp,
    /// Legacy catalog/settings tag. Runtime loading is routed through
    /// transcribe.cpp so existing Whisper `.bin` models avoid whisper-rs.
    Whisper,
    Parakeet,
    Moonshine,
    MoonshineStreaming,
    SenseVoice,
    GigaAM,
    Canary,
    Cohere,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum NativeStreamingLatencyKind {
    ParakeetBuffered,
    #[serde(rename = "nemotron_3_5_cache_aware")]
    Nemotron35CacheAware,
    NemotronSpeechCacheAware,
}

pub fn native_streaming_latency_kind(hint: &str) -> Option<NativeStreamingLatencyKind> {
    let hint = hint.to_ascii_lowercase();
    if hint.contains("parakeet-unified") {
        Some(NativeStreamingLatencyKind::ParakeetBuffered)
    } else if hint.contains("nemotron-3.5-asr-streaming") {
        Some(NativeStreamingLatencyKind::Nemotron35CacheAware)
    } else if hint.contains("nemotron-speech-streaming") {
        Some(NativeStreamingLatencyKind::NemotronSpeechCacheAware)
    } else {
        None
    }
}

const HF_SOURCE_PREFIX: &str = "hf://";
const DOWNLOAD_CONNECT_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(15);
const DOWNLOAD_STALL_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(60);
const HF_DOWNLOAD_ATTEMPTS: usize = 3;
const HF_WATCHDOG_POLL_INTERVAL: std::time::Duration = std::time::Duration::from_secs(5);
const HF_CANCEL_GRACE_PERIOD: std::time::Duration = std::time::Duration::from_millis(250);

struct CancellationAwareReader<R> {
    inner: R,
    cancel_token: CancellationToken,
}

impl<R: Read> Read for CancellationAwareReader<R> {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        if self.cancel_token.is_cancelled() {
            return Err(io::Error::new(
                // Read helpers retry Interrupted indefinitely. Cancellation
                // is terminal and must unwind decompression and extraction.
                io::ErrorKind::Other,
                "model operation cancelled",
            ));
        }
        self.inner.read(buffer)
    }
}

fn hf_source_url(repo_id: &str, revision: &str, filename: &str) -> String {
    format!("{HF_SOURCE_PREFIX}{repo_id}|{revision}|{filename}")
}

fn parse_hf_source_url(url: &str) -> Option<(String, String, String)> {
    let value = url.strip_prefix(HF_SOURCE_PREFIX)?;
    let mut parts = value.splitn(3, '|');
    let repo_id = parts.next()?.to_string();
    let revision = parts.next()?.to_string();
    let filename = parts.next()?.to_string();
    Some((repo_id, revision, filename))
}

fn model_hf_source(model: &ModelInfo) -> Option<(String, String, String)> {
    model.url.as_deref().and_then(parse_hf_source_url)
}

/// Only catalog files have mirrors, and a mirror download lands in the models
/// dir under the catalog filename. A same-named file there next to any other
/// Hugging Face model belongs to a custom model, not to it.
fn hf_file_has_local_mirror(repo_id: &str, filename: &str) -> bool {
    crate::catalog::file_in_catalog(filename, Some(repo_id)).is_some()
}

/// Whether the model's files can live in the models dir: every model not from
/// Hugging Face, and catalog files mirrored there.
fn uses_models_dir(model: &ModelInfo) -> bool {
    model_hf_source(model).is_none_or(|(repo_id, _, filename)| hf_file_has_local_mirror(&repo_id, &filename))
}

/// Active cache first; portable upgrades can borrow their previous shared cache.
/// Downloads and deletion continue to operate only on the active cache.
fn hf_caches() -> Vec<Cache> {
    let current = Cache::from_env();
    let mut caches = vec![current.clone()];
    if crate::portable::data_dir().is_some() {
        let legacy = crate::portable::previous_hf_home()
            .map(|home| Cache::new(home.join("hub")))
            .unwrap_or_default();
        if legacy.path() != current.path() {
            caches.push(legacy);
        }
    }
    caches
}

fn hf_cached_path(repo_id: &str, revision: &str, filename: &str) -> Option<PathBuf> {
    hf_cached_path_in(&hf_caches(), repo_id, revision, filename)
}

/// Reuse an existing file regardless of which revision originally downloaded it.
fn hf_cached_path_in(
    caches: &[Cache],
    repo_id: &str,
    revision: &str,
    filename: &str,
) -> Option<PathBuf> {
    hf_cached_paths_in(caches, repo_id, revision, filename)
        .into_iter()
        .find(|path| path.is_file())
}

/// Snapshot directories in lookup order: the active cache first, even when
/// only the legacy cache has the pin, then the pin, main and other snapshots.
fn hf_snapshot_paths(caches: &[Cache], repo_id: &str, revision: &str) -> Vec<PathBuf> {
    let mut snapshots = Vec::new();
    for (cache_index, cache) in caches.iter().enumerate() {
        let repo_dir = cache
            .path()
            .join(Repo::new(repo_id.to_string(), RepoType::Model).folder_name());
        let root = repo_dir.join("snapshots");
        let refs = repo_dir.join("refs");
        let read_ref = |name: &str| {
            fs::read_to_string(refs.join(name))
                .ok()
                .map(|s| s.trim().to_string())
        };
        let pin = read_ref(revision).unwrap_or_else(|| revision.to_string());
        let main = read_ref("main");
        // Known refs still work when directory listing is unavailable.
        let mut paths = vec![root.join(&pin), root.join(revision)];
        if let Some(main) = &main {
            paths.push(root.join(main));
        }
        match fs::read_dir(&root) {
            Ok(entries) => paths.extend(entries.flatten().map(|e| e.path())),
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            Err(e) => warn!("Couldn't list HF snapshots at {:?}: {}", root, e),
        }
        for path in paths.into_iter().filter(|path| path.is_dir()) {
            let Some(commit) = path.file_name().and_then(|name| name.to_str()) else {
                continue;
            };
            let rank = if commit == revision || commit == pin {
                0
            } else if main.as_deref() == Some(commit) {
                1
            } else {
                2
            };
            snapshots.push((cache_index, rank, path));
        }
    }
    snapshots.sort();
    snapshots.dedup();
    snapshots.into_iter().map(|(_, _, path)| path).collect()
}

/// Every cached copy of a file, dangling pointers included.
fn hf_cached_paths_in(
    caches: &[Cache],
    repo_id: &str,
    revision: &str,
    filename: &str,
) -> Vec<PathBuf> {
    hf_snapshot_paths(caches, repo_id, revision)
        .into_iter()
        .map(|snapshot| snapshot.join(filename))
        .filter(|path| path.is_file() || path.is_symlink())
        .collect()
}

/// `fs::remove_file` where an already missing file counts as nothing removed.
fn remove_file_if_present(path: &Path) -> io::Result<bool> {
    match fs::remove_file(path) {
        Ok(()) => Ok(true),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(false),
        // Name the file: a delete can stop partway through several copies.
        Err(e) => Err(io::Error::new(
            e.kind(),
            format!("couldn't remove {}: {}", path.display(), e),
        )),
    }
}

/// The `models--org--name` dir a cached file lives in.
fn hf_repo_dir(cached_file: &Path) -> Option<PathBuf> {
    cached_file
        .ancestors()
        .find(|dir| {
            dir.file_name()
                .and_then(|n| n.to_str())
                .is_some_and(|n| n.starts_with("models--"))
        })
        .map(Path::to_path_buf)
}

/// The blob a snapshot pointer owns, if it may be deleted along with it:
/// `None` for plain files (on Windows hf-hub's symlink fallback renames the
/// blob into the snapshot), dangling pointers (copies at other pins can share
/// a blob that's already gone), targets outside the repo's `blobs/`, and blobs
/// another filename still references.
fn unshared_blob(pointer: &Path, deleting: &HashSet<PathBuf>) -> io::Result<Option<PathBuf>> {
    let is_symlink = fs::symlink_metadata(pointer)
        .map(|m| m.file_type().is_symlink())
        .unwrap_or(false);
    let Some(repo_dir) = hf_repo_dir(pointer).filter(|_| is_symlink) else {
        return Ok(None);
    };
    let blob = match fs::canonicalize(pointer) {
        Ok(blob) => blob,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e),
    };
    // Only delete actual HF blobs, not arbitrary symlink targets.
    let blobs = match fs::canonicalize(repo_dir.join("blobs")) {
        Ok(blobs) => blobs,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e),
    };
    if blob.parent() != Some(blobs.as_path())
        || blob_is_shared(&repo_dir.join("snapshots"), &blob, deleting)?
    {
        return Ok(None);
    }
    Ok(Some(blob))
}

/// Preserve blobs referenced by another filename, including files in subfolders.
/// Listing errors are returned rather than guessing that a blob is unshared.
fn blob_is_shared(dir: &Path, blob: &Path, deleting: &HashSet<PathBuf>) -> io::Result<bool> {
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        let path = entry.path();
        if deleting.contains(&path) {
            continue;
        }
        let kind = entry.file_type()?;
        if kind.is_dir() {
            if blob_is_shared(&path, blob, deleting)? {
                return Ok(true);
            }
        } else if kind.is_symlink() {
            match fs::canonicalize(&path) {
                Ok(target) if target == blob => return Ok(true),
                Ok(_) => {}
                Err(e) if e.kind() == io::ErrorKind::NotFound => {}
                Err(e) => return Err(e),
            }
        }
    }
    Ok(false)
}

/// Remove these cached copies of one file, with each blob no other file uses.
/// Entries are removed without following their symlinks.
fn remove_hf_cached_copies(pointers: &[PathBuf]) -> io::Result<bool> {
    let deleting: HashSet<PathBuf> = pointers.iter().cloned().collect();
    let mut deleted = false;
    for pointer in pointers {
        // The blob goes first: if it can't be removed, the pointer still
        // marks the model as downloaded, which stays true.
        match unshared_blob(pointer, &deleting) {
            Ok(Some(blob)) => {
                info!("Deleting HF cache blob at: {:?}", blob);
                deleted |= remove_file_if_present(&blob)?;
            }
            Ok(None) => {}
            // Can't tell which blob it is or whether it's shared (e.g.
            // canonicalize is unsupported on some Windows volumes): keep
            // the blob rather than fail the delete or guess. At worst
            // its space stays used.
            Err(e) => warn!("Keeping HF cache blob for {:?}: {}", pointer, e),
        }
        info!("Deleting HF cached model entry at: {:?}", pointer);
        deleted |= remove_file_if_present(pointer)?;
    }
    Ok(deleted)
}

/// Bytes `remove_hf_cached_copies` frees for these copies, and bytes it keeps
/// in blobs other files still use.
fn hf_cached_copies_bytes(pointers: &[PathBuf]) -> io::Result<(u64, u64)> {
    let deleting: HashSet<PathBuf> = pointers.iter().cloned().collect();
    let (mut freed, mut kept) = (0_u64, 0_u64);
    // Revisions with unchanged bytes point at the same blob.
    let mut blobs = HashSet::new();
    for pointer in pointers.iter().filter(|path| path.is_file()) {
        let own_bytes = super::model_storage::storage_bytes(pointer)?;
        if own_bytes > 0 {
            freed = freed.saturating_add(own_bytes);
            continue;
        }
        // A blob the delete can't check stays, like a shared one.
        let owned = unshared_blob(pointer, &deleting).ok().flatten();
        let blob = owned.clone().or_else(|| fs::canonicalize(pointer).ok());
        if !blobs.insert(blob.unwrap_or_else(|| pointer.clone())) {
            continue;
        }
        let len = pointer.metadata().map(|m| m.len()).unwrap_or(0);
        if owned.is_some() {
            freed = freed.saturating_add(len);
        } else {
            kept = kept.saturating_add(len);
        }
    }
    Ok((freed, kept))
}

/// The active-cache copies cleanup removes for this model. Copies only in the
/// legacy cache are read-only, so they block cleanup instead.
fn hf_cleanup_copies(caches: &[Cache], model: &ModelInfo) -> Result<Vec<PathBuf>> {
    let Some((repo, revision, filename)) = model_hf_source(model) else {
        return Ok(Vec::new());
    };
    let active = hf_cached_paths_in(caches.get(..1).unwrap_or(caches), &repo, &revision, &filename);
    if !active.iter().any(|path| path.is_file()) && hf_cached_path_in(caches, &repo, &revision, &filename).is_some() {
        anyhow::bail!("This model uses a read-only legacy Hugging Face cache");
    }
    Ok(active)
}

/// Bytes deleting all `selected` models frees. Files the selection shares count
/// once; a local file or blob counts only when no unselected model or other file
/// keeps it. Unknown ids are ignored.
fn cleanup_bytes_in(models_dir: &Path, caches: &[Cache], models: &[ModelInfo], selected: &HashSet<String>) -> Result<u64> {
    use super::model_storage::{local_mirror_is_shared, managed_child, storage_bytes};

    let kept: Vec<&str> = models.iter().filter(|model| !selected.contains(&model.id) && uses_models_dir(model))
        .map(|model| model.filename.as_str()).collect();
    let mut counted: Vec<&str> = Vec::new();
    let mut copies = Vec::new();
    let mut bytes = 0_u64;
    for model in models.iter().filter(|model| selected.contains(&model.id)) {
        copies.extend(hf_cleanup_copies(caches, model)?);
        if !uses_models_dir(model)
            || local_mirror_is_shared(models_dir, &model.filename, kept.iter().chain(&counted).copied()) {
            continue;
        }
        for suffix in ["", ".partial", ".extracting"] {
            let path = managed_child(models_dir, &format!("{}{suffix}", model.filename))?;
            bytes = bytes.saturating_add(storage_bytes(&path)?);
        }
        counted.push(&model.filename);
    }
    // Deleting them one by one frees a blob with its last user.
    copies.sort();
    copies.dedup();
    Ok(bytes.saturating_add(hf_cached_copies_bytes(&copies)?.0))
}

#[derive(Debug, Clone, Serialize, Deserialize, Type)]
pub struct ModelInfo {
    pub id: String,
    pub name: String,
    pub description: String,
    pub filename: String,
    pub url: Option<String>,
    pub sha256: Option<String>,
    pub size_mb: u64,
    pub is_downloaded: bool,
    pub is_downloading: bool,
    pub partial_size: u64,
    pub is_directory: bool,
    pub engine_type: EngineType,
    pub accuracy_score: f32,        // 0.0 to 1.0, higher is more accurate
    pub speed_score: f32,           // 0.0 to 1.0, higher is faster
    pub supports_translation: bool, // Whether the model supports translating to English
    pub supports_streaming: bool,   // Whether the model supports native realtime streaming
    pub native_streaming_latency_kind: Option<NativeStreamingLatencyKind>,
    pub supports_language_detection: bool, // Whether the model can auto-detect language
    pub is_recommended: bool,              // Whether this is the recommended model for new users
    pub supported_languages: Vec<String>,  // Languages this model can transcribe
    pub is_custom: bool,                   // Whether this is a user-provided custom model
}

const CHINESE_LANGUAGE_CODE: &str = "zh";

fn recognition_language(language: &str) -> &str {
    match language {
        "zh-Hans" | "zh-Hant" => CHINESE_LANGUAGE_CODE,
        other => other,
    }
}

fn base_language(language: &str) -> &str {
    language.split(&['-', '_'][..]).next().unwrap_or(language)
}

/// Stable recognition intent used to compare equivalent language codes across
/// model families. Matching must not rewrite the concrete code sent to a model.
pub(crate) fn canonical_language_code(language: &str) -> &str {
    match base_language(language) {
        "nb" => "no",
        "fil" => "tl",
        "iw" => "he",
        "jw" => "jv",
        base => base,
    }
}

fn canonicalize_supported_languages(languages: Vec<String>) -> Vec<String> {
    let mut seen = HashSet::new();
    let mut canonical = Vec::with_capacity(languages.len());

    for language in languages {
        let language = recognition_language(base_language(&language)).to_string();
        if seen.insert(language.clone()) {
            canonical.push(language);
        }
    }

    if seen.contains(CHINESE_LANGUAGE_CODE) {
        for language in ["zh-Hans", "zh-Hant"] {
            if seen.insert(language.to_string()) {
                canonical.push(language.to_string());
            }
        }
    }

    canonical
}

pub fn effective_language(
    requested_language: &str,
    supported_languages: &[String],
    supports_language_detection: bool,
) -> String {
    let intent = requested_language.trim();
    if intent.is_empty() {
        return "auto".to_string();
    }
    if supported_languages.is_empty() {
        return intent.to_string();
    }

    if intent != "auto" && intent != "os_input" {
        // Prefer the exact base code before considering an equivalence alias.
        // If a model advertises both `no` and `nb`, an explicit selection must
        // retain the user's concrete choice regardless of catalog order.
        let exact_base_match = supported_languages
            .iter()
            .find(|language| base_language(language) == base_language(intent));
        let equivalent_match = || {
            supported_languages.iter().find(|language| {
                canonical_language_code(language) == canonical_language_code(intent)
            })
        };

        if let Some(code) = exact_base_match.or_else(equivalent_match) {
            if matches!(intent, "zh-Hans" | "zh-Hant") && base_language(code) == "zh" {
                return intent.to_string();
            }
            return recognition_language(code).to_string();
        }
        return intent.to_string();
    }

    if supports_language_detection {
        return "auto".to_string();
    }

    if let Some(en) = supported_languages
        .iter()
        .find(|language| base_language(language) == "en")
    {
        return recognition_language(en).to_string();
    }

    recognition_language(&supported_languages[0]).to_string()
}

struct LocalCaps {
    supports_streaming: bool,
    supports_translation: bool,
    supports_language_detection: bool,
    supported_languages: Vec<String>,
}

fn local_caps(probe: &CapabilityProbe) -> LocalCaps {
    LocalCaps {
        supports_streaming: probe.supports_streaming.unwrap_or(false),
        supports_translation: probe.supports_translation.unwrap_or(false),
        supports_language_detection: probe.supports_language_detect.unwrap_or(false),
        supported_languages: canonicalize_supported_languages(
            probe.languages.clone().unwrap_or_default(),
        ),
    }
}

fn probed_display_name(probe: &CapabilityProbe) -> Option<String> {
    probe
        .display_name
        .as_ref()
        .or(probe.variant.as_ref())
        .filter(|name| !name.trim().is_empty())
        .cloned()
}

#[derive(Debug, Clone, Serialize, Deserialize, Type)]
pub struct DownloadProgress {
    pub model_id: String,
    pub downloaded: u64,
    pub total: u64,
    pub percentage: f64,
}

#[derive(Clone)]
struct HfDownloadProgress {
    app_handle: AppHandle,
    model_id: String,
    state: Arc<Mutex<HfDownloadProgressState>>,
}

struct HfDownloadProgressState {
    downloaded: u64,
    attempt_downloaded: u64,
    total: u64,
    last_activity: std::time::Instant,
}

impl HfDownloadProgressState {
    fn begin_attempt(&mut self, total: u64) -> (u64, u64) {
        self.attempt_downloaded = 0;
        self.total = total;
        if self.total > 0 {
            self.downloaded = self.downloaded.min(self.total);
        }
        self.last_activity = std::time::Instant::now();
        (self.downloaded, self.total)
    }

    fn advance_attempt(&mut self, size: u64) -> (u64, u64) {
        self.attempt_downloaded = self.attempt_downloaded.saturating_add(size);
        self.downloaded = self.downloaded.max(self.attempt_downloaded);
        if self.total > 0 {
            self.downloaded = self.downloaded.min(self.total);
        }
        self.last_activity = std::time::Instant::now();
        (self.downloaded, self.total)
    }
}

impl HfDownloadProgress {
    fn new(app_handle: AppHandle, model_id: String, fallback_total: u64) -> Self {
        Self {
            app_handle,
            model_id,
            state: Arc::new(Mutex::new(HfDownloadProgressState {
                downloaded: 0,
                attempt_downloaded: 0,
                total: fallback_total,
                last_activity: std::time::Instant::now(),
            })),
        }
    }

    fn last_activity(&self) -> std::time::Instant {
        self.state.lock().unwrap().last_activity
    }

    fn touch_activity(&self) {
        self.state.lock().unwrap().last_activity = std::time::Instant::now();
    }

    fn emit(&self, downloaded: u64, total: u64) {
        let percentage = if total > 0 {
            (downloaded as f64 / total as f64) * 100.0
        } else {
            0.0
        };
        let _ = self.app_handle.emit(
            "model-download-progress",
            &DownloadProgress {
                model_id: self.model_id.clone(),
                downloaded,
                total,
                percentage,
            },
        );
    }
}

impl Progress for HfDownloadProgress {
    async fn init(&mut self, size: usize, _filename: &str) {
        let total = size as u64;
        let (downloaded, total) = {
            let mut state = self.state.lock().unwrap();
            state.begin_attempt(total)
        };
        self.emit(downloaded, total);
    }

    async fn update(&mut self, size: usize) {
        let (downloaded, total) = {
            let mut state = self.state.lock().unwrap();
            state.advance_attempt(size as u64)
        };
        self.emit(downloaded, total);
    }

    async fn finish(&mut self) {
        let total = {
            let mut state = self.state.lock().unwrap();
            state.downloaded = state.total;
            state.total
        };
        self.emit(total, total);
    }
}

/// Startup notice that the saved local model is unknown to this build.
#[derive(Debug, Clone, Serialize, Type)]
pub struct MissingModelSelectionNotice {
    pub missing_model: String,
    /// Display name of the model that took its place, when one was available.
    pub replacement_model: Option<String>,
    /// The user chose to switch without being asked, so no dialog is needed.
    pub auto_switched: bool,
}

const MAX_RECENT_LOCAL_MODELS: usize = 8;

/// Moves `model_id` to the front of the most-recently-used list.
pub(crate) fn push_recent_model(recent: &mut Vec<String>, model_id: &str) {
    recent.retain(|id| id != model_id);
    recent.insert(0, model_id.to_string());
    recent.truncate(MAX_RECENT_LOCAL_MODELS);
}

/// The most recently used model other than `missing` that this build can run.
fn pick_recent_fallback<'a>(
    recent: &'a [String],
    missing: Option<&str>,
    is_runnable: impl Fn(&str) -> bool,
) -> Option<&'a str> {
    recent
        .iter()
        .map(String::as_str)
        .find(|id| Some(*id) != missing && is_runnable(id))
}

pub struct ModelManager {
    app_handle: AppHandle,
    models_dir: PathBuf,
    available_models: Mutex<HashMap<String, ModelInfo>>,
    missing_selection_notice: Mutex<Option<MissingModelSelectionNotice>>,
    /// Cancellation tokens for active downloads, keyed by model_id
    cancellation_tokens: Mutex<HashMap<String, CancellationToken>>,
    verified_detectors: Mutex<HashMap<PathBuf, (u64, std::time::SystemTime, String)>>,
}

struct ModelDownloadGuard<'a> {
    manager: &'a ModelManager,
    model_id: &'a str,
}

impl Drop for ModelDownloadGuard<'_> {
    fn drop(&mut self) {
        // Keep ownership until the worker and all of its cleanup have returned.
        let mut tokens = self.manager.cancellation_tokens.lock().unwrap();
        let mut models = self.manager.available_models.lock().unwrap();
        if let Some(model) = models.get_mut(self.model_id) {
            model.is_downloading = false;
        }
        tokens.remove(self.model_id);
        drop(models);
        drop(tokens);
        // Cached HF installs are discovered only after this worker releases
        // its reservation; scans deliberately skip active workers.
        if let Err(error) = self.manager.update_download_status() {
            warn!("Failed to refresh completed model download: {}", error);
        }
        let _ = self.manager.app_handle.emit("models-updated", ());
    }
}

const LANGUAGE_DETECTOR_ID: &str = "language-detector";

fn detector_download_urls(repo: &str, revision: &str, filename: &str) -> [String; 2] {
    [
        format!("https://huggingface.co/{repo}/resolve/{revision}/{filename}"),
        format!("https://blob.handy.computer/{repo}/{revision}/{filename}"),
    ]
}

fn detector_file_matches(
    path: &Path, expected_size: u64, expected_sha256: &str,
    cache: &Mutex<HashMap<PathBuf, (u64, std::time::SystemTime, String)>>,
) -> bool {
    let Ok(metadata) = path.metadata() else { return false; };
    if !metadata.is_file() || metadata.len() != expected_size { return false; }
    let Ok(modified) = metadata.modified() else { return false; };
    let mut verified = cache.lock().unwrap();
    if verified.get(path).is_some_and(|(size, mtime, hash)| {
        *size == metadata.len() && *mtime == modified && hash == expected_sha256
    }) { return true; }
    let valid = ModelManager::compute_sha256_cancellable(path, None)
        .ok().flatten().is_some_and(|hash| hash == expected_sha256)
        && path.metadata().ok().is_some_and(|after| {
            after.len() == metadata.len() && after.modified().ok() == Some(modified)
        });
    if valid { verified.insert(path.to_path_buf(), (metadata.len(), modified, expected_sha256.to_string())); }
    valid
}

impl ModelManager {
    pub fn language_detector_download_progress(&self) -> Option<DownloadProgress> {
        let tokens = self.cancellation_tokens.lock().unwrap();
        if !tokens.contains_key(LANGUAGE_DETECTOR_ID) { return None; }
        let detector = crate::catalog::LANGUAGE_DETECTOR.as_ref()?;
        let downloaded = self.models_dir.join(format!("{}.partial", detector.filename))
            .metadata().map(|metadata| metadata.len()).unwrap_or(0).min(detector.size_bytes);
        Some(DownloadProgress {
            model_id: LANGUAGE_DETECTOR_ID.to_string(),
            downloaded,
            total: detector.size_bytes,
            percentage: downloaded as f64 / detector.size_bytes.max(1) as f64 * 100.0,
        })
    }

    pub fn language_detector_path(&self) -> Option<PathBuf> {
        let detector = crate::catalog::LANGUAGE_DETECTOR.as_ref()?;
        let mut candidates = hf_cached_paths_in(
            &hf_caches(), &detector.repo_id, &detector.revision, &detector.filename,
        );
        candidates.push(self.models_dir.join(&detector.filename));
        candidates.into_iter().find(|path| {
            detector_file_matches(path, detector.size_bytes, &detector.sha256, &self.verified_detectors)
        })
    }

    pub async fn download_language_detector(&self) -> Result<()> {
        self.download_language_detector_with(CancellationToken::new()).await
    }

    pub fn cancel_language_detector_download(&self) {
        if let Some(token) = self.cancellation_tokens.lock().unwrap().get(LANGUAGE_DETECTOR_ID) {
            token.cancel();
        }
    }

    async fn download_language_detector_with(&self, cancel: CancellationToken) -> Result<()> {
        let detector = crate::catalog::LANGUAGE_DETECTOR.as_ref()
            .ok_or_else(|| anyhow::anyhow!("Language detector is missing from the catalog"))?;
        {
            let mut tokens = self.cancellation_tokens.lock().unwrap();
            if tokens.contains_key(LANGUAGE_DETECTOR_ID) {
                anyhow::bail!("Language detector download is already running");
            }
            tokens.insert(LANGUAGE_DETECTOR_ID.to_string(), cancel.clone());
        }
        let _guard = ModelDownloadGuard { manager: self, model_id: LANGUAGE_DETECTOR_ID };
        if self.language_detector_path().is_some() {
            return Ok(());
        }
        let _ = self.app_handle.emit("model-download-progress", DownloadProgress {
            model_id: LANGUAGE_DETECTOR_ID.to_string(), downloaded: 0,
            total: detector.size_bytes, percentage: 0.0,
        });
        let urls = detector_download_urls(&detector.repo_id, &detector.revision, &detector.filename);
        self.download_language_detector_from(detector, &urls, cancel).await
    }

    /// Fetches the detector from the first of `urls` that delivers it.
    async fn download_language_detector_from(
        &self, detector: &crate::catalog::LanguageDetectorFile, urls: &[String], cancel: CancellationToken,
    ) -> Result<()> {
        let partial = self.models_dir.join(format!("{}.partial", detector.filename));
        let mut last_error = None;
        for url in urls {
            match self.download_http_file(LANGUAGE_DETECTOR_ID, url, &partial, Some(detector.size_bytes), Some(&detector.sha256), cancel.clone()).await {
                Ok(true) => {
                    let destination = self.models_dir.join(&detector.filename);
                    let installed = (|| -> Result<()> {
                        if destination.exists() { fs::remove_file(&destination)?; }
                        fs::rename(&partial, &destination)?;
                        Ok(())
                    })();
                    match installed {
                        Ok(()) => {
                            let _ = self.app_handle.emit("model-download-complete", LANGUAGE_DETECTOR_ID);
                            return Ok(());
                        }
                        Err(error) => { last_error = Some(error); break; }
                    }
                }
                Ok(false) => return Ok(()),
                Err(error) => {
                    warn!("Language detector download from {url} failed: {error:#}");
                    last_error = Some(error);
                }
            }
        }
        // Progress was shown, so listeners need a terminal event to clear it.
        let error = last_error.unwrap_or_else(|| anyhow::anyhow!("Language detector download failed"));
        let _ = self.app_handle.emit(
            "model-download-failed",
            serde_json::json!({ "model_id": LANGUAGE_DETECTOR_ID, "error": format!("{error:#}") }),
        );
        Err(error)
    }

    pub fn new(app_handle: &AppHandle) -> Result<Self> {
        // Create models directory in app data
        let models_dir = crate::portable::app_data_dir(app_handle)
            .map_err(|e| anyhow::anyhow!("Failed to get app data dir: {}", e))?
            .join("models");

        if !models_dir.exists() {
            fs::create_dir_all(&models_dir)?;
        }

        let mut available_models = HashMap::new();

        // Whisper supported languages (99 languages from tokenizer)
        // Including zh-Hans and zh-Hant variants to match frontend language codes
        let whisper_languages: Vec<String> = vec![
            "en", "zh", "zh-Hans", "zh-Hant", "de", "es", "ru", "ko", "fr", "ja", "pt", "tr", "pl",
            "ca", "nl", "ar", "sv", "it", "id", "hi", "fi", "vi", "he", "uk", "el", "ms", "cs",
            "ro", "da", "hu", "ta", "no", "th", "ur", "hr", "bg", "lt", "la", "mi", "ml", "cy",
            "sk", "te", "fa", "lv", "bn", "sr", "az", "sl", "kn", "et", "mk", "br", "eu", "is",
            "hy", "ne", "mn", "bs", "kk", "sq", "sw", "gl", "mr", "pa", "si", "km", "sn", "yo",
            "so", "af", "oc", "ka", "be", "tg", "sd", "gu", "am", "yi", "lo", "uz", "fo", "ht",
            "ps", "tk", "nn", "mt", "sa", "lb", "my", "bo", "tl", "mg", "as", "tt", "haw", "ln",
            "ha", "ba", "jw", "su", "yue",
        ]
        .into_iter()
        .map(String::from)
        .collect();

        // Parakeet V3 supported languages (25 EU languages + Russian/Ukrainian):
        // bg, hr, cs, da, nl, en, et, fi, fr, de, el, hu, it, lv, lt, mt, pl, pt, ro, sk, sl, es, sv, ru, uk
        let parakeet_v3_languages: Vec<String> = vec![
            "bg", "hr", "cs", "da", "nl", "en", "et", "fi", "fr", "de", "el", "hu", "it", "lv",
            "lt", "mt", "pl", "pt", "ro", "sk", "sl", "es", "sv", "ru", "uk",
        ]
        .into_iter()
        .map(String::from)
        .collect();

        // SenseVoice supported languages
        let sense_voice_languages: Vec<String> =
            vec!["zh", "zh-Hans", "zh-Hant", "en", "yue", "ja", "ko"]
                .into_iter()
                .map(String::from)
                .collect();

        available_models.insert(
            "small".to_string(),
            ModelInfo {
                id: "small".to_string(),
                name: "Whisper Small".to_string(),
                description: "Fast and fairly accurate.".to_string(),
                filename: "ggml-small.bin".to_string(),
                url: Some("https://blob.handy.computer/ggml-small.bin".to_string()),
                sha256: Some(
                    "1be3a9b2063867b937e64e2ec7483364a79917e157fa98c5d94b5c1fffea987b".to_string(),
                ),
                size_mb: 465,
                is_downloaded: false,
                is_downloading: false,
                partial_size: 0,
                is_directory: false,
                engine_type: EngineType::Whisper,
                accuracy_score: 0.60,
                speed_score: 0.85,
                supports_translation: true,
                supports_streaming: false,
                native_streaming_latency_kind: None,
                supports_language_detection: true,
                is_recommended: false,
                supported_languages: whisper_languages.clone(),
                is_custom: false,
            },
        );

        // Add downloadable models
        available_models.insert(
            "medium".to_string(),
            ModelInfo {
                id: "medium".to_string(),
                name: "Whisper Medium".to_string(),
                description: "Good accuracy, medium speed".to_string(),
                filename: "whisper-medium-q4_1.bin".to_string(),
                url: Some("https://blob.handy.computer/whisper-medium-q4_1.bin".to_string()),
                sha256: Some(
                    "79283fc1f9fe12ca3248543fbd54b73292164d8df5a16e095e2bceeaaabddf57".to_string(),
                ),
                size_mb: 469,
                is_downloaded: false,
                is_downloading: false,
                partial_size: 0,
                is_directory: false,
                engine_type: EngineType::Whisper,
                accuracy_score: 0.75,
                speed_score: 0.60,
                supports_translation: true,
                supports_streaming: false,
                native_streaming_latency_kind: None,
                supports_language_detection: true,
                is_recommended: false,
                supported_languages: whisper_languages.clone(),
                is_custom: false,
            },
        );

        available_models.insert(
            "turbo".to_string(),
            ModelInfo {
                id: "turbo".to_string(),
                name: "Whisper Turbo".to_string(),
                description: "Balanced accuracy and speed.".to_string(),
                filename: "ggml-large-v3-turbo.bin".to_string(),
                url: Some("https://blob.handy.computer/ggml-large-v3-turbo.bin".to_string()),
                sha256: Some(
                    "1fc70f774d38eb169993ac391eea357ef47c88757ef72ee5943879b7e8e2bc69".to_string(),
                ),
                size_mb: 1549,
                is_downloaded: false,
                is_downloading: false,
                partial_size: 0,
                is_directory: false,
                engine_type: EngineType::Whisper,
                accuracy_score: 0.80,
                speed_score: 0.40,
                supports_translation: false, // Turbo doesn't support translation
                supports_streaming: false,
                native_streaming_latency_kind: None,
                supports_language_detection: true,
                is_recommended: false,
                supported_languages: whisper_languages.clone(),
                is_custom: false,
            },
        );

        available_models.insert(
            "large".to_string(),
            ModelInfo {
                id: "large".to_string(),
                name: "Whisper Large".to_string(),
                description: "Good accuracy, but slow.".to_string(),
                filename: "ggml-large-v3-q5_0.bin".to_string(),
                url: Some("https://blob.handy.computer/ggml-large-v3-q5_0.bin".to_string()),
                sha256: Some(
                    "d75795ecff3f83b5faa89d1900604ad8c780abd5739fae406de19f23ecd98ad1".to_string(),
                ),
                size_mb: 1031,
                is_downloaded: false,
                is_downloading: false,
                partial_size: 0,
                is_directory: false,
                engine_type: EngineType::Whisper,
                accuracy_score: 0.85,
                speed_score: 0.30,
                supports_translation: true,
                supports_streaming: false,
                native_streaming_latency_kind: None,
                supports_language_detection: true,
                is_recommended: false,
                supported_languages: whisper_languages.clone(),
                is_custom: false,
            },
        );

        available_models.insert(
            "breeze-asr".to_string(),
            ModelInfo {
                id: "breeze-asr".to_string(),
                name: "Breeze ASR".to_string(),
                description: "Optimized for Taiwanese Mandarin. Code-switching support."
                    .to_string(),
                filename: "breeze-asr-q5_k.bin".to_string(),
                url: Some("https://blob.handy.computer/breeze-asr-q5_k.bin".to_string()),
                sha256: Some(
                    "8efbf0ce8a3f50fe332b7617da787fb81354b358c288b008d3bdef8359df64c6".to_string(),
                ),
                size_mb: 1030,
                is_downloaded: false,
                is_downloading: false,
                partial_size: 0,
                is_directory: false,
                engine_type: EngineType::Whisper,
                accuracy_score: 0.85,
                speed_score: 0.35,
                supports_translation: false,
                supports_streaming: false,
                native_streaming_latency_kind: None,
                supports_language_detection: true,
                is_recommended: false,
                // Official model card positions Breeze ASR as optimized for
                // Taiwanese Mandarin and Mandarin-English code-switching.
                supported_languages: vec!["zh", "zh-Hant", "en"]
                    .into_iter()
                    .map(String::from)
                    .collect(),
                is_custom: false,
            },
        );

        // Add NVIDIA Parakeet models (directory-based)
        available_models.insert(
            "parakeet-tdt-0.6b-v2".to_string(),
            ModelInfo {
                id: "parakeet-tdt-0.6b-v2".to_string(),
                name: "Parakeet V2".to_string(),
                description: "English only. The best model for English speakers.".to_string(),
                filename: "parakeet-tdt-0.6b-v2-int8".to_string(), // Directory name
                url: Some("https://blob.handy.computer/parakeet-v2-int8.tar.gz".to_string()),
                sha256: Some(
                    "ac9b9429984dd565b25097337a887bb7f0f8ac393573661c651f0e7d31563991".to_string(),
                ),
                size_mb: 451,
                is_downloaded: false,
                is_downloading: false,
                partial_size: 0,
                is_directory: true,
                engine_type: EngineType::Parakeet,
                accuracy_score: 0.85,
                speed_score: 0.85,
                supports_translation: false,
                supports_streaming: false,
                native_streaming_latency_kind: None,
                supports_language_detection: true,
                is_recommended: false,
                supported_languages: vec!["en".to_string()],
                is_custom: false,
            },
        );

        available_models.insert(
            "parakeet-tdt-0.6b-v3".to_string(),
            ModelInfo {
                id: "parakeet-tdt-0.6b-v3".to_string(),
                name: "Parakeet V3".to_string(),
                description: "Fast and accurate. Supports 25 European languages.".to_string(),
                filename: "parakeet-tdt-0.6b-v3-int8".to_string(), // Directory name
                url: Some("https://blob.handy.computer/parakeet-v3-int8.tar.gz".to_string()),
                sha256: Some(
                    "43d37191602727524a7d8c6da0eef11c4ba24320f5b4730f1a2497befc2efa77".to_string(),
                ),
                size_mb: 456,
                is_downloaded: false,
                is_downloading: false,
                partial_size: 0,
                is_directory: true,
                engine_type: EngineType::Parakeet,
                accuracy_score: 0.80,
                speed_score: 0.85,
                supports_translation: false,
                supports_streaming: false,
                native_streaming_latency_kind: None,
                supports_language_detection: true,
                is_recommended: true,
                supported_languages: parakeet_v3_languages,
                is_custom: false,
            },
        );

        available_models.insert(
            "moonshine-base".to_string(),
            ModelInfo {
                id: "moonshine-base".to_string(),
                name: "Moonshine Base".to_string(),
                description: "Very fast, English only. Handles accents well.".to_string(),
                filename: "moonshine-base".to_string(),
                url: Some("https://blob.handy.computer/moonshine-base.tar.gz".to_string()),
                sha256: Some(
                    "04bf6ab012cfceebd4ac7cf88c1b31d027bbdd3cd704649b692e2e935236b7e8".to_string(),
                ),
                size_mb: 55,
                is_downloaded: false,
                is_downloading: false,
                partial_size: 0,
                is_directory: true,
                engine_type: EngineType::Moonshine,
                accuracy_score: 0.70,
                speed_score: 0.90,
                supports_translation: false,
                supports_streaming: false,
                native_streaming_latency_kind: None,
                supports_language_detection: true,
                is_recommended: false,
                supported_languages: vec!["en".to_string()],
                is_custom: false,
            },
        );

        available_models.insert(
            "moonshine-tiny-streaming-en".to_string(),
            ModelInfo {
                id: "moonshine-tiny-streaming-en".to_string(),
                name: "Moonshine V2 Tiny".to_string(),
                description: "Ultra-fast, English only".to_string(),
                filename: "moonshine-tiny-streaming-en".to_string(),
                url: Some(
                    "https://blob.handy.computer/moonshine-tiny-streaming-en.tar.gz".to_string(),
                ),
                sha256: Some(
                    "465addcfca9e86117415677dfdc98b21edc53537210333a3ecdb58509a80abaf".to_string(),
                ),
                size_mb: 31,
                is_downloaded: false,
                is_downloading: false,
                partial_size: 0,
                is_directory: true,
                engine_type: EngineType::MoonshineStreaming,
                accuracy_score: 0.55,
                speed_score: 0.95,
                supports_translation: false,
                supports_streaming: false,
                native_streaming_latency_kind: None,
                supports_language_detection: true,
                is_recommended: false,
                supported_languages: vec!["en".to_string()],
                is_custom: false,
            },
        );

        available_models.insert(
            "moonshine-small-streaming-en".to_string(),
            ModelInfo {
                id: "moonshine-small-streaming-en".to_string(),
                name: "Moonshine V2 Small".to_string(),
                description: "Fast, English only. Good balance of speed and accuracy.".to_string(),
                filename: "moonshine-small-streaming-en".to_string(),
                url: Some(
                    "https://blob.handy.computer/moonshine-small-streaming-en.tar.gz".to_string(),
                ),
                sha256: Some(
                    "dbb3e1c1832bd88a4ac712f7449a136cc2c9a18c5fe33a12ed1b7cb1cfe9cdd5".to_string(),
                ),
                size_mb: 99,
                is_downloaded: false,
                is_downloading: false,
                partial_size: 0,
                is_directory: true,
                engine_type: EngineType::MoonshineStreaming,
                accuracy_score: 0.65,
                speed_score: 0.90,
                supports_translation: false,
                supports_streaming: false,
                native_streaming_latency_kind: None,
                supports_language_detection: true,
                is_recommended: false,
                supported_languages: vec!["en".to_string()],
                is_custom: false,
            },
        );

        available_models.insert(
            "moonshine-medium-streaming-en".to_string(),
            ModelInfo {
                id: "moonshine-medium-streaming-en".to_string(),
                name: "Moonshine V2 Medium".to_string(),
                description: "English only. High quality.".to_string(),
                filename: "moonshine-medium-streaming-en".to_string(),
                url: Some(
                    "https://blob.handy.computer/moonshine-medium-streaming-en.tar.gz".to_string(),
                ),
                sha256: Some(
                    "07a66f3bff1c77e75a2f637e5a263928a08baae3c29c4c053fc968a9a9373d13".to_string(),
                ),
                size_mb: 192,
                is_downloaded: false,
                is_downloading: false,
                partial_size: 0,
                is_directory: true,
                engine_type: EngineType::MoonshineStreaming,
                accuracy_score: 0.75,
                speed_score: 0.80,
                supports_translation: false,
                supports_streaming: false,
                native_streaming_latency_kind: None,
                supports_language_detection: true,
                is_recommended: false,
                supported_languages: vec!["en".to_string()],
                is_custom: false,
            },
        );

        available_models.insert(
            "sense-voice-int8".to_string(),
            ModelInfo {
                id: "sense-voice-int8".to_string(),
                name: "SenseVoice".to_string(),
                description: "Very fast. Chinese, English, Japanese, Korean, Cantonese."
                    .to_string(),
                filename: "sense-voice-int8".to_string(),
                url: Some("https://blob.handy.computer/sense-voice-int8.tar.gz".to_string()),
                sha256: Some(
                    "171d611fe5d353a50bbb741b6f3ef42559b1565685684e9aa888ef563ba3e8a4".to_string(),
                ),
                size_mb: 152,
                is_downloaded: false,
                is_downloading: false,
                partial_size: 0,
                is_directory: true,
                engine_type: EngineType::SenseVoice,
                accuracy_score: 0.65,
                speed_score: 0.95,
                supports_translation: false,
                supports_streaming: false,
                native_streaming_latency_kind: None,
                supports_language_detection: true,
                is_recommended: false,
                supported_languages: sense_voice_languages,
                is_custom: false,
            },
        );

        // GigaAM v3 supported languages
        let gigaam_languages: Vec<String> = vec!["ru"].into_iter().map(String::from).collect();

        available_models.insert(
            "gigaam-v3-e2e-ctc".to_string(),
            ModelInfo {
                id: "gigaam-v3-e2e-ctc".to_string(),
                name: "GigaAM v3".to_string(),
                description: "Russian speech recognition. Fast and accurate.".to_string(),
                filename: "giga-am-v3-int8".to_string(),
                url: Some("https://blob.handy.computer/giga-am-v3-int8.tar.gz".to_string()),
                sha256: Some(
                    "d872462268430db140b69b72e0fc4b787b194c1dbe51b58de39444d55b6da45b".to_string(),
                ),
                size_mb: 151,
                is_downloaded: false,
                is_downloading: false,
                partial_size: 0,
                is_directory: true,
                engine_type: EngineType::GigaAM,
                accuracy_score: 0.85,
                speed_score: 0.75,
                supports_translation: false,
                supports_streaming: false,
                native_streaming_latency_kind: None,
                supports_language_detection: true,
                is_recommended: false,
                supported_languages: gigaam_languages,
                is_custom: false,
            },
        );

        let canary_flash_languages: Vec<String> = vec!["en", "de", "es", "fr"]
            .into_iter()
            .map(String::from)
            .collect();

        available_models.insert(
            "canary-180m-flash".to_string(),
            ModelInfo {
                id: "canary-180m-flash".to_string(),
                name: "Canary 180M Flash".to_string(),
                description: "Very fast. English, German, Spanish, French. Supports translation."
                    .to_string(),
                filename: "canary-180m-flash".to_string(),
                url: Some("https://blob.handy.computer/canary-180m-flash.tar.gz".to_string()),
                sha256: Some(
                    "6d9cfca6118b296e196eaedc1c8fa9788305a7b0f1feafdb6dc91932ab6e53f7".to_string(),
                ),
                size_mb: 146,
                is_downloaded: false,
                is_downloading: false,
                partial_size: 0,
                is_directory: true,
                engine_type: EngineType::Canary,
                accuracy_score: 0.75,
                speed_score: 0.85,
                supports_translation: true,
                supports_streaming: false,
                native_streaming_latency_kind: None,
                supports_language_detection: false,
                is_recommended: false,
                supported_languages: canary_flash_languages,
                is_custom: false,
            },
        );

        let canary_1b_languages: Vec<String> = vec![
            "bg", "hr", "cs", "da", "nl", "en", "et", "fi", "fr", "de", "el", "hu", "it", "lv",
            "lt", "mt", "pl", "pt", "ro", "sk", "sl", "es", "sv", "ru", "uk",
        ]
        .into_iter()
        .map(String::from)
        .collect();

        available_models.insert(
            "canary-1b-v2".to_string(),
            ModelInfo {
                id: "canary-1b-v2".to_string(),
                name: "Canary 1B v2".to_string(),
                description: "Accurate multilingual. 25 European languages. Supports translation."
                    .to_string(),
                filename: "canary-1b-v2".to_string(),
                url: Some("https://blob.handy.computer/canary-1b-v2.tar.gz".to_string()),
                sha256: Some(
                    "02305b2a25f9cf3e7deaffa7f94df00efa44f442cd55c101c2cb9c000f904666".to_string(),
                ),
                size_mb: 691,
                is_downloaded: false,
                is_downloading: false,
                partial_size: 0,
                is_directory: true,
                engine_type: EngineType::Canary,
                accuracy_score: 0.85,
                speed_score: 0.70,
                supports_translation: true,
                supports_streaming: false,
                native_streaming_latency_kind: None,
                supports_language_detection: false,
                is_recommended: false,
                supported_languages: canary_1b_languages,
                is_custom: false,
            },
        );

        let cohere_languages: Vec<String> = vec![
            "en", "fr", "de", "it", "es", "pt", "el", "nl", "pl", "zh", "zh-Hans", "zh-Hant", "ja",
            "ko", "vi", "ar",
        ]
        .into_iter()
        .map(String::from)
        .collect();

        available_models.insert(
            "cohere-int8".to_string(),
            ModelInfo {
                id: "cohere-int8".to_string(),
                name: "Cohere".to_string(),
                description: "A large, slower, but very accurate multilingual model.".to_string(),
                filename: "cohere-int8".to_string(),
                url: Some("https://blob.handy.computer/cohere-int8.tar.gz".to_string()),
                sha256: Some(
                    "ea2257d52434f3644574f187dcdcf666e302cd11b92866116ab8e14cd9c887f0".to_string(),
                ),
                size_mb: 1708,
                is_downloaded: false,
                is_downloading: false,
                partial_size: 0,
                is_directory: true,
                engine_type: EngineType::Cohere,
                accuracy_score: 0.90,
                speed_score: 0.60,
                supports_translation: false,
                supports_streaming: false,
                native_streaming_latency_kind: None,
                supports_language_detection: true,
                is_recommended: false,
                supported_languages: cohere_languages,
                is_custom: false,
            },
        );

        Self::seed_catalog_models(&mut available_models);

        // Auto-discover custom transcribe.cpp models (.bin / .gguf) in the models directory.
        if let Err(e) = Self::discover_custom_transcribe_models(&models_dir, &mut available_models)
        {
            warn!("Failed to discover custom models: {}", e);
        }

        // Auto-discover transcribe.cpp GGUF models already in the shared HF cache.
        Self::discover_hf_cache_models(&mut available_models);

        let manager = Self {
            app_handle: app_handle.clone(),
            models_dir,
            available_models: Mutex::new(available_models),
            missing_selection_notice: Mutex::new(None),
            cancellation_tokens: Mutex::new(HashMap::new()),
            verified_detectors: Mutex::new(HashMap::new()),
        };

        // Migrate any bundled models to user directory
        manager.migrate_bundled_models()?;

        // Migrate GigaAM from its old single-file format to the new directory layout
        manager.migrate_gigaam_to_directory()?;

        // Check which models are already downloaded
        manager.update_download_status()?;

        // Move settings saved under the old id of a catalog quant to its catalog id
        manager.migrate_catalog_quant_stem_ids();

        // Auto-select a model if none is currently selected
        manager.auto_select_model_if_needed()?;

        Ok(manager)
    }

    pub fn get_available_models(&self) -> Vec<ModelInfo> {
        let tokens = self.cancellation_tokens.lock().unwrap();
        let models = self.available_models.lock().unwrap();
        models.values().cloned().map(|mut model| {
            model.is_downloading = tokens.contains_key(&model.id);
            model
        }).collect()
    }

    pub fn get_model_info(&self, model_id: &str) -> Option<ModelInfo> {
        let tokens = self.cancellation_tokens.lock().unwrap();
        let models = self.available_models.lock().unwrap();
        models.get(model_id).cloned().map(|mut model| {
            model.is_downloading = tokens.contains_key(model_id);
            model
        })
    }

    pub fn set_runtime_capabilities(
        &self,
        model_id: &str,
        supports_streaming: bool,
        supports_translation: bool,
        supports_language_detection: bool,
        supported_languages: Vec<String>,
    ) {
        let supported_languages = canonicalize_supported_languages(supported_languages);
        let mut models = self.available_models.lock().unwrap();
        if let Some(model) = models.get_mut(model_id) {
            model.supports_streaming = supports_streaming;
            model.supports_translation = supports_translation;
            model.supports_language_detection = supports_language_detection;
            if !supported_languages.is_empty() {
                model.supported_languages = supported_languages;
            }
        }
    }

    pub fn rescan_local_models(&self) -> Result<()> {
        let mut snapshot = self.available_models.lock().unwrap().clone();
        if let Err(e) = Self::discover_custom_transcribe_models(&self.models_dir, &mut snapshot) {
            warn!("Rescan: failed to discover custom models: {}", e);
        }
        Self::discover_hf_cache_models(&mut snapshot);

        let mut added = 0usize;
        {
            let mut live = self.available_models.lock().unwrap();
            for (id, info) in snapshot {
                if let std::collections::hash_map::Entry::Vacant(entry) = live.entry(id) {
                    entry.insert(info);
                    added += 1;
                }
            }
        }

        self.update_download_status()?;
        // A quant that appeared after startup may be the target of settings saved under its old id.
        self.migrate_catalog_quant_stem_ids();
        self.auto_select_model_if_needed()?;
        if added > 0 {
            info!("Model rescan discovered {} new model(s)", added);
        }
        let _ = self.app_handle.emit("models-updated", ());
        Ok(())
    }

    fn seed_catalog_models(available_models: &mut HashMap<String, ModelInfo>) {
        for catalog_model in crate::catalog::CATALOG.iter() {
            let Some(file) = catalog_model.default_file() else {
                continue;
            };

            let model_id = format!("{}/{}", catalog_model.repo_id, file.filename);
            if available_models.contains_key(&model_id) {
                continue;
            }

            available_models.insert(model_id, Self::catalog_model_info(catalog_model, file));
        }
    }

    /// One catalog quant as a model entry. Alternate quants found on disk keep
    /// the catalog metadata, with the quant in the name so two quants of one
    /// model stay tellable apart; only the default carries the Recommended badge.
    fn catalog_model_info(
        catalog_model: &crate::catalog::CatalogModel,
        file: &crate::catalog::CatalogFile,
    ) -> ModelInfo {
        let is_default = file.quant == catalog_model.default_quant;
        let name = if is_default {
            catalog_model.name.clone()
        } else {
            format!("{} ({})", catalog_model.name, file.quant)
        };

        let mut supported_languages = catalog_model.languages.clone();
        if supported_languages.iter().any(|language| language == "zh") {
            if !supported_languages
                .iter()
                .any(|language| language == "zh-Hans")
            {
                supported_languages.push("zh-Hans".to_string());
            }
            if !supported_languages
                .iter()
                .any(|language| language == "zh-Hant")
            {
                supported_languages.push("zh-Hant".to_string());
            }
        }

        ModelInfo {
            id: format!("{}/{}", catalog_model.repo_id, file.filename),
            name,
            description: catalog_model.description.clone(),
            filename: file.filename.clone(),
            url: Some(hf_source_url(
                &catalog_model.repo_id,
                &catalog_model.revision,
                &file.filename,
            )),
            sha256: Some(file.sha256.clone()),
            size_mb: file.size_bytes / (1024 * 1024),
            is_downloaded: false,
            is_downloading: false,
            partial_size: 0,
            is_directory: false,
            engine_type: EngineType::TranscribeCpp,
            accuracy_score: catalog_model.accuracy_score,
            speed_score: catalog_model.speed_score,
            supports_translation: catalog_model.capabilities.translate,
            supports_streaming: catalog_model.capabilities.streaming,
            native_streaming_latency_kind: native_streaming_latency_kind(&catalog_model.repo_id),
            supports_language_detection: catalog_model.capabilities.lang_detect,
            is_recommended: catalog_model.recommended && is_default,
            supported_languages: canonicalize_supported_languages(supported_languages),
            is_custom: false,
        }
    }

    /// Models discovered only from disk should disappear together with their
    /// files. Catalog defaults remain visible so they can be downloaded again.
    fn disappears_when_missing(model: &ModelInfo) -> bool {
        if model.is_custom {
            return true;
        }

        let Some((repo_id, _, filename)) = model_hf_source(model) else {
            return false;
        };
        !crate::catalog::CATALOG.iter().any(|catalog_model| {
            catalog_model.repo_id == repo_id
                && catalog_model
                    .default_file()
                    .is_some_and(|file| file.filename == filename)
        })
    }

    fn clear_download_state(&self, model_id: &str, partial_path: &Path) {
        let partial_size = partial_path
            .metadata()
            .map(|metadata| metadata.len())
            .unwrap_or(0);

        {
            let mut models = self.available_models.lock().unwrap();
            if let Some(model) = models.get_mut(model_id) {
                model.is_downloading = false;
                model.partial_size = partial_size;
            }
        }

    }

    fn finish_cancelled_partial_download(&self, model_id: &str, partial_path: &Path) {
        if let Err(error) = fs::remove_file(partial_path) {
            if error.kind() != std::io::ErrorKind::NotFound {
                warn!(
                    "Failed to delete cancelled partial download {:?}: {}",
                    partial_path, error
                );
            }
        }
        self.clear_download_state(model_id, partial_path);
        let _ = self.app_handle.emit("model-download-cancelled", model_id);
    }

    #[cfg(test)]
    fn verify_sha256(path: &Path, expected_sha256: Option<&str>, model_id: &str) -> Result<()> {
        Self::verify_sha256_cancellable(path, expected_sha256, model_id, None).map(|_| ())
    }

    /// Returns `Ok(false)` when verification was cancelled without treating the
    /// partially downloaded file as corrupt.
    fn verify_sha256_cancellable(
        path: &Path,
        expected_sha256: Option<&str>,
        model_id: &str,
        cancel_token: Option<&CancellationToken>,
    ) -> Result<bool> {
        let Some(expected) = expected_sha256 else {
            return Ok(true);
        };

        match Self::compute_sha256_cancellable(path, cancel_token) {
            Ok(None) => Ok(false),
            Ok(Some(actual)) if actual == expected => {
                info!("SHA256 verified for model {}", model_id);
                Ok(true)
            }
            Ok(Some(actual)) => {
                warn!(
                    "SHA256 mismatch for model {}: expected {}, got {}",
                    model_id, expected, actual
                );
                let _ = fs::remove_file(path);
                Err(anyhow::anyhow!(
                    "Download verification failed for model {}: file is corrupt. Please retry.",
                    model_id
                ))
            }
            Err(error) => {
                let _ = fs::remove_file(path);
                Err(anyhow::anyhow!(
                    "Failed to verify download for model {}: {}. Please retry.",
                    model_id,
                    error
                ))
            }
        }
    }

    #[cfg(test)]
    fn compute_sha256(path: &Path) -> Result<String> {
        Self::compute_sha256_cancellable(path, None)?
            .ok_or_else(|| anyhow::anyhow!("SHA256 verification was unexpectedly cancelled"))
    }

    fn compute_sha256_cancellable(
        path: &Path,
        cancel_token: Option<&CancellationToken>,
    ) -> Result<Option<String>> {
        let mut file = File::open(path)?;
        let mut hasher = Sha256::new();
        let mut buffer = [0u8; 65536];

        loop {
            if cancel_token.is_some_and(CancellationToken::is_cancelled) {
                return Ok(None);
            }
            let bytes_read = file.read(&mut buffer)?;
            if bytes_read == 0 {
                break;
            }
            hasher.update(&buffer[..bytes_read]);
        }

        if cancel_token.is_some_and(CancellationToken::is_cancelled) {
            return Ok(None);
        }

        Ok(Some(format!("{:x}", hasher.finalize())))
    }

    fn migrate_bundled_models(&self) -> Result<()> {
        // Check for bundled models and copy them to user directory
        let bundled_models = ["ggml-small.bin"]; // Add other bundled models here if any

        for filename in &bundled_models {
            let bundled_path = self.app_handle.path().resolve(
                &format!("resources/models/{}", filename),
                tauri::path::BaseDirectory::Resource,
            );

            if let Ok(bundled_path) = bundled_path {
                if bundled_path.exists() {
                    let user_path = self.models_dir.join(filename);

                    // Only copy if user doesn't already have the model
                    if !user_path.exists() {
                        info!("Migrating bundled model {} to user directory", filename);
                        fs::copy(&bundled_path, &user_path)?;
                        info!("Successfully migrated {}", filename);
                    }
                }
            }
        }

        Ok(())
    }

    /// Migrate GigaAM from the old single-file format (`giga-am-v3.int8.onnx`)
    /// to the new directory format expected by transcribe-rs 0.3.x
    /// (`giga-am-v3-int8/model.int8.onnx` + `vocab.txt`).
    fn migrate_gigaam_to_directory(&self) -> Result<()> {
        let old_file = self.models_dir.join("giga-am-v3.int8.onnx");
        let new_dir = self.models_dir.join("giga-am-v3-int8");

        if !old_file.exists() || new_dir.exists() {
            return Ok(());
        }

        info!("Migrating GigaAM from single-file to directory format");

        let vocab_path = self
            .app_handle
            .path()
            .resolve(
                "resources/models/gigaam_vocab.txt",
                tauri::path::BaseDirectory::Resource,
            )
            .map_err(|e| anyhow::anyhow!("Failed to resolve GigaAM vocab path: {}", e))?;

        fs::create_dir_all(&new_dir)?;
        fs::rename(&old_file, new_dir.join("model.int8.onnx"))?;
        fs::copy(&vocab_path, new_dir.join("vocab.txt"))?;

        let old_partial = self.models_dir.join("giga-am-v3.int8.onnx.partial");
        if old_partial.exists() {
            let _ = fs::remove_file(&old_partial);
        }

        info!("GigaAM migration complete");
        Ok(())
    }

    /// v1.0.49 listed a catalog quant found in the models dir as a custom
    /// model named after its file stem; it now keeps its catalog id. Moves
    /// settings saved under such a stem to that id while the model is on disk,
    /// so its selection and per-model settings carry over.
    fn migrate_catalog_quant_stem_ids(&self) {
        let mut settings = get_settings(&self.app_handle);
        let models = self.available_models.lock().unwrap();
        let changed = Self::rename_catalog_quant_stem_ids(&mut settings, &models);
        drop(models);
        if changed {
            write_settings(&self.app_handle, settings);
        }
    }

    fn rename_catalog_quant_stem_ids(
        settings: &mut crate::settings::AppSettings,
        models: &HashMap<String, ModelInfo>,
    ) -> bool {
        let catalog_id = |stem: &str| -> Option<String> {
            if models.contains_key(stem) {
                return None;
            }
            let (catalog_model, file) =
                crate::catalog::file_in_catalog(&format!("{stem}.gguf"), None)?;
            let id = format!("{}/{}", catalog_model.repo_id, file.filename);
            models
                .get(&id)
                .is_some_and(|model| model.is_downloaded)
                .then_some(id)
        };
        let mut changed = false;
        let mut rename = |id: &mut String| {
            if let Some(new_id) = catalog_id(id) {
                info!("Moving settings of model '{}' to '{}'", id, new_id);
                *id = new_id;
                changed = true;
            }
        };

        rename(&mut settings.selected_model);
        let profiles = settings.transcription_profiles.iter_mut().chain(
            settings
                .file_transcription_model_configs
                .values_mut()
                .filter_map(|config| config.profile_snapshot.as_mut()),
        );
        let selections = settings
            .file_transcription_model_selection
            .iter_mut()
            .chain(settings.live_sound_model_selection.iter_mut())
            .chain(profiles.filter_map(|profile| profile.stt_model_selection_override.as_mut()));
        for selection in selections {
            if selection.provider == crate::settings::TranscriptionProvider::Local {
                rename(&mut selection.model_id);
            }
        }
        for id in &mut settings.native_streaming_live_output_models {
            rename(id);
        }
        // The stem and the catalog id may both have been listed.
        let mut seen = HashSet::new();
        settings
            .native_streaming_live_output_models
            .retain(|id| seen.insert(id.clone()));

        changed |= Self::rename_keys(&mut settings.transcription_prompts, &catalog_id);
        changed |= Self::rename_keys(&mut settings.native_streaming_latency_presets, &catalog_id);
        // Keys are `provider|preset|model id`; older ones spell the provider `Local`.
        changed |= Self::rename_keys(&mut settings.file_transcription_model_configs, |key| {
            let mut parts = key.splitn(3, '|');
            let (provider, preset, id) = (parts.next()?, parts.next()?, parts.next()?);
            if provider != "local" && provider != "Local" {
                return None;
            }
            Some(format!("{provider}|{preset}|{}", catalog_id(id)?))
        });
        changed
    }

    /// Moves every entry whose key `new_key` renames. An entry already saved
    /// under the new key wins.
    fn rename_keys<V>(
        map: &mut HashMap<String, V>,
        new_key: impl Fn(&str) -> Option<String>,
    ) -> bool {
        let renames: Vec<(String, String)> = map
            .keys()
            .filter_map(|key| Some((key.clone(), new_key(key)?)))
            .collect();
        for (key, new_key) in &renames {
            if let Some(value) = map.remove(key) {
                map.entry(new_key.clone()).or_insert(value);
            }
        }
        !renames.is_empty()
    }

    fn update_download_status(&self) -> Result<()> {
        self.update_download_status_inner(true)
    }

    fn update_download_status_inner(&self, clean_stale_extractions: bool) -> Result<()> {
        // Reserve the worker registry throughout scanning and stale cleanup.
        // A live extraction is not an interrupted installation.
        let tokens = self.cancellation_tokens.lock().unwrap();
        let mut models = self.available_models.lock().unwrap();
        let mut vanished_models = Vec::new();

        for model in models.values_mut() {
            if tokens.contains_key(&model.id) {
                continue;
            }
            if let Some((repo_id, revision, filename)) = model_hf_source(model) {
                let mirrored = hf_file_has_local_mirror(&repo_id, &filename);
                let local_path = self.models_dir.join(&filename);
                let partial_path = self.models_dir.join(format!("{}.partial", &filename));
                model.is_downloaded = hf_cached_path(&repo_id, &revision, &filename).is_some()
                    || (mirrored && local_path.exists());
                model.is_downloading = false;
                model.partial_size = partial_path
                    .metadata()
                    .ok()
                    .filter(|_| mirrored)
                    .map(|metadata| metadata.len())
                    .unwrap_or(0);
                if !model.is_downloaded && Self::disappears_when_missing(model) {
                    vanished_models.push(model.id.clone());
                }
                continue;
            }

            if model.is_directory {
                // For directory-based models, check if the directory exists
                let model_path = self.models_dir.join(&model.filename);
                let partial_path = self.models_dir.join(format!("{}.partial", &model.filename));
                let extracting_path = self
                    .models_dir
                    .join(format!("{}.extracting", &model.filename));

                // Clean up any leftover .extracting directories from interrupted extractions
                if clean_stale_extractions
                    && extracting_path.exists()
                    && !super::model_storage::touched_recently(&extracting_path)
                {
                    warn!("Cleaning up interrupted extraction for model: {}", model.id);
                    let _ = fs::remove_dir_all(&extracting_path);
                }

                model.is_downloaded = super::model_storage::model_directory_is_complete(&model_path);
                model.is_downloading = false;

                // Get partial file size if it exists (for the .tar.gz being downloaded)
                if partial_path.exists() {
                    model.partial_size = partial_path.metadata().map(|m| m.len()).unwrap_or(0);
                } else {
                    model.partial_size = 0;
                }
            } else {
                // For file-based models (existing logic)
                let model_path = self.models_dir.join(&model.filename);
                let partial_path = self.models_dir.join(format!("{}.partial", &model.filename));

                model.is_downloaded = model_path.exists();
                model.is_downloading = false;

                // Get partial file size if it exists
                if partial_path.exists() {
                    model.partial_size = partial_path.metadata().map(|m| m.len()).unwrap_or(0);
                } else {
                    model.partial_size = 0;
                }
            }

            if !model.is_downloaded && Self::disappears_when_missing(model) {
                vanished_models.push(model.id.clone());
            }
        }

        for model_id in vanished_models {
            models.remove(&model_id);
        }

        Ok(())
    }

    pub fn take_missing_selection_notice(&self) -> Option<MissingModelSelectionNotice> {
        self.missing_selection_notice.lock().unwrap().take()
    }

    fn auto_select_model_if_needed(&self) -> Result<()> {
        let mut settings = get_settings(&self.app_handle);
        let mut missing_selection = None;
        let mut replacement_name = None;

        // Clear stale selection when selected model no longer exists in available list.
        if !settings.selected_model.is_empty() {
            let models = self.available_models.lock().unwrap();
            let exists = models.contains_key(&settings.selected_model);
            drop(models);

            if !exists {
                info!(
                    "Selected model '{}' not found in available models, clearing selection",
                    settings.selected_model
                );
                missing_selection = Some(settings.selected_model.clone());
                settings.selected_model = String::new();
                write_settings(&self.app_handle, settings.clone());
            }
        }

        // Decide under the lock, then release it before any settings write (disk I/O).
        let (selected_model_available, fallback_model) = {
            let models = self.available_models.lock().unwrap();
            let selected_model_available = if settings.selected_model.is_empty() {
                false
            } else {
                models
                    .get(&settings.selected_model)
                    .map(|model| model.is_downloaded)
                    .unwrap_or(false)
            };
            let fallback_model = if settings.selected_model.is_empty() || !selected_model_available {
                pick_recent_fallback(
                    &settings.recent_local_models,
                    missing_selection.as_deref(),
                    |id| models.get(id).is_some_and(|model| model.is_downloaded),
                )
                .and_then(|id| models.get(id))
                .or_else(|| models.values().find(|model| model.is_downloaded))
                .map(|model| (model.id.clone(), model.name.clone()))
            } else {
                None
            };
            (selected_model_available, fallback_model)
        };

        if selected_model_available
            && settings.recent_local_models.first() != Some(&settings.selected_model)
        {
            let mut updated_settings = settings.clone();
            push_recent_model(
                &mut updated_settings.recent_local_models,
                &settings.selected_model,
            );
            write_settings(&self.app_handle, updated_settings);
        }

        // If no model is selected or selected model is unavailable, prefer the model the
        // user used most recently, otherwise the first downloaded one.
        if settings.selected_model.is_empty() || !selected_model_available {
            if let Some((available_id, available_name)) = fallback_model {
                info!("Auto-selecting model: {} ({})", available_id, available_name);

                // Update settings with the selected model
                let mut updated_settings = settings.clone();
                updated_settings.selected_model = available_id.clone();
                push_recent_model(&mut updated_settings.recent_local_models, &available_id);
                if let Some(model) = self.get_model_info(&available_id) {
                    crate::shortcut::disable_preview_for_direct_output(&mut updated_settings, &model);
                }
                replacement_name = Some(available_name);
                write_settings(&self.app_handle, updated_settings);

                info!("Successfully auto-selected model: {}", available_id);
            } else if !settings.selected_model.is_empty() {
                warn!(
                    "Selected model {} is unavailable and no downloaded models were found.",
                    settings.selected_model
                );
            }
        }

        // Startup precedes the WebView listener. Retain the notice until the UI reads it.
        if let Some(model_id) = missing_selection {
            let auto_switched =
                replacement_name.is_some() && settings.auto_switch_unavailable_model;
            *self.missing_selection_notice.lock().unwrap() = Some(MissingModelSelectionNotice {
                missing_model: model_id,
                replacement_model: replacement_name,
                auto_switched,
            });
        }
        Ok(())
    }

    /// Discover custom transcribe.cpp models (.bin / .gguf files) in the models directory.
    /// Skips files that match predefined model filenames.
    fn discover_custom_transcribe_models(
        models_dir: &Path,
        available_models: &mut HashMap<String, ModelInfo>,
    ) -> Result<()> {
        if !models_dir.exists() {
            return Ok(());
        }

        // Collect predefined file model names to avoid duplicate entries. The fork still
        // ships legacy Whisper `.bin` entries alongside transcribe.cpp catalog models.
        // A Hugging Face cache model only of the same filename doesn't own the file.
        let predefined_filenames: HashSet<String> = available_models
            .values()
            .filter(|m| !m.is_directory && uses_models_dir(m))
            .map(|m| m.filename.clone())
            .collect();

        for entry in fs::read_dir(models_dir)? {
            let entry = match entry {
                Ok(entry) => entry,
                Err(e) => {
                    warn!("Failed to read models directory entry: {}", e);
                    continue;
                }
            };

            let path = entry.path();
            if !path.is_file() {
                continue;
            }

            let filename = match path.file_name().and_then(|name| name.to_str()) {
                Some(name) => name.to_string(),
                None => continue,
            };

            // Skip hidden files.
            if filename.starts_with('.') {
                continue;
            }

            let (model_id, is_gguf) = if let Some(stem) = filename.strip_suffix(".bin") {
                (stem.to_string(), false)
            } else if let Some(stem) = filename.strip_suffix(".gguf") {
                (stem.to_string(), true)
            } else {
                continue;
            };

            if predefined_filenames.contains(&filename) {
                continue;
            }

            // Any catalog quant, such as a mirror download of a former default,
            // keeps its catalog id and metadata instead of becoming custom.
            if let Some((catalog_model, catalog_file)) =
                crate::catalog::file_in_catalog(&filename, None)
            {
                let mut info = Self::catalog_model_info(catalog_model, catalog_file);
                info.is_downloaded = true;
                info!("Discovered catalog quant in models dir: {}", info.id);
                available_models.insert(info.id.clone(), info);
                continue;
            }

            if available_models.contains_key(&model_id) {
                continue;
            }

            let display_name = model_id
                .replace(['-', '_'], " ")
                .split_whitespace()
                .map(|word| {
                    let mut chars = word.chars();
                    match chars.next() {
                        None => String::new(),
                        Some(first) => first.to_uppercase().collect::<String>() + chars.as_str(),
                    }
                })
                .collect::<Vec<_>>()
                .join(" ");

            let size_mb = match path.metadata() {
                Ok(metadata) => metadata.len() / (1024 * 1024),
                Err(e) => {
                    warn!("Failed to read metadata for {}: {}", filename, e);
                    0
                }
            };

            let probe = if is_gguf {
                GgufHeaderProber.probe_file(&path)
            } else {
                CapabilityProbe::default()
            };
            let caps = local_caps(&probe);
            let display_name = probed_display_name(&probe).unwrap_or(display_name);
            let latency_kind = native_streaming_latency_kind(&model_id);

            info!(
                "Discovered custom transcribe.cpp model: {} ({}, {} MB, streaming={})",
                model_id, filename, size_mb, caps.supports_streaming
            );

            available_models.insert(
                model_id.clone(),
                ModelInfo {
                    id: model_id,
                    name: display_name,
                    description: "Not officially supported".to_string(),
                    filename,
                    url: None,
                    sha256: None,
                    size_mb,
                    is_downloaded: true,
                    is_downloading: false,
                    partial_size: 0,
                    is_directory: false,
                    engine_type: EngineType::TranscribeCpp,
                    accuracy_score: 0.0,
                    speed_score: 0.0,
                    supports_translation: caps.supports_translation,
                    supports_streaming: caps.supports_streaming,
                    native_streaming_latency_kind: latency_kind,
                    supports_language_detection: caps.supports_language_detection,
                    is_recommended: false,
                    supported_languages: caps.supported_languages,
                    is_custom: true,
                },
            );
        }

        Ok(())
    }

    fn discover_hf_cache_models(available_models: &mut HashMap<String, ModelInfo>) {
        for cache in hf_caches() {
            Self::discover_hf_cache_models_in(cache.path(), available_models);
        }
    }

    fn discover_hf_cache_models_in(
        cache_root: &Path,
        available_models: &mut HashMap<String, ModelInfo>,
    ) {
        if !cache_root.is_dir() {
            return;
        }

        let known_hf: HashSet<(String, String)> = available_models
            .values()
            .filter_map(model_hf_source)
            .map(|(repo_id, _revision, filename)| (repo_id, filename))
            .collect();
        let prober = GgufHeaderProber;

        let entries = match fs::read_dir(cache_root) {
            Ok(entries) => entries,
            Err(_) => return,
        };

        for entry in entries.flatten() {
            let folder = entry.file_name();
            let folder = folder.to_string_lossy();
            let Some(rest) = folder.strip_prefix("models--") else {
                continue;
            };
            let repo_id = rest.replace("--", "/");

            let caches = [Cache::new(cache_root.to_path_buf())];
            for snapshot in hf_snapshot_paths(&caches, &repo_id, "main") {
                let Some(revision) = snapshot.file_name().and_then(|name| name.to_str()) else {
                    continue;
                };
                let Ok(files) = fs::read_dir(&snapshot) else {
                    continue;
                };

                for file in files.flatten() {
                    let fname = file.file_name().to_string_lossy().to_string();
                    if !fname.ends_with(".gguf") || !file.path().is_file() {
                        continue;
                    }
                    if known_hf.contains(&(repo_id.clone(), fname.clone())) {
                        continue;
                    }

                    let model_id = format!("{}/{}", repo_id, fname);
                    if available_models.contains_key(&model_id) {
                        continue;
                    }

                    // Catalog quants of the same repo keep their catalog
                    // metadata; the catalog is authoritative for its own files.
                    if let Some((catalog_model, catalog_file)) =
                        crate::catalog::file_in_catalog(&fname, Some(&repo_id))
                    {
                        let mut info = Self::catalog_model_info(catalog_model, catalog_file);
                        info.is_downloaded = true;
                        info!(
                            "Discovered catalog quant in HF cache: {} ({})",
                            info.id, repo_id
                        );
                        available_models.insert(info.id.clone(), info);
                        continue;
                    }

                    let path = snapshot.join(&fname);
                    let probe = prober.probe_file(&path);
                    if probe.verdict != Compatibility::Compatible {
                        continue;
                    }
                    let caps = local_caps(&probe);
                    let size_mb = path
                        .metadata()
                        .map(|metadata| metadata.len() / (1024 * 1024))
                        .unwrap_or(0);
                    let display_name = probed_display_name(&probe)
                        .unwrap_or_else(|| fname.trim_end_matches(".gguf").to_string());
                    let latency_kind = native_streaming_latency_kind(&model_id);

                    info!("Discovered HF cache model: {} ({})", model_id, repo_id);
                    available_models.insert(
                        model_id.clone(),
                        ModelInfo {
                            id: model_id,
                            name: display_name,
                            description: format!("From Hugging Face cache: {}", repo_id),
                            filename: fname.clone(),
                            url: Some(hf_source_url(&repo_id, revision, &fname)),
                            sha256: None,
                            size_mb,
                            is_downloaded: true,
                            is_downloading: false,
                            partial_size: 0,
                            is_directory: false,
                            engine_type: EngineType::TranscribeCpp,
                            accuracy_score: 0.0,
                            speed_score: 0.0,
                            supports_translation: caps.supports_translation,
                            supports_streaming: caps.supports_streaming,
                            native_streaming_latency_kind: latency_kind,
                            supports_language_detection: caps.supports_language_detection,
                            is_recommended: false,
                            supported_languages: caps.supported_languages,
                            is_custom: false,
                        },
                    );
                }
            }
        }
    }

    /// Download one direct-HTTP file into a resumable partial path. This is
    /// shared by legacy URL models and the catalog mirror fallback. A stalled
    /// connection returns an error while preserving the partial file so the
    /// caller can retry or switch mirrors.
    async fn download_http_file(
        &self,
        model_id: &str,
        url: &str,
        partial_path: &Path,
        expected_size: Option<u64>,
        expected_sha256: Option<&str>,
        cancel_token: CancellationToken,
    ) -> Result<bool> {
        if let Some(expected) = expected_size {
            if partial_path
                .metadata()
                .map(|metadata| metadata.len())
                .unwrap_or(0)
                == expected
            {
                if let Some(expected_sha256) = expected_sha256 {
                    let path = partial_path.to_path_buf();
                    let expected = expected_sha256.to_string();
                    let id = model_id.to_string();
                    let verification_token = cancel_token.clone();
                    let completed = tokio::task::spawn_blocking(move || {
                        Self::verify_sha256_cancellable(
                            &path,
                            Some(&expected),
                            &id,
                            Some(&verification_token),
                        )
                    })
                    .await
                    .map_err(|error| anyhow::anyhow!("SHA256 task panicked: {}", error))??;
                    if !completed {
                        self.finish_cancelled_partial_download(model_id, partial_path);
                        return Ok(false);
                    }
                }
                if cancel_token.is_cancelled() {
                    self.finish_cancelled_partial_download(model_id, partial_path);
                    return Ok(false);
                }
                return Ok(true);
            }
        }

        let client = reqwest::Client::builder()
            .connect_timeout(DOWNLOAD_CONNECT_TIMEOUT)
            .build()?;
        let mut resume_from = partial_path
            .metadata()
            .map(|metadata| metadata.len())
            .unwrap_or(0);

        if let Some(expected) = expected_size {
            if resume_from > expected {
                let _ = fs::remove_file(partial_path);
                resume_from = 0;
            }
        }

        if resume_from > 0 {
            info!(
                "Resuming model download {} from byte {} via {}",
                model_id, resume_from, url
            );
        } else {
            info!("Starting model download {} from {}", model_id, url);
        }

        let mut request = client.get(url);
        if resume_from > 0 {
            request = request.header("Range", format!("bytes={}-", resume_from));
        }
        let mut response = tokio::select! {
            _ = cancel_token.cancelled() => {
                self.finish_cancelled_partial_download(model_id, partial_path);
                return Ok(false);
            }
            response = tokio::time::timeout(DOWNLOAD_STALL_TIMEOUT, request.send()) => {
                response.map_err(|_| anyhow::anyhow!("Download stalled while connecting to {}", url))??
            }
        };

        // 416: the partial file is already as long as the server's file, or longer.
        if resume_from > 0
            && matches!(
                response.status(),
                reqwest::StatusCode::OK | reqwest::StatusCode::RANGE_NOT_SATISFIABLE
            )
        {
            warn!(
                "Could not resume the download of {} (HTTP {}); restarting from zero",
                model_id,
                response.status()
            );
            drop(response);
            let _ = fs::remove_file(partial_path);
            resume_from = 0;
            response = tokio::select! {
                _ = cancel_token.cancelled() => {
                    self.finish_cancelled_partial_download(model_id, partial_path);
                    return Ok(false);
                }
                response = tokio::time::timeout(DOWNLOAD_STALL_TIMEOUT, client.get(url).send()) => {
                    response.map_err(|_| anyhow::anyhow!("Download stalled while restarting {}", model_id))??
                }
            };
        }

        if !response.status().is_success()
            && response.status() != reqwest::StatusCode::PARTIAL_CONTENT
        {
            return Err(anyhow::anyhow!(
                "Failed to download {}: HTTP {}",
                model_id,
                response.status()
            ));
        }

        if resume_from > 0 && response.status() != reqwest::StatusCode::PARTIAL_CONTENT {
            return Err(anyhow::anyhow!(
                "Server returned an invalid resume response for {}",
                model_id
            ));
        }

        let total_size = expected_size.or_else(|| {
            response.content_length().map(|length| {
                if resume_from > 0 {
                    resume_from + length
                } else {
                    length
                }
            })
        });
        let mut downloaded = resume_from;
        let mut stream = response.bytes_stream();
        let mut file = if resume_from > 0 {
            fs::OpenOptions::new()
                .create(true)
                .append(true)
                .open(partial_path)?
        } else {
            fs::File::create(partial_path)?
        };

        let emit_progress = |downloaded: u64| {
            let total = total_size.unwrap_or(0);
            let _ = self.app_handle.emit(
                "model-download-progress",
                &DownloadProgress {
                    model_id: model_id.to_string(),
                    downloaded,
                    total,
                    percentage: if total > 0 {
                        (downloaded as f64 / total as f64) * 100.0
                    } else {
                        0.0
                    },
                },
            );
        };
        emit_progress(downloaded);

        loop {
            tokio::select! {
                _ = cancel_token.cancelled() => {
                    drop(file);
                    self.finish_cancelled_partial_download(model_id, partial_path);
                    return Ok(false);
                }
                chunk_result = tokio::time::timeout(DOWNLOAD_STALL_TIMEOUT, stream.next()) => {
                    let chunk_result = chunk_result
                        .map_err(|_| anyhow::anyhow!(
                            "Download stalled for {}: no data for {} seconds",
                            model_id,
                            DOWNLOAD_STALL_TIMEOUT.as_secs()
                        ))?;
                    match chunk_result {
                        Some(Ok(chunk)) => {
                            file.write_all(&chunk)?;
                            downloaded = downloaded.saturating_add(chunk.len() as u64);
                            emit_progress(downloaded);
                        }
                        Some(Err(error)) => return Err(error.into()),
                        None => break,
                    }
                }
            }
        }

        file.flush()?;
        drop(file);

        let actual_size = partial_path.metadata()?.len();
        if let Some(expected) = total_size {
            if actual_size != expected {
                return Err(anyhow::anyhow!(
                    "Download incomplete for {}: expected {} bytes, got {} bytes",
                    model_id,
                    expected,
                    actual_size
                ));
            }
        }

        if let Some(expected_sha256) = expected_sha256 {
            let _ = self.app_handle.emit("model-verification-started", model_id);
            let path = partial_path.to_path_buf();
            let expected = expected_sha256.to_string();
            let id = model_id.to_string();
            let verification_token = cancel_token.clone();
            let completed = tokio::task::spawn_blocking(move || {
                Self::verify_sha256_cancellable(
                    &path,
                    Some(&expected),
                    &id,
                    Some(&verification_token),
                )
            })
            .await
            .map_err(|error| anyhow::anyhow!("SHA256 task panicked: {}", error))??;
            if !completed {
                self.finish_cancelled_partial_download(model_id, partial_path);
                return Ok(false);
            }
            if cancel_token.is_cancelled() {
                self.finish_cancelled_partial_download(model_id, partial_path);
                return Ok(false);
            }
            let _ = self
                .app_handle
                .emit("model-verification-completed", model_id);
        }

        Ok(true)
    }

    // hf-hub publishes the snapshot before returning, even if cancellation
    // raced with its final rename. Only touch the file this transfer produced.
    async fn verify_hf_download(
        path: PathBuf,
        expected: Option<&str>,
        model_id: &str,
        cancel_token: &CancellationToken,
    ) -> Result<bool> {
        if let Some(expected) = expected {
            let file = path.clone();
            let id = model_id.to_string();
            let expected = expected.to_string();
            let token = cancel_token.clone();
            tokio::task::spawn_blocking(move || {
                Self::verify_sha256_cancellable(&file, Some(&expected), &id, Some(&token))
            })
            .await
            .map_err(|error| anyhow::anyhow!("SHA256 task panicked: {}", error))??;
        }
        if cancel_token.is_cancelled() {
            remove_hf_cached_copies(&[path])?;
            return Ok(false);
        }
        Ok(true)
    }

    async fn run_hf_download_attempt<F>(
        download: F,
        attempt_token: CancellationToken,
        last_activity: impl Fn() -> std::time::Instant + Send + 'static,
        stall_timeout: std::time::Duration,
        watchdog_poll: std::time::Duration,
        cancel_grace: std::time::Duration,
    ) -> std::result::Result<PathBuf, ApiError>
    where
        F: std::future::Future<Output = std::result::Result<PathBuf, ApiError>>,
    {
        if attempt_token.is_cancelled() {
            return Err(ApiError::Cancelled);
        }

        let watchdog_token = attempt_token.clone();
        let watchdog = tokio::spawn(async move {
            loop {
                tokio::time::sleep(watchdog_poll).await;
                if watchdog_token.is_cancelled() {
                    break;
                }
                if last_activity().elapsed() > stall_timeout {
                    watchdog_token.cancel();
                    break;
                }
            }
        });

        tokio::pin!(download);
        let transfer = tokio::select! {
            res = &mut download => res,
            _ = attempt_token.cancelled() => {
                // hf-hub awaits metadata and sequential connect requests without
                // observing the cancellation token. Give its own cancellation path
                // (chunk JoinSet shutdown, lock release, or an in-flight rename)
                // a brief window before dropping the future.
                match tokio::time::timeout(cancel_grace, &mut download).await {
                    Ok(res) => res,
                    Err(_) => Err(ApiError::Cancelled),
                }
            }
        };

        watchdog.abort();
        let _ = watchdog.await;
        // An unrelated error racing with cancellation must not turn a user cancel
        // into a failed download, or hide a stall. A published file is kept so the
        // caller can remove it or use it.
        match transfer {
            Err(_) if attempt_token.is_cancelled() => Err(ApiError::Cancelled),
            transfer => transfer,
        }
    }

    async fn download_hf_model(
        &self,
        model_info: &ModelInfo,
        repo_id: String,
        revision: String,
        filename: String,
        cancel_token: CancellationToken,
    ) -> Result<bool> {
        if hf_cached_path(&repo_id, &revision, &filename).is_some()
            || (hf_file_has_local_mirror(&repo_id, &filename)
                && self.models_dir.join(&filename).exists())
        {
            self.update_download_status()?;
            return Ok(true);
        }

        {
            let mut models = self.available_models.lock().unwrap();
            if let Some(model) = models.get_mut(&model_info.id) {
                model.is_downloading = true;
                model.partial_size = 0;
            }
        }

        // `true` means the download completed; `false` is a user cancellation.
        // Keeping cancellation distinct lets cleanup run without turning it
        // into a model-download-failed event in the command wrapper.
        let result: Result<bool> = async {
            let _ = self.app_handle.emit(
                "model-download-progress",
                &DownloadProgress {
                    model_id: model_info.id.clone(),
                    downloaded: 0,
                    total: model_info.size_mb.saturating_mul(1024 * 1024),
                    percentage: 0.0,
                },
            );

            let progress = HfDownloadProgress::new(
                self.app_handle.clone(),
                model_info.id.clone(),
                model_info.size_mb.saturating_mul(1024 * 1024),
            );
            let mut last_error = "no download attempt was made".to_string();
            for attempt in 1..=HF_DOWNLOAD_ATTEMPTS {
                if cancel_token.is_cancelled() {
                    return Ok(false);
                }

                // Fresh stall budget per attempt (a previous metadata stall
                // never reaches Progress::init).
                progress.touch_activity();

                // Every catalog repository is public. Ignore cached credentials
                // so an expired token cannot break a public model download.
                // Use the same HF_HOME as lookup, verification and deletion, including portable mode.
                let api = ApiBuilder::from_cache(Cache::from_env()).with_token(None).build()?;
                let repo = api.repo(Repo::with_revision(
                    repo_id.clone(),
                    RepoType::Model,
                    revision.clone(),
                ));
                let attempt_token = cancel_token.child_token();
                let watchdog_progress = progress.clone();
                let transfer = Self::run_hf_download_attempt(
                    repo.download_with_progress_cancellable(
                        &filename,
                        progress.clone(),
                        attempt_token.clone(),
                    ),
                    attempt_token,
                    move || watchdog_progress.last_activity(),
                    DOWNLOAD_STALL_TIMEOUT,
                    HF_WATCHDOG_POLL_INTERVAL,
                    HF_CANCEL_GRACE_PERIOD,
                )
                .await;

                match transfer {
                    Ok(path) => {
                        match Self::verify_hf_download(
                            path, model_info.sha256.as_deref(), &model_info.id, &cancel_token,
                        ).await {
                            Ok(false) => return Ok(false),
                            Ok(true) => {
                                self.update_download_status()?;
                                info!("Successfully downloaded HF model {}", model_info.id);
                                return Ok(true);
                            }
                            Err(error) => {
                                last_error = error.to_string();
                            }
                        }
                    }
                    Err(ApiError::Cancelled) if cancel_token.is_cancelled() => {
                        info!("HF download cancelled for: {}", model_info.id);
                        return Ok(false);
                    }
                    Err(ApiError::Cancelled) => {
                        last_error = format!(
                            "transfer stalled for more than {} seconds",
                            DOWNLOAD_STALL_TIMEOUT.as_secs()
                        );
                    }
                    Err(error) => {
                        last_error = format!("Hugging Face download failed: {}", error);
                    }
                }

                if attempt < HF_DOWNLOAD_ATTEMPTS {
                    let delay = std::time::Duration::from_secs(attempt as u64);
                    warn!(
                        "HF download attempt {}/{} failed for {}; retrying in {}s: {}",
                        attempt,
                        HF_DOWNLOAD_ATTEMPTS,
                        model_info.id,
                        delay.as_secs(),
                        last_error
                    );
                    tokio::select! {
                        _ = cancel_token.cancelled() => return Ok(false),
                        _ = tokio::time::sleep(delay) => {}
                    }
                }
            }

            let partial_path = self.models_dir.join(format!("{}.partial", &filename));
            for mirror in crate::catalog::mirror_fallbacks(&model_info.id) {
                if cancel_token.is_cancelled() {
                    return Ok(false);
                }
                info!(
                    "Falling back to model mirror for {}: {}",
                    model_info.id, mirror.url
                );
                match self
                    .download_http_file(
                        &model_info.id,
                        &mirror.url,
                        &partial_path,
                        Some(mirror.size_bytes),
                        Some(&mirror.sha256),
                        cancel_token.clone(),
                    )
                    .await
                {
                    Ok(true) => {
                        let model_path = self.models_dir.join(&filename);
                        if model_path.exists() {
                            let _ = fs::remove_file(&model_path);
                        }
                        fs::rename(&partial_path, &model_path)?;
                        self.update_download_status()?;
                        info!(
                            "Successfully downloaded model {} from mirror",
                            model_info.id
                        );
                        return Ok(true);
                    }
                    Ok(false) => return Ok(false),
                    Err(error) => {
                        last_error = format!("{}: {}", mirror.url, error);
                        warn!("Model mirror failed for {}: {}", model_info.id, error);
                    }
                }
            }

            Err(anyhow::anyhow!(
                "Hugging Face download failed after {} attempts: {}",
                HF_DOWNLOAD_ATTEMPTS,
                last_error
            ))
        }
        .await;

        let completed = matches!(&result, Ok(true));
        let cancelled = matches!(&result, Ok(false));

        if !completed {
            let mut models = self.available_models.lock().unwrap();
            if let Some(model) = models.get_mut(&model_info.id) {
                model.is_downloading = false;
                model.partial_size = self
                    .models_dir
                    .join(format!("{}.partial", &filename))
                    .metadata()
                    .map(|metadata| metadata.len())
                    .unwrap_or(0);
            }
        }
        if cancelled {
            let _ = self
                .app_handle
                .emit("model-download-cancelled", &model_info.id);
        }

        result
    }

    fn download_detector_for_model(&self, model: &ModelInfo) {
        let languages = crate::language_detection::policy::ModelLanguages {
            languages: &model.supported_languages,
            detects: model.supports_language_detection,
            streaming: model.supports_streaming,
        };
        if !crate::language_detection::policy::requires_language_detector(&languages) { return; }

        if self.language_detector_path().is_some() { return; }
        // The detector is a shared, independently cancellable download. A
        // completed STT install must not remain at 100% waiting for it.
        let Some(manager) = self.app_handle.try_state::<Arc<ModelManager>>() else { return; };
        let manager = Arc::clone(&manager);
        tauri::async_runtime::spawn(async move {
            if let Err(error) = manager.download_language_detector().await {
                if manager.language_detector_download_progress().is_none() {
                    warn!("Could not download language detector: {error:#}");
                }
            }
        });
    }

    pub async fn download_model(&self, model_id: &str) -> Result<()> {
        let cancel_token = {
            let mut tokens = self.cancellation_tokens.lock().unwrap();
            reserve_model_download(&mut tokens, model_id)?
        };
        let _download_guard = ModelDownloadGuard { manager: self, model_id };
        let model_info = {
            let mut models = self.available_models.lock().unwrap();
            if let Some(model) = models.get_mut(model_id) {
                model.is_downloading = true;
            }
            models.get(model_id).cloned()
        };

        let model_info =
            model_info.ok_or_else(|| anyhow::anyhow!("Model not found: {}", model_id))?;

        if let Some((repo_id, revision, filename)) = model_hf_source(&model_info) {
            let completed = self
                .download_hf_model(&model_info, repo_id, revision, filename, cancel_token.clone())
                .await?;
            if completed {
                let _ = self.app_handle.emit("model-download-complete", model_id);
                self.download_detector_for_model(&model_info);
            }
            return Ok(());
        }

        let url = model_info
            .url.clone()
            .ok_or_else(|| anyhow::anyhow!("No download URL for model"))?;
        let model_path = self.models_dir.join(&model_info.filename);
        let partial_path = self
            .models_dir
            .join(format!("{}.partial", &model_info.filename));

        if model_path.exists() {
            if model_info.is_directory && !super::model_storage::model_directory_is_complete(&model_path) {
                anyhow::bail!("Model cleanup is incomplete; finish removing its files before downloading it again");
            }
            if partial_path.exists() {
                let _ = fs::remove_file(&partial_path);
            }
            self.update_download_status()?;
            let _ = self.app_handle.emit("model-download-complete", model_id);
            self.download_detector_for_model(&model_info);
            return Ok(());
        }

        {
            let mut models = self.available_models.lock().unwrap();
            if let Some(model) = models.get_mut(model_id) {
                model.is_downloading = true;
            }
        }

        let result: Result<()> = async {
            let completed = self
                .download_http_file(
                    model_id,
                    &url,
                    &partial_path,
                    None,
                    model_info.sha256.as_deref(),
                    cancel_token.clone(),
                )
                .await?;
            if !completed {
                return Ok(());
            }
            if cancel_token.is_cancelled() {
                self.finish_cancelled_partial_download(model_id, &partial_path);
                return Ok(());
            }

            if model_info.is_directory {
                let _ = self.app_handle.emit("model-extraction-started", model_id);
                info!("Extracting archive for directory-based model: {}", model_id);

                let temp_extract_dir = self
                    .models_dir
                    .join(format!("{}.extracting", &model_info.filename));
                let final_model_dir = self.models_dir.join(&model_info.filename);

                if temp_extract_dir.exists() {
                    let _ = fs::remove_dir_all(&temp_extract_dir);
                }
                fs::create_dir_all(&temp_extract_dir)?;

                let extraction_partial_path = partial_path.clone();
                let extraction_temp_dir = temp_extract_dir.clone();
                let extraction_final_dir = final_model_dir.clone();
                let extraction_token = cancel_token.clone();
                let extraction_result: Result<bool> = match tokio::task::spawn_blocking(move || {
                    let tar_gz = File::open(&extraction_partial_path)?;
                    let tar = GzDecoder::new(CancellationAwareReader {
                        inner: tar_gz,
                        cancel_token: extraction_token.clone(),
                    });
                    let mut archive = Archive::new(tar);
                    for entry in archive.entries()? {
                        if extraction_token.is_cancelled() {
                            return Ok(false);
                        }
                        let mut entry = entry?;
                        entry.unpack_in(&extraction_temp_dir)?;
                    }

                    if extraction_token.is_cancelled() {
                        return Ok(false);
                    }

                    let extracted_dirs: Vec<_> = fs::read_dir(&extraction_temp_dir)?
                        .filter_map(|entry| entry.ok())
                        .filter(|entry| entry.file_type().map(|ft| ft.is_dir()).unwrap_or(false))
                        .collect();

                    if extracted_dirs.len() == 1 {
                        let source_dir = extracted_dirs[0].path();
                        if extraction_final_dir.exists() {
                            fs::remove_dir_all(&extraction_final_dir)?;
                        }
                        fs::rename(&source_dir, &extraction_final_dir)?;
                        let _ = fs::remove_dir_all(&extraction_temp_dir);
                    } else {
                        if extraction_final_dir.exists() {
                            fs::remove_dir_all(&extraction_final_dir)?;
                        }
                        fs::rename(&extraction_temp_dir, &extraction_final_dir)?;
                    }

                    Ok(true)
                })
                .await
                {
                    Ok(result) => result,
                    Err(error) => Err(anyhow::anyhow!("Model extraction task panicked: {}", error)),
                };

                match extraction_result {
                    Ok(false) => {
                        let _ = fs::remove_dir_all(&temp_extract_dir);
                        self.finish_cancelled_partial_download(model_id, &partial_path);
                        return Ok(());
                    }
                    Ok(true) => {}
                    Err(_) if cancel_token.is_cancelled() => {
                        let _ = fs::remove_dir_all(&temp_extract_dir);
                        self.finish_cancelled_partial_download(model_id, &partial_path);
                        return Ok(());
                    }
                    Err(error) => {
                        let error_msg = format!("Failed to extract archive: {}", error);
                        let _ = fs::remove_dir_all(&temp_extract_dir);
                        let _ = fs::remove_file(&partial_path);
                        let _ = self.app_handle.emit(
                            "model-extraction-failed",
                            &serde_json::json!({
                                "model_id": model_id,
                                "error": error_msg
                            }),
                        );
                        return Err(anyhow::anyhow!(error_msg));
                    }
                }

                info!("Successfully extracted archive for model: {}", model_id);
                let _ = self.app_handle.emit("model-extraction-completed", model_id);
                let _ = fs::remove_file(&partial_path);
            } else {
                fs::rename(&partial_path, &model_path)?;
            }

            {
                let mut models = self.available_models.lock().unwrap();
                if let Some(model) = models.get_mut(model_id) {
                    model.is_downloading = false;
                    model.is_downloaded = true;
                    model.partial_size = 0;
                }
            }

            let _ = self.app_handle.emit("model-download-complete", model_id);
            self.download_detector_for_model(&model_info);

            info!(
                "Successfully downloaded model {} to {:?}",
                model_id, model_path
            );

            Ok(())
        }
        .await;

        if result.is_err() {
            self.clear_download_state(model_id, &partial_path);
        }

        result
    }

    pub(crate) fn local_model_storage(&self) -> Vec<super::model_storage::LocalModelStorageEntry> {
        use super::model_storage::{managed_child, storage_bytes, LocalModelStorageEntry};

        let models = self.get_available_models();
        let caches = hf_caches();
        let local: HashSet<&str> = models.iter().filter(|model| uses_models_dir(model)).map(|model| model.id.as_str()).collect();
        models.iter().cloned().filter_map(|model| {
            let uses_local = local.contains(model.id.as_str());
            let owns_local_files = uses_local && !models.iter().any(|other| other.id != model.id
                && local.contains(other.id.as_str())
                && (model_hf_source(other).is_some(), &other.id) < (model_hf_source(&model).is_some(), &model.id)
                && super::model_storage::local_mirror_is_shared(&self.models_dir, &model.filename, [other.filename.as_str()]));
            let mut entry = LocalModelStorageEntry {
                id: model.id.clone(), name: model.name.clone(), kind: "stt".into(),
                bytes: 0, bytes_known: true, shared_cache_bytes: 0, blocked_reason: None,
            };
            let measure = || -> Result<(u64, u64, bool)> {
                let mut bytes = 0_u64;
                let mut local_files_present = false;
                for suffix in ["", ".partial", ".extracting"].into_iter().filter(|_| uses_local) {
                    let path = managed_child(&self.models_dir, &format!("{}{suffix}", model.filename))?;
                    local_files_present |= path.try_exists()?;
                    if owns_local_files { bytes = bytes.saturating_add(storage_bytes(&path)?); }
                }
                let (freed, shared) = hf_cached_copies_bytes(&hf_cleanup_copies(&caches, &model)?)?;
                Ok((bytes.saturating_add(freed), shared, local_files_present))
            };
            let mut local_files_present = false;
            match measure() {
                Ok((bytes, shared, present)) => { entry.bytes = bytes; entry.shared_cache_bytes = shared; local_files_present = present; }
                Err(error) => { entry.bytes_known = false; entry.blocked_reason = Some(error.to_string()); }
            }
            if model.is_downloading {
                entry.blocked_reason = Some("Wait for the model download or extraction to finish, or cancel it first".into());
            }
            (local_files_present || entry.bytes > 0 || entry.shared_cache_bytes > 0 || model.is_downloaded || model.is_downloading || entry.blocked_reason.is_some())
                .then_some(entry)
        }).collect()
    }

    /// Bytes cleaning up all these models together frees, see `cleanup_bytes_in`.
    pub(crate) fn local_cleanup_bytes(&self, selected: &HashSet<String>) -> Result<u64> {
        cleanup_bytes_in(&self.models_dir, &hf_caches(), &self.get_available_models(), selected)
    }

    pub(crate) fn local_model_file_path(&self, model_id: &str) -> Result<PathBuf> {
        let model = self.get_model_info(model_id).ok_or_else(|| anyhow::anyhow!("Model not found"))?;
        if !uses_models_dir(&model) {
            anyhow::bail!("Model has no file in the models folder");
        }
        Ok(super::model_storage::managed_child(&self.models_dir, &model.filename)?)
    }

    pub(crate) fn delete_model_in_scope(&self, model_id: &str, selected_model_ids: &HashSet<String>) -> Result<()> {
        debug!("ModelManager: delete_model called for: {}", model_id);

        // Serialize removal with download admission, including extraction and
        // cancelled workers that have not finished cleaning up yet.
        let tokens = self.cancellation_tokens.lock().unwrap();
        if tokens.contains_key(model_id) {
            anyhow::bail!("Cancel the active model download and wait for it to stop before cleanup");
        }

        let (model_info, local_file_owners) = {
            let models = self.available_models.lock().unwrap();
            let model = models.get(model_id).cloned();
            if let Some(target) = model.as_ref().filter(|target| uses_models_dir(target)) {
                // A selected alias can start downloading after the UI scan.
                // Its worker owns the same mirror/partial even under another ID.
                if super::model_storage::local_mirror_is_shared(&self.models_dir, &target.filename,
                    models.values().filter(|other| tokens.contains_key(&other.id) && uses_models_dir(other))
                        .map(|other| other.filename.as_str())) {
                    anyhow::bail!("Wait for downloads sharing this model's files to stop before cleanup");
                }
            }
            let owners: Vec<String> = models.values()
                .filter(|other| !selected_model_ids.contains(&other.id) && uses_models_dir(other))
                .map(|other| other.filename.clone()).collect();
            (model, owners)
        };

        let model_info =
            model_info.ok_or_else(|| anyhow::anyhow!("Model not found: {}", model_id))?;

        debug!("ModelManager: Found model info: {:?}", model_info);

        if let Some((repo_id, revision, filename)) = model_hf_source(&model_info) {
            let removal = (|| -> Result<bool> {
            let mut deleted_something = false;
            let active_paths = hf_cached_paths_in(
                &[Cache::from_env()], &repo_id, &revision, &filename,
            );
            let active_has_file = active_paths.iter().any(|path| path.is_file());
            if !active_has_file && hf_cached_path(&repo_id, &revision, &filename).is_some() {
                return Err(anyhow::anyhow!(
                    "This model is stored in the read-only legacy Hugging Face cache. Remove it from that cache manually if needed."
                ));
            }
            // A same-named models-dir file next to a model without a mirror is
            // a custom model's, so only mirrored files are removed with it.
            if hf_file_has_local_mirror(&repo_id, &filename) {
                if !active_has_file && super::model_storage::local_mirror_is_shared(
                    &self.models_dir, &filename, local_file_owners.iter().map(String::as_str),
                ) {
                    anyhow::bail!("This local file is used by another unselected model; select its model too before deleting it");
                }
                deleted_something |= super::model_storage::remove_hf_local_files(
                    &self.models_dir, &filename, local_file_owners.iter().map(String::as_str),
                )?;
            }
            // Every snapshot's entry for this filename belongs to this model,
            // or it would stay downloaded through another revision. Blobs that
            // other files in the repository still use stay for them.
            deleted_something |= remove_hf_cached_copies(&active_paths)?;

            if !deleted_something {
                debug!(
                    "ModelManager: no HF cache or mirrored files found for {}; clearing stale state",
                    model_id
                );
            }

            Ok(deleted_something)
            })();
            drop(tokens);
            self.update_download_status_inner(false)?;
            if let Err(error) = removal {
                let _ = self.app_handle.emit("models-updated", ());
                return Err(error);
            }
            let _ = self.app_handle.emit("model-deleted", model_id);
            return Ok(());
        }

        if super::model_storage::local_mirror_is_shared(&self.models_dir, &model_info.filename,
            local_file_owners.iter().map(String::as_str)) {
            anyhow::bail!("This local file is used by another unselected model; select its model too before deleting it");
        }
        let removal = super::model_storage::remove_model_files(
            &self.models_dir, &model_info.filename, model_info.is_directory,
        );
        if removal.is_err() {
            drop(tokens);
            // A failed removal may already have removed the complete model.
            let refresh = self.update_download_status_inner(false);
            if model_info.is_directory {
                // A partially removed directory is not a usable installation,
                // even when its top-level folder survived a locked child.
                self.mark_model_unavailable(model_id);
            }
            let _ = self.app_handle.emit("models-updated", ());
            refresh?;
            return removal.map(|_| ()).map_err(Into::into);
        }
        let deleted_something = removal?;

        if !deleted_something {
            debug!(
                "ModelManager: no files found on disk for {}; clearing stale state",
                model_id
            );
        }

        drop(tokens);
        // Custom models have no download URL and should disappear after deletion.
        if model_info.is_custom {
            let mut models = self.available_models.lock().unwrap();
            models.remove(model_id);
            debug!("ModelManager: removed custom model from available models");
        } else {
            self.update_download_status_inner(false)?;
            debug!("ModelManager: download status updated");
        }

        // Notify UI/state stores that a model was deleted
        let _ = self.app_handle.emit("model-deleted", model_id);

        Ok(())
    }

    /// Reconcile a model that was advertised as downloaded but whose file has
    /// disappeared since the last scan. This does not touch the persisted
    /// selection: catalog models can be downloaded on demand by the fork.
    fn mark_model_unavailable(&self, model_id: &str) {
        let removed = {
            let mut models = self.available_models.lock().unwrap();
            let should_remove = models
                .get(model_id)
                .is_some_and(Self::disappears_when_missing);
            if should_remove {
                models.remove(model_id);
                true
            } else if let Some(model) = models.get_mut(model_id) {
                model.is_downloaded = false;
                false
            } else {
                return;
            }
        };

        if removed {
            info!("Removing vanished discovered model '{}'", model_id);
        } else {
            info!("Marking model '{}' as unavailable on disk", model_id);
        }
        let _ = self.app_handle.emit("models-updated", ());
    }

    pub fn get_model_path(&self, model_id: &str) -> Result<PathBuf> {
        let model_info = self
            .get_model_info(model_id)
            .ok_or_else(|| anyhow::anyhow!("Model not found: {}", model_id))?;

        if !model_info.is_downloaded {
            return Err(anyhow::anyhow!("Model not available: {}", model_id));
        }

        // Ensure we don't return partial files/directories
        if model_info.is_downloading {
            return Err(anyhow::anyhow!(
                "Model is currently downloading: {}",
                model_id
            ));
        }

        if let Some((repo_id, revision, filename)) = model_hf_source(&model_info) {
            if let Some(path) = hf_cached_path(&repo_id, &revision, &filename) {
                return Ok(path);
            }
            let local_path = self.models_dir.join(&filename);
            if hf_file_has_local_mirror(&repo_id, &filename) && local_path.exists() {
                return Ok(local_path);
            }
            self.mark_model_unavailable(model_id);
            return Err(anyhow::anyhow!(
                "Complete model file not found in HF cache or mirror directory: {}",
                model_id
            ));
        }

        let model_path = self.models_dir.join(&model_info.filename);
        let partial_path = self
            .models_dir
            .join(format!("{}.partial", &model_info.filename));

        if model_info.is_directory {
            if !model_path.exists() || !model_path.is_dir() {
                self.mark_model_unavailable(model_id);
                return Err(anyhow::anyhow!(
                    "Complete model directory not found: {}",
                    model_id
                ));
            }
            if partial_path.exists() {
                return Err(anyhow::anyhow!(
                    "Model directory is incomplete: {}",
                    model_id
                ));
            }
            Ok(model_path)
        } else {
            if !model_path.exists() {
                self.mark_model_unavailable(model_id);
                return Err(anyhow::anyhow!(
                    "Complete model file not found: {}",
                    model_id
                ));
            }
            if partial_path.exists() {
                return Err(anyhow::anyhow!("Model file is incomplete: {}", model_id));
            }
            Ok(model_path)
        }
    }

    pub fn cancel_download(&self, model_id: &str) -> Result<()> {
        debug!("ModelManager: cancel_download called for: {}", model_id);

        let model_info = {
            let models = self.available_models.lock().unwrap();
            models.get(model_id).cloned()
        };

        let model_info =
            model_info.ok_or_else(|| anyhow::anyhow!("Model not found: {}", model_id))?;

        // Cancel the download task via cancellation token.
        let tokens = self.cancellation_tokens.lock().unwrap();
        let cancellation_sent = {
            if let Some(token) = tokens.get(model_id) {
                token.cancel();
                info!("Cancellation signal sent for model: {}", model_id);
                true
            } else {
                debug!("No active download found for model: {}", model_id);
                false
            }
        };

        if cancellation_sent {
            // The active worker owns its partial/cache files. It will observe
            // the token, stop verification/extraction, clean up, and only then
            // publish the final non-downloading state. This avoids deleting a
            // file from under a blocking worker or starting a replacement
            // worker before the old one has actually exited.
            info!("Download cancellation requested for: {}", model_id);
            return Ok(());
        }

        // No worker owns this stale partial state, so it is safe to clean up
        // synchronously.
        {
            let mut models = self.available_models.lock().unwrap();
            if let Some(model) = models.get_mut(model_id) {
                model.is_downloading = false;
                model.partial_size = 0;
            }
        }

        // Delete the partial file so the model returns to "downloadable" state
        let partial_path = self
            .models_dir
            .join(format!("{}.partial", &model_info.filename));
        if partial_path.exists() {
            if let Err(e) = fs::remove_file(&partial_path) {
                warn!("Failed to delete partial file {:?}: {}", partial_path, e);
            } else {
                info!(
                    "Deleted partial file for cancelled download: {:?}",
                    partial_path
                );
            }
        }

        // Keep the token map locked through stale-file cleanup so a new worker
        // cannot acquire this path while it is being removed.
        drop(tokens);

        info!("Download cancelled for: {}", model_id);
        Ok(())
    }
}

fn reserve_model_download(
    tokens: &mut HashMap<String, CancellationToken>,
    model_id: &str,
) -> Result<CancellationToken> {
    if tokens.contains_key(model_id) {
        anyhow::bail!("A download for this model is still running or stopping");
    }
    let cancel_token = CancellationToken::new();
    tokens.insert(model_id.to_string(), cancel_token.clone());
    Ok(cancel_token)
}

#[cfg(test)]
mod tests {
    use super::{
        effective_language, hf_source_url, model_hf_source, reserve_model_download,
        HfDownloadProgressState, ModelManager,
    };
    use std::collections::HashMap;

    #[test]
    fn cancelled_download_keeps_model_reserved_until_worker_releases_it() {
        let mut tokens = HashMap::new();
        let worker_token = reserve_model_download(&mut tokens, "model-a").unwrap();
        worker_token.cancel();

        let retry = reserve_model_download(&mut tokens, "model-a");
        assert!(retry.is_err());

        tokens.remove("model-a");
        assert!(reserve_model_download(&mut tokens, "model-a").is_ok());
    }

    #[test]
    fn recent_models_keep_newest_first_without_duplicates_and_stay_bounded() {
        let mut recent = Vec::new();
        for id in ["a", "b", "a", "c"] {
            super::push_recent_model(&mut recent, id);
        }
        assert_eq!(recent, ["c", "a", "b"]);
        for n in 0..20 {
            super::push_recent_model(&mut recent, &format!("m{n}"));
        }
        assert_eq!(recent.len(), super::MAX_RECENT_LOCAL_MODELS);
        assert_eq!(recent[0], "m19");
    }

    #[test]
    fn fallback_prefers_the_newest_runnable_model_and_skips_the_missing_one() {
        let recent = ["dev-only", "turbo", "small"].map(String::from);
        let runnable = |id: &str| id != "dev-only" && id != "small";
        assert_eq!(super::pick_recent_fallback(&recent, None, runnable), Some("turbo"));
        assert_eq!(
            super::pick_recent_fallback(&recent, Some("turbo"), |id| id != "dev-only"),
            Some("small")
        );
        assert_eq!(super::pick_recent_fallback(&recent, None, |_| false), None);
        assert_eq!(super::pick_recent_fallback(&[], None, |_| true), None);
    }

    #[test]
    fn detector_sources_are_real_http_urls() {
        let urls = super::detector_download_urls("owner/model", "pinned", "model.gguf");
        assert_eq!(urls[0], "https://huggingface.co/owner/model/resolve/pinned/model.gguf");
        assert_eq!(urls[1], "https://blob.handy.computer/owner/model/pinned/model.gguf");
    }

    #[test]
    fn detector_file_verification_rejects_wrong_bytes_and_keeps_original() {
        let fixture = HfCacheFixture::new();
        let cache_dir = fixture.cache("verify");
        let file = fixture.snapshot(&cache_dir, "pinned", "pinned-commit");
        let cache = std::sync::Mutex::new(HashMap::new());
        let hash = ModelManager::compute_sha256(&file).unwrap();
        assert!(super::detector_file_matches(&file, 13, &hash, &cache));
        assert!(!super::detector_file_matches(&file, 13, &"0".repeat(64), &cache));
        assert!(!super::detector_file_matches(&file, 99, &hash, &cache));
        assert!(file.exists());
    }

    #[test]
    fn language_aliases_match_the_frontend_identity() {
        // Mirrors src/lib/languageIdentity.test.ts: the spoken-language picker
        // hides what the frontend calls a duplicate, and saving drops what this
        // calls one, so both must group codes the same way.
        let same = [("no", "nb"), ("tl", "fil"), ("he", "iw"), ("jv", "jw"), ("pt", "pt-BR"), ("zh", "zh-Hant")];
        for (left, right) in same {
            assert_eq!(super::canonical_language_code(left), super::canonical_language_code(right), "{left} {right}");
        }
        let distinct = ["zh", "yue", "pt", "en", "no", "he", "tl", "jv"];
        for (index, left) in distinct.iter().enumerate() {
            for right in &distinct[index + 1..] {
                assert_ne!(super::canonical_language_code(left), super::canonical_language_code(right), "{left} {right}");
            }
        }
    }

    fn detector_test_app() -> &'static tauri::AppHandle {
        crate::test_app_handle()
    }

    /// Detector downloads share one id, so their events would mix across tests.
    static DETECTOR_DOWNLOADS: std::sync::Mutex<()> = std::sync::Mutex::new(());

    fn detector_manager(models_dir: &Path) -> ModelManager {
        ModelManager {
            app_handle: detector_test_app().clone(),
            models_dir: models_dir.to_path_buf(),
            available_models: std::sync::Mutex::new(HashMap::new()),
            missing_selection_notice: std::sync::Mutex::new(None),
            cancellation_tokens: std::sync::Mutex::new(HashMap::new()),
            verified_detectors: std::sync::Mutex::new(HashMap::new()),
        }
    }

    fn detector_file(body: &[u8]) -> crate::catalog::LanguageDetectorFile {
        use sha2::Digest;
        crate::catalog::LanguageDetectorFile {
            repo_id: "owner/detector".to_string(),
            revision: "pinned".to_string(),
            filename: "detector.gguf".to_string(),
            size_bytes: body.len() as u64,
            sha256: format!("{:x}", sha2::Sha256::digest(body)),
            labels: Vec::new(),
        }
    }

    fn http(status: &str, body: &[u8]) -> Vec<u8> {
        let mut response = format!(
            "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
            body.len()
        )
        .into_bytes();
        response.extend_from_slice(body);
        response
    }

    /// Serves one canned response per connection, in order.
    fn serve(responses: Vec<Vec<u8>>) -> String {
        use std::io::{Read, Write};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        std::thread::spawn(move || {
            for response in responses {
                let Ok((mut stream, _)) = listener.accept() else { return };
                // Read the request first: closing an unread socket resets it on Windows.
                let mut request = Vec::new();
                let mut buffer = [0; 1024];
                while !request.windows(4).any(|window| window == b"\r\n\r\n") {
                    match stream.read(&mut buffer) {
                        Ok(0) | Err(_) => break,
                        Ok(read) => request.extend_from_slice(&buffer[..read]),
                    }
                }
                let _ = stream.write_all(&response);
            }
        });
        format!("http://{address}/detector.gguf")
    }

    /// Records the detector's `model-download-*` events, in order.
    struct DetectorEvents {
        ids: Vec<tauri::EventId>,
        seen: std::sync::Arc<std::sync::Mutex<Vec<&'static str>>>,
    }

    impl DetectorEvents {
        fn record() -> Self {
            use tauri::Listener;
            let seen = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
            let ids = ["progress", "complete", "cancelled", "failed"]
                .into_iter()
                .map(|kind| {
                    let seen = seen.clone();
                    detector_test_app().listen_any(format!("model-download-{kind}"), move |event| {
                        if event.payload().contains(super::LANGUAGE_DETECTOR_ID) {
                            seen.lock().unwrap().push(kind);
                        }
                    })
                })
                .collect();
            Self { ids, seen }
        }

        fn saw_progress(&self) -> bool {
            self.seen.lock().unwrap().contains(&"progress")
        }

        /// The events that end the download for the UI.
        fn terminal(&self) -> Vec<&'static str> {
            self.seen.lock().unwrap().iter().copied().filter(|kind| *kind != "progress").collect()
        }
    }

    impl Drop for DetectorEvents {
        fn drop(&mut self) {
            use tauri::Listener;
            for id in self.ids.drain(..) {
                detector_test_app().unlisten(id);
            }
        }
    }

    #[tokio::test]
    async fn detector_download_failure_ends_its_progress_with_a_failed_event() {
        let _serial = DETECTOR_DOWNLOADS.lock().unwrap_or_else(|error| error.into_inner());
        let dir = HfCacheFixture::new();
        let manager = detector_manager(&dir.0);
        let events = DetectorEvents::record();
        // The first source drops the connection halfway; the mirror is missing.
        let urls = [serve(vec![http("200 OK", b"dete")]), serve(vec![http("404 Not Found", b"")])];
        let result = manager
            .download_language_detector_from(&detector_file(b"detector"), &urls, CancellationToken::new())
            .await;
        assert!(result.is_err());
        assert!(events.saw_progress());
        // Without a terminal event the UI shows the download running forever.
        assert_eq!(events.terminal(), ["failed"]);
        assert!(!dir.0.join("detector.gguf").exists());
    }

    #[tokio::test]
    async fn cancelled_detector_download_reports_cancelled_and_leaves_no_files() {
        let _serial = DETECTOR_DOWNLOADS.lock().unwrap_or_else(|error| error.into_inner());
        let dir = HfCacheFixture::new();
        let manager = detector_manager(&dir.0);
        let events = DetectorEvents::record();
        let cancel = CancellationToken::new();
        cancel.cancel();
        let urls = [serve(vec![http("200 OK", b"detector")])];
        let result = manager
            .download_language_detector_from(&detector_file(b"detector"), &urls, cancel)
            .await;
        assert!(result.is_ok());
        assert_eq!(events.terminal(), ["cancelled"]);
        assert!(!dir.0.join("detector.gguf").exists());
        assert!(!dir.0.join("detector.gguf.partial").exists());
    }

    #[tokio::test]
    async fn detector_download_falls_back_to_the_mirror_without_reporting_failure() {
        let _serial = DETECTOR_DOWNLOADS.lock().unwrap_or_else(|error| error.into_inner());
        for first in [http("404 Not Found", b""), http("200 OK", b"corrupt!")] {
            let dir = HfCacheFixture::new();
            let manager = detector_manager(&dir.0);
            let events = DetectorEvents::record();
            let urls = [serve(vec![first]), serve(vec![http("200 OK", b"detector")])];
            manager
                .download_language_detector_from(&detector_file(b"detector"), &urls, CancellationToken::new())
                .await
                .unwrap();
            assert_eq!(events.terminal(), ["complete"]);
            assert_eq!(fs::read(dir.0.join("detector.gguf")).unwrap(), b"detector");
            assert!(!dir.0.join("detector.gguf.partial").exists());
        }
    }

    #[tokio::test]
    async fn second_detector_download_is_refused_without_ending_the_first() {
        let _serial = DETECTOR_DOWNLOADS.lock().unwrap_or_else(|error| error.into_inner());
        let dir = HfCacheFixture::new();
        let manager = detector_manager(&dir.0);
        let running = CancellationToken::new();
        manager
            .cancellation_tokens
            .lock()
            .unwrap()
            .insert(super::LANGUAGE_DETECTOR_ID.to_string(), running.clone());
        let events = DetectorEvents::record();
        let error = manager.download_language_detector().await.unwrap_err();
        assert!(error.to_string().contains("already running"));
        assert!(events.terminal().is_empty());
        assert!(manager.cancellation_tokens.lock().unwrap().contains_key(super::LANGUAGE_DETECTOR_ID));
        manager.cancel_language_detector_download();
        assert!(running.is_cancelled());
    }

    #[test]
    fn extraction_cancellation_is_terminal_instead_of_retryable_interruption() {
        use std::io::Read;
        let token = tokio_util::sync::CancellationToken::new();
        let mut reader = super::CancellationAwareReader {
            inner: std::io::Cursor::new(b"archive bytes"),
            cancel_token: token.clone(),
        };
        let mut prefix = [0; 3];
        reader.read_exact(&mut prefix).unwrap();
        assert_eq!(&prefix, b"arc");
        token.cancel();
        // Inspect one read rather than calling io::copy: the old Interrupted
        // error would make copy retry forever and hang the regression test.
        let error = reader.read(&mut prefix).unwrap_err();
        assert_ne!(error.kind(), std::io::ErrorKind::Interrupted);
        assert!(error.to_string().contains("cancelled"));
    }

    #[test]
    fn extraction_reader_preserves_archive_bytes_without_cancellation() {
        let expected = b"archive bytes\0with binary data";
        let mut reader = super::CancellationAwareReader {
            inner: std::io::Cursor::new(expected),
            cancel_token: tokio_util::sync::CancellationToken::new(),
        };
        let mut output = Vec::new();
        assert_eq!(std::io::copy(&mut reader, &mut output).unwrap(), expected.len() as u64);
        assert_eq!(output, expected);
    }

    #[test]
    fn only_discovery_created_models_disappear_when_their_files_do() {
        let mut models = HashMap::new();
        ModelManager::seed_catalog_models(&mut models);
        let catalog_default = models
            .values()
            .find(|model| model_hf_source(model).is_some())
            .expect("catalog HF model")
            .clone();
        assert!(!ModelManager::disappears_when_missing(&catalog_default));

        let (repo_id, revision, _) = model_hf_source(&catalog_default).unwrap();
        let mut alternate = catalog_default.clone();
        alternate.filename = "alternate-quant.gguf".to_string();
        alternate.url = Some(hf_source_url(&repo_id, &revision, &alternate.filename));
        assert!(ModelManager::disappears_when_missing(&alternate));

        let mut custom = catalog_default;
        custom.is_custom = true;
        custom.url = None;
        assert!(ModelManager::disappears_when_missing(&custom));
    }

    use std::fs;
    use std::path::{Path, PathBuf};
    use std::time::{SystemTime, UNIX_EPOCH};
    use tokio_util::sync::CancellationToken;

    fn temp_file_path(name: &str) -> PathBuf {
        let unique = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        std::env::temp_dir().join(format!("aivorelay-{name}-{unique}.partial"))
    }

    struct HfCacheFixture(PathBuf);

    impl HfCacheFixture {
        fn new() -> Self {
            let root = temp_file_path("hf-cache");
            fs::create_dir_all(&root).unwrap();
            Self(root)
        }

        fn cache(&self, name: &str) -> hf_hub::Cache {
            hf_hub::Cache::new(self.0.join(name))
        }

        fn snapshot(&self, cache: &hf_hub::Cache, revision: &str, commit: &str) -> PathBuf {
            let repository = cache.path().join("models--test--model");
            let refs = repository.join("refs");
            let snapshot = repository.join("snapshots").join(commit);
            fs::create_dir_all(&refs).unwrap();
            fs::create_dir_all(&snapshot).unwrap();
            fs::write(refs.join(revision), commit).unwrap();
            let file = snapshot.join("model.gguf");
            fs::write(&file, commit).unwrap();
            file
        }

        /// A snapshot entry linked to `target`, as hf-hub stores files where
        /// symlinks work. `false` where they don't, as on Windows without
        /// Developer Mode.
        fn link(&self, cache: &hf_hub::Cache, commit: &str, filename: &str, target: &Path) -> bool {
            let snapshot = cache
                .path()
                .join("models--test--model")
                .join("snapshots")
                .join(commit);
            fs::create_dir_all(&snapshot).unwrap();
            #[cfg(unix)]
            let linked = std::os::unix::fs::symlink(target, snapshot.join(filename));
            #[cfg(windows)]
            let linked = std::os::windows::fs::symlink_file(target, snapshot.join(filename));
            linked.is_ok()
        }
    }

    impl Drop for HfCacheFixture {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[tokio::test]
    async fn hf_download_cancelled_after_publish_removes_only_the_new_snapshot() {
        let fixture = HfCacheFixture::new();
        let active = fixture.cache("active");
        let legacy = fixture.cache("legacy");
        let old = fixture.snapshot(&legacy, "main", "old");
        let token = CancellationToken::new();
        token.cancel();
        for expected in [Some("unverified"), None] {
            let file = fixture.snapshot(&active, "main", "new");
            assert!(!ModelManager::verify_hf_download(file.clone(), expected, "model", &token)
                .await.unwrap());
            assert!(!file.exists());
            assert!(old.is_file());
        }
    }

    #[tokio::test]
    async fn hf_stalled_metadata_cancels_promptly_and_retry_succeeds() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        use tokio::net::TcpListener;

        let fixture = HfCacheFixture::new();
        let cache = fixture.cache("stall-cancel");

        let stall_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let stall_addr = stall_listener.local_addr().unwrap();
        let stall_server = tokio::spawn(async move {
            let mut held = Vec::new();
            while let Ok((stream, _)) = stall_listener.accept().await {
                held.push(stream);
            }
        });

        let api = super::ApiBuilder::from_cache(cache.clone())
            .with_endpoint(format!("http://{stall_addr}"))
            .with_token(None)
            .build()
            .unwrap();
        let repo = api.repo(hf_hub::Repo::with_revision(
            "test/model".into(),
            hf_hub::RepoType::Model,
            "main".into(),
        ));

        let cancel_token = CancellationToken::new();
        let attempt_token = cancel_token.child_token();
        let cancel_trigger = cancel_token.clone();
        tokio::spawn(async move {
            tokio::time::sleep(std::time::Duration::from_millis(30)).await;
            cancel_trigger.cancel();
        });

        let started = std::time::Instant::now();
        let result = ModelManager::run_hf_download_attempt(
            repo.download_with_progress_cancellable("model.gguf", (), attempt_token.clone()),
            attempt_token,
            move || started,
            std::time::Duration::from_secs(60),
            std::time::Duration::from_secs(5),
            std::time::Duration::from_millis(50),
        )
        .await;
        stall_server.abort();

        assert!(matches!(result, Err(super::ApiError::Cancelled)));
        assert!(started.elapsed() < std::time::Duration::from_secs(2));
        assert!(super::hf_cached_paths_in(&[cache.clone()], "test/model", "main", "model.gguf").is_empty());

        let payload = b"hello world";
        let ok_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let ok_addr = ok_listener.local_addr().unwrap();
        let ok_server = tokio::spawn(async move {
            while let Ok((mut stream, _)) = ok_listener.accept().await {
                tokio::spawn(async move {
                    let mut req = Vec::new();
                    let mut buf = [0u8; 1024];
                    while let Ok(n) = stream.read(&mut buf).await {
                        if n == 0 {
                            break;
                        }
                        req.extend_from_slice(&buf[..n]);
                        if req.windows(4).any(|w| w == b"\r\n\r\n") {
                            break;
                        }
                    }
                    let req_text = String::from_utf8_lossy(&req).to_ascii_lowercase();
                    if req_text.contains("range: bytes=0-0") {
                        let resp = format!(
                            "HTTP/1.1 206 Partial Content\r\n\
                             x-repo-commit: abc123\r\n\
                             x-linked-etag: \"etag-abc\"\r\n\
                             x-linked-size: {}\r\n\
                             Content-Length: 1\r\n\
                             Connection: close\r\n\r\n",
                            payload.len()
                        );
                        let _ = stream.write_all(resp.as_bytes()).await;
                        let _ = stream.write_all(&payload[..1]).await;
                    } else {
                        let resp = format!(
                            "HTTP/1.1 206 Partial Content\r\n\
                             Content-Length: {}\r\n\
                             Connection: close\r\n\r\n",
                            payload.len()
                        );
                        let _ = stream.write_all(resp.as_bytes()).await;
                        let _ = stream.write_all(payload).await;
                    }
                });
            }
        });

        let retry_api = super::ApiBuilder::from_cache(cache.clone())
            .with_endpoint(format!("http://{ok_addr}"))
            .with_token(None)
            .build()
            .unwrap();
        let retry_repo = retry_api.repo(hf_hub::Repo::with_revision(
            "test/model".into(),
            hf_hub::RepoType::Model,
            "main".into(),
        ));
        let retry_token = CancellationToken::new();
        let retry_started = std::time::Instant::now();
        let path = ModelManager::run_hf_download_attempt(
            retry_repo.download_with_progress_cancellable("model.gguf", (), retry_token.clone()),
            retry_token,
            move || retry_started,
            std::time::Duration::from_secs(60),
            std::time::Duration::from_secs(5),
            std::time::Duration::from_millis(50),
        )
        .await
        .unwrap();
        ok_server.abort();

        assert_eq!(fs::read(&path).unwrap(), payload);
    }

    #[tokio::test]
    async fn hf_stalled_metadata_triggers_watchdog_promptly() {
        use tokio::net::TcpListener;

        let fixture = HfCacheFixture::new();
        let cache = fixture.cache("stall-watchdog");

        let stall_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let stall_addr = stall_listener.local_addr().unwrap();
        let stall_server = tokio::spawn(async move {
            let mut held = Vec::new();
            while let Ok((stream, _)) = stall_listener.accept().await {
                held.push(stream);
            }
        });

        let api = super::ApiBuilder::from_cache(cache.clone())
            .with_endpoint(format!("http://{stall_addr}"))
            .with_token(None)
            .build()
            .unwrap();
        let repo = api.repo(hf_hub::Repo::with_revision(
            "test/model".into(),
            hf_hub::RepoType::Model,
            "main".into(),
        ));

        let cancel_token = CancellationToken::new();
        let attempt_token = cancel_token.child_token();
        let started = std::time::Instant::now();
        let result = ModelManager::run_hf_download_attempt(
            repo.download_with_progress_cancellable("model.gguf", (), attempt_token.clone()),
            attempt_token,
            move || started,
            std::time::Duration::from_millis(60),
            std::time::Duration::from_millis(20),
            std::time::Duration::from_millis(50),
        )
        .await;
        stall_server.abort();

        assert!(matches!(result, Err(super::ApiError::Cancelled)));
        assert!(!cancel_token.is_cancelled());
        assert!(started.elapsed() < std::time::Duration::from_secs(2));
        assert!(super::hf_cached_paths_in(&[cache], "test/model", "main", "model.gguf").is_empty());
    }

    #[tokio::test]
    async fn hf_cancelled_attempt_reports_cancellation_unless_it_published() {
        async fn attempt(outcome: Result<PathBuf, super::ApiError>) -> Result<PathBuf, super::ApiError> {
            let token = CancellationToken::new();
            let hf_token = token.clone();
            let started = std::time::Instant::now();
            let user_token = token.clone();
            tokio::spawn(async move { user_token.cancel() });
            ModelManager::run_hf_download_attempt(
                async move {
                    hf_token.cancelled().await;
                    outcome
                },
                token,
                move || started,
                std::time::Duration::from_secs(60),
                std::time::Duration::from_secs(5),
                std::time::Duration::from_secs(5),
            )
            .await
        }

        // A request that fails while the user cancels is not a failed download.
        let late_error = super::ApiError::LockAcquisition(PathBuf::from("blob.lock"));
        assert!(matches!(attempt(Err(late_error)).await, Err(super::ApiError::Cancelled)));

        // A finished download is still handed over, so the caller can clean it up.
        let published = PathBuf::from("model.gguf");
        assert_eq!(attempt(Ok(published.clone())).await.unwrap(), published);
    }

    /// Dropping hf-hub mid-transfer must free its lock and leave a partial file
    /// that the next attempt resumes.
    #[tokio::test]
    async fn hf_transfer_dropped_after_cancel_releases_lock_and_resumes() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};

        const PAYLOAD: &[u8] = b"hello world!";
        let fixture = HfCacheFixture::new();
        let cache = fixture.cache("drop-resume");
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let api = super::ApiBuilder::from_cache(cache.clone())
            .with_endpoint(format!("http://{}", listener.local_addr().unwrap()))
            .with_token(None)
            .with_chunk_size(Some(4))
            .build()
            .unwrap();
        let repo = api.repo(hf_hub::Repo::with_revision(
            "test/model".into(),
            hf_hub::RepoType::Model,
            "main".into(),
        ));

        // Until cancelled, only the first chunk honors Range. hf-hub then falls
        // back to a plain GET, whose response it awaits without watching the token.
        let cancel_token = CancellationToken::new();
        let server_token = cancel_token.clone();
        let resumed_from = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let server_resumed_from = resumed_from.clone();
        let server = tokio::spawn(async move {
            let mut held = Vec::new();
            while let Ok((mut stream, _)) = listener.accept().await {
                let mut request = Vec::new();
                while !request.ends_with(b"\r\n\r\n") {
                    match stream.read_u8().await {
                        Ok(byte) => request.push(byte),
                        Err(_) => break,
                    }
                }
                let request = String::from_utf8_lossy(&request).to_ascii_lowercase();
                let Some((start, stop)) = request
                    .split("range: bytes=")
                    .nth(1)
                    .and_then(|range| range.lines().next()?.split_once('-'))
                    .map(|(a, b)| (a.parse::<usize>().unwrap(), b.parse::<usize>().unwrap()))
                else {
                    held.push(stream);
                    server_token.cancel();
                    continue;
                };
                let metadata = (start, stop) == (0, 0);
                let retrying = server_token.is_cancelled();
                if retrying && !metadata {
                    server_resumed_from.lock().unwrap().push(start);
                }
                let (status, body) = if metadata || start == 0 || retrying {
                    ("206 Partial Content", &PAYLOAD[start..=stop.min(PAYLOAD.len() - 1)])
                } else {
                    ("200 OK", PAYLOAD)
                };
                let head = format!(
                    "HTTP/1.1 {status}\r\nx-repo-commit: abc123\r\nx-linked-etag: \"etag\"\r\n\
                     x-linked-size: {}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    PAYLOAD.len(),
                    body.len()
                );
                let _ = stream.write_all(head.as_bytes()).await;
                let _ = stream.write_all(body).await;
            }
        });

        let attempt = |token: CancellationToken| {
            let started = std::time::Instant::now();
            ModelManager::run_hf_download_attempt(
                repo.download_with_progress_cancellable("model.gguf", (), token.clone()),
                token,
                move || started,
                std::time::Duration::from_secs(60),
                std::time::Duration::from_secs(5),
                std::time::Duration::from_millis(50),
            )
        };
        assert!(matches!(attempt(cancel_token).await, Err(super::ApiError::Cancelled)));
        assert!(super::hf_cached_paths_in(&[cache], "test/model", "main", "model.gguf").is_empty());

        let path = attempt(CancellationToken::new()).await.unwrap();
        server.abort();
        assert_eq!(fs::read(&path).unwrap(), PAYLOAD);
        assert_eq!(*resumed_from.lock().unwrap(), [4, 8]);
    }

    #[test]
    fn hf_cache_lookup_prefers_active_main_over_legacy_pinned_snapshot() {
        let fixture = HfCacheFixture::new();
        let active = fixture.cache("active");
        let legacy = fixture.cache("legacy");
        let active_file = fixture.snapshot(&active, "main", "active-commit");
        let legacy_file = fixture.snapshot(&legacy, "pinned", "legacy-commit");

        assert_eq!(super::hf_cached_path_in(
            &[active.clone(), legacy], "test/model", "pinned", "model.gguf",
        ), Some(active_file.clone()));
        assert_eq!(super::hf_cached_path_in(
            &[active], "test/model", "pinned", "model.gguf",
        ), Some(active_file));
        assert_eq!(fs::read_to_string(legacy_file).unwrap(), "legacy-commit");
    }

    #[test]
    fn hf_cache_lookup_borrows_legacy_without_exposing_it_as_active() {
        let fixture = HfCacheFixture::new();
        let active = fixture.cache("active");
        let legacy = fixture.cache("legacy");
        let legacy_file = fixture.snapshot(&legacy, "main", "legacy-commit");

        assert_eq!(super::hf_cached_path_in(
            &[active.clone(), legacy], "test/model", "pinned", "model.gguf",
        ), Some(legacy_file.clone()));
        // Deletion queries only the active cache, so a borrowed snapshot must
        // never be returned as an active entry eligible for removal.
        assert_eq!(super::hf_cached_path_in(
            &[active], "test/model", "pinned", "model.gguf",
        ), None);
        assert_eq!(fs::read_to_string(legacy_file).unwrap(), "legacy-commit");
    }

    #[test]
    fn hf_cache_lookup_prefers_requested_revision_and_rejects_missing_files() {
        let fixture = HfCacheFixture::new();
        let active = fixture.cache("active");
        fixture.snapshot(&active, "main", "old-commit");
        let pinned_file = fixture.snapshot(&active, "pinned", "pinned-commit");

        assert_eq!(super::hf_cached_path_in(
            &[active.clone()], "test/model", "pinned", "model.gguf",
        ), Some(pinned_file));
        assert_eq!(super::hf_cached_path_in(
            &[active], "test/model", "pinned", "missing.gguf",
        ), None);
    }

    #[test]
    fn hf_cache_lookup_falls_back_from_pin_to_main_to_any_snapshot() {
        let fixture = HfCacheFixture::new();
        let active = fixture.cache("active");
        let main_file = fixture.snapshot(&active, "main", "main-commit");
        let pinned_file = fixture.snapshot(&active, "pinned", "pinned-commit");
        let orphan = active
            .path()
            .join("models--test--model")
            .join("snapshots")
            .join("orphan-commit");
        fs::create_dir_all(&orphan).unwrap();
        let orphan_file = orphan.join("model.gguf");
        fs::write(&orphan_file, "orphan-commit").unwrap();
        let caches = [active];

        assert_eq!(
            super::hf_cached_paths_in(&caches, "test/model", "pinned", "model.gguf"),
            vec![pinned_file.clone(), main_file.clone(), orphan_file.clone()]
        );
        fs::remove_file(pinned_file).unwrap();
        assert_eq!(
            super::hf_cached_path_in(&caches, "test/model", "pinned", "model.gguf"),
            Some(main_file.clone())
        );
        fs::remove_file(main_file).unwrap();
        assert_eq!(
            super::hf_cached_path_in(&caches, "test/model", "pinned", "model.gguf"),
            Some(orphan_file)
        );
    }

    #[test]
    fn hf_cache_removal_takes_every_snapshot_copy_and_tolerates_missing_ones() {
        let fixture = HfCacheFixture::new();
        let active = fixture.cache("active");
        let main_file = fixture.snapshot(&active, "main", "main-commit");
        fixture.snapshot(&active, "pinned", "pinned-commit");
        let readme = main_file.with_file_name("README.md");
        fs::write(&readme, "readme").unwrap();
        let caches = [active];
        let copies = super::hf_cached_paths_in(&caches, "test/model", "pinned", "model.gguf");
        assert_eq!(copies.len(), 2);
        // Plain files, as hf-hub stores them where symlinks fail.
        let file_bytes = ("main-commit".len() + "pinned-commit".len()) as u64;
        assert_eq!(
            super::hf_cached_copies_bytes(&copies).unwrap(),
            (file_bytes, 0)
        );

        assert!(super::remove_hf_cached_copies(&copies).unwrap());
        assert!(!super::remove_hf_cached_copies(&copies).unwrap());
        assert!(copies.iter().all(|path| !path.exists()));
        assert!(readme.is_file());
    }

    /// Blocks deleting `file` until dropped: Windows refuses to delete a file
    /// held open without delete sharing, unix to unlink from a read-only dir.
    struct DeleteBlocker {
        #[cfg(windows)]
        _file: fs::File,
        #[cfg(unix)]
        dir: PathBuf,
    }

    impl DeleteBlocker {
        fn new(file: &Path) -> Self {
            #[cfg(windows)]
            {
                use std::os::windows::fs::OpenOptionsExt;
                let file = fs::OpenOptions::new().read(true).share_mode(0).open(file);
                Self {
                    _file: file.unwrap(),
                }
            }
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                let dir = file.parent().unwrap().to_path_buf();
                fs::set_permissions(&dir, fs::Permissions::from_mode(0o555)).unwrap();
                Self { dir }
            }
        }
    }

    #[cfg(unix)]
    impl Drop for DeleteBlocker {
        fn drop(&mut self) {
            use std::os::unix::fs::PermissionsExt;
            let _ = fs::set_permissions(&self.dir, fs::Permissions::from_mode(0o755));
        }
    }

    #[cfg(any(windows, unix))]
    #[test]
    fn hf_cache_removal_reports_a_copy_it_cant_remove() {
        // A delete that leaves the model on disk must fail, not report success.
        let fixture = HfCacheFixture::new();
        let active = fixture.cache("active");
        let file = fixture.snapshot(&active, "main", "main-commit");
        let caches = [active.clone()];
        let copies = super::hf_cached_paths_in(&caches, "test/model", "main", "model.gguf");
        let blocker = DeleteBlocker::new(&file);
        assert!(super::remove_hf_cached_copies(&copies).is_err());
        drop(blocker);
        assert!(file.is_file());
        assert!(super::remove_hf_cached_copies(&copies).unwrap());

        // A blob that stays keeps its pointer, so the model still reads as
        // downloaded, which remains true.
        let blob = active.path().join("models--test--model/blobs/hash");
        fs::create_dir_all(blob.parent().unwrap()).unwrap();
        fs::write(&blob, "blob").unwrap();
        if !fixture.link(&active, "linked", "linked.gguf", &blob) {
            eprintln!("skipped: this system can't create file symlinks");
            return;
        }
        let copies = super::hf_cached_paths_in(&caches, "test/model", "main", "linked.gguf");
        let blocker = DeleteBlocker::new(&blob);
        assert!(super::remove_hf_cached_copies(&copies).is_err());
        drop(blocker);
        assert!(blob.is_file() && copies[0].is_symlink());
        assert!(super::remove_hf_cached_copies(&copies).unwrap());
        assert!(!blob.exists());
    }

    #[test]
    fn hf_cache_removal_frees_only_blobs_no_other_file_uses() {
        let fixture = HfCacheFixture::new();
        let active = fixture.cache("active");
        let repository = active.path().join("models--test--model");
        let blob = repository.join("blobs").join("shared");
        fs::create_dir_all(blob.parent().unwrap()).unwrap();
        fs::write(&blob, "shared").unwrap();
        let outside = fixture.0.join("outside.gguf");
        fs::write(&outside, "outside").unwrap();
        if !fixture.link(&active, "first", "model.gguf", &blob) {
            eprintln!("skipped: this system can't create file symlinks");
            return;
        }
        assert!(fixture.link(&active, "first", "other.gguf", &blob));
        assert!(fixture.link(&active, "second", "other.gguf", &blob));
        assert!(fixture.link(&active, "first", "stray.gguf", &outside));
        let caches = [active];
        let copies = |filename| super::hf_cached_paths_in(&caches, "test/model", "main", filename);

        // other.gguf still uses the blob.
        let model = copies("model.gguf");
        assert_eq!(super::hf_cached_copies_bytes(&model).unwrap(), (0, 6));
        assert!(super::remove_hf_cached_copies(&model).unwrap());
        assert!(copies("model.gguf").is_empty());
        assert!(blob.is_file());

        // Both revisions share the blob: it's counted and removed once, and
        // the second entry is removed although it dangles by then.
        let other = copies("other.gguf");
        assert_eq!(other.len(), 2);
        assert_eq!(super::hf_cached_copies_bytes(&other).unwrap(), (6, 0));
        assert!(super::remove_hf_cached_copies(&other).unwrap());
        assert!(copies("other.gguf").is_empty());
        assert!(!blob.exists());

        // A link to anything but the repository's blobs loses only the link.
        let stray = copies("stray.gguf");
        assert_eq!(super::hf_cached_copies_bytes(&stray).unwrap(), (0, 7));
        assert!(super::remove_hf_cached_copies(&stray).unwrap());
        assert!(copies("stray.gguf").is_empty());
        assert!(outside.is_file());
    }

    fn cleanup_model(id: &str, filename: &str, hf: bool) -> super::ModelInfo {
        let mut models = HashMap::new();
        ModelManager::seed_catalog_models(&mut models);
        let mut model = models.into_values().next().expect("catalog model");
        model.id = id.to_string();
        model.filename = filename.to_string();
        model.url = hf.then(|| hf_source_url("test/model", "main", filename));
        model
    }

    fn cleanup_bytes(models_dir: &Path, caches: &[hf_hub::Cache], models: &[super::ModelInfo], ids: &[&str]) -> u64 {
        let selected = ids.iter().map(|id| id.to_string()).collect();
        super::cleanup_bytes_in(models_dir, caches, models, &selected).unwrap()
    }

    #[test]
    fn cleanup_estimate_frees_a_blob_once_all_its_files_are_selected() {
        let fixture = HfCacheFixture::new();
        let active = fixture.cache("active");
        let blob = active.path().join("models--test--model/blobs/shared");
        fs::create_dir_all(blob.parent().unwrap()).unwrap();
        fs::write(&blob, "shared").unwrap();
        if !fixture.link(&active, "first", "model.gguf", &blob) {
            eprintln!("skipped: this system can't create file symlinks");
            return;
        }
        assert!(fixture.link(&active, "first", "other.gguf", &blob));
        let models = [
            cleanup_model("model", "model.gguf", true),
            cleanup_model("other", "other.gguf", true),
            cleanup_model("alias", "model.gguf", true),
        ];
        let (models_dir, caches) = (fixture.0.join("models"), [active]);

        // Alone, each file leaves the blob to the other one.
        assert_eq!(cleanup_bytes(&models_dir, &caches, &models, &["model"]), 0);
        assert_eq!(cleanup_bytes(&models_dir, &caches, &models, &["other"]), 0);
        assert_eq!(cleanup_bytes(&models_dir, &caches, &models, &["model", "other"]), 6);
        assert_eq!(cleanup_bytes(&models_dir, &caches, &models, &["model", "other", "alias"]), 6);
    }

    #[test]
    fn cleanup_estimate_counts_files_selected_under_two_ids_once() {
        let catalog_model = &crate::catalog::CATALOG[0];
        let file = catalog_model.default_file().expect("catalog default file");
        let fixture = HfCacheFixture::new();
        let active = fixture.cache("active");
        let repo = hf_hub::Repo::new(catalog_model.repo_id.clone(), hf_hub::RepoType::Model);
        let snapshot = active.path().join(repo.folder_name()).join("snapshots").join("main-commit");
        fs::create_dir_all(&snapshot).unwrap();
        fs::write(snapshot.join(&file.filename), "main-commit").unwrap();
        let models_dir = fixture.0.join("models");
        fs::create_dir_all(&models_dir).unwrap();
        fs::write(models_dir.join(&file.filename), [0; 7]).unwrap();
        fs::write(models_dir.join(format!("{}.partial", file.filename)), [0; 3]).unwrap();
        let catalog = ModelManager::catalog_model_info(catalog_model, file);
        let mut discovered = catalog.clone();
        discovered.id = "discovered".to_string();
        let models = [
            catalog.clone(),
            discovered,
            cleanup_model("custom", &file.filename, false),
            // Same filename from a repo without a mirror: never the local file's owner.
            cleanup_model("foreign", &file.filename, true),
        ];
        let caches = [active];
        let cached = "main-commit".len() as u64;
        let catalog = catalog.id.as_str();

        // Unselected models keep the local file, not the cache copy.
        assert_eq!(cleanup_bytes(&models_dir, &caches, &models, &[catalog]), cached);
        assert_eq!(cleanup_bytes(&models_dir, &caches, &models, &[catalog, "discovered"]), cached);
        assert_eq!(cleanup_bytes(&models_dir, &caches, &models, &["custom"]), 0);
        assert_eq!(cleanup_bytes(&models_dir, &caches, &models, &[catalog, "discovered", "custom"]), cached + 10);
        assert_eq!(cleanup_bytes(&models_dir, &caches, &models, &["foreign"]), 0);
        assert_eq!(cleanup_bytes(&models_dir, &caches, &models, &["missing"]), 0);
    }

    #[test]
    fn cleanup_estimate_leaves_same_named_local_files_to_custom_models() {
        let fixture = HfCacheFixture::new();
        let models_dir = fixture.0.join("models");
        fs::create_dir_all(&models_dir).unwrap();
        fs::write(models_dir.join("model.gguf"), [0; 7]).unwrap();
        fs::write(models_dir.join("model.gguf.partial"), [0; 3]).unwrap();
        let models = [
            cleanup_model("custom", "model.gguf", false),
            cleanup_model("foreign", "model.gguf", true),
        ];
        let caches = [fixture.cache("active")];

        // The Hugging Face model neither keeps nor frees the custom model's file.
        assert_eq!(cleanup_bytes(&models_dir, &caches, &models, &["custom"]), 10);
        assert_eq!(cleanup_bytes(&models_dir, &caches, &models, &["foreign"]), 0);
        assert_eq!(cleanup_bytes(&models_dir, &caches, &models, &["custom", "foreign"]), 10);
    }

    #[test]
    fn only_catalog_files_of_hugging_face_models_use_the_models_dir() {
        let catalog_model = &crate::catalog::CATALOG[0];
        let file = catalog_model.default_file().expect("catalog default file");
        assert!(super::uses_models_dir(&ModelManager::catalog_model_info(catalog_model, file)));
        assert!(super::uses_models_dir(&cleanup_model("custom", &file.filename, false)));
        assert!(!super::uses_models_dir(&cleanup_model("foreign", &file.filename, true)));
    }

    #[test]
    fn cleanup_estimate_refuses_models_only_in_the_legacy_cache() {
        let fixture = HfCacheFixture::new();
        let (active, legacy) = (fixture.cache("active"), fixture.cache("legacy"));
        fixture.snapshot(&legacy, "main", "legacy-commit");
        let models = [cleanup_model("model", "model.gguf", true)];
        let selected = ["model".to_string()].into_iter().collect();
        let error = super::cleanup_bytes_in(&fixture.0.join("models"), &[active, legacy], &models, &selected).unwrap_err();
        assert!(error.to_string().contains("legacy"));
    }

    #[test]
    fn hf_cache_discovery_lists_alternate_catalog_quants_with_catalog_metadata() {
        let catalog_model = crate::catalog::CATALOG
            .iter()
            .find(|model| model.files.len() > 1)
            .expect("catalog offers multi-quant models");
        let alternate = catalog_model
            .files
            .iter()
            .find(|file| file.quant != catalog_model.default_quant)
            .unwrap();
        let fixture = HfCacheFixture::new();
        let cache = fixture.cache("active");
        let repo = hf_hub::Repo::new(catalog_model.repo_id.clone(), hf_hub::RepoType::Model);
        let snapshot = cache
            .path()
            .join(repo.folder_name())
            .join("snapshots")
            .join("old-commit");
        fs::create_dir_all(&snapshot).unwrap();
        fs::write(snapshot.join(&alternate.filename), "cached").unwrap();

        let mut models = HashMap::new();
        ModelManager::discover_hf_cache_models_in(cache.path(), &mut models);

        let info = &models[&format!("{}/{}", catalog_model.repo_id, alternate.filename)];
        let name = format!("{} ({})", catalog_model.name, alternate.quant);
        assert_eq!(info.name, name);
        assert_eq!(info.sha256.as_deref(), Some(alternate.sha256.as_str()));
        assert_eq!(info.accuracy_score, catalog_model.accuracy_score);
        assert!(info.is_downloaded && !info.is_recommended);
        assert!(ModelManager::disappears_when_missing(info));
    }

    #[test]
    fn models_dir_discovery_keeps_catalog_identity_for_alternate_quants() {
        let catalog_model = crate::catalog::CATALOG
            .iter()
            .find(|model| model.files.len() > 1)
            .expect("catalog offers multi-quant models");
        let alternate = catalog_model
            .files
            .iter()
            .find(|file| file.quant != catalog_model.default_quant)
            .unwrap();
        let fixture = HfCacheFixture::new();
        let models_dir = fixture.0.join("models");
        fs::create_dir_all(&models_dir).unwrap();
        // A mirror download of a quant that's no longer the default.
        fs::write(models_dir.join(&alternate.filename), "mirror").unwrap();
        fs::write(models_dir.join("custom.gguf"), "custom").unwrap();

        let mut models = HashMap::new();
        ModelManager::seed_catalog_models(&mut models);
        ModelManager::discover_custom_transcribe_models(&models_dir, &mut models).unwrap();

        let info = &models[&format!("{}/{}", catalog_model.repo_id, alternate.filename)];
        let name = format!("{} ({})", catalog_model.name, alternate.quant);
        assert_eq!(info.name, name);
        assert_eq!(info.sha256.as_deref(), Some(alternate.sha256.as_str()));
        assert!(info.is_downloaded && !info.is_custom);
        assert!(ModelManager::disappears_when_missing(info));
        assert!(!models.contains_key(alternate.filename.trim_end_matches(".gguf")));
        assert!(models["custom"].is_custom);
    }

    #[test]
    fn models_dir_discovery_lists_custom_files_named_like_hugging_face_cache_models() {
        let fixture = HfCacheFixture::new();
        let models_dir = fixture.0.join("models");
        fs::create_dir_all(&models_dir).unwrap();
        fs::write(models_dir.join("custom.gguf"), "custom").unwrap();
        // A rescan keeps the cache model found last time.
        let cached = cleanup_model("test/model/custom.gguf", "custom.gguf", true);
        let mut models = HashMap::from([(cached.id.clone(), cached)]);

        ModelManager::discover_custom_transcribe_models(&models_dir, &mut models).unwrap();

        assert!(models["custom"].is_custom);
        assert!(!models["test/model/custom.gguf"].is_custom);
    }

    #[test]
    fn settings_saved_under_a_models_dir_stem_move_to_the_catalog_id() {
        use crate::settings::{
            get_default_settings, FileTranscriptionModelConfig, NativeStreamingLatencyPreset,
            SttModelSelection, TranscriptionProfile, TranscriptionProvider,
        };

        let catalog_model = crate::catalog::CATALOG
            .iter()
            .find(|model| model.files.len() > 1)
            .expect("catalog offers multi-quant models");
        let alternate = catalog_model
            .files
            .iter()
            .find(|file| file.quant != catalog_model.default_quant)
            .unwrap();
        // v1.0.49 named a catalog quant in the models dir after its file stem.
        let stem = alternate.filename.trim_end_matches(".gguf").to_string();
        let catalog_id = format!("{}/{}", catalog_model.repo_id, alternate.filename);
        let mut models = HashMap::new();
        ModelManager::seed_catalog_models(&mut models);
        let mut info = ModelManager::catalog_model_info(catalog_model, alternate);
        info.is_downloaded = true;
        models.insert(catalog_id.clone(), info);

        let selection = |provider, model_id: &str| SttModelSelection {
            provider,
            model_id: model_id.to_string(),
            provider_preset: String::new(),
        };
        let local = selection(TranscriptionProvider::Local, &stem);
        let remote = selection(TranscriptionProvider::RemoteOpenAiCompatible, &stem);
        let mut profile: TranscriptionProfile = serde_json::from_value(serde_json::json!({
            "id": "profile_test",
            "name": "Test",
            "language": "auto",
            "translate_to_english": false
        }))
        .unwrap();
        profile.stt_model_selection_override = Some(local.clone());
        let mut config: FileTranscriptionModelConfig =
            serde_json::from_value(serde_json::json!({})).unwrap();
        config.profile_snapshot = Some(profile.clone());

        let mut settings = get_default_settings();
        settings.selected_model = stem.clone();
        settings.live_sound_model_selection = Some(local);
        settings.file_transcription_model_selection = Some(remote.clone());
        settings.transcription_profiles.push(profile);
        let configs = &mut settings.file_transcription_model_configs;
        configs.insert(format!("Local||{stem}"), config.clone());
        configs.insert(format!("remote_openai_compatible||{stem}"), config);
        settings.native_streaming_live_output_models = vec![stem.clone(), catalog_id.clone()];
        let latency = &mut settings.native_streaming_latency_presets;
        latency.insert(stem.clone(), NativeStreamingLatencyPreset::Fast);
        let prompts = &mut settings.transcription_prompts;
        prompts.insert(stem.clone(), "old".to_string());
        prompts.insert(catalog_id.clone(), "new".to_string());
        prompts.insert("custom".to_string(), "custom".to_string());

        assert!(ModelManager::rename_catalog_quant_stem_ids(
            &mut settings,
            &models
        ));
        let model_id = |selection: &Option<SttModelSelection>| selection.clone().unwrap().model_id;
        assert_eq!(settings.selected_model, catalog_id);
        assert_eq!(model_id(&settings.live_sound_model_selection), catalog_id);
        assert_eq!(settings.file_transcription_model_selection, Some(remote));
        let profile = settings.transcription_profiles.last().unwrap();
        assert_eq!(model_id(&profile.stt_model_selection_override), catalog_id);
        let configs = &settings.file_transcription_model_configs;
        let config = &configs[&format!("Local||{catalog_id}")];
        let snapshot = config.profile_snapshot.as_ref().unwrap();
        assert_eq!(model_id(&snapshot.stt_model_selection_override), catalog_id);
        assert!(configs.contains_key(&format!("remote_openai_compatible||{stem}")));
        assert!(!configs.contains_key(&format!("Local||{stem}")));
        assert_eq!(
            settings.native_streaming_live_output_models,
            [catalog_id.clone()]
        );
        assert_eq!(
            settings.native_streaming_latency_presets,
            HashMap::from([(catalog_id.clone(), NativeStreamingLatencyPreset::Fast)])
        );
        let prompts = &settings.transcription_prompts;
        assert_eq!(prompts.len(), 2);
        assert_eq!(prompts[&catalog_id], "new");
        assert_eq!(prompts["custom"], "custom");
        assert!(!ModelManager::rename_catalog_quant_stem_ids(
            &mut settings,
            &models
        ));

        // Without the model on disk the stem stays, so the missing model is reported.
        models.get_mut(&catalog_id).unwrap().is_downloaded = false;
        settings.selected_model = stem.clone();
        assert!(!ModelManager::rename_catalog_quant_stem_ids(
            &mut settings,
            &models
        ));
        assert_eq!(settings.selected_model, stem);
    }

    #[test]
    fn effective_language_falls_back_when_auto_detect_is_missing() {
        let languages = vec!["de".to_string(), "en".to_string()];

        assert_eq!(effective_language("auto", &languages, false), "en");
    }

    #[test]
    fn effective_language_preserves_chinese_script_intent() {
        let languages = vec!["zh".to_string()];

        assert_eq!(effective_language("zh-Hans", &languages, false), "zh-Hans");
        assert_eq!(effective_language("zh-Hant", &languages, false), "zh-Hant");
    }

    #[test]
    fn effective_language_preserves_intent_across_model_code_variants() {
        assert_eq!(effective_language("no", &["nb".to_string()], true), "nb");
        assert_eq!(effective_language("nb", &["no".to_string()], true), "no");
        assert_eq!(effective_language("tl", &["fil".to_string()], true), "fil");
        assert_eq!(effective_language("fil", &["tl".to_string()], true), "tl");
    }

    #[test]
    fn effective_language_prefers_exact_norwegian_code() {
        let languages = vec!["no".to_string(), "nb".to_string()];

        assert_eq!(effective_language("nb", &languages, true), "nb");
        assert_eq!(effective_language("no", &languages, true), "no");
    }

    #[test]
    fn hf_retry_progress_never_moves_backwards() {
        let mut state = HfDownloadProgressState {
            downloaded: 600,
            attempt_downloaded: 600,
            total: 1_000,
            last_activity: std::time::Instant::now(),
        };

        assert_eq!(state.begin_attempt(1_000), (600, 1_000));
        // The hf-hub fork reports the persisted resume offset first. It may be
        // below bytes displayed from out-of-order chunks on the prior attempt.
        assert_eq!(state.advance_attempt(400), (600, 1_000));
        assert_eq!(state.advance_attempt(250), (650, 1_000));
    }

    #[test]
    fn verify_sha256_skips_when_hash_is_missing() {
        let path = temp_file_path("skip");
        fs::write(&path, b"hello").unwrap();

        assert!(ModelManager::verify_sha256(&path, None, "custom").is_ok());
        assert!(path.exists());

        let _ = fs::remove_file(path);
    }

    #[test]
    fn verify_sha256_accepts_matching_hash() {
        let path = temp_file_path("match");
        fs::write(&path, b"hello").unwrap();
        let hash = ModelManager::compute_sha256(&path).unwrap();

        assert!(ModelManager::verify_sha256(&path, Some(&hash), "test").is_ok());
        assert!(path.exists());

        let _ = fs::remove_file(path);
    }

    #[test]
    fn cancelled_sha256_verification_preserves_partial_for_worker_cleanup() {
        let path = temp_file_path("cancelled-verification");
        fs::write(&path, b"hello").unwrap();
        let hash = ModelManager::compute_sha256(&path).unwrap();
        let cancel_token = CancellationToken::new();
        cancel_token.cancel();

        let completed = ModelManager::verify_sha256_cancellable(
            &path,
            Some(&hash),
            "cancelled-model",
            Some(&cancel_token),
        )
        .unwrap();

        assert!(!completed);
        assert!(path.exists());

        let _ = fs::remove_file(path);
    }

    #[test]
    fn verify_sha256_deletes_corrupt_partial() {
        let path = temp_file_path("mismatch");
        fs::write(&path, b"hello").unwrap();

        let result = ModelManager::verify_sha256(
            &path,
            Some("ffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffff"),
            "bad-model",
        );

        assert!(result.is_err());
        assert!(!path.exists());
    }

    #[test]
    fn verify_sha256_fails_when_file_is_missing() {
        let path = temp_file_path("missing");

        let result = ModelManager::verify_sha256(&path, Some("deadbeef"), "missing-model");

        assert!(result.is_err());
    }

    #[test]
    fn compute_sha256_matches_known_hash_for_empty_file() {
        let path = temp_file_path("empty");
        fs::write(&path, b"").unwrap();

        let hash = ModelManager::compute_sha256(&path).unwrap();

        assert_eq!(
            hash,
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
        );

        let _ = fs::remove_file(path);
    }

    #[test]
    fn compute_sha256_matches_known_hash_for_hello_file() {
        let path = temp_file_path("hello-known");
        fs::write(&path, b"hello").unwrap();

        let hash = ModelManager::compute_sha256(&path).unwrap();

        assert_eq!(
            hash,
            "2cf24dba5fb0a30e26e83b2ac5b9e29e1b161e5c1fa7425e73043362938b9824"
        );

        let _ = fs::remove_file(path);
    }

    #[test]
    fn compute_sha256_fails_for_directory_paths() {
        let path = temp_file_path("dir");
        fs::create_dir_all(&path).unwrap();

        let result = ModelManager::compute_sha256(&path);

        assert!(result.is_err());

        let _ = fs::remove_dir_all(path);
    }

    #[test]
    fn verify_sha256_mismatch_error_mentions_model_id_and_retry() {
        let path = temp_file_path("mismatch-message");
        fs::write(&path, b"hello").unwrap();

        let error = ModelManager::verify_sha256(
            &path,
            Some("ffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffff"),
            "voice-model",
        )
        .unwrap_err()
        .to_string();

        assert!(error.contains("voice-model"));
        assert!(error.contains("Please retry"));
        assert!(!path.exists());
    }

    #[test]
    fn verify_sha256_missing_file_error_mentions_model_id_and_retry() {
        let path = temp_file_path("missing-message");

        let error = ModelManager::verify_sha256(&path, Some("deadbeef"), "missing-voice-model")
            .unwrap_err()
            .to_string();

        assert!(error.contains("missing-voice-model"));
        assert!(error.contains("Please retry"));
    }

    #[tokio::test]
    async fn a_rejected_resume_position_restarts_the_download() {
        let _serial = DETECTOR_DOWNLOADS.lock().unwrap_or_else(|error| error.into_inner());
        let dir = HfCacheFixture::new();
        let manager = detector_manager(&dir.0);
        let partial = dir.0.join("model.partial");
        // The file already has every byte, so the server has no range to send.
        fs::write(&partial, b"stale-model").unwrap();
        let url = serve(vec![http("416 Range Not Satisfiable", b""), http("200 OK", b"fresh-model")]);
        let finished = manager
            .download_http_file("resume-test", &url, &partial, None, None, CancellationToken::new())
            .await
            .unwrap();
        assert!(finished);
        assert_eq!(fs::read(&partial).unwrap(), b"fresh-model");
    }
}
