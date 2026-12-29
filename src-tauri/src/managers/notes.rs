//! Dedicated storage, encryption, file management, and runtime state for Desktop Notes.
//!
//! All note state lives in its own `notes.db` SQLite database inside the app data directory so it
//! never alters dictation history, TTS history, or unrelated settings. On Windows, in-app note
//! bodies, titles, and the draft are protected with current-user DPAPI (`CryptProtectData`); any
//! protection failure fails closed and never falls back to plaintext.

use crate::managers::tts_resume::output_path_identity;
use crate::no_clobber::publish_new_file;
use chrono::{DateTime, Local, Utc};
use log::{debug, error};
#[cfg(unix)]
use log::warn;
use parking_lot::Mutex;
use rusqlite::{params, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};
use specta::Type;
use std::collections::HashSet;
use std::fs::{self, OpenOptions};
use std::io::{self, Read, Write};
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use tauri::{AppHandle, Emitter};
use tokio_util::sync::CancellationToken;

pub const NOTES_STATE_CHANGED_EVENT: &str = "notes-state-changed";
pub const NOTES_LIBRARY_CHANGED_EVENT: &str = "notes-library-changed";
pub const MAX_NOTE_FILE_READ_BYTES: u64 = 4 * 1024 * 1024;
const MAX_COLLISION_ATTEMPTS: usize = 1_000;
const MAX_RANDOM_ATTEMPTS: usize = 32;
const META_KEY_DRAFT: &str = "draft";
const META_KEY_DEFAULT_FOLDER: &str = "default_folder";
const META_KEY_DEFAULT_FORMAT: &str = "default_format";
const ENCODING_DPAPI_V1: &str = "dpapi-v1";
#[cfg(any(test, not(target_os = "windows")))]
const ENCODING_PLAIN_V1: &str = "plain-v1";

#[cfg(target_os = "windows")]
const DPAPI_ENTROPY: &[u8] = b"AivoRelay.Desktop.Notes.v1";

static TEMP_FILE_COUNTER: AtomicU64 = AtomicU64::new(1);

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "lowercase")]
pub enum NoteFormat {
    #[default]
    Md,
    Txt,
}

impl NoteFormat {
    pub fn as_str(self) -> &'static str {
        match self {
            NoteFormat::Md => "md",
            NoteFormat::Txt => "txt",
        }
    }

    pub fn from_db(value: &str) -> Result<Self, String> {
        match value {
            "md" => Ok(NoteFormat::Md),
            "txt" => Ok(NoteFormat::Txt),
            other => Err(format!("Unsupported note format '{other}'")),
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "lowercase")]
pub enum NoteRecordingPhase {
    #[default]
    Ready,
    Listening,
    Stopping,
    Transcribing,
}

#[derive(Clone, Debug, Serialize, Deserialize, Type)]
pub struct NotesStatePayload {
    pub draft: String,
    pub draft_load_error: Option<String>,
    pub default_folder: Option<String>,
    pub default_format: NoteFormat,
    pub storage_encrypted: bool,
    pub recording_phase: NoteRecordingPhase,
    pub recording_started_at_ms: Option<i64>,
    pub error_message: Option<String>,
    pub last_status_message: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize, Type)]
pub struct SavedNoteCopy {
    pub id: i64,
    pub note_id: String,
    pub created_at_ms: i64,
    pub title: String,
    pub format: NoteFormat,
    pub is_internal: bool,
    pub folder_path: Option<String>,
    pub file_name: Option<String>,
    pub file_path: Option<String>,
    pub unavailable: bool,
    pub unreadable_error: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize, Type)]
pub struct SaveNoteResult {
    pub saved_in_app: bool,
    pub file_name: Option<String>,
    pub file_path: Option<String>,
    pub copy_id: i64,
}

#[derive(Clone, Debug, Serialize, Deserialize, Type)]
pub struct ExportNoteResult {
    pub file_name: String,
    pub file_path: String,
    pub copy_id: i64,
}

#[derive(Clone, Debug, Serialize, Deserialize, Type)]
pub struct DeleteNoteCopyResult {
    pub deleted_internal: bool,
    pub removed_link_only: bool,
    pub file_name: Option<String>,
}

/// Pluggable protection layer for internal note text stored in `notes.db`.
pub trait NoteCipher: Send + Sync {
    fn encoding(&self) -> &'static str;
    fn is_encrypted(&self) -> bool;
    fn protect(&self, plaintext: &str) -> Result<Vec<u8>, String>;
    fn unprotect(&self, ciphertext: &[u8], encoding: &str) -> Result<String, String>;
}

#[cfg(target_os = "windows")]
pub struct WindowsDpapiCipher;

#[cfg(target_os = "windows")]
impl NoteCipher for WindowsDpapiCipher {
    fn encoding(&self) -> &'static str {
        ENCODING_DPAPI_V1
    }

    fn is_encrypted(&self) -> bool {
        true
    }

    fn protect(&self, plaintext: &str) -> Result<Vec<u8>, String> {
        dpapi_protect(plaintext.as_bytes())
    }

    fn unprotect(&self, ciphertext: &[u8], encoding: &str) -> Result<String, String> {
        if encoding != ENCODING_DPAPI_V1 {
            return Err(format!(
                "Refusing to read internal note with unsupported protection '{encoding}' on Windows."
            ));
        }
        let bytes = dpapi_unprotect(ciphertext)?;
        String::from_utf8(bytes)
            .map_err(|err| format!("Decrypted note text is not valid UTF-8: {err}"))
    }
}

#[cfg(target_os = "windows")]
struct LocalFreeGuard(*mut std::ffi::c_void);

#[cfg(target_os = "windows")]
impl Drop for LocalFreeGuard {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe {
                let _ = windows::Win32::Foundation::LocalFree(Some(
                    windows::Win32::Foundation::HLOCAL(self.0),
                ));
            }
        }
    }
}

#[cfg(target_os = "windows")]
fn dpapi_protect(plaintext: &[u8]) -> Result<Vec<u8>, String> {
    use windows::Win32::Security::Cryptography::{
        CryptProtectData, CRYPTPROTECT_UI_FORBIDDEN, CRYPT_INTEGER_BLOB,
    };

    let len = u32::try_from(plaintext.len())
        .map_err(|_| "Note text is too large to encrypt with Windows DPAPI.".to_string())?;
    let input = CRYPT_INTEGER_BLOB {
        cbData: len,
        pbData: if plaintext.is_empty() {
            std::ptr::null_mut()
        } else {
            plaintext.as_ptr() as *mut u8
        },
    };
    let entropy = CRYPT_INTEGER_BLOB {
        cbData: DPAPI_ENTROPY.len() as u32,
        pbData: DPAPI_ENTROPY.as_ptr() as *mut u8,
    };
    let mut output = CRYPT_INTEGER_BLOB::default();

    // Current-user DPAPI scope (no CRYPTPROTECT_LOCAL_MACHINE flag).
    unsafe {
        CryptProtectData(
            &input,
            windows::core::PCWSTR::null(),
            Some(&entropy),
            None,
            None,
            CRYPTPROTECT_UI_FORBIDDEN,
            &mut output,
        )
    }
    .map_err(|err| format!("Windows DPAPI encryption failed: {err}"))?;

    let _guard = LocalFreeGuard(output.pbData.cast());
    if output.pbData.is_null() {
        return Err("Windows DPAPI returned an empty encryption buffer.".to_string());
    }
    let slice = unsafe { std::slice::from_raw_parts(output.pbData, output.cbData as usize) };
    Ok(slice.to_vec())
}

