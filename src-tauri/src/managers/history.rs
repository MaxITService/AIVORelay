use anyhow::{anyhow, Result};
use chrono::{DateTime, Local, Utc};
use log::{debug, error, info};
use rusqlite::{params, Connection, OptionalExtension, TransactionBehavior};
use rusqlite_migration::{Migrations, M};
use serde::{Deserialize, Serialize};
use specta::Type;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;
use tauri::{AppHandle, Emitter};

use crate::audio_toolkit::save_wav_file;

const RETENTION_CLEANUP_INTERVAL: Duration = Duration::from_secs(60 * 60);
pub const ACTION_TYPE_CANCELLED_RECORDING: &str = "cancelled_recording";

/// Database migrations for transcription history.
/// Each migration is applied in order. The library tracks which migrations
/// have been applied using SQLite's user_version pragma.
///
/// Note: For users upgrading from tauri-plugin-sql, migrate_from_tauri_plugin_sql()
/// converts the old _sqlx_migrations table tracking to the user_version pragma,
/// ensuring migrations don't re-run on existing databases.
static MIGRATIONS: &[M] = &[
    M::up(
        "CREATE TABLE IF NOT EXISTS transcription_history (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            file_name TEXT NOT NULL,
            timestamp INTEGER NOT NULL,
            saved BOOLEAN NOT NULL DEFAULT 0,
            title TEXT NOT NULL,
            transcription_text TEXT NOT NULL
        );",
    ),
    M::up("ALTER TABLE transcription_history ADD COLUMN post_processed_text TEXT;"),
    M::up("ALTER TABLE transcription_history ADD COLUMN post_process_prompt TEXT;"),
    // Migration 4: Add columns for AI Replace history support
    M::up(
        "ALTER TABLE transcription_history ADD COLUMN action_type TEXT DEFAULT 'transcribe';
         ALTER TABLE transcription_history ADD COLUMN original_selection TEXT;
         ALTER TABLE transcription_history ADD COLUMN ai_response TEXT;",
    ),
    M::up(
        "ALTER TABLE transcription_history ADD COLUMN post_process_requested BOOLEAN NOT NULL DEFAULT 0;",
    ),
];

// Nullable additive columns keep older application versions able to open the
// database; rusqlite_migration's user_version is intentionally unchanged.
fn ensure_nullable_text_columns(conn: &Connection, columns: &[&str]) -> Result<()> {
    let mut statement = conn.prepare("PRAGMA table_info(transcription_history)")?;
    let names = statement.query_map([], |row| row.get::<_, String>(1))?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    drop(statement);
    for column in columns {
        if !names.iter().any(|name| name == column) {
            conn.execute(&format!("ALTER TABLE transcription_history ADD COLUMN {column} TEXT"), [])?;
        }
    }
    Ok(())
}

fn ensure_language_columns(conn: &Connection) -> Result<()> {
    ensure_nullable_text_columns(conn, &["language", "language_source"])
}

fn ensure_post_process_metadata_columns(conn: &Connection) -> Result<()> {
    ensure_nullable_text_columns(
        conn,
        &[
            "post_process_provider",
            "post_process_model",
            "post_process_reasoning",
            "post_process_status",
            "post_process_route",
            "astra_route",
        ],
    )
}

/// Why an LLM post-processing attempt did not produce a complete answer.
/// `Failed`: no LLM output was used. `Interrupted`: the answer broke off
/// mid-stream and the part already inserted was kept as the processed text.
/// `Truncated`: the provider stopped at the output token limit; the answer is
/// used as usual but may be incomplete.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum PostProcessHistoryStatus {
    Failed,
    Interrupted,
    Truncated,
}

impl PostProcessHistoryStatus {
    fn as_db_str(self) -> &'static str {
        match self {
            Self::Failed => "failed",
            Self::Interrupted => "interrupted",
            Self::Truncated => "truncated",
        }
    }

    fn from_db_str(value: &str) -> Option<Self> {
        match value {
            "failed" => Some(Self::Failed),
            "interrupted" => Some(Self::Interrupted),
            "truncated" => Some(Self::Truncated),
            _ => None,
        }
    }
}

use super::subscription_cli::catalog::CliError;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct RequestRoute {
    pub route: String,
    pub provider: String,
    pub key_name: Option<String>,
    pub fallback_from: Option<String>,
    pub fallback_to: Option<String>,
    pub fallback_reason: Option<CliError>,
    pub error: Option<CliError>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub attempted_routes: Vec<String>,
}

impl RequestRoute {
    pub fn new(route: &str, provider: &str) -> Self {
        Self {
            route: route.into(), provider: provider.into(), key_name: None,
            fallback_from: None, fallback_to: None, fallback_reason: None, error: None,
            attempted_routes: Vec::new(),
        }
    }

    pub fn fallback(&mut self, from: &str, reason: CliError) {
        self.fallback_from = Some(from.into());
        self.fallback_to = Some(self.route.clone());
        self.fallback_reason = Some(reason);
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PostProcessHistoryMetadata {
    pub provider: Option<String>,
    pub model: Option<String>,
    pub reasoning: Option<String>,
    pub status: Option<PostProcessHistoryStatus>,
    pub route: Option<RequestRoute>,
    pub astra: Option<RequestRoute>,
}

#[derive(Clone, Debug, Serialize, Deserialize, Type)]
pub struct PaginatedHistory {
    pub entries: Vec<HistoryEntry>,
    pub has_more: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize, Type)]
#[serde(tag = "action")]
pub enum HistoryUpdatePayload {
    #[serde(rename = "added")]
    Added { entry: HistoryEntry },
    #[serde(rename = "updated")]
    Updated { entry: HistoryEntry },
    #[serde(rename = "deleted")]
    Deleted { id: i64 },
    #[serde(rename = "cleared")]
    Cleared,
    #[serde(rename = "toggled")]
    Toggled { id: i64, saved: bool },
}

#[derive(Clone, Debug, Serialize, Deserialize, Type)]
pub struct HistoryEntry {
    pub id: i64,
    pub file_name: String,
    pub timestamp: i64,
    pub saved: bool,
    pub title: String,
    pub transcription_text: String,
    pub post_processed_text: Option<String>,
    pub post_process_prompt: Option<String>,
    pub post_process_requested: bool,
    /// Type of action: "transcribe", "ai_replace", etc.
    pub action_type: String,
    /// For AI Replace: the original selected text that was transformed
    pub original_selection: Option<String>,
    /// For AI Replace: the AI response (None if request failed/never received)
    pub ai_response: Option<String>,
    pub language: Option<String>,
    pub language_source: Option<String>,
    pub post_process_provider: Option<String>,
    pub post_process_model: Option<String>,
    pub post_process_reasoning: Option<String>,
    /// Set when LLM post-processing failed or was interrupted; `None` on older rows.
    pub post_process_status: Option<PostProcessHistoryStatus>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub post_process_route: Option<RequestRoute>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub astra_route: Option<RequestRoute>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum HistoryDeleteFailureReason {
    FileInUse,
    FileLocked,
    AccessDenied,
    ReadOnly,
    WriteProtected,
    DatabaseError,
    IoError,
}

#[derive(Clone, Debug, Serialize)]
pub struct HistoryDeleteFailure {
    pub reason: HistoryDeleteFailureReason,
    pub file_name: Option<String>,
    pub processes: Vec<String>,
    pub os_error: Option<i32>,
    pub details: String,
}

#[derive(Clone, Debug, Serialize)]
pub struct HistoryDeleteError {
    pub failures: Vec<HistoryDeleteFailure>,
    pub deleted_count: usize,
    pub remaining_count: usize,
}

impl HistoryDeleteError {
    fn single(failure: HistoryDeleteFailure) -> Self {
        Self {
            failures: vec![failure],
            deleted_count: 0,
            remaining_count: 1,
        }
    }

    fn database(error: impl std::fmt::Display, remaining_count: usize) -> Self {
        Self::single(HistoryDeleteFailure {
            reason: HistoryDeleteFailureReason::DatabaseError,
            file_name: None,
            processes: Vec::new(),
            os_error: None,
            details: error.to_string(),
        })
        .with_remaining_count(remaining_count)
    }

    fn with_remaining_count(mut self, remaining_count: usize) -> Self {
        self.remaining_count = remaining_count;
        self
    }
}

impl std::fmt::Display for HistoryDeleteError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let details = self
            .failures
            .first()
            .map(|failure| failure.details.as_str())
            .unwrap_or("unknown deletion error");
        write!(
            formatter,
            "History deletion failed (deleted {}, kept {}): {}",
            self.deleted_count, self.remaining_count, details
        )
    }
}

impl std::error::Error for HistoryDeleteError {}

pub struct HistoryManager {
    app_handle: AppHandle,
    recordings_dir: PathBuf,
    db_path: PathBuf,
}

