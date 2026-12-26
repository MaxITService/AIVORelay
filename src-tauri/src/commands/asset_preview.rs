use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use tauri::AppHandle;

use super::file_transcription::SUPPORTED_EXTENSIONS;
use crate::audio_toolkit::audio::container;

const TRANSCRIBE_FILE_PREVIEW_DIR: &str = "transcribe-file-preview";

fn preview_dir(app: &AppHandle) -> Result<PathBuf, String> {
    let cache_dir = crate::portable::app_cache_dir(app)
        .map_err(|e| format!("Failed to get app cache directory: {}", e))?;

    Ok(cache_dir.join(TRANSCRIBE_FILE_PREVIEW_DIR))
}

fn sanitize_file_stem(path: &Path) -> String {
    let stem = path
        .file_stem()
        .and_then(|value| value.to_str())
        .unwrap_or("audio-preview");

    let sanitized: String = stem
        .chars()
        .map(|ch| match ch {
            'a'..='z' | 'A'..='Z' | '0'..='9' | '-' | '_' => ch,
            _ => '_',
        })
        .collect();

    if sanitized.is_empty() {
        "audio-preview".to_string()
    } else {
        sanitized
    }
}

/// The clock alone can repeat, so a per-process counter keeps names unique. The
/// stamp stays last because `spawn_stale_preview_cleanup` reads it from there.
fn build_preview_file_name(source_path: &Path) -> String {
    static NEXT_PREVIEW: AtomicU64 = AtomicU64::new(0);

    let file_stem = sanitize_file_stem(source_path);
    let sequence = NEXT_PREVIEW.fetch_add(1, Ordering::Relaxed);
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    let unique_suffix = format!("{sequence}-{nanos}");

    match source_path.extension().and_then(|value| value.to_str()) {
        Some(extension) if !extension.is_empty() => {
            format!("{file_stem}-{unique_suffix}.{extension}")
        }
        _ => format!("{file_stem}-{unique_suffix}"),
    }
}

/// Copies into a file that must not exist yet: an existing one may be a hard
/// link to a user's original, and writing to it would destroy that file.
fn copy_to_new_file(source: &Path, destination: &Path) -> io::Result<()> {
    let mut reader = io::BufReader::with_capacity(1024 * 1024, fs::File::open(source)?);
    let mut writer = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(destination)?;
    let copied = io::copy(&mut reader, &mut writer);
    drop(writer);
    if copied.is_err() {
        let _ = fs::remove_file(destination);
    }
    copied.map(|_| ())
}

/// Removes preview copies left behind by earlier app runs. Names end in
/// `-<unix nanos>`; only files stamped before this process started are removed,
/// so a preview prepared in this run is never touched. The stamp is used instead
/// of mtime because hard links share the source's mtime.
pub fn spawn_stale_preview_cleanup(app: &AppHandle) {
    let started_nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    let Ok(dir) = preview_dir(app) else {
        return;
    };
    std::thread::spawn(move || {
        let Ok(entries) = fs::read_dir(&dir) else {
            return;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if !entry.file_type().is_ok_and(|kind| kind.is_file()) {
                continue;
            }
            let stamp = path
                .file_stem()
                .and_then(|value| value.to_str())
                .and_then(|stem| stem.rsplit_once('-'))
                .and_then(|(_, digits)| digits.parse::<u128>().ok());
            match stamp {
                Some(stamp) if stamp < started_nanos => match fs::remove_file(&path) {
                    Ok(()) => log::debug!("Removed stale transcribe-file preview {}", path.display()),
                    Err(error) => log::warn!(
                        "Failed to remove stale transcribe-file preview {}: {}",
                        path.display(),
                        error
                    ),
                },
                Some(_) => {}
                None => log::debug!(
                    "Skipping unrecognized file in transcribe-file preview cache: {}",
                    path.display()
                ),
            }
        }
    });
}