#[cfg(target_os = "windows")]
fn dpapi_unprotect(ciphertext: &[u8]) -> Result<Vec<u8>, String> {
    use windows::Win32::Security::Cryptography::{
        CryptUnprotectData, CRYPTPROTECT_UI_FORBIDDEN, CRYPT_INTEGER_BLOB,
    };

    if ciphertext.is_empty() {
        return Err("Encrypted note payload is empty.".to_string());
    }
    let len = u32::try_from(ciphertext.len())
        .map_err(|_| "Encrypted note payload is too large for Windows DPAPI.".to_string())?;
    let input = CRYPT_INTEGER_BLOB {
        cbData: len,
        pbData: ciphertext.as_ptr() as *mut u8,
    };
    let entropy = CRYPT_INTEGER_BLOB {
        cbData: DPAPI_ENTROPY.len() as u32,
        pbData: DPAPI_ENTROPY.as_ptr() as *mut u8,
    };
    let mut output = CRYPT_INTEGER_BLOB::default();

    unsafe {
        CryptUnprotectData(
            &input,
            None,
            Some(&entropy),
            None,
            None,
            CRYPTPROTECT_UI_FORBIDDEN,
            &mut output,
        )
    }
    .map_err(|err| format!("Windows DPAPI decryption failed: {err}"))?;

    let _guard = LocalFreeGuard(output.pbData.cast());
    if output.pbData.is_null() {
        return if output.cbData == 0 {
            Ok(Vec::new())
        } else {
            Err("Windows DPAPI returned an invalid decryption buffer.".to_string())
        };
    }
    let slice = unsafe { std::slice::from_raw_parts(output.pbData, output.cbData as usize) };
    Ok(slice.to_vec())
}

#[cfg(any(test, not(target_os = "windows")))]
pub struct PlaintextCipher;

#[cfg(any(test, not(target_os = "windows")))]
impl NoteCipher for PlaintextCipher {
    fn encoding(&self) -> &'static str {
        ENCODING_PLAIN_V1
    }

    fn is_encrypted(&self) -> bool {
        false
    }

    fn protect(&self, plaintext: &str) -> Result<Vec<u8>, String> {
        Ok(plaintext.as_bytes().to_vec())
    }

    fn unprotect(&self, ciphertext: &[u8], encoding: &str) -> Result<String, String> {
        if encoding != ENCODING_PLAIN_V1 {
            return Err(format!("Unsupported note encoding '{encoding}'."));
        }
        String::from_utf8(ciphertext.to_vec())
            .map_err(|err| format!("Stored note text is not valid UTF-8: {err}"))
    }
}

pub fn default_cipher() -> Arc<dyn NoteCipher> {
    #[cfg(target_os = "windows")]
    {
        Arc::new(WindowsDpapiCipher)
    }
    #[cfg(not(target_os = "windows"))]
    {
        Arc::new(PlaintextCipher)
    }
}

/// Appends new transcribed text to an existing draft on a new line without replacing prior text.
pub fn append_note_text(existing: &str, addition: &str) -> String {
    let trimmed = addition.trim();
    if trimmed.is_empty() {
        return existing.to_string();
    }
    if existing.is_empty() || existing.ends_with('\n') {
        format!("{existing}{trimmed}")
    } else {
        format!("{existing}\n{trimmed}")
    }
}

fn derive_note_title(text: &str) -> String {
    let first_line = text
        .lines()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .unwrap_or("");
    let truncated: String = first_line.chars().take(100).collect();
    if truncated.is_empty() {
        "Untitled note".to_string()
    } else {
        truncated
    }
}

fn generate_uuid_v4() -> Result<String, String> {
    let mut bytes = [0u8; 16];
    getrandom::getrandom(&mut bytes)
        .map_err(|err| format!("Failed to generate note identifier: {err}"))?;
    bytes[6] = (bytes[6] & 0x0f) | 0x40;
    bytes[8] = (bytes[8] & 0x3f) | 0x80;
    Ok(format!(
        "{:02x}{:02x}{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}{:02x}{:02x}{:02x}{:02x}",
        bytes[0], bytes[1], bytes[2], bytes[3],
        bytes[4], bytes[5],
        bytes[6], bytes[7],
        bytes[8], bytes[9],
        bytes[10], bytes[11], bytes[12], bytes[13], bytes[14], bytes[15]
    ))
}

fn generate_random_hex_8() -> Result<String, String> {
    let mut bytes = [0u8; 4];
    getrandom::getrandom(&mut bytes)
        .map_err(|err| format!("Failed to generate filename suffix: {err}"))?;
    Ok(format!(
        "{:02x}{:02x}{:02x}{:02x}",
        bytes[0], bytes[1], bytes[2], bytes[3]
    ))
}

fn validate_single_filename(file_name: &str) -> Result<(), String> {
    if file_name.trim().is_empty() {
        return Err("Invalid note filename.".to_string());
    }
    let mut components = Path::new(file_name).components();
    match (components.next(), components.next()) {
        (Some(Component::Normal(_)), None) => Ok(()),
        _ => Err("Invalid note filename.".to_string()),
    }
}

fn validate_folder_path(folder_path: &str) -> Result<PathBuf, String> {
    let trimmed = folder_path.trim();
    if trimmed.is_empty() {
        return Err("Choose a valid folder.".to_string());
    }
    let path = PathBuf::from(trimmed);
    let metadata = fs::metadata(&path)
        .map_err(|err| format!("Folder is not accessible ({}): {err}", path.display()))?;
    if !metadata.is_dir() {
        return Err(format!("Selected path is not a folder: {}", path.display()));
    }
    Ok(path)
}

#[derive(Debug)]
enum TrackedFileError {
    Unavailable(String),
    Rejected(String),
}

impl TrackedFileError {
    fn message(self) -> String {
        match self {
            TrackedFileError::Unavailable(msg) | TrackedFileError::Rejected(msg) => msg,
        }
    }
}

fn verify_tracked_disk_file(
    folder_path: &str,
    file_name: &str,
    file_path: &str,
) -> Result<PathBuf, TrackedFileError> {
    validate_single_filename(file_name).map_err(TrackedFileError::Rejected)?;
    let expected = Path::new(folder_path).join(file_name);
    let recorded = Path::new(file_path);
    if expected != recorded {
        return Err(TrackedFileError::Rejected(
            "Recorded note path does not match its folder and filename.".to_string(),
        ));
    }

    let metadata = fs::symlink_metadata(&expected).map_err(|err| {
        if err.kind() == io::ErrorKind::NotFound {
            TrackedFileError::Unavailable(format!("File not found: {}", expected.display()))
        } else {
            TrackedFileError::Unavailable(format!(
                "File is not accessible ({}): {err}",
                expected.display()
            ))
        }
    })?;
    if metadata.file_type().is_symlink() {
        return Err(TrackedFileError::Rejected(
            "Refused to access a symbolic link instead of the note file.".to_string(),
        ));
    }
    if !metadata.file_type().is_file() {
        return Err(TrackedFileError::Rejected(
            "Target path is not a regular file.".to_string(),
        ));
    }
    Ok(expected)
}

fn read_tracked_disk_file(
    folder_path: &str,
    file_name: &str,
    file_path: &str,
) -> Result<String, String> {
    let path = verify_tracked_disk_file(folder_path, file_name, file_path)
        .map_err(TrackedFileError::message)?;
    let file =
        fs::File::open(&path).map_err(|err| format!("Could not open note file: {err}"))?;
    let mut limited = file.take(MAX_NOTE_FILE_READ_BYTES + 1);
    let mut bytes = Vec::new();
    limited
        .read_to_end(&mut bytes)
        .map_err(|err| format!("Could not read note file: {err}"))?;
    if (bytes.len() as u64) > MAX_NOTE_FILE_READ_BYTES {
        return Err("Note file exceeds the 4 MB read limit.".to_string());
    }
    String::from_utf8(bytes)
        .map_err(|err| format!("Note file is not valid UTF-8 text: {err}"))
}