fn save_imported_entry(
    conn: &Connection,
    recordings_dir: &Path,
    samples: &[f32],
    title: &str,
    text: &str,
) -> Result<HistoryEntry> {
    if samples.is_empty() || text.trim().is_empty() {
        return Err(anyhow!("Imported audio and transcription must not be empty"));
    }
    let timestamp = Utc::now().timestamp();
    let unique = Utc::now().timestamp_millis();
    let (file_name, file) = (0..1000)
        .find_map(|suffix| {
            let name = format!("aivorelay-import-{unique}-{suffix}.wav");
            match fs::OpenOptions::new().write(true).create_new(true).open(recordings_dir.join(&name)) {
                Ok(file) => Some(Ok((name, file))),
                Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => None,
                Err(error) => Some(Err(error)),
            }
        })
        .ok_or_else(|| anyhow!("Could not reserve a history audio filename"))??;
    let path = recordings_dir.join(&file_name);
    let result = (|| -> Result<HistoryEntry> {
        let spec = hound::WavSpec {
            channels: 1,
            sample_rate: 16000,
            bits_per_sample: 16,
            sample_format: hound::SampleFormat::Int,
        };
        let mut writer = hound::WavWriter::new(std::io::BufWriter::new(file), spec)?;
        for sample in samples {
            writer.write_sample((sample * i16::MAX as f32) as i16)?;
        }
        writer.finalize()?;
        conn.execute(
            "INSERT INTO transcription_history (file_name, timestamp, saved, title, transcription_text, action_type) VALUES (?1, ?2, 0, ?3, ?4, 'transcribe')",
            params![file_name, timestamp, title, text],
        )?;
        Ok(HistoryEntry {
            id: conn.last_insert_rowid(),
            file_name: file_name.clone(),
            timestamp,
            saved: false,
            title: title.to_string(),
            transcription_text: text.to_string(),
            post_processed_text: None,
            post_process_prompt: None,
            post_process_requested: false,
            action_type: "transcribe".to_string(),
            original_selection: None,
            ai_response: None,
            language: None,
            language_source: None,
            post_process_provider: None,
            post_process_model: None,
            post_process_reasoning: None,
            post_process_status: None,
            post_process_route: None,
            astra_route: None,
        })
    })();
    if result.is_err() {
        if let Err(error) = fs::remove_file(&path) {
            error!("Failed to remove incomplete history import {:?}: {}", path, error);
        }
    }
    result
}

fn save_cancelled_entry_with_conn(
    conn: &Connection,
    recordings_dir: &Path,
    samples: &[f32],
    timestamp: i64,
    title: &str,
) -> Result<HistoryEntry> {
    if samples.is_empty() {
        return Err(anyhow!("Cancelled recording audio must not be empty"));
    }
    let unique = Utc::now().timestamp_millis();
    let (file_name, file) = (0..1000)
        .find_map(|suffix| {
            let name = format!("aivorelay-cancelled-{unique}-{suffix}.wav");
            match fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(recordings_dir.join(&name))
            {
                Ok(file) => Some(Ok((name, file))),
                Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => None,
                Err(error) => Some(Err(error)),
            }
        })
        .ok_or_else(|| anyhow!("Could not reserve a cancelled history audio filename"))??;
    let path = recordings_dir.join(&file_name);
    let result = (|| -> Result<HistoryEntry> {
        let spec = hound::WavSpec {
            channels: 1,
            sample_rate: 16000,
            bits_per_sample: 16,
            sample_format: hound::SampleFormat::Int,
        };
        let mut writer = hound::WavWriter::new(std::io::BufWriter::new(file), spec)?;
        for sample in samples {
            writer.write_sample((sample * i16::MAX as f32) as i16)?;
        }
        writer.finalize()?;
        conn.execute(
            "INSERT INTO transcription_history (file_name, timestamp, saved, title, transcription_text, action_type) VALUES (?1, ?2, 0, ?3, '', ?4)",
            params![file_name, timestamp, title, ACTION_TYPE_CANCELLED_RECORDING],
        )?;
        Ok(HistoryEntry {
            id: conn.last_insert_rowid(),
            file_name: file_name.clone(),
            timestamp,
            saved: false,
            title: title.to_string(),
            transcription_text: String::new(),
            post_processed_text: None,
            post_process_prompt: None,
            post_process_requested: false,
            action_type: ACTION_TYPE_CANCELLED_RECORDING.to_string(),
            original_selection: None,
            ai_response: None,
            language: None,
            language_source: None,
            post_process_provider: None,
            post_process_model: None,
            post_process_reasoning: None,
            post_process_status: None,
            post_process_route: None,
            astra_route: None,
        })
    })();
    if result.is_err() {
        if let Err(error) = fs::remove_file(&path) {
            error!(
                "Failed to remove incomplete cancelled history recording {:?}: {}",
                path, error
            );
        }
    }
    result
}

impl HistoryManager {
    pub fn new(app_handle: &AppHandle) -> Result<Self> {
        // Create recordings directory in app data dir
        let app_data_dir = crate::portable::app_data_dir(app_handle)?;
        let recordings_dir = app_data_dir.join("recordings");
        let db_path = app_data_dir.join("history.db");

        // Ensure recordings directory exists
        if !recordings_dir.exists() {
            fs::create_dir_all(&recordings_dir)?;
            debug!("Created recordings directory: {:?}", recordings_dir);
        }

        let manager = Self {
            app_handle: app_handle.clone(),
            recordings_dir,
            db_path,
        };

        // Initialize database and run migrations synchronously
        manager.init_database()?;

        Ok(manager)
    }

    fn init_database(&self) -> Result<()> {
        info!("Initializing database at {:?}", self.db_path);

        let mut conn = Connection::open(&self.db_path)?;

        // Handle migration from tauri-plugin-sql to rusqlite_migration
        // tauri-plugin-sql used _sqlx_migrations table, rusqlite_migration uses user_version pragma
        self.migrate_from_tauri_plugin_sql(&conn)?;

        // Create migrations object and run to latest version
        let migrations = Migrations::new(MIGRATIONS.to_vec());

        // Validate migrations in debug builds
        #[cfg(debug_assertions)]
        migrations.validate().expect("Invalid migrations");

        // Get current version before migration
        let version_before: i32 =
            conn.pragma_query_value(None, "user_version", |row| row.get(0))?;
        debug!("Database version before migration: {}", version_before);

        // Apply any pending migrations
        migrations.to_latest(&mut conn)?;
        ensure_language_columns(&conn)?;
        ensure_post_process_metadata_columns(&conn)?;

        // Get version after migration
        let version_after: i32 = conn.pragma_query_value(None, "user_version", |row| row.get(0))?;

        if version_after > version_before {
            info!(
                "Database migrated from version {} to {}",
                version_before, version_after
            );
        } else {
            debug!("Database already at latest version {}", version_after);
        }

        Ok(())
    }

    /// Migrate from tauri-plugin-sql's migration tracking to rusqlite_migration's.
    /// tauri-plugin-sql used a _sqlx_migrations table, while rusqlite_migration uses
    /// SQLite's user_version pragma. This function checks if the old system was in use
    /// and sets the user_version accordingly so migrations don't re-run.
    fn migrate_from_tauri_plugin_sql(&self, conn: &Connection) -> Result<()> {
        // Check if the old _sqlx_migrations table exists
        let has_sqlx_migrations: bool = conn
            .query_row(
                "SELECT COUNT(*) > 0 FROM sqlite_master WHERE type='table' AND name='_sqlx_migrations'",
                [],
                |row| row.get(0),
            )
            .unwrap_or(false);

        if !has_sqlx_migrations {
            return Ok(());
        }

        // Check current user_version
        let current_version: i32 =
            conn.pragma_query_value(None, "user_version", |row| row.get(0))?;

        if current_version > 0 {
            // Already migrated to rusqlite_migration system
            return Ok(());
        }

        // Get the highest version from the old migrations table
        let old_version: i32 = conn
            .query_row(
                "SELECT COALESCE(MAX(version), 0) FROM _sqlx_migrations WHERE success = 1",
                [],
                |row| row.get(0),
            )
            .unwrap_or(0);

        if old_version > 0 {
            info!(
                "Migrating from tauri-plugin-sql (version {}) to rusqlite_migration",
                old_version
            );

            // Set user_version to match the old migration state
            conn.pragma_update(None, "user_version", old_version)?;

            // Optionally drop the old migrations table (keeping it doesn't hurt)
            // conn.execute("DROP TABLE IF EXISTS _sqlx_migrations", [])?;

            info!(
                "Migration tracking converted: user_version set to {}",
                old_version
            );
        }

        Ok(())
    }

    fn get_connection(&self) -> Result<Connection> {
        Ok(Connection::open(&self.db_path)?)
    }

    fn has_file_reference(conn: &Connection, file_name: &str) -> Result<bool> {
        Ok(conn.query_row(
            "SELECT COUNT(*) > 0 FROM transcription_history WHERE file_name = ?1",
            params![file_name],
            |row| row.get(0),
        )?)
    }

    pub fn recordings_dir(&self) -> &std::path::Path {
        &self.recordings_dir
    }

    /// Store an imported file as a separate managed recording. The source is
    /// never moved or linked, so deleting History cannot affect the original.
    pub fn save_imported_transcription(
        &self,
        samples: &[f32],
        title: &str,
        text: &str,
    ) -> Result<HistoryEntry> {
        let conn = self.get_connection()?;
        let entry = save_imported_entry(&conn, &self.recordings_dir, samples, title, text)?;
        if let Err(error) = self.cleanup_old_entries() {
            error!("Failed to clean up history after import: {}", error);
        }
        match Self::entry_exists(&conn, entry.id) {
            Ok(true) => self.emit_history_added(entry.clone()),
            Ok(false) => return Err(anyhow!("History retention removed the imported entry")),
            Err(error) => error!("Failed to check imported history entry: {}", error),
        }
        Ok(entry)
    }

    /// Save a transcription to history (both database and WAV file)
    #[allow(clippy::too_many_arguments)]
    pub async fn save_transcription(
        &self,
        audio_samples: Vec<f32>,
        transcription_text: String,
        post_process_requested: bool,
        post_processed_text: Option<String>,
        post_process_prompt: Option<String>,
        language: Option<crate::language_detection::LanguageDecision>,
        post_process_metadata: Option<PostProcessHistoryMetadata>,
    ) -> Result<HistoryEntry> {
        let file_name = format!("aivorelay-{}.wav", chrono::Utc::now().timestamp_millis());

        // Save WAV file
        let file_path = self.recordings_dir.join(&file_name);
        save_wav_file(file_path, &audio_samples)?;

        self.save_entry_with_language(
            file_name,
            transcription_text,
            post_process_requested,
            post_processed_text,
            post_process_prompt,
            language,
            post_process_metadata,
        )
    }

