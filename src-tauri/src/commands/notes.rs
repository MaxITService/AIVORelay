use crate::actions::{self, NoteSttStatus};
use crate::managers::notes::{
    DeleteNoteCopyResult, ExportNoteResult, NoteFormat, NotesManager, NotesStatePayload,
    SaveNoteResult, SavedNoteCopy,
};
use std::sync::Arc;
use tauri::{AppHandle, State};

#[tauri::command]
#[specta::specta]
pub fn get_notes_state(notes_manager: State<'_, Arc<NotesManager>>) -> NotesStatePayload {
    notes_manager.state_payload()
}

#[tauri::command]
#[specta::specta]
pub fn set_note_draft(
    notes_manager: State<'_, Arc<NotesManager>>,
    text: String,
) -> Result<(), String> {
    notes_manager.set_draft(text)
}

#[tauri::command]
#[specta::specta]
pub fn set_notes_default_folder(
    notes_manager: State<'_, Arc<NotesManager>>,
    folder_path: Option<String>,
) -> Result<Option<String>, String> {
    notes_manager.set_default_folder(folder_path)
}

#[tauri::command]
#[specta::specta]
pub fn set_notes_default_format(
    notes_manager: State<'_, Arc<NotesManager>>,
    format: NoteFormat,
) -> Result<NoteFormat, String> {
    notes_manager.set_default_format(format)
}

#[tauri::command]
#[specta::specta]
pub fn save_note(
    notes_manager: State<'_, Arc<NotesManager>>,
    text: String,
) -> Result<SaveNoteResult, String> {
    notes_manager.save_note(text)
}

#[tauri::command]
#[specta::specta]
pub fn list_saved_note_copies(
    notes_manager: State<'_, Arc<NotesManager>>,
) -> Result<Vec<SavedNoteCopy>, String> {
    notes_manager.list_saved_copies()
}

#[tauri::command]
#[specta::specta]
pub fn read_saved_note_copy(
    notes_manager: State<'_, Arc<NotesManager>>,
    copy_id: i64,
) -> Result<String, String> {
    notes_manager.read_saved_copy(copy_id)
}

#[tauri::command]
#[specta::specta]
pub fn import_saved_note_copy_to_app(
    notes_manager: State<'_, Arc<NotesManager>>,
    copy_id: i64,
) -> Result<i64, String> {
    notes_manager.import_copy_to_app(copy_id)
}

#[tauri::command]
#[specta::specta]
pub fn export_saved_note_copy(
    notes_manager: State<'_, Arc<NotesManager>>,
    copy_id: i64,
    destination_folder: String,
    format: NoteFormat,
) -> Result<ExportNoteResult, String> {
    notes_manager.export_copy(copy_id, destination_folder, format)
}

#[tauri::command]
#[specta::specta]
pub fn delete_saved_note_copy(
    notes_manager: State<'_, Arc<NotesManager>>,
    copy_id: i64,
    forget_only: bool,
) -> Result<DeleteNoteCopyResult, String> {
    notes_manager.delete_copy(copy_id, forget_only)
}

#[tauri::command]
#[specta::specta]
pub fn start_note_recording_command(app: AppHandle) -> Result<(), String> {
    actions::start_note_recording(&app)
}

#[tauri::command]
#[specta::specta]
pub fn stop_note_recording_command(app: AppHandle) -> Result<(), String> {
    actions::stop_and_transcribe_note_recording(&app)
}

#[tauri::command]
#[specta::specta]
pub fn cancel_note_recording_command(app: AppHandle) -> Result<(), String> {
    actions::cancel_note_recording(&app)
}

#[tauri::command]
#[specta::specta]
pub fn get_note_stt_status(app: AppHandle) -> NoteSttStatus {
    actions::get_note_stt_status(&app)
}