fn write_unique_note_file(
    conn: &Connection,
    folder: &Path,
    text: &str,
    format: NoteFormat,
    now: DateTime<Local>,
) -> Result<(String, PathBuf), String> {
    let folder = validate_folder_path(&folder.to_string_lossy())?;
    let ext = format.as_str();
    let base = format!("note-{}", now.format("%Y-%m-%d-%H%M%S"));

    // A missing copy still owns its path until its link is removed.
    let tracked_paths: HashSet<String> = {
        let mut stmt = conn
            .prepare("SELECT file_path FROM note_copies WHERE is_internal = 0 AND file_path IS NOT NULL")
            .map_err(|err| format!("Could not check saved note filename: {err}"))?;
        let rows = stmt
            .query_map([], |row| row.get::<_, String>(0))
            .map_err(|err| format!("Could not check saved note filename: {err}"))?;
        let mut paths = HashSet::new();
        for row in rows {
            let stored = row.map_err(|err| format!("Could not check saved note filename: {err}"))?;
            paths.insert(output_path_identity(Path::new(&stored)));
        }
        paths
    };

    let temp_path = {
        let mut created = None;
        for _ in 0..32 {
            let seq = TEMP_FILE_COUNTER.fetch_add(1, Ordering::Relaxed);
            let token = generate_random_hex_8()?;
            let candidate = folder.join(format!(
                ".aivorelay-note-{}-{}-{}.tmp",
                std::process::id(),
                seq,
                token
            ));
            match OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&candidate)
            {
                Ok(mut file) => {
                    let write_res = file
                        .write_all(text.as_bytes())
                        .and_then(|()| file.sync_all());
                    drop(file);
                    if let Err(err) = write_res {
                        let _ = fs::remove_file(&candidate);
                        return Err(format!("Could not write note file: {err}"));
                    }
                    created = Some(candidate);
                    break;
                }
                Err(err) if err.kind() == io::ErrorKind::AlreadyExists => continue,
                Err(err) => {
                    return Err(format!(
                        "Could not create a file in '{}': {err}",
                        folder.display()
                    ));
                }
            }
        }
        created.ok_or_else(|| "Could not create a temporary note file.".to_string())?
    };

    let try_publish = |candidate_name: String| -> Result<Option<(String, PathBuf)>, String> {
        let destination = folder.join(&candidate_name);
        if fs::symlink_metadata(&destination).is_ok() {
            return Ok(None);
        }
        if tracked_paths.contains(&output_path_identity(&destination)) {
            return Ok(None);
        }
        match publish_new_file(&temp_path, &destination) {
            Ok(()) => Ok(Some((candidate_name, destination))),
            Err(err) if err.kind() == io::ErrorKind::AlreadyExists => Ok(None),
            Err(err) => Err(format!("Could not save note file '{candidate_name}': {err}")),
        }
    };

    let first_name = format!("{base}.{ext}");
    match try_publish(first_name) {
        Ok(Some(published)) => return Ok(published),
        Ok(None) => {}
        Err(err) => {
            let _ = fs::remove_file(&temp_path);
            return Err(err);
        }
    }

    for suffix in 2..=MAX_COLLISION_ATTEMPTS {
        let candidate_name = format!("{base}-{suffix}.{ext}");
        match try_publish(candidate_name) {
            Ok(Some(published)) => return Ok(published),
            Ok(None) => {}
            Err(err) => {
                let _ = fs::remove_file(&temp_path);
                return Err(err);
            }
        }
    }

    for _ in 0..MAX_RANDOM_ATTEMPTS {
        let token = match generate_random_hex_8() {
            Ok(token) => token,
            Err(err) => {
                let _ = fs::remove_file(&temp_path);
                return Err(err);
            }
        };
        let candidate_name = format!("{base}-{token}.{ext}");
        match try_publish(candidate_name) {
            Ok(Some(published)) => return Ok(published),
            Ok(None) => {}
            Err(err) => {
                let _ = fs::remove_file(&temp_path);
                return Err(err);
            }
        }
    }

    let _ = fs::remove_file(&temp_path);
    Err("Could not find a unique filename in the selected folder.".to_string())
}

#[cfg(unix)]
fn restrict_db_permissions(path: &Path) {
    use std::os::unix::fs::PermissionsExt;
    if let Ok(meta) = fs::metadata(path) {
        let mut perms = meta.permissions();
        perms.set_mode(0o600);
        if let Err(err) = fs::set_permissions(path, perms) {
            warn!("Could not restrict permissions on {}: {}", path.display(), err);
        }
    }
}

#[cfg(not(unix))]
fn restrict_db_permissions(_path: &Path) {}

struct StoredCopyRow {
    id: i64,
    note_id: String,
    format: NoteFormat,
    is_internal: bool,
    body_blob: Option<Vec<u8>>,
    encoding: Option<String>,
    folder_path: Option<String>,
    file_name: Option<String>,
    file_path: Option<String>,
}

/// Core persistence store for `notes.db`, testable independently of `AppHandle`.
pub struct NotesStore {
    db_path: PathBuf,
    cipher: Arc<dyn NoteCipher>,
    lock: Mutex<()>,
}

impl NotesStore {
    pub fn open(db_path: PathBuf, cipher: Arc<dyn NoteCipher>) -> Result<Self, String> {
        if let Some(parent) = db_path.parent() {
            fs::create_dir_all(parent)
                .map_err(|err| format!("Failed to create notes data directory: {err}"))?;
        }
        let store = Self {
            db_path,
            cipher,
            lock: Mutex::new(()),
        };
        {
            let _guard = store.lock.lock();
            let conn = store.open_connection()?;
            store.init_schema(&conn)?;
            drop(conn);
            restrict_db_permissions(&store.db_path);
        }
        Ok(store)
    }

    pub fn is_encrypted(&self) -> bool {
        self.cipher.is_encrypted()
    }

    fn open_connection(&self) -> Result<Connection, String> {
        let conn = Connection::open(&self.db_path)
            .map_err(|err| format!("Failed to open notes database: {err}"))?;
        conn.busy_timeout(std::time::Duration::from_secs(5))
            .map_err(|err| format!("Failed to configure notes database timeout: {err}"))?;
        conn.execute_batch("PRAGMA journal_mode = WAL; PRAGMA synchronous = FULL;")
            .map_err(|err| format!("Failed to configure notes database pragmas: {err}"))?;
        Ok(conn)
    }