    pub fn save_entry(
        &self,
        file_name: String,
        transcription_text: String,
        post_process_requested: bool,
        post_processed_text: Option<String>,
        post_process_prompt: Option<String>,
    ) -> Result<HistoryEntry> {
        self.save_entry_with_language(
            file_name,
            transcription_text,
            post_process_requested,
            post_processed_text,
            post_process_prompt,
            None,
            None,
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub fn save_entry_with_language(
        &self,
        file_name: String,
        transcription_text: String,
        post_process_requested: bool,
        post_processed_text: Option<String>,
        post_process_prompt: Option<String>,
        decision: Option<crate::language_detection::LanguageDecision>,
        post_process_metadata: Option<PostProcessHistoryMetadata>,
    ) -> Result<HistoryEntry> {
        let language_source = decision.as_ref().map(|value| value.source.as_str().to_string());
        let language = decision.and_then(|value| value.language);
        let post_process_route = post_process_metadata.as_ref().and_then(|m| m.route.clone());
        let astra_route = post_process_metadata.as_ref().and_then(|m| m.astra.clone());
        let route_json = post_process_route.as_ref().map(serde_json::to_string).transpose()?;
        let astra_json = astra_route.as_ref().map(serde_json::to_string).transpose()?;
        let (post_process_provider, post_process_model, post_process_reasoning, post_process_status) =
            match post_process_metadata {
                Some(metadata) => (metadata.provider, metadata.model, metadata.reasoning, metadata.status),
                None => (None, None, None, None),
            };
        let post_process_status_db = post_process_status.map(PostProcessHistoryStatus::as_db_str);
        let timestamp = Utc::now().timestamp();
        let title = self.format_timestamp_title(timestamp);
        let conn = self.get_connection()?;
        conn.execute(
            "INSERT INTO transcription_history (
                file_name,
                timestamp,
                saved,
                title,
                transcription_text,
                post_processed_text,
                post_process_prompt,
                post_process_requested,
                action_type,
                language,
                language_source,
                post_process_provider,
                post_process_model,
                post_process_reasoning,
                post_process_status, post_process_route, astra_route
            ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17)",
            params![
                file_name,
                timestamp,
                false,
                title,
                transcription_text,
                post_processed_text,
                post_process_prompt,
                post_process_requested,
                "transcribe",
                language,
                language_source,
                post_process_provider,
                post_process_model,
                post_process_reasoning,
                post_process_status_db, route_json, astra_json
            ],
        )?;

        let entry = HistoryEntry {
            id: conn.last_insert_rowid(),
            file_name,
            timestamp,
            saved: false,
            title,
            transcription_text,
            post_processed_text,
            post_process_prompt,
            post_process_requested,
            action_type: "transcribe".to_string(),
            original_selection: None,
            ai_response: None,
            language,
            language_source,
            post_process_provider,
            post_process_model,
            post_process_reasoning,
            post_process_status,
            post_process_route,
            astra_route,
        };

        debug!("Saved transcription to database");
        self.cleanup_old_entries()?;
        if Self::entry_exists(&conn, entry.id)? {
            self.emit_history_added(entry.clone());
        }
        Ok(entry)
    }

    /// Saves a transcript that has no retained recording, such as an
    /// independent Live Session stream. An empty file name is the existing
    /// schema's text-only marker; callers and deletion must not fabricate an
    /// audio file for it.
    pub fn save_text_only_transcription(
        &self,
        transcription_text: String,
    ) -> Result<HistoryEntry> {
        self.save_entry(String::new(), transcription_text, false, None, None)
    }

    /// Saves audio from a cancelled dictation recording to disk and History
    /// without transcribing it. Intended to run on a blocking worker thread.
    pub fn save_cancelled_recording_blocking(&self, samples: &[f32]) -> Result<HistoryEntry> {
        let timestamp = Utc::now().timestamp();
        let title = self.format_timestamp_title(timestamp);
        let conn = self.get_connection()?;
        let entry =
            save_cancelled_entry_with_conn(&conn, &self.recordings_dir, samples, timestamp, &title)?;
        debug!("Saved cancelled recording to history");
        self.cleanup_old_entries()?;
        if Self::entry_exists(&conn, entry.id)? {
            self.emit_history_added(entry.clone());
        }
        Ok(entry)
    }

    /// Records an already-written managed WAV file as a cancelled recording in History.
    pub fn save_cancelled_recording_entry(&self, file_name: String) -> Result<HistoryEntry> {
        if !is_safe_history_audio_filename(&file_name) {
            return Err(anyhow!(
                "Refusing unsafe history audio filename: {file_name}"
            ));
        }
        let timestamp = Utc::now().timestamp();
        let title = self.format_timestamp_title(timestamp);
        let conn = self.get_connection()?;
        conn.execute(
            "INSERT INTO transcription_history (file_name, timestamp, saved, title, transcription_text, action_type) VALUES (?1, ?2, 0, ?3, '', ?4)",
            params![file_name, timestamp, title, ACTION_TYPE_CANCELLED_RECORDING],
        )?;
        let entry = HistoryEntry {
            id: conn.last_insert_rowid(),
            file_name,
            timestamp,
            saved: false,
            title,
            transcription_text: String::new(),
            post_processed_text: None,
            post_process_prompt: None,
            post_process_requested: false,
            action_type: ACTION_TYPE_CANCELLED_RECORDING.to_string(),
            original_selection: None,
            ai_response: None,
            language: None,
            language_source: None,
            post_process_provider: None,
            post_process_model: None,
            post_process_reasoning: None,
            post_process_status: None,
            post_process_route: None,
            astra_route: None,
        };
        debug!("Saved cancelled recording entry to history");
        self.cleanup_old_entries()?;
        if Self::entry_exists(&conn, entry.id)? {
            self.emit_history_added(entry.clone());
        }
        Ok(entry)
    }

    /// `decision` describes this run, not the previous text: `None` clears the
    /// stored language, as a new entry without a known language has none.
    #[allow(clippy::too_many_arguments)]
    pub fn update_transcription(
        &self,
        id: i64,
        transcription_text: String,
        post_process_requested: bool,
        post_processed_text: Option<String>,
        post_process_prompt: Option<String>,
        decision: Option<crate::language_detection::LanguageDecision>,
        post_process_metadata: Option<PostProcessHistoryMetadata>,
    ) -> Result<HistoryEntry> {
        let language_source = decision.as_ref().map(|value| value.source.as_str().to_string());
        let language = decision.and_then(|value| value.language);
        let post_process_route = post_process_metadata.as_ref().and_then(|m| m.route.clone());
        let astra_route = post_process_metadata.as_ref().and_then(|m| m.astra.clone());
        let route_json = post_process_route.as_ref().map(serde_json::to_string).transpose()?;
        let astra_json = astra_route.as_ref().map(serde_json::to_string).transpose()?;
        let (post_process_provider, post_process_model, post_process_reasoning, post_process_status) =
            match post_process_metadata {
                Some(metadata) => (metadata.provider, metadata.model, metadata.reasoning, metadata.status),
                None => (None, None, None, None),
            };
        let post_process_status_db = post_process_status.map(PostProcessHistoryStatus::as_db_str);
        let conn = self.get_connection()?;
        let updated = conn.execute(
            "UPDATE transcription_history
             SET transcription_text = ?1,
                 post_process_requested = ?2,
                 post_processed_text = ?3,
                 post_process_prompt = ?4,
                 post_process_provider = ?5,
                 post_process_model = ?6,
                 post_process_reasoning = ?7,
                 post_process_status = ?8,
                 post_process_route = ?10, astra_route = ?11,
                 language = ?12,
                 language_source = ?13,
                 action_type = CASE WHEN action_type = 'cancelled_recording' THEN 'transcribe' ELSE action_type END
             WHERE id = ?9",
            params![
                transcription_text,
                post_process_requested,
                post_processed_text,
                post_process_prompt,
                post_process_provider,
                post_process_model,
                post_process_reasoning,
                post_process_status_db,
                id, route_json, astra_json,
                language,
                language_source
            ],
        )?;

        if updated == 0 {
            return Err(anyhow!("History entry {} not found", id));
        }

        let entry = conn
            .query_row(
                "SELECT id, file_name, timestamp, saved, title, transcription_text, post_processed_text, post_process_prompt, post_process_requested, action_type, original_selection, ai_response, language, language_source, post_process_provider, post_process_model, post_process_reasoning, post_process_status, post_process_route, astra_route
                 FROM transcription_history
                 WHERE id = ?1",
                params![id],
                Self::map_history_entry,
            )?;

        if let Err(e) = self.app_handle.emit(
            "history-update-payload",
            &HistoryUpdatePayload::Updated {
                entry: entry.clone(),
            },
        ) {
            error!("Failed to emit history-update-payload event: {}", e);
        }

        if let Err(e) = self.app_handle.emit("history-updated", ()) {
            error!("Failed to emit history-updated event: {}", e);
        }

        Ok(entry)
    }

    pub fn cleanup_old_entries(&self) -> Result<()> {
        let retention_period = crate::settings::get_recording_retention_period(&self.app_handle);

        match retention_period {
            crate::settings::RecordingRetentionPeriod::Never => {
                // Don't delete anything
                return Ok(());
            }
            crate::settings::RecordingRetentionPeriod::PreserveLimit => {
                // Use the old count-based logic with history_limit
                let limit = crate::settings::get_history_limit(&self.app_handle);
                return self.cleanup_by_count(limit);
            }
            _ => {
                // Use time-based logic
                return self.cleanup_by_time(retention_period);
            }
        }
    }

    /// Number of entries `cleanup_old_entries` would delete right now under the
    /// given policy, so the UI can ask before a stricter one is applied.
    pub fn count_entries_removed_by_retention(
        &self,
        retention_period: crate::settings::RecordingRetentionPeriod,
        limit: usize,
    ) -> Result<usize> {
        let conn = self.get_connection()?;
        Self::count_removed_by_retention_with_conn(
            &conn,
            retention_period,
            limit,
            Utc::now().timestamp(),
        )
    }

    fn count_removed_by_retention_with_conn(
        conn: &Connection,
        retention_period: crate::settings::RecordingRetentionPeriod,
        limit: usize,
        now: i64,
    ) -> Result<usize> {
        use crate::settings::RecordingRetentionPeriod;

        Ok(match retention_period {
            RecordingRetentionPeriod::Never => 0,
            RecordingRetentionPeriod::PreserveLimit => {
                Self::unsaved_entries_beyond_limit(conn, limit)?.len()
            }
            _ => Self::unsaved_entries_past_retention(conn, retention_period, now)?.len(),
        })
    }

    /// Saving an entry is not the only retention trigger: entries must also
    /// expire while nothing new is saved, e.g. after days without dictation.
    /// Runs once at startup and then hourly on a background thread.
    pub fn start_retention_cleanup(self: &Arc<Self>) {
        let manager = Arc::clone(self);
        let spawn_result = std::thread::Builder::new()
            .name("history-retention".into())
            .spawn(move || loop {
                if let Err(e) = manager.cleanup_old_entries() {
                    error!("Scheduled history retention cleanup failed: {}", e);
                }
                std::thread::sleep(RETENTION_CLEANUP_INTERVAL);
            });

        if let Err(e) = spawn_result {
            error!("Failed to start history retention cleanup: {}", e);
        }
    }

    fn delete_entries_and_files(&self, entries: &[(i64, String)]) -> Result<usize> {
        if entries.is_empty() {
            return Ok(0);
        }

        let mut deleted_count = 0;

        for (id, _) in entries {
            match self.delete_unsaved_entry(*id) {
                Ok(true) => deleted_count += 1,
                Ok(false) => {}
                Err(error) => {
                    deleted_count += error.deleted_count;
                    error!("Failed to clean up history entry {}: {}", id, error);
                }
            }
        }

        Ok(deleted_count)
    }

    fn unsaved_entries_beyond_limit(conn: &Connection, limit: usize) -> Result<Vec<(i64, String)>> {
        // Get all entries that are not saved, ordered by timestamp desc
        let mut stmt = conn.prepare(
            "SELECT id, file_name FROM transcription_history WHERE saved = 0 ORDER BY timestamp DESC, id DESC"
        )?;

        let rows = stmt.query_map([], |row| {
            Ok((row.get::<_, i64>("id")?, row.get::<_, String>("file_name")?))
        })?;

        let mut entries: Vec<(i64, String)> = Vec::new();
        for row in rows {
            entries.push(row?);
        }

        Ok(entries.into_iter().skip(limit).collect())
    }

    fn cleanup_by_count(&self, limit: usize) -> Result<()> {
        let conn = self.get_connection()?;
        let entries_to_delete = Self::unsaved_entries_beyond_limit(&conn, limit)?;
        drop(conn);

        let deleted_count = self.delete_entries_and_files(&entries_to_delete)?;

        if deleted_count > 0 {
            debug!("Cleaned up {} old history entries by count", deleted_count);
        }

        Ok(())
    }

    fn unsaved_entries_past_retention(
        conn: &Connection,
        retention_period: crate::settings::RecordingRetentionPeriod,
        now: i64,
    ) -> Result<Vec<(i64, String)>> {
        // Calculate cutoff timestamp (current time minus retention period)
        let cutoff_timestamp = match retention_period {
            crate::settings::RecordingRetentionPeriod::Days3 => now - (3 * 24 * 60 * 60), // 3 days in seconds
            crate::settings::RecordingRetentionPeriod::Weeks2 => now - (2 * 7 * 24 * 60 * 60), // 2 weeks in seconds
            crate::settings::RecordingRetentionPeriod::Months3 => now - (3 * 30 * 24 * 60 * 60), // 3 months in seconds (approximate)
            _ => unreachable!("Should not reach here"),
        };

        // Get all unsaved entries older than the cutoff timestamp
        let mut stmt = conn.prepare(
            "SELECT id, file_name FROM transcription_history WHERE saved = 0 AND timestamp < ?1",
        )?;

        let rows = stmt.query_map(params![cutoff_timestamp], |row| {
            Ok((row.get::<_, i64>("id")?, row.get::<_, String>("file_name")?))
        })?;

        let mut entries_to_delete: Vec<(i64, String)> = Vec::new();
        for row in rows {
            entries_to_delete.push(row?);
        }

        Ok(entries_to_delete)
    }

    fn cleanup_by_time(
        &self,
        retention_period: crate::settings::RecordingRetentionPeriod,
    ) -> Result<()> {
        let conn = self.get_connection()?;
        let entries_to_delete = Self::unsaved_entries_past_retention(
            &conn,
            retention_period,
            Utc::now().timestamp(),
        )?;
        drop(conn);

        let deleted_count = self.delete_entries_and_files(&entries_to_delete)?;

        if deleted_count > 0 {
            debug!(
                "Cleaned up {} old history entries based on retention period",
                deleted_count
            );
        }

        Ok(())
    }

    fn map_history_entry(row: &rusqlite::Row) -> rusqlite::Result<HistoryEntry> {
        Ok(HistoryEntry {
            id: row.get("id")?,
            file_name: row.get("file_name")?,
            timestamp: row.get("timestamp")?,
            saved: row.get("saved")?,
            title: row.get("title")?,
            transcription_text: row.get("transcription_text")?,
            post_processed_text: row.get("post_processed_text")?,
            post_process_prompt: row.get("post_process_prompt")?,
            post_process_requested: row
                .get::<_, Option<bool>>("post_process_requested")?
                .unwrap_or(false),
            action_type: row
                .get::<_, Option<String>>("action_type")?
                .unwrap_or_else(|| "transcribe".to_string()),
            original_selection: row.get("original_selection")?,
            ai_response: row.get("ai_response")?,
            language: row.get("language")?,
            language_source: row.get("language_source")?,
            post_process_provider: row.get("post_process_provider")?,
            post_process_model: row.get("post_process_model")?,
            post_process_reasoning: row.get("post_process_reasoning")?,
            post_process_route: row.get::<_, Option<String>>("post_process_route")?
                .and_then(|s| serde_json::from_str(&s).ok()),
            astra_route: row.get::<_, Option<String>>("astra_route")?
                .and_then(|s| serde_json::from_str(&s).ok()),
            post_process_status: row
                .get::<_, Option<String>>("post_process_status")?
                .as_deref()
                .and_then(PostProcessHistoryStatus::from_db_str),
        })
    }

    fn entry_exists(conn: &Connection, id: i64) -> Result<bool> {
        conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM transcription_history WHERE id = ?1)",
            params![id],
            |row| row.get(0),
        )
        .map_err(Into::into)
    }

    fn emit_history_added(&self, entry: HistoryEntry) {
        if let Err(e) = self.app_handle.emit(
            "history-update-payload",
            &HistoryUpdatePayload::Added {
                entry: entry.clone(),
            },
        ) {
            error!("Failed to emit history-update-payload event: {}", e);
        }

        if let Err(e) = self.app_handle.emit("history-updated", ()) {
            error!("Failed to emit history-updated event: {}", e);
        }
    }

    fn emit_history_deleted(&self, id: i64) {
        if let Err(e) = self.app_handle.emit(
            "history-update-payload",
            &HistoryUpdatePayload::Deleted { id },
        ) {
            error!("Failed to emit history-update-payload event: {}", e);
        }

        if let Err(e) = self.app_handle.emit("history-updated", ()) {
            error!("Failed to emit history-updated event: {}", e);
        }
    }

    fn emit_history_toggled(&self, id: i64, saved: bool) {
        if let Err(e) = self.app_handle.emit(
            "history-update-payload",
            &HistoryUpdatePayload::Toggled { id, saved },
        ) {
            error!("Failed to emit history-update-payload event: {}", e);
        }

        if let Err(e) = self.app_handle.emit("history-updated", ()) {
            error!("Failed to emit history-updated event: {}", e);
        }
    }

    pub async fn get_history_entries(
        &self,
        cursor: Option<i64>,
        limit: Option<usize>,
        search: Option<String>,
    ) -> Result<PaginatedHistory> {
        let conn = self.get_connection()?;
        let limit = limit.map(|value| value.min(100));

        if let Some(query) = search
            .as_deref()
            .map(str::trim)
            .filter(|query| !query.is_empty())
        {
            return Self::search_entries_with_conn(&conn, query, cursor, limit);
        }

        let mut entries = match (cursor, limit) {
            (Some(cursor_id), Some(page_size)) => {
                let mut stmt = conn.prepare(
                    "SELECT id, file_name, timestamp, saved, title, transcription_text, post_processed_text, post_process_prompt, post_process_requested, action_type, original_selection, ai_response, language, language_source, post_process_provider, post_process_model, post_process_reasoning, post_process_status, post_process_route, astra_route
                     FROM transcription_history
                     WHERE id < ?1
                     ORDER BY id DESC
                     LIMIT ?2",
                )?;
                let rows = stmt.query_map(
                    params![cursor_id, (page_size + 1) as i64],
                    Self::map_history_entry,
                )?;
                rows.collect::<std::result::Result<Vec<_>, _>>()?
            }
            (None, Some(page_size)) => {
                let mut stmt = conn.prepare(
                    "SELECT id, file_name, timestamp, saved, title, transcription_text, post_processed_text, post_process_prompt, post_process_requested, action_type, original_selection, ai_response, language, language_source, post_process_provider, post_process_model, post_process_reasoning, post_process_status, post_process_route, astra_route
                     FROM transcription_history
                     ORDER BY id DESC
                     LIMIT ?1",
                )?;
                let rows =
                    stmt.query_map(params![(page_size + 1) as i64], Self::map_history_entry)?;
                rows.collect::<std::result::Result<Vec<_>, _>>()?
            }
            (_, None) => {
                let mut stmt = conn.prepare(
                    "SELECT id, file_name, timestamp, saved, title, transcription_text, post_processed_text, post_process_prompt, post_process_requested, action_type, original_selection, ai_response, language, language_source, post_process_provider, post_process_model, post_process_reasoning, post_process_status, post_process_route, astra_route
                     FROM transcription_history
                     ORDER BY id DESC",
                )?;
                let rows = stmt.query_map([], Self::map_history_entry)?;
                rows.collect::<std::result::Result<Vec<_>, _>>()?
            }
        };

        let has_more = limit.is_some_and(|page_size| entries.len() > page_size);
        if has_more {
            entries.pop();
        }

        Ok(PaginatedHistory { entries, has_more })
    }

    /// Search the fields rendered by History, with literal Unicode case-insensitive
    /// matching (the frontend uses the same rules for highlighting).
    fn search_entries_with_conn(
        conn: &Connection,
        query: &str,
        cursor: Option<i64>,
        limit: Option<usize>,
    ) -> Result<PaginatedHistory> {
        let needle = regex::RegexBuilder::new(&regex::escape(query))
            .case_insensitive(true)
            .build()?;
        let fetch_count = limit.map_or(usize::MAX, |value| value + 1);
        let mut stmt = conn.prepare(
            "SELECT id, file_name, timestamp, saved, title, transcription_text, post_processed_text, post_process_prompt, post_process_requested, action_type, original_selection, ai_response, language, language_source, post_process_provider, post_process_model, post_process_reasoning, post_process_status, post_process_route, astra_route
             FROM transcription_history
             WHERE ?1 IS NULL OR id < ?1
             ORDER BY id DESC",
        )?;
        let rows = stmt.query_map(params![cursor], Self::map_history_entry)?;
        let mut entries = Vec::new();
        for row in rows {
            let entry = row?;
            let matches = if entry.action_type == "ai_replace" {
                needle.is_match(&entry.transcription_text)
                    || entry
                        .original_selection
                        .as_deref()
                        .is_some_and(|text| needle.is_match(text))
                    || entry
                        .ai_response
                        .as_deref()
                        .is_some_and(|text| needle.is_match(text))
            } else {
                needle.is_match(
                    entry
                        .post_processed_text
                        .as_deref()
                        .unwrap_or(&entry.transcription_text),
                )
            };
            if matches {
                entries.push(entry);
                if entries.len() >= fetch_count {
                    break;
                }
            }
        }
        let has_more = limit.is_some_and(|value| entries.len() > value);
        if has_more {
            entries.pop();
        }
        Ok(PaginatedHistory { entries, has_more })
    }

    /// Returns the newest history entry suitable for Repaste Last, skipping
    /// untranscribed cancelled recordings so cancelling a new recording does
    /// not override the user's previous dictation or AI Replace result.
    pub fn get_latest_repastable_entry(&self) -> Result<Option<HistoryEntry>> {
        let conn = self.get_connection()?;
        Self::get_latest_repastable_entry_with_conn(&conn)
    }

    fn get_latest_repastable_entry_with_conn(conn: &Connection) -> Result<Option<HistoryEntry>> {
        let mut stmt = conn.prepare(
            "SELECT id, file_name, timestamp, saved, title, transcription_text, post_processed_text, post_process_prompt, post_process_requested, action_type, original_selection, ai_response, language, language_source, post_process_provider, post_process_model, post_process_reasoning, post_process_status, post_process_route, astra_route
             FROM transcription_history
             WHERE COALESCE(action_type, 'transcribe') != ?1
             ORDER BY timestamp DESC, id DESC
             LIMIT 1",
        )?;

        let entry = stmt
            .query_row(params![ACTION_TYPE_CANCELLED_RECORDING], Self::map_history_entry)
            .optional()?;

        Ok(entry)
    }

    #[cfg(test)]
    fn get_latest_entry_with_conn(conn: &Connection) -> Result<Option<HistoryEntry>> {
        let mut stmt = conn.prepare(
            "SELECT id, file_name, timestamp, saved, title, transcription_text, post_processed_text, post_process_prompt, post_process_requested, action_type, original_selection, ai_response, language, language_source, post_process_provider, post_process_model, post_process_reasoning, post_process_status, post_process_route, astra_route
             FROM transcription_history
             ORDER BY timestamp DESC, id DESC
             LIMIT 1",
        )?;

        let entry = stmt.query_row([], Self::map_history_entry).optional()?;

        Ok(entry)
    }

    pub fn get_latest_completed_entry(&self) -> Result<Option<HistoryEntry>> {
        let conn = self.get_connection()?;
        Self::get_latest_completed_entry_with_conn(&conn)
    }

    fn get_latest_completed_entry_with_conn(conn: &Connection) -> Result<Option<HistoryEntry>> {
        let mut stmt = conn.prepare(
            "SELECT id, file_name, timestamp, saved, title, transcription_text, post_processed_text, post_process_prompt, post_process_requested, action_type, original_selection, ai_response, language, language_source, post_process_provider, post_process_model, post_process_reasoning, post_process_status, post_process_route, astra_route
             FROM transcription_history
             WHERE action_type = 'transcribe' AND transcription_text != ''
             ORDER BY timestamp DESC, id DESC
             LIMIT 1",
        )?;

        let entry = stmt.query_row([], Self::map_history_entry).optional()?;

        Ok(entry)
    }

    pub async fn toggle_saved_status(&self, id: i64) -> Result<()> {
        let mut conn = self.get_connection()?;
        let transaction = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;

        // Get current saved status
        let current_saved: bool = transaction.query_row(
            "SELECT saved FROM transcription_history WHERE id = ?1",
            params![id],
            |row| row.get("saved"),
        )?;

        let new_saved = !current_saved;

        transaction.execute(
            "UPDATE transcription_history SET saved = ?1 WHERE id = ?2",
            params![new_saved, id],
        )?;
        transaction.commit()?;

        debug!("Toggled saved status for entry {}: {}", id, new_saved);

        self.emit_history_toggled(id, new_saved);

        Ok(())
    }

    pub fn get_audio_file_path(&self, file_name: &str) -> Result<PathBuf> {
        if !is_safe_history_audio_filename(file_name) {
            return Err(anyhow!(
                "Refusing unsafe history audio filename: {file_name}"
            ));
        }

        Ok(self.recordings_dir.join(file_name))
    }

    pub async fn get_entry_by_id(&self, id: i64) -> Result<Option<HistoryEntry>> {
        let conn = self.get_connection()?;
        let mut stmt = conn.prepare(
            "SELECT id, file_name, timestamp, saved, title, transcription_text, post_processed_text, post_process_prompt, post_process_requested, action_type, original_selection, ai_response, language, language_source, post_process_provider, post_process_model, post_process_reasoning, post_process_status, post_process_route, astra_route
             FROM transcription_history WHERE id = ?1",
        )?;

        let entry = stmt.query_row([id], Self::map_history_entry).optional()?;

        Ok(entry)
    }

    pub fn delete_entry(&self, id: i64) -> std::result::Result<bool, HistoryDeleteError> {
        self.delete_entry_matching(id, false)
    }

    /// Retention candidates are snapshots. Re-check `saved` while holding the
    /// SQLite write transaction so a newly saved entry cannot be deleted from
    /// a stale cleanup list.
    fn delete_unsaved_entry(
        &self,
        id: i64,
    ) -> std::result::Result<bool, HistoryDeleteError> {
        self.delete_entry_matching(id, true)
    }

    fn delete_entry_matching(
        &self,
        id: i64,
        require_unsaved: bool,
    ) -> std::result::Result<bool, HistoryDeleteError> {
        let mut conn = self
            .get_connection()
            .map_err(|error| HistoryDeleteError::database(error, 1))?;
        let transaction = conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|error| HistoryDeleteError::database(error, 1))?;

        let select_sql = if require_unsaved {
            "SELECT file_name FROM transcription_history WHERE id = ?1 AND saved = 0"
        } else {
            "SELECT file_name FROM transcription_history WHERE id = ?1"
        };
        let file_name = transaction
            .query_row(
                select_sql,
                params![id],
                |row| row.get::<_, String>(0),
            )
            .optional()
            .map_err(|error| HistoryDeleteError::database(error, 1))?;
        let Some(file_name) = file_name else {
            return Ok(false);
        };

        let delete_sql = if require_unsaved {
            "DELETE FROM transcription_history WHERE id = ?1 AND saved = 0"
        } else {
            "DELETE FROM transcription_history WHERE id = ?1"
        };
        let deleted = transaction
            .execute(delete_sql, params![id])
            .map_err(|error| HistoryDeleteError::database(error, 1))?;
        debug_assert_eq!(deleted, 1);

        let remove_audio = if file_name.is_empty() {
            false
        } else {
            let has_other = Self::has_file_reference(&transaction, &file_name)
                .map_err(|error| HistoryDeleteError::database(error, 1))?;
            !has_other
        };

        transaction
            .commit()
            .map_err(|error| HistoryDeleteError::database(error, 1))?;
        debug!("Deleted history entry with id: {}", id);
        self.emit_history_deleted(id);

        if remove_audio {
            if let Err(mut error) = self.remove_history_audio(&file_name) {
                error.deleted_count = 1;
                error.remaining_count = 0;
                return Err(error);
            }
        }

        Ok(true)
    }

    /// Deletes every requested database entry. Managed-audio cleanup runs only
    /// after each row is committed, so cleanup failures cannot corrupt History.
    pub fn delete_all_entries(&self) -> std::result::Result<usize, HistoryDeleteError> {
        let ids = {
            let conn = self
                .get_connection()
                .map_err(|error| HistoryDeleteError::database(error, 0))?;
            let mut statement = conn
                .prepare("SELECT id FROM transcription_history ORDER BY id")
                .map_err(|error| HistoryDeleteError::database(error, 0))?;
            let rows = statement
                .query_map([], |row| row.get::<_, i64>(0))
                .map_err(|error| HistoryDeleteError::database(error, 0))?;
            rows.collect::<std::result::Result<Vec<_>, _>>()
                .map_err(|error| HistoryDeleteError::database(error, 0))?
        };

        Self::delete_snapshot(ids, |id| self.delete_entry(id))
    }

    fn delete_snapshot(
        ids: Vec<i64>,
        mut delete: impl FnMut(i64) -> std::result::Result<bool, HistoryDeleteError>,
    ) -> std::result::Result<usize, HistoryDeleteError> {
        // Count only the original rows. New recordings are outside this request,
        // and a row removed concurrently no longer needs a retry.
        let mut pending = ids.into_iter();
        let mut deleted_count = 0;
        let mut remaining_count = 0;
        let mut failures = Vec::new();
        while let Some(id) = pending.next() {
            match delete(id) {
                Ok(true) => deleted_count += 1,
                Ok(false) => {}
                Err(error) => {
                    deleted_count += error.deleted_count;
                    remaining_count += error.remaining_count;
                    let database_failed = error.failures.iter()
                        .any(|failure| failure.reason == HistoryDeleteFailureReason::DatabaseError);
                    failures.extend(error.failures);
                    if database_failed {
                        remaining_count += pending.len();
                        break;
                    }
                }
            }
        }

        if failures.is_empty() {
            Ok(deleted_count)
        } else {
            Err(HistoryDeleteError { failures, deleted_count, remaining_count })
        }
    }

    fn remove_history_audio(&self, file_name: &str) -> std::result::Result<(), HistoryDeleteError> {
        if !is_safe_history_audio_filename(file_name) {
            return Err(HistoryDeleteError::single(HistoryDeleteFailure {
                reason: HistoryDeleteFailureReason::IoError,
                file_name: Some(file_name.to_string()),
                processes: Vec::new(),
                os_error: None,
                details: format!("Refusing unsafe history audio filename: {file_name}"),
            }));
        }

        let file_path = self.recordings_dir.join(file_name);
        match fs::remove_file(&file_path) {
            Ok(()) => Ok(()),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(error) => {
                let failure = history_file_delete_failure(file_name, &file_path, &error);
                error!("{}", failure.details);
                Err(HistoryDeleteError::single(failure))
            }
        }
    }

    /// Save an AI Replace operation to history (no audio file, just the text data)
    pub async fn save_ai_replace_entry(
        &self,
        instruction: String,
        original_selection: String,
        ai_response: Option<String>,
    ) -> Result<()> {
        let timestamp = Utc::now().timestamp();
        let file_name = format!("ai-replace-{}.txt", timestamp); // Virtual file, not actually created
        let title = self.format_timestamp_title(timestamp);

        let conn = self.get_connection()?;
        conn.execute(
            "INSERT INTO transcription_history (file_name, timestamp, saved, title, transcription_text, action_type, original_selection, ai_response) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
            params![file_name, timestamp, false, title, instruction, "ai_replace", original_selection, ai_response],
        )?;

        debug!("Saved AI Replace entry to database");
        let entry_id = conn.last_insert_rowid();
        self.cleanup_old_entries()?;
        if Self::entry_exists(&conn, entry_id)? {
            self.emit_history_added(HistoryEntry {
                id: entry_id,
                file_name,
                timestamp,
                saved: false,
                title,
                transcription_text: instruction,
                post_processed_text: None,
                post_process_prompt: None,
                post_process_requested: false,
                action_type: "ai_replace".to_string(),
                original_selection: Some(original_selection),
                ai_response,
                language: None,
                language_source: None,
                post_process_provider: None,
                post_process_model: None,
                post_process_reasoning: None,
                post_process_status: None,
                post_process_route: None,
                astra_route: None,
            });
        }

        Ok(())
    }

    fn format_timestamp_title(&self, timestamp: i64) -> String {
        if let Some(utc_datetime) = DateTime::from_timestamp(timestamp, 0) {
            // Convert UTC to local timezone
            let local_datetime = utc_datetime.with_timezone(&Local);
            local_datetime.format("%B %e, %Y - %l:%M%p").to_string()
        } else {
            format!("Recording {}", timestamp)
        }
    }
}