#[tauri::command]
#[specta::specta]
pub async fn prepare_transcribe_file_asset(
    app: AppHandle,
    source_path: String,
) -> Result<String, String> {
    tokio::task::spawn_blocking(move || prepare_transcribe_file_asset_blocking(app, source_path))
        .await
        .map_err(|error| format!("Preview staging task failed: {error}"))?
}

fn prepare_transcribe_file_asset_blocking(
    app: AppHandle,
    source_path: String,
) -> Result<String, String> {
    let source_path = PathBuf::from(source_path);
    let extension = source_path
        .extension()
        .and_then(|value| value.to_str())
        .map(str::to_ascii_lowercase)
        .unwrap_or_default();
    if !SUPPORTED_EXTENSIONS.contains(&extension.as_str()) {
        return Err(format!(
            "Unsupported file format: .{}. Supported formats: {}",
            extension,
            SUPPORTED_EXTENSIONS.join(", ")
        ));
    }

    if !source_path.is_file() {
        return Err("Selected file does not exist".to_string());
    }

    let preview_dir = preview_dir(&app)?;
    fs::create_dir_all(&preview_dir)
        .map_err(|e| format!("Failed to create preview cache directory: {}", e))?;

    let staged_path = preview_dir.join(build_preview_file_name(&source_path));

    match fs::hard_link(&source_path, &staged_path) {
        Ok(_) => {}
        // Copying a whole video for a preview could fill the system drive.
        Err(e) if container::is_video_extension(&extension) => {
            return Err(format!("No preview for this video, it cannot be linked: {}", e));
        }
        Err(_) => {
            copy_to_new_file(&source_path, &staged_path)
                .map_err(|e| format!("Failed to stage preview file: {}", e))?;
        }
    }

    Ok(staged_path.to_string_lossy().to_string())
}

#[tauri::command]
#[specta::specta]
pub async fn delete_transcribe_file_asset(app: AppHandle, staged_path: String) -> Result<(), String> {
    tokio::task::spawn_blocking(move || delete_transcribe_file_asset_blocking(app, staged_path))
        .await
        .map_err(|error| format!("Preview cleanup task failed: {error}"))?
}

fn delete_transcribe_file_asset_blocking(app: AppHandle, staged_path: String) -> Result<(), String> {
    if staged_path.trim().is_empty() {
        return Ok(());
    }

    let staged_path = PathBuf::from(staged_path);
    let preview_dir = preview_dir(&app)?;

    if staged_path.parent() != Some(preview_dir.as_path()) {
        return Err("Refusing to delete file outside preview cache".to_string());
    }

    if staged_path.exists() {
        fs::remove_file(&staged_path)
            .map_err(|e| format!("Failed to delete preview file: {}", e))?;
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn preview_names_are_unique_and_keep_the_stamp_last() {
        let source = Path::new("my talk-1.mp3");
        let names: std::collections::HashSet<String> =
            (0..1000).map(|_| build_preview_file_name(source)).collect();
        assert_eq!(names.len(), 1000);
        for name in names {
            let stem = Path::new(&name).file_stem().unwrap().to_str().unwrap().to_string();
            let (_, stamp) = stem.rsplit_once('-').unwrap();
            // A stamp in nanoseconds since 1970, not the counter.
            assert!(stamp.parse::<u128>().unwrap() > 1_000_000_000_000_000_000);
        }
    }

    #[test]
    fn copying_never_writes_to_an_existing_preview() {
        let dir = tempfile::tempdir().unwrap();
        let original = dir.path().join("original.wav");
        let staged = dir.path().join("staged.wav");
        let other = dir.path().join("other.wav");
        fs::write(&original, b"original audio").unwrap();
        fs::write(&other, b"other").unwrap();
        fs::hard_link(&original, &staged).unwrap();

        let error = copy_to_new_file(&other, &staged).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::AlreadyExists);
        assert_eq!(fs::read(&original).unwrap(), b"original audio");
        assert_eq!(fs::read(&staged).unwrap(), b"original audio");

        let fresh = dir.path().join("fresh.wav");
        copy_to_new_file(&other, &fresh).unwrap();
        assert_eq!(fs::read(&fresh).unwrap(), b"other");
    }
}