    fn init_schema(&self, conn: &Connection) -> Result<(), String> {
        conn.execute_batch(
            "CREATE TABLE IF NOT EXISTS note_meta (
                key TEXT PRIMARY KEY,
                value_text TEXT,
                value_blob BLOB,
                encoding TEXT
            );
            CREATE TABLE IF NOT EXISTS note_copies (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                note_id TEXT NOT NULL,
                created_at_ms INTEGER NOT NULL,
                format TEXT NOT NULL CHECK (format IN ('md', 'txt')),
                is_internal INTEGER NOT NULL CHECK (is_internal IN (0, 1)),
                title_blob BLOB,
                body_blob BLOB,
                encoding TEXT,
                folder_path TEXT,
                file_name TEXT,
                file_path TEXT UNIQUE,
                CHECK (
                    (is_internal = 1 AND body_blob IS NOT NULL AND title_blob IS NOT NULL AND encoding IS NOT NULL AND file_path IS NULL)
                    OR
                    (is_internal = 0 AND body_blob IS NULL AND folder_path IS NOT NULL AND file_name IS NOT NULL AND file_path IS NOT NULL)
                )
            );
            CREATE UNIQUE INDEX IF NOT EXISTS one_internal_per_note
                ON note_copies(note_id) WHERE is_internal = 1;",
        )
        .map_err(|err| format!("Failed to initialize notes database schema: {err}"))
    }

    fn read_draft_locked(&self, conn: &Connection) -> Result<String, String> {
        let row: Option<(Option<Vec<u8>>, Option<String>)> = conn
            .query_row(
                "SELECT value_blob, encoding FROM note_meta WHERE key = ?1",
                params![META_KEY_DRAFT],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()
            .map_err(|err| format!("Failed to read draft from notes database: {err}"))?;

        let Some((blob, encoding)) = row else {
            return Ok(String::new());
        };
        let blob = blob.ok_or_else(|| "Stored note draft payload is missing.".to_string())?;
        let encoding =
            encoding.ok_or_else(|| "Stored note draft encoding is missing.".to_string())?;
        self.cipher.unprotect(&blob, &encoding)
    }

    fn write_draft_locked(&self, conn: &Connection, text: &str) -> Result<(), String> {
        if text.is_empty() {
            conn.execute(
                "DELETE FROM note_meta WHERE key = ?1",
                params![META_KEY_DRAFT],
            )
            .map_err(|err| format!("Failed to clear draft in notes database: {err}"))?;
            return Ok(());
        }

        // Protect BEFORE touching SQLite so any DPAPI failure leaves the database unchanged and
        // never persists plaintext on Windows.
        let encoding = self.cipher.encoding();
        if self.cipher.is_encrypted() && encoding != ENCODING_DPAPI_V1 {
            return Err("Refused to store note draft without Windows DPAPI protection.".to_string());
        }
        let protected = self.cipher.protect(text)?;
        conn.execute(
            "INSERT INTO note_meta (key, value_text, value_blob, encoding)
             VALUES (?1, NULL, ?2, ?3)
             ON CONFLICT(key) DO UPDATE SET
                value_text = NULL,
                value_blob = excluded.value_blob,
                encoding = excluded.encoding",
            params![META_KEY_DRAFT, protected, encoding],
        )
        .map_err(|err| format!("Failed to save draft to notes database: {err}"))?;
        Ok(())
    }

    pub fn load_draft_and_prefs(&self) -> (String, Option<String>, Option<String>, NoteFormat) {
        let _guard = self.lock.lock();
        let conn = match self.open_connection() {
            Ok(conn) => conn,
            Err(err) => return (String::new(), Some(err), None, NoteFormat::Md),
        };
        let (draft, draft_err) = match self.read_draft_locked(&conn) {
            Ok(draft) => (draft, None),
            Err(err) => (String::new(), Some(err)),
        };
        let default_folder = self.read_default_folder_locked(&conn).unwrap_or(None);
        let default_format = self
            .read_default_format_locked(&conn)
            .unwrap_or(NoteFormat::Md);
        (draft, draft_err, default_folder, default_format)
    }

    pub fn set_draft(&self, text: &str) -> Result<(), String> {
        let _guard = self.lock.lock();
        let conn = self.open_connection()?;
        self.write_draft_locked(&conn, text)
    }

    pub fn append_to_draft(&self, addition: &str) -> Result<String, String> {
        let _guard = self.lock.lock();
        let conn = self.open_connection()?;
        let existing = self.read_draft_locked(&conn)?;
        let combined = append_note_text(&existing, addition);
        self.write_draft_locked(&conn, &combined)?;
        Ok(combined)
    }

    fn read_default_folder_locked(&self, conn: &Connection) -> Result<Option<String>, String> {
        let folder: Option<Option<String>> = conn
            .query_row(
                "SELECT value_text FROM note_meta WHERE key = ?1",
                params![META_KEY_DEFAULT_FOLDER],
                |row| row.get(0),
            )
            .optional()
            .map_err(|err| format!("Failed to read notes folder preference: {err}"))?;
        Ok(folder.flatten().filter(|value| !value.trim().is_empty()))
    }

    fn read_default_format_locked(&self, conn: &Connection) -> Result<NoteFormat, String> {
        let format: Option<Option<String>> = conn
            .query_row(
                "SELECT value_text FROM note_meta WHERE key = ?1",
                params![META_KEY_DEFAULT_FORMAT],
                |row| row.get(0),
            )
            .optional()
            .map_err(|err| format!("Failed to read notes format preference: {err}"))?;
        match format.flatten().as_deref() {
            Some("txt") => Ok(NoteFormat::Txt),
            _ => Ok(NoteFormat::Md),
        }
    }

    pub fn set_default_folder(&self, folder_path: Option<String>) -> Result<Option<String>, String> {
        let normalized = match folder_path {
            Some(path) => {
                let valid = validate_folder_path(&path)?;
                Some(valid.to_string_lossy().to_string())
            }
            None => None,
        };
        let _guard = self.lock.lock();
        let conn = self.open_connection()?;
        match &normalized {
            Some(path) => {
                conn.execute(
                    "INSERT INTO note_meta (key, value_text, value_blob, encoding)
                     VALUES (?1, ?2, NULL, NULL)
                     ON CONFLICT(key) DO UPDATE SET value_text = excluded.value_text",
                    params![META_KEY_DEFAULT_FOLDER, path],
                )
                .map_err(|err| format!("Failed to save default notes folder: {err}"))?;
            }
            None => {
                conn.execute(
                    "DELETE FROM note_meta WHERE key = ?1",
                    params![META_KEY_DEFAULT_FOLDER],
                )
                .map_err(|err| format!("Failed to clear default notes folder: {err}"))?;
            }
        }
        Ok(normalized)
    }

    pub fn set_default_format(&self, format: NoteFormat) -> Result<NoteFormat, String> {
        let _guard = self.lock.lock();
        let conn = self.open_connection()?;
        conn.execute(
            "INSERT INTO note_meta (key, value_text, value_blob, encoding)
             VALUES (?1, ?2, NULL, NULL)
             ON CONFLICT(key) DO UPDATE SET value_text = excluded.value_text",
            params![META_KEY_DEFAULT_FORMAT, format.as_str()],
        )
        .map_err(|err| format!("Failed to save default note format: {err}"))?;
        Ok(format)
    }

    fn insert_internal_copy_locked(
        &self,
        conn: &Connection,
        note_id: &str,
        text: &str,
        format: NoteFormat,
    ) -> Result<i64, String> {
        let encoding = self.cipher.encoding();
        if self.cipher.is_encrypted() && encoding != ENCODING_DPAPI_V1 {
            return Err("Refused to store internal note without Windows DPAPI protection.".to_string());
        }
        let title = derive_note_title(text);
        let title_blob = self.cipher.protect(&title)?;
        let body_blob = self.cipher.protect(text)?;
        let created_at_ms = Utc::now().timestamp_millis();

        conn.execute(
            "INSERT INTO note_copies (
                note_id, created_at_ms, format, is_internal, title_blob, body_blob, encoding,
                folder_path, file_name, file_path
             ) VALUES (?1, ?2, ?3, 1, ?4, ?5, ?6, NULL, NULL, NULL)",
            params![
                note_id,
                created_at_ms,
                format.as_str(),
                title_blob,
                body_blob,
                encoding
            ],
        )
        .map_err(|err| format!("Could not save note in the app: {err}"))?;
        Ok(conn.last_insert_rowid())
    }

    fn insert_disk_copy_locked(
        &self,
        conn: &Connection,
        note_id: &str,
        format: NoteFormat,
        folder_path: &str,
        file_name: &str,
        file_path: &str,
    ) -> Result<i64, String> {
        let created_at_ms = Utc::now().timestamp_millis();
        conn.execute(
            "INSERT INTO note_copies (
                note_id, created_at_ms, format, is_internal, title_blob, body_blob, encoding,
                folder_path, file_name, file_path
             ) VALUES (?1, ?2, ?3, 0, NULL, NULL, NULL, ?4, ?5, ?6)",
            params![
                note_id,
                created_at_ms,
                format.as_str(),
                folder_path,
                file_name,
                file_path
            ],
        )
        .map_err(|err| {
            format!(
                "Created {file_name}, but could not add it to Saved notes ({err}). Your draft is still here."
            )
        })?;
        Ok(conn.last_insert_rowid())
    }

    pub fn save_note(&self, text: &str) -> Result<SaveNoteResult, String> {
        self.save_note_at(text, Local::now())
    }

    pub fn save_note_at(&self, text: &str, now: DateTime<Local>) -> Result<SaveNoteResult, String> {
        if text.trim().is_empty() {
            return Err("Note text is empty.".to_string());
        }
        let _guard = self.lock.lock();
        let conn = self.open_connection()?;
        let default_folder = self.read_default_folder_locked(&conn)?;
        let default_format = self.read_default_format_locked(&conn)?;
        let note_id = generate_uuid_v4()?;

        let result = if let Some(folder_str) = default_folder {
            let folder_path = PathBuf::from(&folder_str);
            let (file_name, file_path) =
                write_unique_note_file(&conn, &folder_path, text, default_format, now)?;
            let file_path_str = file_path.to_string_lossy().to_string();
            let copy_id = self.insert_disk_copy_locked(
                &conn,
                &note_id,
                default_format,
                &folder_str,
                &file_name,
                &file_path_str,
            )?;
            SaveNoteResult {
                saved_in_app: false,
                file_name: Some(file_name),
                file_path: Some(file_path_str),
                copy_id,
            }
        } else {
            let copy_id = self.insert_internal_copy_locked(&conn, &note_id, text, default_format)?;
            SaveNoteResult {
                saved_in_app: true,
                file_name: None,
                file_path: None,
                copy_id,
            }
        };

        // Clear the persisted draft only if it still matches what we just saved.
        if let Ok(current_draft) = self.read_draft_locked(&conn) {
            if current_draft == text {
                let _ = self.write_draft_locked(&conn, "");
            }
        }

        Ok(result)
    }

    fn load_copy_row_locked(
        &self,
        conn: &Connection,
        copy_id: i64,
    ) -> Result<StoredCopyRow, String> {
        let row = conn
            .query_row(
                "SELECT id, note_id, format, is_internal, body_blob,
                        encoding, folder_path, file_name, file_path
                 FROM note_copies
                 WHERE id = ?1",
                params![copy_id],
                |row| {
                    let format_raw: String = row.get(2)?;
                    Ok((
                        row.get::<_, i64>(0)?,
                        row.get::<_, String>(1)?,
                        format_raw,
                        row.get::<_, i64>(3)? != 0,
                        row.get::<_, Option<Vec<u8>>>(4)?,
                        row.get::<_, Option<String>>(5)?,
                        row.get::<_, Option<String>>(6)?,
                        row.get::<_, Option<String>>(7)?,
                        row.get::<_, Option<String>>(8)?,
                    ))
                },
            )
            .optional()
            .map_err(|err| format!("Failed to read saved note record: {err}"))?
            .ok_or_else(|| "Saved note copy was not found.".to_string())?;

        Ok(StoredCopyRow {
            id: row.0,
            note_id: row.1,
            format: NoteFormat::from_db(&row.2)?,
            is_internal: row.3,
            body_blob: row.4,
            encoding: row.5,
            folder_path: row.6,
            file_name: row.7,
            file_path: row.8,
        })
    }

    fn read_copy_body_locked(&self, row: &StoredCopyRow) -> Result<String, String> {
        if row.is_internal {
            let body_blob = row
                .body_blob
                .as_deref()
                .ok_or_else(|| "Stored note body is missing.".to_string())?;
            let encoding = row
                .encoding
                .as_deref()
                .ok_or_else(|| "Stored note encoding is missing.".to_string())?;
            self.cipher.unprotect(body_blob, encoding)
        } else {
            let folder_path = row
                .folder_path
                .as_deref()
                .ok_or_else(|| "Saved note folder path is missing.".to_string())?;
            let file_name = row
                .file_name
                .as_deref()
                .ok_or_else(|| "Saved note filename is missing.".to_string())?;
            let file_path = row
                .file_path
                .as_deref()
                .ok_or_else(|| "Saved note file path is missing.".to_string())?;
            read_tracked_disk_file(folder_path, file_name, file_path)
        }
    }

    pub fn list_saved_copies(&self) -> Result<Vec<SavedNoteCopy>, String> {
        let _guard = self.lock.lock();
        let conn = self.open_connection()?;
        let mut stmt = conn
            .prepare(
                "SELECT id, note_id, created_at_ms, format, is_internal, title_blob, encoding,
                        folder_path, file_name, file_path
                 FROM note_copies
                 ORDER BY id DESC",
            )
            .map_err(|err| format!("Failed to query saved notes: {err}"))?;

        let rows = stmt
            .query_map([], |row| {
                Ok((
                    row.get::<_, i64>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, i64>(2)?,
                    row.get::<_, String>(3)?,
                    row.get::<_, i64>(4)? != 0,
                    row.get::<_, Option<Vec<u8>>>(5)?,
                    row.get::<_, Option<String>>(6)?,
                    row.get::<_, Option<String>>(7)?,
                    row.get::<_, Option<String>>(8)?,
                    row.get::<_, Option<String>>(9)?,
                ))
            })
            .map_err(|err| format!("Failed to iterate saved notes: {err}"))?;

        let mut copies = Vec::new();
        for item in rows {
            let (
                id,
                note_id,
                created_at_ms,
                format_raw,
                is_internal,
                title_blob,
                encoding,
                folder_path,
                file_name,
                file_path,
            ) = item.map_err(|err| format!("Failed to decode saved note row: {err}"))?;
            let format = NoteFormat::from_db(&format_raw)?;

            if is_internal {
                let (title, unreadable_error) = match (title_blob.as_deref(), encoding.as_deref()) {
                    (Some(blob), Some(enc)) => match self.cipher.unprotect(blob, enc) {
                        Ok(title) => (
                            if title.trim().is_empty() {
                                "Untitled note".to_string()
                            } else {
                                title
                            },
                            None,
                        ),
                        Err(err) => ("Unreadable note".to_string(), Some(err)),
                    },
                    _ => (
                        "Unreadable note".to_string(),
                        Some("Stored note metadata is missing.".to_string()),
                    ),
                };
                copies.push(SavedNoteCopy {
                    id,
                    note_id,
                    created_at_ms,
                    title,
                    format,
                    is_internal: true,
                    folder_path: None,
                    file_name: None,
                    file_path: None,
                    unavailable: unreadable_error.is_some(),
                    unreadable_error,
                });
            } else {
                let available = match (
                    folder_path.as_deref(),
                    file_name.as_deref(),
                    file_path.as_deref(),
                ) {
                    (Some(folder), Some(name), Some(path)) => {
                        verify_tracked_disk_file(folder, name, path).is_ok()
                    }
                    _ => false,
                };
                let title = file_name
                    .clone()
                    .unwrap_or_else(|| "Untitled note".to_string());
                copies.push(SavedNoteCopy {
                    id,
                    note_id,
                    created_at_ms,
                    title,
                    format,
                    is_internal: false,
                    folder_path,
                    file_name,
                    file_path,
                    unavailable: !available,
                    unreadable_error: None,
                });
            }
        }
        Ok(copies)
    }

    pub fn read_saved_copy(&self, copy_id: i64) -> Result<String, String> {
        let _guard = self.lock.lock();
        let conn = self.open_connection()?;
        let row = self.load_copy_row_locked(&conn, copy_id)?;
        self.read_copy_body_locked(&row)
    }

    pub fn import_copy_to_app(&self, copy_id: i64) -> Result<i64, String> {
        let _guard = self.lock.lock();
        let conn = self.open_connection()?;
        let row = self.load_copy_row_locked(&conn, copy_id)?;
        if row.is_internal {
            return Err("This copy is already stored in the app.".to_string());
        }
        let exists_internal: Option<i64> = conn
            .query_row(
                "SELECT id FROM note_copies WHERE note_id = ?1 AND is_internal = 1 LIMIT 1",
                params![row.note_id],
                |r| r.get(0),
            )
            .optional()
            .map_err(|err| format!("Failed to check existing in-app copy: {err}"))?;
        if exists_internal.is_some() {
            return Err("An in-app copy already exists for this note.".to_string());
        }
        let text = self.read_copy_body_locked(&row)?;
        self.insert_internal_copy_locked(&conn, &row.note_id, &text, row.format)
    }

    pub fn export_copy(
        &self,
        copy_id: i64,
        destination_folder: &str,
        format: NoteFormat,
    ) -> Result<ExportNoteResult, String> {
        self.export_copy_at(copy_id, destination_folder, format, Local::now())
    }

    pub fn export_copy_at(
        &self,
        copy_id: i64,
        destination_folder: &str,
        format: NoteFormat,
        now: DateTime<Local>,
    ) -> Result<ExportNoteResult, String> {
        let folder = validate_folder_path(destination_folder)?;
        let folder_str = folder.to_string_lossy().to_string();

        let _guard = self.lock.lock();
        let conn = self.open_connection()?;
        let row = self.load_copy_row_locked(&conn, copy_id)?;
        let text = self.read_copy_body_locked(&row)?;

        // Never modifies default_folder or default_format.
        let (file_name, file_path) = write_unique_note_file(&conn, &folder, &text, format, now)?;
        let file_path_str = file_path.to_string_lossy().to_string();
        let new_copy_id = self.insert_disk_copy_locked(
            &conn,
            &row.note_id,
            format,
            &folder_str,
            &file_name,
            &file_path_str,
        )?;
        Ok(ExportNoteResult {
            file_name,
            file_path: file_path_str,
            copy_id: new_copy_id,
        })
    }

    pub fn delete_copy(
        &self,
        copy_id: i64,
        forget_only: bool,
    ) -> Result<DeleteNoteCopyResult, String> {
        let _guard = self.lock.lock();
        let conn = self.open_connection()?;
        let row = self.load_copy_row_locked(&conn, copy_id)?;

        if row.is_internal {
            if forget_only {
                return Err("In-app copies cannot be removed as links.".to_string());
            }
            let deleted = conn
                .execute(
                    "DELETE FROM note_copies WHERE id = ?1 AND note_id = ?2 AND is_internal = 1",
                    params![row.id, row.note_id],
                )
                .map_err(|err| format!("Could not delete in-app note copy: {err}"))?;
            if deleted != 1 {
                return Err("Saved note copy was not found.".to_string());
            }
            return Ok(DeleteNoteCopyResult {
                deleted_internal: true,
                removed_link_only: false,
                file_name: None,
            });
        }

        let folder_path = row
            .folder_path
            .as_deref()
            .ok_or_else(|| "Saved note folder path is missing.".to_string())?;
        let file_name = row
            .file_name
            .as_deref()
            .ok_or_else(|| "Saved note filename is missing.".to_string())?;
        let file_path = row
            .file_path
            .as_deref()
            .ok_or_else(|| "Saved note file path is missing.".to_string())?;

        if forget_only {
            // Only allow forgetting the link when the tracked file is genuinely unavailable.
            if verify_tracked_disk_file(folder_path, file_name, file_path).is_ok() {
                return Err(
                    "This file is available on disk. Confirm deleting the file instead of removing only its link."
                        .to_string(),
                );
            }
            let deleted = conn
                .execute(
                    "DELETE FROM note_copies WHERE id = ?1 AND note_id = ?2 AND is_internal = 0",
                    params![row.id, row.note_id],
                )
                .map_err(|err| format!("Could not remove unavailable note link: {err}"))?;
            if deleted != 1 {
                return Err("Saved note copy was not found.".to_string());
            }
            return Ok(DeleteNoteCopyResult {
                deleted_internal: false,
                removed_link_only: true,
                file_name: Some(file_name.to_string()),
            });
        }

        // Delete the exact verified tracked file FIRST; if removing the file fails, keep the DB
        // entry intact so the user still sees where their file is.
        let verified_path = verify_tracked_disk_file(folder_path, file_name, file_path)
            .map_err(TrackedFileError::message)?;
        fs::remove_file(&verified_path).map_err(|err| {
            format!(
                "Could not delete file '{}': {err}",
                verified_path.display()
            )
        })?;

        let deleted = conn
            .execute(
                "DELETE FROM note_copies WHERE id = ?1 AND note_id = ?2 AND is_internal = 0",
                params![row.id, row.note_id],
            )
            .map_err(|err| format!("Deleted file, but failed to update Saved notes: {err}"))?;
        if deleted != 1 {
            return Err("Saved note copy was not found.".to_string());
        }

        Ok(DeleteNoteCopyResult {
            deleted_internal: false,
            removed_link_only: false,
            file_name: Some(file_name.to_string()),
        })
    }
}