fn is_safe_history_audio_filename(file_name: &str) -> bool {
    Path::new(file_name)
        .file_name()
        .and_then(|name| name.to_str())
        == Some(file_name)
}

fn history_file_delete_failure(
    file_name: &str,
    file_path: &Path,
    error: &std::io::Error,
) -> HistoryDeleteFailure {
    let read_only = file_path
        .metadata()
        .map(|metadata| metadata.permissions().readonly())
        .unwrap_or(false);
    let reason = classify_history_delete_error(error, read_only);
    let processes = if matches!(
        reason,
        HistoryDeleteFailureReason::FileInUse | HistoryDeleteFailureReason::FileLocked
    ) {
        locking_process_names(file_path)
    } else {
        Vec::new()
    };

    HistoryDeleteFailure {
        reason,
        file_name: Some(file_name.to_string()),
        processes,
        os_error: error.raw_os_error(),
        details: format!(
            "Failed to delete history audio {}: {}",
            file_path.display(),
            error
        ),
    }
}

fn classify_history_delete_error(
    error: &std::io::Error,
    read_only: bool,
) -> HistoryDeleteFailureReason {
    match error.raw_os_error() {
        // Windows ERROR_SHARING_VIOLATION / ERROR_LOCK_VIOLATION.
        Some(32) => HistoryDeleteFailureReason::FileInUse,
        Some(33) => HistoryDeleteFailureReason::FileLocked,
        // Windows ERROR_WRITE_PROTECT.
        Some(19) => HistoryDeleteFailureReason::WriteProtected,
        // Windows reports both ACL failures and read-only files as access denied.
        Some(5) if read_only => HistoryDeleteFailureReason::ReadOnly,
        Some(5) => HistoryDeleteFailureReason::AccessDenied,
        _ if read_only => HistoryDeleteFailureReason::ReadOnly,
        _ if error.kind() == std::io::ErrorKind::PermissionDenied => {
            HistoryDeleteFailureReason::AccessDenied
        }
        _ => HistoryDeleteFailureReason::IoError,
    }
}

