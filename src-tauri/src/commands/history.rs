use crate::actions::{
    perform_history_live_transcription, perform_transcription_for_profile,
    process_transcription_output, settings_for_history_transcription, should_use_live_streaming,
    TranscriptionOutcome,
};
use crate::managers::{
    history::{HistoryManager, PaginatedHistory},
    history_replay::{HistoryReplayGuard, HISTORY_REPLAY_CANCELLED},
    transcription::TranscriptionManager,
};
use std::sync::Arc;
use tauri::{AppHandle, State};

#[tauri::command]
#[specta::specta]
pub async fn get_history_entries(
    _app: AppHandle,
    history_manager: State<'_, Arc<HistoryManager>>,
    cursor: Option<i64>,
    limit: Option<usize>,
    search: Option<String>,
) -> Result<PaginatedHistory, String> {
    history_manager
        .get_history_entries(cursor, limit, search)
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
#[specta::specta]
pub async fn toggle_history_entry_saved(
    _app: AppHandle,
    history_manager: State<'_, Arc<HistoryManager>>,
    id: i64,
) -> Result<(), String> {
    history_manager
        .toggle_saved_status(id)
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
#[specta::specta]
pub async fn get_audio_file_path(
    _app: AppHandle,
    history_manager: State<'_, Arc<HistoryManager>>,
    file_name: String,
) -> Result<String, String> {
    let path = history_manager
        .get_audio_file_path(&file_name)
        .map_err(|e| e.to_string())?;
    path.to_str()
        .ok_or_else(|| "Invalid file path".to_string())
        .map(|s| s.to_string())
}

#[tauri::command]
#[specta::specta]
pub async fn delete_history_entry(
    _app: AppHandle,
    history_manager: State<'_, Arc<HistoryManager>>,
    id: i64,
) -> Result<(), String> {
    history_manager
        .delete_entry(id)
        .map(|_| ())
        .map_err(serialize_history_delete_error)
}

#[tauri::command]
#[specta::specta]
pub async fn delete_all_history_entries(
    _app: AppHandle,
    history_manager: State<'_, Arc<HistoryManager>>,
) -> Result<usize, String> {
    history_manager
        .delete_all_entries()
        .map_err(serialize_history_delete_error)
}

fn serialize_history_delete_error(error: crate::managers::history::HistoryDeleteError) -> String {
    serde_json::to_string(&error).unwrap_or_else(|_| error.to_string())
}

#[tauri::command]
#[specta::specta]
pub async fn retry_history_entry_transcription(
    app: AppHandle,
    history_manager: State<'_, Arc<HistoryManager>>,
    _transcription_manager: State<'_, Arc<TranscriptionManager>>,
    id: i64,
) -> Result<(), String> {
    let entry = history_manager
        .get_entry_by_id(id)
        .await
        .map_err(|e| e.to_string())?
        .ok_or_else(|| format!("History entry {} not found", id))?;

    if !matches!(
        entry.action_type.as_str(),
        "transcribe" | crate::managers::history::ACTION_TYPE_CANCELLED_RECORDING
    ) {
        return Err("Only transcription history entries can be re-transcribed".to_string());
    }

    let audio_path = history_manager
        .get_audio_file_path(&entry.file_name)
        .map_err(|e| e.to_string())?;
    let samples = crate::audio_toolkit::read_wav_samples(&audio_path)
        .map_err(|e| format!("Failed to load audio: {}", e))?;

    if samples.is_empty() {
        return Err("Recording has no audio samples".to_string());
    }

    let mut settings = settings_for_history_transcription(crate::settings::get_settings(&app))?;
    // The user asked for this run, so a short recording still gets its LLM pass.
    settings.post_process_skip_short_enabled = false;
    let profile_id = Some(settings.active_profile_id.clone());
    let replay_guard = if should_use_live_streaming(&settings) {
        Some(HistoryReplayGuard::start(&app, id, samples.len()).map_err(|error| error.to_string())?)
    } else {
        None
    };
    let mut astra = None;
    // Live replay reports no language decision, same as a new live recording.
    let mut language_decision = None;
    let transcription = if let Some(guard) = &replay_guard {
        tokio::select! {
            biased;
            _ = guard.replay.cancelled() => return Err(HISTORY_REPLAY_CANCELLED.to_string()),
            result = perform_history_live_transcription(&app, &samples, &settings, &guard.replay) => result?,
        }
    } else {
        let outcome = crate::managers::astra_stt::capture_history(Box::pin(async {
            let result = perform_transcription_for_profile(&app, samples, None, profile_id.clone(), &settings).await;
            astra = crate::managers::astra_stt::history_route();
            result
        })).await;
        match outcome {
            TranscriptionOutcome::Success(text, language) => {
                language_decision = language;
                text
            }
            TranscriptionOutcome::Cancelled => {
                return Err("Re-transcription was cancelled".to_string());
            }
            TranscriptionOutcome::Error { message, .. } => {
                return Err(message);
            }
        }
    };

    if transcription.is_empty() {
        return Err("Recording contains no speech".to_string());
    }

    let processing = process_transcription_output(
        &app,
        &settings,
        &transcription,
        profile_id.as_deref(),
        "History retry",
        false,
    );
    let mut processed = if let Some(guard) = &replay_guard {
        guard.replay.emit("processing");
        tokio::select! {
            biased;
            _ = guard.replay.cancelled() => return Err(HISTORY_REPLAY_CANCELLED.to_string()),
            result = processing => result,
        }
    } else {
        processing.await
    }
    .ok_or_else(|| "Re-transcription post-processing was cancelled".to_string())?;

    if replay_guard.as_ref().is_some_and(|guard| guard.replay.is_cancelled()) {
        return Err(HISTORY_REPLAY_CANCELLED.to_string());
    }
    if astra.is_some() {
        processed.post_process_metadata.get_or_insert_with(Default::default).astra = astra;
    }
    history_manager
        .update_transcription(
            id,
            transcription,
            processed.post_process_requested,
            processed.post_processed_text,
            processed.post_process_prompt,
            language_decision,
            processed.post_process_metadata,
        )
        .map(|_| ())
        .map_err(|e| e.to_string())
}

#[tauri::command]
#[specta::specta]
pub fn cancel_history_entry_transcription(id: i64) {
    crate::managers::history_replay::cancel(id);
}

/// The UI sends the generated binding names (`days_3`), while serde stores
/// `days3`, so both spellings are accepted.
fn parse_retention_period(
    period: &str,
) -> Result<crate::settings::RecordingRetentionPeriod, String> {
    use crate::settings::RecordingRetentionPeriod;

    match period {
        "never" => Ok(RecordingRetentionPeriod::Never),
        "preserve_limit" => Ok(RecordingRetentionPeriod::PreserveLimit),
        "days_3" | "days3" => Ok(RecordingRetentionPeriod::Days3),
        "weeks_2" | "weeks2" => Ok(RecordingRetentionPeriod::Weeks2),
        "months_3" | "months3" => Ok(RecordingRetentionPeriod::Months3),
        _ => Err(format!("Invalid retention period: {}", period)),
    }
}

/// Counts the entries that changing the history limit and/or the retention
/// period would delete immediately. Omitted values keep the current setting.
#[tauri::command]
#[specta::specta]
pub async fn count_history_entries_removed_by_retention(
    app: AppHandle,
    history_manager: State<'_, Arc<HistoryManager>>,
    limit: Option<usize>,
    period: Option<String>,
) -> Result<usize, String> {
    let settings = crate::settings::get_settings(&app);
    let period = period.as_deref().map(parse_retention_period).transpose()?;
    history_manager
        .count_entries_removed_by_retention(
            period.unwrap_or(settings.recording_retention_period),
            limit
                .unwrap_or(settings.history_limit)
                .min(crate::settings::MAX_HISTORY_LIMIT),
        )
        .map_err(|e| e.to_string())
}

#[tauri::command]
#[specta::specta]
pub async fn update_history_limit(
    app: AppHandle,
    history_manager: State<'_, Arc<HistoryManager>>,
    limit: usize,
) -> Result<(), String> {
    let bounded_limit = limit.min(crate::settings::MAX_HISTORY_LIMIT);
    let mut settings = crate::settings::get_settings(&app);
    settings.history_limit = bounded_limit;
    crate::settings::write_settings_checked(&app, settings)?;

    history_manager
        .cleanup_old_entries()
        .map_err(|e| e.to_string())?;

    Ok(())
}

#[tauri::command]
#[specta::specta]
pub async fn update_recording_retention_period(
    app: AppHandle,
    history_manager: State<'_, Arc<HistoryManager>>,
    period: String,
) -> Result<(), String> {
    let retention_period = parse_retention_period(&period)?;

    let mut settings = crate::settings::get_settings(&app);
    settings.recording_retention_period = retention_period;
    crate::settings::write_settings_checked(&app, settings)?;

    history_manager
        .cleanup_old_entries()
        .map_err(|e| e.to_string())?;

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::parse_retention_period;
    use crate::settings::RecordingRetentionPeriod;

    #[test]
    fn retention_period_accepts_ui_and_stored_spellings() {
        for (ui, period) in [
            ("never", RecordingRetentionPeriod::Never),
            ("preserve_limit", RecordingRetentionPeriod::PreserveLimit),
            ("days_3", RecordingRetentionPeriod::Days3),
            ("weeks_2", RecordingRetentionPeriod::Weeks2),
            ("months_3", RecordingRetentionPeriod::Months3),
        ] {
            assert_eq!(parse_retention_period(ui), Ok(period));
            let stored = serde_json::to_value(period).unwrap();
            assert_eq!(parse_retention_period(stored.as_str().unwrap()), Ok(period));
        }
        assert!(parse_retention_period("").is_err());
    }
}