#[derive(Default)]
struct NotesRuntime {
    phase: NoteRecordingPhase,
    recording_started_at_ms: Option<i64>,
    active_operation_id: Option<u64>,
    transcription_cancel: Option<CancellationToken>,
    error_message: Option<String>,
    last_status_message: Option<String>,
    /// In-memory fallback draft if persistence fails so transcribed text is never silently dropped.
    unsaved_memory_draft: Option<String>,
}

impl NotesRuntime {
    fn mark_transcribing(&mut self, operation_id: u64) -> bool {
        if self.active_operation_id != Some(operation_id) || self.phase != NoteRecordingPhase::Stopping {
            return false;
        }
        self.phase = NoteRecordingPhase::Transcribing;
        self.recording_started_at_ms = None;
        true
    }

    fn cancel(&mut self, expected: Option<u64>) -> bool {
        if expected.is_some() && self.active_operation_id != expected {
            return false;
        }
        let was_active = self.phase != NoteRecordingPhase::Ready || self.active_operation_id.is_some();
        if let Some(token) = self.transcription_cancel.take() {
            token.cancel();
        }
        self.phase = NoteRecordingPhase::Ready;
        self.recording_started_at_ms = None;
        self.active_operation_id = None;
        self.error_message = None;
        was_active
    }
}