#[cfg(windows)]
fn locking_process_names(file_path: &Path) -> Vec<String> {
    use std::collections::BTreeSet;
    use std::os::windows::ffi::OsStrExt;
    use windows::core::{PCWSTR, PWSTR};
    use windows::Win32::Foundation::{ERROR_MORE_DATA, ERROR_SUCCESS};
    use windows::Win32::System::RestartManager::{
        RmEndSession, RmGetList, RmRegisterResources, RmStartSession, CCH_RM_SESSION_KEY,
        RM_PROCESS_INFO,
    };

    struct RestartManagerSession(u32);

    impl Drop for RestartManagerSession {
        fn drop(&mut self) {
            // SAFETY: The handle was returned by RmStartSession and is ended once.
            unsafe {
                let _ = RmEndSession(self.0);
            }
        }
    }

    let mut session_handle = 0_u32;
    let mut session_key = vec![0_u16; (CCH_RM_SESSION_KEY + 1) as usize];
    // SAFETY: Both pointers reference writable storage of the sizes required by
    // Restart Manager for the duration of the call.
    let start_status =
        unsafe { RmStartSession(&mut session_handle, None, PWSTR(session_key.as_mut_ptr())) };
    if start_status != ERROR_SUCCESS {
        return Vec::new();
    }
    let session = RestartManagerSession(session_handle);

    let wide_path = file_path
        .as_os_str()
        .encode_wide()
        .chain(std::iter::once(0))
        .collect::<Vec<_>>();
    let resources = [PCWSTR(wide_path.as_ptr())];
    // SAFETY: The PCWSTR points to the NUL-terminated wide_path buffer, which
    // stays alive for this call. No process shutdown is ever requested.
    let register_status = unsafe { RmRegisterResources(session.0, Some(&resources), None, None) };
    if register_status != ERROR_SUCCESS {
        return Vec::new();
    }

    let mut needed = 0_u32;
    let mut count = 0_u32;
    let mut reboot_reasons = 0_u32;
    // SAFETY: Null process storage is intentional for the documented sizing call.
    let list_status = unsafe {
        RmGetList(
            session.0,
            &mut needed,
            &mut count,
            None,
            &mut reboot_reasons,
        )
    };
    if list_status == ERROR_SUCCESS && needed == 0 {
        return Vec::new();
    }
    if list_status != ERROR_MORE_DATA || needed == 0 {
        return Vec::new();
    }

    let mut process_info = vec![RM_PROCESS_INFO::default(); needed as usize];
    let mut list_completed = false;
    for _ in 0..3 {
        count = process_info.len() as u32;
        // SAFETY: process_info has count writable RM_PROCESS_INFO elements and
        // remains allocated until the API call returns.
        let status = unsafe {
            RmGetList(
                session.0,
                &mut needed,
                &mut count,
                Some(process_info.as_mut_ptr()),
                &mut reboot_reasons,
            )
        };
        if status == ERROR_SUCCESS {
            process_info.truncate(count as usize);
            list_completed = true;
            break;
        }
        if status != ERROR_MORE_DATA || needed == 0 {
            return Vec::new();
        }
        process_info.resize(needed as usize, RM_PROCESS_INFO::default());
    }
    if !list_completed {
        return Vec::new();
    }

    process_info
        .into_iter()
        .filter_map(|process| {
            let end = process
                .strAppName
                .iter()
                .position(|character| *character == 0)
                .unwrap_or(process.strAppName.len());
            let name = String::from_utf16_lossy(&process.strAppName[..end])
                .trim()
                .to_string();
            if name.is_empty() {
                Some(format!("PID {}", process.Process.dwProcessId))
            } else {
                Some(name)
            }
        })
        .collect::<BTreeSet<_>>()
        .into_iter()
        .take(5)
        .collect()
}