/// App-managed coordinator combining `NotesStore` persistence and live note-recording state.
pub struct NotesManager {
    app: AppHandle,
    store: NotesStore,
    runtime: Mutex<NotesRuntime>,
}

impl NotesManager {
    pub fn new(app: &AppHandle) -> Result<Self, String> {
        let db_path = crate::portable::app_data_dir(app)
            .map_err(|err| format!("Failed to resolve app data directory for notes: {err}"))?
            .join("notes.db");
        let store = NotesStore::open(db_path, default_cipher())?;
        Ok(Self {
            app: app.clone(),
            store,
            runtime: Mutex::new(NotesRuntime::default()),
        })
    }

    pub fn state_payload(&self) -> NotesStatePayload {
        let (persisted_draft, draft_load_error, default_folder, default_format) =
            self.store.load_draft_and_prefs();
        let runtime = self.runtime.lock();
        let draft = runtime
            .unsaved_memory_draft
            .clone()
            .unwrap_or(persisted_draft);
        NotesStatePayload {
            draft,
            draft_load_error,
            default_folder,
            default_format,
            storage_encrypted: self.store.is_encrypted(),
            recording_phase: runtime.phase,
            recording_started_at_ms: runtime.recording_started_at_ms,
            error_message: runtime.error_message.clone(),
            last_status_message: runtime.last_status_message.clone(),
        }
    }

    fn emit_state(&self) {
        let payload = self.state_payload();
        let _ = self.app.emit(NOTES_STATE_CHANGED_EVENT, payload);
    }

    fn emit_library_changed(&self) {
        let _ = self.app.emit(NOTES_LIBRARY_CHANGED_EVENT, ());
    }

    pub fn is_busy(&self) -> bool {
        self.runtime.lock().phase != NoteRecordingPhase::Ready
    }

    pub fn set_draft(&self, text: String) -> Result<(), String> {
        if self.is_busy() {
            return Err("Wait until note recording or transcription finishes before editing.".to_string());
        }
        match self.store.set_draft(&text) {
            Ok(()) => {
                let mut rt = self.runtime.lock();
                rt.unsaved_memory_draft = None;
                rt.error_message = None;
                rt.last_status_message = None;
                drop(rt);
                self.emit_state();
                Ok(())
            }
            Err(err) => {
                let mut rt = self.runtime.lock();
                rt.unsaved_memory_draft = Some(text);
                rt.error_message = Some(err.clone());
                drop(rt);
                self.emit_state();
                Err(err)
            }
        }
    }

    pub fn set_default_folder(&self, folder_path: Option<String>) -> Result<Option<String>, String> {
        if self.is_busy() {
            return Err("Finish note recording before changing the save location.".to_string());
        }
        let result = self.store.set_default_folder(folder_path)?;
        {
            let mut rt = self.runtime.lock();
            rt.error_message = None;
        }
        self.emit_state();
        Ok(result)
    }

    pub fn set_default_format(&self, format: NoteFormat) -> Result<NoteFormat, String> {
        if self.is_busy() {
            return Err("Finish note recording before changing the note format.".to_string());
        }
        let result = self.store.set_default_format(format)?;
        self.emit_state();
        Ok(result)
    }

    pub fn save_note(&self, text: String) -> Result<SaveNoteResult, String> {
        if self.is_busy() {
            return Err("Wait until note recording or transcription finishes before saving.".to_string());
        }
        let result = self.store.save_note(&text);
        match &result {
            Ok(saved) => {
                let mut rt = self.runtime.lock();
                if rt.unsaved_memory_draft.as_deref() == Some(text.as_str()) {
                    rt.unsaved_memory_draft = None;
                }
                rt.error_message = None;
                rt.last_status_message = Some(if saved.saved_in_app {
                    "Saved in app".to_string()
                } else {
                    format!(
                        "Saved {}",
                        saved.file_name.as_deref().unwrap_or("note")
                    )
                });
                drop(rt);
                self.emit_state();
                self.emit_library_changed();
            }
            Err(err) => {
                let mut rt = self.runtime.lock();
                rt.error_message = Some(err.clone());
                rt.last_status_message = None;
                drop(rt);
                self.emit_state();
            }
        }
        result
    }

    pub fn list_saved_copies(&self) -> Result<Vec<SavedNoteCopy>, String> {
        self.store.list_saved_copies()
    }

    pub fn read_saved_copy(&self, copy_id: i64) -> Result<String, String> {
        self.store.read_saved_copy(copy_id)
    }

    pub fn import_copy_to_app(&self, copy_id: i64) -> Result<i64, String> {
        let id = self.store.import_copy_to_app(copy_id)?;
        self.emit_library_changed();
        Ok(id)
    }

    pub fn export_copy(
        &self,
        copy_id: i64,
        destination_folder: String,
        format: NoteFormat,
    ) -> Result<ExportNoteResult, String> {
        let result = self.store.export_copy(copy_id, &destination_folder, format)?;
        self.emit_library_changed();
        Ok(result)
    }

    pub fn delete_copy(
        &self,
        copy_id: i64,
        forget_only: bool,
    ) -> Result<DeleteNoteCopyResult, String> {
        let result = self.store.delete_copy(copy_id, forget_only)?;
        self.emit_library_changed();
        Ok(result)
    }

    pub fn begin_listening(&self, operation_id: u64) {
        {
            let mut rt = self.runtime.lock();
            rt.phase = NoteRecordingPhase::Listening;
            rt.recording_started_at_ms = Some(Utc::now().timestamp_millis());
            rt.active_operation_id = Some(operation_id);
            rt.transcription_cancel = None;
            rt.error_message = None;
            rt.last_status_message = None;
        }
        self.emit_state();
    }

    pub fn mark_stopping(&self, operation_id: u64, token: CancellationToken) {
        let changed = {
            let mut rt = self.runtime.lock();
            if rt.active_operation_id == Some(operation_id) {
                rt.phase = NoteRecordingPhase::Stopping;
                rt.transcription_cancel = Some(token);
                true
            } else {
                false
            }
        };
        if changed {
            self.emit_state();
        }
    }

    pub fn mark_transcribing(&self, operation_id: u64) -> bool {
        let changed = self.runtime.lock().mark_transcribing(operation_id);
        if changed {
            self.emit_state();
        }
        changed
    }

    pub fn finish_with_transcription(&self, operation_id: u64, text: &str) {
        let trimmed = text.trim();
        {
            let mut rt = self.runtime.lock();
            if rt.active_operation_id != Some(operation_id) {
                debug!(
                    "Ignoring stale note transcription completion for operation {}",
                    operation_id
                );
                return;
            }
            rt.phase = NoteRecordingPhase::Ready;
            rt.recording_started_at_ms = None;
            rt.active_operation_id = None;
            rt.transcription_cancel = None;
            if trimmed.is_empty() {
                rt.error_message = Some("No speech recognized.".to_string());
                rt.last_status_message = None;
            } else {
                let fallback_base = rt.unsaved_memory_draft.clone();
                drop(rt);
                let persist_result = if let Some(mem_draft) = fallback_base {
                    let combined = append_note_text(&mem_draft, trimmed);
                    self.store.set_draft(&combined).map(|()| combined)
                } else {
                    self.store.append_to_draft(trimmed)
                };
                let mut rt = self.runtime.lock();
                match persist_result {
                    Ok(_) => {
                        rt.unsaved_memory_draft = None;
                        rt.error_message = None;
                        rt.last_status_message = None;
                    }
                    Err(err) => {
                        error!("Failed to persist transcribed note draft: {}", err);
                        // Keep the newly transcribed text in memory so the user does not lose it,
                        // while never writing plaintext to disk on Windows.
                        let existing_mem = rt
                            .unsaved_memory_draft
                            .clone()
                            .unwrap_or_else(|| self.store.load_draft_and_prefs().0);
                        rt.unsaved_memory_draft = Some(append_note_text(&existing_mem, trimmed));
                        rt.error_message = Some(format!(
                            "Transcribed text is kept in memory because saving the draft failed: {err}"
                        ));
                    }
                }
            }
        }
        self.emit_state();
    }

    pub fn finish_with_error(&self, operation_id: Option<u64>, message: String) {
        {
            let mut rt = self.runtime.lock();
            if let Some(expected) = operation_id {
                if rt.active_operation_id != Some(expected) {
                    return;
                }
                rt.phase = NoteRecordingPhase::Ready;
                rt.recording_started_at_ms = None;
                rt.active_operation_id = None;
                rt.transcription_cancel = None;
            }
            rt.error_message = Some(message);
            rt.last_status_message = None;
        }
        self.emit_state();
    }

    pub fn cancel_active(&self) {
        self.cancel_operation(None);
    }