#[cfg(not(windows))]
fn locking_process_names(_file_path: &Path) -> Vec<String> {
    Vec::new()
}

#[cfg(test)]
mod tests {
    use super::*;
    use rusqlite::{params, Connection};

    #[test]
    fn language_columns_preserve_existing_history_and_schema_version() {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(
            "CREATE TABLE transcription_history (id INTEGER PRIMARY KEY, transcription_text TEXT NOT NULL);
             INSERT INTO transcription_history VALUES (1, 'existing');
             PRAGMA user_version = 5;",
        ).unwrap();
        ensure_language_columns(&conn).unwrap();
        ensure_language_columns(&conn).unwrap();
        let existing: (String, Option<String>, Option<String>) = conn.query_row(
            "SELECT transcription_text, language, language_source FROM transcription_history WHERE id = 1",
            [], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        ).unwrap();
        assert_eq!(existing, ("existing".to_string(), None, None));
        let version: i32 = conn.pragma_query_value(None, "user_version", |row| row.get(0)).unwrap();
        assert_eq!(version, 5);
        conn.execute("UPDATE transcription_history SET language = 'ru', language_source = 'detected' WHERE id = 1", []).unwrap();
        let stored: (String, String) = conn.query_row(
            "SELECT language, language_source FROM transcription_history WHERE id = 1",
            [], |row| Ok((row.get(0)?, row.get(1)?)),
        ).unwrap();
        assert_eq!(stored, ("ru".to_string(), "detected".to_string()));
    }

    #[test]
    fn post_process_metadata_columns_preserve_existing_history_and_schema_version() {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(
            "CREATE TABLE transcription_history (id INTEGER PRIMARY KEY, transcription_text TEXT NOT NULL);
             INSERT INTO transcription_history VALUES (1, 'existing');
             PRAGMA user_version = 5;",
        ).unwrap();
        ensure_post_process_metadata_columns(&conn).unwrap();
        ensure_post_process_metadata_columns(&conn).unwrap();
        let existing: (String, Option<String>, Option<String>, Option<String>) = conn.query_row(
            "SELECT transcription_text, post_process_provider, post_process_model, post_process_reasoning FROM transcription_history WHERE id = 1",
            [],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
        ).unwrap();
        assert_eq!(existing, ("existing".to_string(), None, None, None));
        let version: i32 = conn.pragma_query_value(None, "user_version", |row| row.get(0)).unwrap();
        assert_eq!(version, 5);
        conn.execute(
            "UPDATE transcription_history SET post_process_provider = 'OpenRouter', post_process_model = 'openai/gpt-4o-mini', post_process_reasoning = 'minimal' WHERE id = 1",
            [],
        ).unwrap();
        let stored: (String, String, String) = conn.query_row(
            "SELECT post_process_provider, post_process_model, post_process_reasoning FROM transcription_history WHERE id = 1",
            [],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        ).unwrap();
        assert_eq!(
            stored,
            (
                "OpenRouter".to_string(),
                "openai/gpt-4o-mini".to_string(),
                "minimal".to_string()
            )
        );
    }

    #[test]
    fn post_process_status_round_trips_and_ignores_unknown_values() {
        let conn = setup_conn();
        insert_entry(&conn, 1, "raw", Some("partial"));
        for (stored, expected) in [
            (Some("interrupted"), Some(PostProcessHistoryStatus::Interrupted)),
            (Some("failed"), Some(PostProcessHistoryStatus::Failed)),
            (Some("truncated"), Some(PostProcessHistoryStatus::Truncated)),
            (Some("unknown"), None),
            (None, None),
        ] {
            conn.execute("UPDATE transcription_history SET post_process_status = ?1", params![stored]).unwrap();
            let entry = HistoryManager::get_latest_entry_with_conn(&conn).unwrap().unwrap();
            assert_eq!(entry.post_process_status, expected);
        }
    }

    #[test]
    fn imported_history_keeps_audio_and_database_consistent() {
        let dir = std::env::temp_dir().join(format!(
            "aivorelay-history-import-{}-{}",
            std::process::id(), Utc::now().timestamp_nanos_opt().unwrap()
        ));
        fs::create_dir_all(&dir).unwrap();
        let conn = setup_conn();
        let entry = save_imported_entry(&conn, &dir, &[0.25, -0.25], "source.mp3", "hello")
            .unwrap();
        let audio = crate::audio_toolkit::read_wav_samples(dir.join(&entry.file_name)).unwrap();
        assert_eq!(audio.len(), 2);
        assert!((audio[0] - 0.25).abs() < 0.001);
        let saved = HistoryManager::get_latest_entry_with_conn(&conn).unwrap().unwrap();
        assert_eq!(saved.file_name, entry.file_name);
        assert_eq!(saved.title, "source.mp3");
        assert_eq!(saved.transcription_text, "hello");

        let broken = Connection::open_in_memory().unwrap();
        assert!(save_imported_entry(&broken, &dir, &[0.5], "source.mp3", "text").is_err());
        assert_eq!(fs::read_dir(&dir).unwrap().count(), 1);
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn history_reads_distinct_routes_and_snapshot_names() {
        let conn = setup_conn();
        insert_entry(&conn, 1, "hello", None);
        let mut astra = RequestRoute::new("api_openrouter", "OpenRouter");
        astra.fallback("cli_codex", CliError::QuotaExceeded);
        astra.key_name = Some("Work".into());
        astra.attempted_routes = vec!["cli_codex".into(), "api_openrouter".into()];
        let mut post = RequestRoute::new("api", "OpenAI");
        post.error = Some(CliError::SpendLimit);
        conn.execute("UPDATE transcription_history SET astra_route = ?1, post_process_route = ?2",
            params![serde_json::to_string(&astra).unwrap(), serde_json::to_string(&post).unwrap()]).unwrap();
        let entry = HistoryManager::get_latest_entry_with_conn(&conn).unwrap().unwrap();
        assert_eq!(entry.astra_route, Some(astra));
        assert_eq!(entry.post_process_route, Some(post));
    }

    fn setup_conn() -> Connection {
        let conn = Connection::open_in_memory().expect("open in-memory db");
        conn.execute_batch(
            "CREATE TABLE transcription_history (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                file_name TEXT NOT NULL,
                timestamp INTEGER NOT NULL,
                saved BOOLEAN NOT NULL DEFAULT 0,
                title TEXT NOT NULL,
                transcription_text TEXT NOT NULL,
                post_processed_text TEXT,
                post_process_prompt TEXT,
                post_process_requested BOOLEAN NOT NULL DEFAULT 0,
                action_type TEXT DEFAULT 'transcribe',
                original_selection TEXT,
                ai_response TEXT,
                language TEXT,
                language_source TEXT,
                post_process_provider TEXT,
                post_process_model TEXT,
                post_process_reasoning TEXT,
                post_process_status TEXT, post_process_route TEXT, astra_route TEXT
            );",
        )
        .expect("create transcription_history table");
        conn
    }