    pub fn cancel_operation(&self, expected: Option<u64>) {
        let changed = self.runtime.lock().cancel(expected);
        if changed {
            self.emit_state();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeZone;
    use tempfile::TempDir;

    #[test]
    fn cancelled_stop_cannot_dispatch_or_cancel_the_next_note() {
        let first = CancellationToken::new();
        let mut rt = NotesRuntime {
            active_operation_id: Some(1),
            phase: NoteRecordingPhase::Stopping,
            transcription_cancel: Some(first.clone()),
            ..Default::default()
        };
        assert!(rt.cancel(None));
        assert!(first.is_cancelled());
        assert!(!rt.mark_transcribing(1));

        let next = CancellationToken::new();
        rt.active_operation_id = Some(2);
        rt.phase = NoteRecordingPhase::Stopping;
        rt.transcription_cancel = Some(next.clone());
        assert!(!rt.mark_transcribing(1));
        assert!(rt.mark_transcribing(2));
        assert!(!rt.cancel(Some(1)));
        assert!(!next.is_cancelled());
        assert_eq!(rt.phase, NoteRecordingPhase::Transcribing);
        assert!(rt.cancel(Some(2)));
        assert!(next.is_cancelled());
    }

    struct FailingCipher;

    impl NoteCipher for FailingCipher {
        fn encoding(&self) -> &'static str {
            ENCODING_DPAPI_V1
        }

        fn is_encrypted(&self) -> bool {
            true
        }

        fn protect(&self, _plaintext: &str) -> Result<Vec<u8>, String> {
            Err("simulated DPAPI failure".to_string())
        }

        fn unprotect(&self, _ciphertext: &[u8], _encoding: &str) -> Result<String, String> {
            Err("simulated DPAPI failure".to_string())
        }
    }

    #[test]
    fn append_note_text_adds_on_new_line_without_replacing() {
        assert_eq!(append_note_text("", "Hello world"), "Hello world");
        assert_eq!(append_note_text("First line", "Second line"), "First line\nSecond line");
        assert_eq!(append_note_text("First line\n", "Second line"), "First line\nSecond line");
        assert_eq!(append_note_text("Keep me", "   "), "Keep me");
    }

    #[cfg(target_os = "windows")]
    #[test]
    fn windows_dpapi_protects_and_unprotects_utf8_and_rejects_corrupted_bytes() {
        let cipher = WindowsDpapiCipher;
        let secret = "Секретная заметка 🚀\nSecond line";
        let encrypted = cipher.protect(secret).expect("DPAPI protect should succeed");
        assert_ne!(encrypted, secret.as_bytes());
        assert!(!String::from_utf8_lossy(&encrypted).contains("Секретная"));
        let decrypted = cipher
            .unprotect(&encrypted, ENCODING_DPAPI_V1)
            .expect("DPAPI unprotect should succeed");
        assert_eq!(decrypted, secret);

        // Reject plaintext encoding marker on Windows.
        assert!(cipher.unprotect(secret.as_bytes(), ENCODING_PLAIN_V1).is_err());

        // Reject tampered ciphertext.
        let mut tampered = encrypted.clone();
        tampered[0] ^= 0xff;
        assert!(cipher.unprotect(&tampered, ENCODING_DPAPI_V1).is_err());
    }

    #[test]
    fn dpapi_failure_never_persists_plaintext_for_draft_or_internal_notes() {
        let temp = TempDir::new().unwrap();
        let db_path = temp.path().join("notes.db");
        let store = NotesStore::open(db_path.clone(), Arc::new(FailingCipher)).unwrap();

        let secret = "TOP_SECRET_NEVER_PLAINTEXT";
        assert!(store.set_draft(secret).is_err());
        assert!(store.save_note(secret).is_err());

        // Confirm neither the SQLite file nor any WAL contains the plaintext secret.
        for entry in fs::read_dir(temp.path()).unwrap().flatten() {
            let bytes = fs::read(entry.path()).unwrap();
            let text = String::from_utf8_lossy(&bytes);
            assert!(
                !text.contains(secret),
                "found plaintext secret in {}",
                entry.path().display()
            );
        }
        assert!(store.list_saved_copies().unwrap().is_empty());
    }

    #[test]
    fn internal_and_disk_copies_support_save_open_export_import_and_separate_delete() {
        let temp = TempDir::new().unwrap();
        let db_path = temp.path().join("notes.db");
        let folder_a = temp.path().join("folder_a");
        let folder_b = temp.path().join("folder_b");
        fs::create_dir_all(&folder_a).unwrap();
        fs::create_dir_all(&folder_b).unwrap();

        let store = NotesStore::open(db_path.clone(), default_cipher()).unwrap();
        store.set_draft("First draft line").unwrap();
        let combined = store.append_to_draft("Second spoken line").unwrap();
        assert_eq!(combined, "First draft line\nSecond spoken line");

        // Save in app when no default folder is set.
        let saved_internal = store.save_note(&combined).unwrap();
        assert!(saved_internal.saved_in_app);
        assert_eq!(store.load_draft_and_prefs().0, "");

        // On Windows, raw database bytes must not contain the note text in plaintext.
        #[cfg(target_os = "windows")]
        {
            for entry in fs::read_dir(temp.path()).unwrap().flatten() {
                if entry.path().is_file() {
                    let bytes = fs::read(entry.path()).unwrap();
                    let raw = String::from_utf8_lossy(&bytes);
                    assert!(!raw.contains("First draft line"));
                    assert!(!raw.contains("Second spoken line"));
                }
            }
        }

        // One-off export to folder_b must NOT change default_folder (still None).
        let ts = Local.with_ymd_and_hms(2026, 6, 15, 10, 30, 0).unwrap();
        let exported = store
            .export_copy_at(
                saved_internal.copy_id,
                &folder_b.to_string_lossy(),
                NoteFormat::Txt,
                ts,
            )
            .unwrap();
        assert_eq!(exported.file_name, "note-2026-06-15-103000.txt");
        assert!(store.load_draft_and_prefs().2.is_none());
        assert_eq!(
            fs::read_to_string(&exported.file_path).unwrap(),
            "First draft line\nSecond spoken line"
        );

        // Second export with identical timestamp must NOT overwrite the first file.
        let exported_2 = store
            .export_copy_at(
                saved_internal.copy_id,
                &folder_b.to_string_lossy(),
                NoteFormat::Txt,
                ts,
            )
            .unwrap();
        assert_eq!(exported_2.file_name, "note-2026-06-15-103000-2.txt");

        // Delete internal copy keeps exported files on disk.
        let del_internal = store.delete_copy(saved_internal.copy_id, false).unwrap();
        assert!(del_internal.deleted_internal);
        assert!(Path::new(&exported.file_path).exists());

        // Import exported disk file back into app.
        let reimported_id = store.import_copy_to_app(exported.copy_id).unwrap();
        assert_eq!(
            store.read_saved_copy(reimported_id).unwrap(),
            "First draft line\nSecond spoken line"
        );

        // Delete specific disk file leaves other disk copy and in-app copy intact.
        let del_disk = store.delete_copy(exported.copy_id, false).unwrap();
        assert!(!del_disk.deleted_internal);
        assert!(!del_disk.removed_link_only);
        assert!(!Path::new(&exported.file_path).exists());
        assert!(Path::new(&exported_2.file_path).exists());
        assert_eq!(
            store.read_saved_copy(reimported_id).unwrap(),
            "First draft line\nSecond spoken line"
        );

        // External deletion marks remaining disk copy unavailable and allows link-only removal.
        fs::remove_file(&exported_2.file_path).unwrap();
        let copies = store.list_saved_copies().unwrap();
        let missing_copy = copies.iter().find(|c| c.id == exported_2.copy_id).unwrap();
        assert!(missing_copy.unavailable);
        let removed_link = store.delete_copy(exported_2.copy_id, true).unwrap();
        assert!(removed_link.removed_link_only);

        // Default folder saving writes .md UTF-8 files and preserves draft on error.
        store
            .set_default_folder(Some(folder_a.to_string_lossy().to_string()))
            .unwrap();
        store.set_default_format(NoteFormat::Md).unwrap();
        store.set_draft("Markdown note content").unwrap();
        let saved_file = store.save_note_at("Markdown note content", ts).unwrap();
        assert!(!saved_file.saved_in_app);
        assert_eq!(
            saved_file.file_name.as_deref(),
            Some("note-2026-06-15-103000.md")
        );
        assert_eq!(store.load_draft_and_prefs().0, "");

        // Remove folder_a so saving fails -> draft MUST be preserved.
        fs::remove_dir_all(&folder_a).unwrap();
        store.set_draft("Draft that must survive error").unwrap();
        assert!(store.save_note("Draft that must survive error").is_err());
        assert_eq!(
            store.load_draft_and_prefs().0,
            "Draft that must survive error"
        );
    }

    #[test]
    fn a_missing_disk_copy_still_reserves_its_note_filename() {
        let temp = TempDir::new().unwrap();
        let store = NotesStore::open(temp.path().join("notes.db"), default_cipher()).unwrap();
        store.set_default_folder(Some(temp.path().to_string_lossy().to_string())).unwrap();
        store.set_default_format(NoteFormat::Txt).unwrap();
        let ts = Local.with_ymd_and_hms(2026, 6, 15, 10, 30, 0).unwrap();
        let old = store.save_note_at("old", ts).unwrap();
        fs::remove_file(old.file_path.unwrap()).unwrap();

        let new = store.save_note_at("new", ts).unwrap();
        assert_eq!(new.file_name.as_deref(), Some("note-2026-06-15-103000-2.txt"));
        assert!(store.read_saved_copy(old.copy_id).is_err());
        assert!(store.delete_copy(old.copy_id, true).unwrap().removed_link_only);
        assert_eq!(store.read_saved_copy(new.copy_id).unwrap(), "new");
    }

    #[cfg(windows)]
    #[test]
    fn a_missing_disk_copy_reserves_its_filename_across_windows_unicode_folder_casing() {
        let temp = TempDir::new().unwrap();
        let folder = temp.path().join("Заметки");
        fs::create_dir_all(&folder).unwrap();
        let upper_folder = temp.path().join("ЗАМЕТКИ");

        let store = NotesStore::open(temp.path().join("notes.db"), default_cipher()).unwrap();
        store
            .set_default_folder(Some(folder.to_string_lossy().to_string()))
            .unwrap();
        store.set_default_format(NoteFormat::Txt).unwrap();
        let ts = Local.with_ymd_and_hms(2026, 6, 15, 10, 30, 0).unwrap();
        let old = store.save_note_at("old", ts).unwrap();
        fs::remove_file(old.file_path.unwrap()).unwrap();

        store
            .set_default_folder(Some(upper_folder.to_string_lossy().to_string()))
            .unwrap();
        let new = store.save_note_at("new", ts).unwrap();
        assert_eq!(new.file_name.as_deref(), Some("note-2026-06-15-103000-2.txt"));
        assert!(store.read_saved_copy(old.copy_id).is_err());
        assert!(store.delete_copy(old.copy_id, true).unwrap().removed_link_only);
        assert_eq!(store.read_saved_copy(new.copy_id).unwrap(), "new");
    }

    #[test]
    fn delete_copy_refuses_tampered_or_untracked_paths() {
        let temp = TempDir::new().unwrap();
        let db_path = temp.path().join("notes.db");
        let folder = temp.path().join("notes");
        fs::create_dir_all(&folder).unwrap();
        let outside = temp.path().join("outside.txt");
        fs::write(&outside, "important").unwrap();

        let store = NotesStore::open(db_path, Arc::new(PlaintextCipher)).unwrap();
        // Inject a malformed row attempting path traversal to verify defense-in-depth.
        {
            let conn = store.open_connection().unwrap();
            conn.execute(
                "INSERT INTO note_copies (
                    note_id, created_at_ms, format, is_internal, folder_path, file_name, file_path
                 ) VALUES ('n1', 1, 'txt', 0, ?1, '../outside.txt', ?2)",
                params![
                    folder.to_string_lossy().to_string(),
                    outside.to_string_lossy().to_string()
                ],
            )
            .unwrap();
        }
        assert!(store.delete_copy(1, false).is_err());
        assert!(outside.exists());
    }
}