    fn insert_entry(conn: &Connection, timestamp: i64, text: &str, post_processed: Option<&str>) {
        conn.execute(
            "INSERT INTO transcription_history (
                file_name,
                timestamp,
                saved,
                title,
                transcription_text,
                post_processed_text,
                post_process_prompt,
                post_process_requested,
                action_type,
                original_selection,
                ai_response
            ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)",
            params![
                format!("aivorelay-{}.wav", timestamp),
                timestamp,
                false,
                format!("Recording {}", timestamp),
                text,
                post_processed,
                Option::<String>::None,
                false,
                "transcribe",
                Option::<String>::None,
                Option::<String>::None
            ],
        )
        .expect("insert history entry");
    }

    fn insert_entry_with_file(
        conn: &Connection,
        file_name: &str,
        timestamp: i64,
        text: &str,
    ) -> i64 {
        conn.execute(
            "INSERT INTO transcription_history (
                file_name,
                timestamp,
                saved,
                title,
                transcription_text,
                post_processed_text,
                post_process_prompt,
                post_process_requested,
                action_type,
                original_selection,
                ai_response
            ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)",
            params![
                file_name,
                timestamp,
                false,
                format!("Recording {}", timestamp),
                text,
                Option::<String>::None,
                Option::<String>::None,
                false,
                "transcribe",
                Option::<String>::None,
                Option::<String>::None
            ],
        )
        .expect("insert history entry");
        conn.last_insert_rowid()
    }

    fn insert_ai_replace_entry(
        conn: &Connection,
        timestamp: i64,
        instruction: &str,
        original_selection: &str,
        ai_response: Option<&str>,
    ) {
        conn.execute(
            "INSERT INTO transcription_history (
                file_name,
                timestamp,
                saved,
                title,
                transcription_text,
                post_processed_text,
                post_process_prompt,
                post_process_requested,
                action_type,
                original_selection,
                ai_response
            ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)",
            params![
                format!("ai-replace-{}.txt", timestamp),
                timestamp,
                false,
                format!("Recording {}", timestamp),
                instruction,
                Option::<String>::None,
                Option::<String>::None,
                false,
                "ai_replace",
                original_selection,
                ai_response
            ],
        )
        .expect("insert ai_replace entry");
    }

    #[test]
    fn retention_preview_counts_only_unsaved_entries_the_policy_removes() {
        use crate::settings::RecordingRetentionPeriod::*;

        const DAY: i64 = 24 * 60 * 60;
        let now = 1_000 * DAY;
        let conn = setup_conn();
        for age_days in [1, 5, 20, 100] {
            insert_entry(&conn, now - age_days * DAY, "text", None);
        }
        let saved_id = insert_entry_with_file(&conn, "saved.wav", now - 200 * DAY, "saved");
        conn.execute(
            "UPDATE transcription_history SET saved = 1 WHERE id = ?1",
            params![saved_id],
        )
        .expect("mark entry saved");
        let count = |period, limit| {
            HistoryManager::count_removed_by_retention_with_conn(&conn, period, limit, now)
                .expect("count entries")
        };

        assert_eq!(count(Never, 0), 0);
        assert_eq!(count(PreserveLimit, 0), 4);
        assert_eq!(count(PreserveLimit, 3), 1);
        assert_eq!(count(PreserveLimit, 4), 0);
        assert_eq!(count(PreserveLimit, 1000), 0);
        assert_eq!(count(Days3, 0), 3);
        assert_eq!(count(Weeks2, 0), 2);
        assert_eq!(count(Months3, 0), 1);

        let oldest = HistoryManager::unsaved_entries_beyond_limit(&conn, 3).expect("select");
        assert_eq!(oldest[0].1, format!("aivorelay-{}.wav", now - 100 * DAY));
    }

    #[test]
    fn get_latest_entry_returns_none_when_empty() {
        let conn = setup_conn();
        let entry = HistoryManager::get_latest_entry_with_conn(&conn).expect("fetch latest entry");
        assert!(entry.is_none());
    }

    #[test]
    fn latest_queries_break_equal_timestamp_ties_by_newest_id() {
        let conn = setup_conn();
        insert_entry(&conn, 100, "first", None);
        insert_entry(&conn, 100, "second", Some("processed"));
        let newest_id = conn.last_insert_rowid();
        for entry in [
            HistoryManager::get_latest_entry_with_conn(&conn).unwrap().unwrap(),
            HistoryManager::get_latest_completed_entry_with_conn(&conn).unwrap().unwrap(),
        ] {
            assert_eq!(entry.id, newest_id);
            assert_eq!(entry.transcription_text, "second");
        }
        insert_ai_replace_entry(&conn, 100, "rewrite", "selected", Some("rewritten"));
        let latest = HistoryManager::get_latest_entry_with_conn(&conn).unwrap().unwrap();
        assert_eq!(latest.action_type, "ai_replace");
        let completed = HistoryManager::get_latest_completed_entry_with_conn(&conn).unwrap().unwrap();
        assert_eq!(completed.id, newest_id);
    }

    #[test]
    fn get_latest_entry_returns_newest_entry() {
        let conn = setup_conn();
        insert_entry(&conn, 100, "first", None);
        insert_entry(&conn, 200, "second", Some("processed"));

        let entry = HistoryManager::get_latest_entry_with_conn(&conn)
            .expect("fetch latest entry")
            .expect("entry exists");

        assert_eq!(entry.timestamp, 200);
        assert_eq!(entry.transcription_text, "second");
        assert_eq!(entry.post_processed_text.as_deref(), Some("processed"));
    }

    #[test]
    fn get_latest_completed_entry_skips_empty_entries() {
        let conn = setup_conn();
        insert_entry(&conn, 100, "completed", None);
        insert_entry(&conn, 200, "", None);

        let entry = HistoryManager::get_latest_completed_entry_with_conn(&conn)
            .expect("fetch latest completed entry")
            .expect("completed entry exists");

        assert_eq!(entry.timestamp, 100);
        assert_eq!(entry.transcription_text, "completed");
    }

    #[test]
    fn get_latest_completed_entry_returns_none_when_only_empty_transcriptions_exist() {
        let conn = setup_conn();
        insert_entry(&conn, 100, "", None);
        insert_entry(&conn, 200, "", Some("processed"));

        let entry =
            HistoryManager::get_latest_completed_entry_with_conn(&conn).expect("fetch latest");

        assert!(entry.is_none());
    }

    #[test]
    fn get_latest_completed_entry_ignores_newer_ai_replace_rows() {
        let conn = setup_conn();
        insert_entry(&conn, 100, "spoken text", None);
        insert_ai_replace_entry(&conn, 200, "rewrite this", "original", Some("rewritten"));

        let entry = HistoryManager::get_latest_completed_entry_with_conn(&conn)
            .expect("fetch latest completed entry")
            .expect("completed entry exists");

        assert_eq!(entry.timestamp, 100);
        assert_eq!(entry.action_type, "transcribe");
    }

    #[test]
    fn get_latest_entry_returns_newest_ai_replace_row_with_payload_fields() {
        let conn = setup_conn();
        insert_entry(&conn, 100, "spoken text", None);
        insert_ai_replace_entry(&conn, 300, "rewrite this", "selected", Some("rewritten"));

        let entry = HistoryManager::get_latest_entry_with_conn(&conn)
            .expect("fetch latest entry")
            .expect("entry exists");

        assert_eq!(entry.timestamp, 300);
        assert_eq!(entry.action_type, "ai_replace");
        assert_eq!(entry.original_selection.as_deref(), Some("selected"));
        assert_eq!(entry.ai_response.as_deref(), Some("rewritten"));
    }

    #[test]
    fn get_latest_completed_entry_prefers_newest_non_empty_transcribe_row() {
        let conn = setup_conn();
        insert_entry(&conn, 100, "first", None);
        insert_entry(&conn, 150, "", None);
        insert_entry(&conn, 200, "second", Some("processed"));

        let entry = HistoryManager::get_latest_completed_entry_with_conn(&conn)
            .expect("fetch latest completed entry")
            .expect("completed entry exists");

        assert_eq!(entry.timestamp, 200);
        assert_eq!(entry.transcription_text, "second");
        assert_eq!(entry.post_processed_text.as_deref(), Some("processed"));
    }

    #[test]
    fn get_latest_entry_returns_none_when_only_table_exists_without_rows() {
        let conn = setup_conn();

        let entry = HistoryManager::get_latest_entry_with_conn(&conn).expect("fetch latest entry");

        assert!(entry.is_none());
    }

    #[test]
    fn has_file_reference_tracks_duplicate_file_rows() {
        let conn = setup_conn();
        let file_name = "shared.wav";
        let first_id = insert_entry_with_file(&conn, file_name, 100, "");
        let _second_id = insert_entry_with_file(&conn, file_name, 200, "retry success");

        conn.execute(
            "DELETE FROM transcription_history WHERE id = ?1",
            params![first_id],
        )
        .expect("delete first row");

        assert!(
            HistoryManager::has_file_reference(&conn, file_name).expect("check references"),
            "audio must be preserved while another row still references it"
        );

        conn.execute(
            "DELETE FROM transcription_history WHERE file_name = ?1",
            params![file_name],
        )
        .expect("delete remaining rows");

        assert!(
            !HistoryManager::has_file_reference(&conn, file_name).expect("check no references"),
            "audio may be deleted only after no DB rows reference it"
        );
    }

    #[test]
    fn has_file_reference_fails_closed_when_query_fails() {
        let conn = Connection::open_in_memory().expect("open in-memory db");

        assert!(
            HistoryManager::has_file_reference(&conn, "missing.wav").is_err(),
            "callers must treat query failures as referenced and preserve audio"
        );
    }

    #[test]
    fn history_audio_filename_rejects_paths() {
        assert!(is_safe_history_audio_filename("aivorelay-123.wav"));
        assert!(!is_safe_history_audio_filename(""));
        assert!(!is_safe_history_audio_filename("."));
        assert!(!is_safe_history_audio_filename(".."));
        assert!(!is_safe_history_audio_filename(&format!(
            "nested{}recording.wav",
            std::path::MAIN_SEPARATOR
        )));
    }

    #[test]
    fn delete_snapshot_excludes_new_arrivals_and_already_removed_rows() {
        let mut rows = vec![1, 2];
        let snapshot = rows.clone();
        let deleted = HistoryManager::delete_snapshot(snapshot, |id| {
            if id == 1 {
                rows.retain(|row| *row != 2);
                rows.push(3);
            }
            let before = rows.len();
            rows.retain(|row| *row != id);
            Ok(rows.len() != before)
        }).unwrap();
        assert_eq!(deleted, 1);
        assert_eq!(rows, [3]);
    }

    #[test]
    fn delete_snapshot_counts_only_failed_and_unattempted_rows() {
        let error = HistoryManager::delete_snapshot(vec![1, 2, 3, 4], |id| match id {
            1 => Ok(false),
            2 => Ok(true),
            3 => Err(HistoryDeleteError::database("busy", 1)),
            _ => panic!("must stop on database failure"),
        }).unwrap_err();
        assert_eq!(error.deleted_count, 1);
        assert_eq!(error.remaining_count, 2);
    }

    #[test]
    fn delete_error_classification_distinguishes_windows_failure_modes() {
        assert_eq!(
            classify_history_delete_error(&std::io::Error::from_raw_os_error(32), false),
            HistoryDeleteFailureReason::FileInUse
        );
        assert_eq!(
            classify_history_delete_error(&std::io::Error::from_raw_os_error(33), false),
            HistoryDeleteFailureReason::FileLocked
        );
        assert_eq!(
            classify_history_delete_error(&std::io::Error::from_raw_os_error(5), false),
            HistoryDeleteFailureReason::AccessDenied
        );
        assert_eq!(
            classify_history_delete_error(&std::io::Error::from_raw_os_error(5), true),
            HistoryDeleteFailureReason::ReadOnly
        );
        assert_eq!(
            classify_history_delete_error(&std::io::Error::from_raw_os_error(19), false),
            HistoryDeleteFailureReason::WriteProtected
        );
    }

    #[test]
    fn cancelled_recording_entry_is_saved_and_excluded_from_repaste_and_completed() {
        let conn = setup_conn();
        insert_entry(&conn, 100, "earlier dictation", None);
        let temp_dir = std::env::temp_dir().join(format!(
            "aivorelay-cancelled-history-test-{}",
            Utc::now().timestamp_nanos_opt().unwrap_or_default()
        ));
        fs::create_dir_all(&temp_dir).expect("create temp dir");

        let samples = vec![0.1f32; 16000];
        let entry = save_cancelled_entry_with_conn(&conn, &temp_dir, &samples, 200, "Cancelled")
            .expect("save cancelled recording");
        assert_eq!(entry.action_type, ACTION_TYPE_CANCELLED_RECORDING);
        assert!(entry.transcription_text.is_empty());
        assert!(temp_dir.join(&entry.file_name).exists());

        let repastable = HistoryManager::get_latest_repastable_entry_with_conn(&conn)
            .expect("fetch repastable")
            .expect("repastable entry exists");
        assert_eq!(repastable.transcription_text, "earlier dictation");

        let completed = HistoryManager::get_latest_completed_entry_with_conn(&conn)
            .expect("fetch completed")
            .expect("completed entry exists");
        assert_eq!(completed.transcription_text, "earlier dictation");

        let search_hits = HistoryManager::search_entries_with_conn(&conn, "earlier", None, None)
            .expect("search history");
        assert_eq!(search_hits.entries.len(), 1);
        assert_eq!(search_hits.entries[0].transcription_text, "earlier dictation");

        let _ = fs::remove_dir_all(&temp_dir);
    }
}
