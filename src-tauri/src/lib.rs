#![recursion_limit = "256"]

mod actions;
mod active_app;
#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
mod apple_intelligence;
mod audio_feedback;
mod output_dispatch;
mod platform_shortcuts;
mod autostart;
pub mod audio_toolkit;
mod catalog;
mod chinese_script;
pub mod cli;
mod cli_file_conversion;
mod cli_local_tts;
mod cli_tts_history;
mod clipboard;
mod commands;
mod early_open;
mod elevenlabs_language;
pub mod engine_supervisor;
mod file_transcription_diarization;
mod gemini_config;
mod helpers;
mod hotkey_guide;
mod input;
mod input_source;
mod language_resolver;
mod language_detection;
mod live_output_buffer;
mod llm_client;
mod llm_dispatch;
mod llm_reasoning;
mod llm_live_output;
mod managers;
mod media_key_shortcuts;
mod memory;
mod no_clobber;
mod background_activity;
mod notices;
mod native_overlay;
mod overlay;
mod plus_overlay_state;
mod portable;
mod distribution;
#[cfg(any(test, target_os = "linux"))]
mod primary_selection;
mod recording_auto_stop;
mod spoken_end_word;
mod recording_model_loading;
mod recording_silence_auto_stop;
mod remote_control;
mod reson8_language;
#[cfg(target_os = "windows")]
mod region_capture;
mod secure_keys;
mod selection;
mod send_selected_text;
mod session_manager;
mod settings;
mod shortcut;
mod shortcut_handy_keys;
mod signal_handle;
mod smart_spacing;
mod stream_chunk_processor;
pub mod subtitle;
mod text_output_hooks;
mod text_replacement_decapitalize;
mod transcript_context;
mod tray;
mod tray_i18n;
mod tray_language;
mod url_security;
mod tls;
mod utils;
#[cfg(target_os = "linux")]
pub use utils::{apply_aivorelay_gdk_backend, disable_gamescope_wsi_layer};
mod webview_hardening;
mod webview_mode;
mod webview_on_demand;
pub mod webkit_renderer;
mod webview_recovery;
#[cfg(target_os = "windows")]
mod webview_runtime;
#[cfg(debug_assertions)]
use specta_typescript::{BigIntExportBehavior, Typescript};
use tauri_specta::{collect_commands, Builder};

#[cfg(debug_assertions)]
fn normalize_generated_typescript(source: &str) -> String {
    let mut output = String::with_capacity(source.len());
    for segment in source.split_inclusive('\n') {
        let (line, newline) = segment
            .strip_suffix('\n')
            .map_or((segment, ""), |line| (line, "\n"));
        let (line, carriage_return) = line
            .strip_suffix('\r')
            .map_or((line, ""), |line| (line, "\r"));
        let line = line.trim_end_matches([' ', '\t']);
        // Specta emits a placeholder for Channel as well as the runtime import.
        if line == "export type TAURI_CHANNEL<TSend> = null" {
            continue;
        }
        output.push_str(line);
        output.push_str(carriage_return);
        output.push_str(newline);
    }
    output
}

#[cfg(debug_assertions)]
fn normalize_generated_typescript_file(path: &std::path::Path) -> std::io::Result<()> {
    let source = std::fs::read_to_string(path)?;
    let normalized = normalize_generated_typescript(&source);
    if normalized != source {
        std::fs::write(path, normalized)?;
    }
    Ok(())
}

pub use cli::CliArgs;
use clap::Parser;
#[cfg(not(debug_assertions))]
use env_filter::Builder as EnvFilterBuilder;
use managers::audio::AudioRecordingManager;
use managers::connector::ConnectorManager;
use managers::deepgram_realtime::DeepgramRealtimeManager;
use managers::deepgram_stt::DeepgramSttManager;
use managers::elevenlabs_realtime::ElevenLabsRealtimeManager;
use managers::gemini_realtime::GeminiRealtimeManager;
use managers::history::HistoryManager;
use managers::key_listener::KeyListenerState;
use managers::llm_operation::LlmOperationTracker;
use managers::model::ModelManager;
use managers::openai_realtime_whisper::OpenAiRealtimeWhisperManager;
use managers::remote_stt::RemoteSttManager;
use managers::reson8_realtime::Reson8RealtimeManager;
use managers::send_selected_text_history::SendSelectedTextHistoryManager;
use managers::soniox_realtime::SonioxRealtimeManager;
use managers::soniox_stt::SonioxSttManager;
use managers::transcription::TranscriptionManager;
use managers::tts::TtsManager;
use managers::tts_history::TtsHistoryManager;
#[cfg(target_os = "macos")]
use signal_hook::consts::SIGUSR1;
#[cfg(unix)]
use signal_hook::consts::SIGUSR2;
#[cfg(unix)]
use signal_hook::iterator::Signals;
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};
use std::sync::{Arc, Mutex};
use tauri::image::Image;

use tauri::tray::TrayIconBuilder;
use tauri::Emitter;
use tauri::{AppHandle, Listener, Manager};
use tauri_plugin_autostart::MacosLauncher;
use tauri_plugin_log::{
    Builder as LogBuilder, RotationStrategy, Target, TargetKind, TimezoneStrategy,
};

use crate::settings::get_settings;

// Global atomic to store the file log level filter.
// We use u8 to store the log::LevelFilter as a number.
pub static FILE_LOG_LEVEL: AtomicU8 = AtomicU8::new(log::LevelFilter::Debug as u8);

// Dev-console verbosity is intentionally process-local: it is neither written
// to AppSettings nor compiled into release builds. The frontend exposes it only
// when Vite is running in the same Dev Mode that renders the Dev Mode badge.
#[cfg(debug_assertions)]
pub static DEV_CONSOLE_LOG_LEVEL: AtomicU8 = AtomicU8::new(log::LevelFilter::Info as u8);

static APP_QUIT_REQUESTED: AtomicBool = AtomicBool::new(false);

fn level_filter_from_u8(value: u8) -> log::LevelFilter {
    match value {
        0 => log::LevelFilter::Off,
        1 => log::LevelFilter::Error,
        2 => log::LevelFilter::Warn,
        3 => log::LevelFilter::Info,
        4 => log::LevelFilter::Debug,
        5 => log::LevelFilter::Trace,
        _ => log::LevelFilter::Trace,
    }
}

#[cfg(debug_assertions)]
pub(crate) fn dev_console_log_level() -> settings::LogLevel {
    match level_filter_from_u8(DEV_CONSOLE_LOG_LEVEL.load(Ordering::Relaxed)) {
        log::LevelFilter::Trace => settings::LogLevel::Trace,
        log::LevelFilter::Debug => settings::LogLevel::Debug,
        log::LevelFilter::Info => settings::LogLevel::Info,
        log::LevelFilter::Warn => settings::LogLevel::Warn,
        log::LevelFilter::Error | log::LevelFilter::Off => settings::LogLevel::Error,
    }
}

#[cfg(debug_assertions)]
pub(crate) fn set_dev_console_log_level(level: settings::LogLevel) {
    let tauri_log_level: tauri_plugin_log::LogLevel = level.into();
    let log_level: log::Level = tauri_log_level.into();
    DEV_CONSOLE_LOG_LEVEL.store(log_level.to_level_filter() as u8, Ordering::Relaxed);
}

#[cfg(not(debug_assertions))]
fn build_console_filter() -> env_filter::Filter {
    let mut builder = EnvFilterBuilder::new();

    match std::env::var("RUST_LOG") {
        Ok(spec) if !spec.trim().is_empty() => {
            if let Err(err) = builder.try_parse(&spec) {
                log::warn!(
                    "Ignoring invalid RUST_LOG value '{}': {}. Falling back to info-level console logging",
                    spec, err
                );
                builder.filter_level(log::LevelFilter::Info);
            }
        }
        _ => {
            builder.filter_level(log::LevelFilter::Info);
        }
    }

    builder.build()
}

#[derive(Debug, Clone, Copy)]
enum ShortcutPressState {
    AutoRecording {
        recording_started_at: Option<std::time::Instant>,
    },
    PushToTalk,
    Toggle,
    Stopping,
}

#[derive(Default)]
struct ShortcutToggleStates {
    // Map: shortcut_binding_id -> is_active
    active_toggles: HashMap<String, bool>,
    // Physical press ownership captured on keydown. The matching keyup must
    // use this state even if settings or the active profile change meanwhile.
    active_presses: HashMap<String, ShortcutPressState>,
}

type ManagedToggleState = Mutex<ShortcutToggleStates>;

fn restart_with_webview_ui(app: &AppHandle) {
    if !webview_mode::webviews_disabled() {
        show_main_window(app);
        return;
    }

    let mut settings = settings::get_settings(app);
    settings.never_launch_webview = false;
    // The recovery action explicitly asks to open Settings. Ensure the
    // restarted process does not immediately hide the restored window.
    settings.start_hidden = false;
    match settings::write_settings_checked(app, settings) {
        Ok(()) => {
            if let Err(error) = webview_mode::mark_recovery_notice(app) {
                log::warn!("Could not save speech-only recovery notice: {error}");
            }
            log::info!("Disabling no-WebView mode and restarting with the Settings UI");
            app.request_restart();
        }
        Err(error) => {
            log::error!("Could not disable no-WebView mode before restarting: {error}");
            use tauri_plugin_dialog::DialogExt;
            app.dialog()
                .message(error)
                .title("AivoRelay")
                .kind(tauri_plugin_dialog::MessageDialogKind::Error)
                .show(|_| {});
        }
    }
}

fn restart_in_speech_only_mode(app: &AppHandle) {
    if webview_mode::webviews_disabled() {
        return;
    }

    let mut settings = settings::get_settings(app);
    settings.never_launch_webview = true;
    match settings::write_settings_checked(app, settings) {
        Ok(()) => {
            log::info!("Enabling speech-only mode from the tray and restarting");
            app.request_restart();
        }
        Err(error) => {
            log::error!("Could not enable speech-only mode before restarting: {error}");
            use tauri_plugin_dialog::DialogExt;
            app.dialog()
                .message(error)
                .title("AivoRelay")
                .kind(tauri_plugin_dialog::MessageDialogKind::Error)
                .show(|_| {});
        }
    }
}

fn main_window_title(settings: &settings::AppSettings) -> &'static str {
    let hidden = settings.autostart_as_admin_enabled && settings.hide_admin_in_window_title;
    if utils::current_process_is_elevated() && !hidden {
        "AivoRelay (Administrator)"
    } else {
        "AivoRelay"
    }
}

/// Re-applies the main window title after a setting it depends on changed.
pub(crate) fn refresh_main_window_title(app: &AppHandle) {
    if let Some(window) = app.get_webview_window("main") {
        let _ = window.set_title(main_window_title(&settings::get_settings(app)));
    }
}

/// Builds the hidden main window and restores its saved geometry. Used at
/// startup and again by `webview_recovery` after the WebView2 browser process
/// dies and every webview has to be rebuilt. With `focus_on_show` false the
/// first `show()` does not activate the window, so a rebuild that nobody
/// asked for cannot steal the focus from whatever the user is doing.
pub(crate) fn create_main_window(
    app: &AppHandle,
    settings: &settings::AppSettings,
    focus_on_show: bool,
) -> tauri::Result<tauri::WebviewWindow> {
    let mut window_builder =
        tauri::WebviewWindowBuilder::new(app, "main", tauri::WebviewUrl::App("/".into()))
            .title(main_window_title(settings))
            .inner_size(680.0, 570.0)
            .min_inner_size(680.0, 570.0)
            .resizable(true)
            .maximizable(true)
            .focused(focus_on_show)
            .visible(false);

    #[cfg(target_os = "windows")]
    {
        let runtime = webview_runtime::config(app)?;
        window_builder = window_builder.data_directory(runtime.data_directory);
        if let Some(browser_args) = runtime.additional_browser_args {
            window_builder = window_builder.additional_browser_args(&browser_args);
        }
    }

    #[cfg(not(target_os = "windows"))]
    if let Some(data_dir) = portable::data_dir() {
        window_builder = window_builder.data_directory(data_dir.join("webview"));
    }

    if webview_mode::on_demand() {
        window_builder = window_builder.initialization_script(webview_on_demand::initialization_script());
    }
    let main_window = window_builder.build()?;
    webview_hardening::disable_browser_accelerator_keys(&main_window);
    webview_recovery::watch(&main_window);

    // Restore main window geometry before showing
    if settings.remember_window_size
        && settings.saved_window_width > 0
        && settings.saved_window_height > 0
    {
        let _ = main_window.set_size(tauri::Size::Physical(tauri::PhysicalSize {
            width: settings.saved_window_width,
            height: settings.saved_window_height,
        }));
    }
    if settings.remember_window_position
        && settings.saved_window_x != i32::MIN
        && saved_window_position_is_usable(
            settings.saved_window_x,
            settings.saved_window_y,
            main_window.available_monitors(),
        )
    {
        let _ = main_window.set_position(tauri::Position::Physical(tauri::PhysicalPosition {
            x: settings.saved_window_x,
            y: settings.saved_window_y,
        }));
    }

    Ok(main_window)
}

/// The app launches without a Dock icon only when it will start hidden
/// (setting or speech-only mode) AND a tray icon is available. With no tray the
/// Dock icon stays as the only way back into the app. Headless one-shot runs
/// are left alone.
#[cfg(target_os = "macos")]
fn apply_startup_activation_policy(app: &mut tauri::App, headless_mode: bool) {
    if headless_mode {
        return;
    }

    let settings = settings::get_settings(app.handle());
    // `webview_mode` is only initialized in `setup`, which runs after this, so the
    // speech-only (never launch WebView) setting is read directly. Speech-only
    // always has the native tray.
    let should_hide = settings.start_hidden || settings.never_launch_webview;
    let tray_available = settings.show_tray_icon || settings.never_launch_webview;
    if should_hide && tray_available {
        log::info!("Starting hidden with tray available: launching as Accessory (no Dock icon)");
        app.set_activation_policy(tauri::ActivationPolicy::Accessory);
    }
}

fn show_main_window(app: &AppHandle) {
    if webview_mode::webviews_disabled() {
        log::info!(
            "Ignoring UI request in no-WebView mode; use the native tray to restart with UI"
        );
        return;
    }

    if webview_mode::on_demand() {
        webview_on_demand::open(app);
    } else if !show_existing_main_window(app) {
        // Automatic WebView2 recovery may have closed the dead windows; an
        // explicit request is the moment to try again.
        webview_recovery::rebuild_for_user(app);
    }
}

/// Returns `false` when there is no main window.
fn show_existing_main_window(app: &AppHandle) -> bool {
    if let Some(main_window) = app.get_webview_window("main") {
        if let Err(e) = main_window.unminimize() {
            log::error!("Failed to unminimize window: {}", e);
        }
        // First, ensure the window is visible
        if let Err(e) = main_window.show() {
            log::error!("Failed to show window: {}", e);
        }
        // Then, bring it to the front and give it focus
        if let Err(e) = main_window.set_focus() {
            log::error!("Failed to focus window: {}", e);
        }
        // Optional: On macOS, ensure the app becomes active if it was an accessory
        #[cfg(target_os = "macos")]
        {
            if let Err(e) = app.set_activation_policy(tauri::ActivationPolicy::Regular) {
                log::error!("Failed to set activation policy to Regular: {}", e);
            }
        }
        true
    } else {
        false
    }
}

fn is_windows_minimized_position(x: i32, y: i32) -> bool {
    x <= -30000 || y <= -30000
}

fn saved_window_position_is_usable(
    x: i32,
    y: i32,
    monitors: Result<Vec<tauri::Monitor>, tauri::Error>,
) -> bool {
    if is_windows_minimized_position(x, y) {
        return false;
    }

    let Ok(monitors) = monitors else {
        return true;
    };

    monitors.iter().any(|monitor| {
        let position = monitor.position();
        let size = monitor.size();
        let left = position.x;
        let top = position.y;
        let right = left + size.width as i32;
        let bottom = top + size.height as i32;

        x >= left && x < right && y >= top && y < bottom
    })
}

fn save_main_window_geometry(window: &tauri::Window, save_size: bool, save_position: bool) {
    if window.label() != "main" {
        return;
    }

    if webview_mode::on_demand() {
        webview_on_demand::remember_geometry(window);
    }
    let settings = get_settings(&window.app_handle());
    if (!save_size || !settings.remember_window_size)
        && (!save_position || !settings.remember_window_position)
    {
        return;
    }

    if window.is_minimized().unwrap_or(false) {
        return;
    }

    let mut new_settings = settings.clone();
    let mut changed = false;

    if save_size && settings.remember_window_size {
        if let Ok(size) = window.inner_size() {
            if size.width > 0
                && size.height > 0
                && (new_settings.saved_window_width != size.width
                    || new_settings.saved_window_height != size.height)
            {
                new_settings.saved_window_width = size.width;
                new_settings.saved_window_height = size.height;
                changed = true;
            }
        }
    }

    if save_position && settings.remember_window_position {
        if let Ok(pos) = window.outer_position() {
            if saved_window_position_is_usable(pos.x, pos.y, window.available_monitors())
                && (new_settings.saved_window_x != pos.x || new_settings.saved_window_y != pos.y)
            {
                new_settings.saved_window_x = pos.x;
                new_settings.saved_window_y = pos.y;
                changed = true;
            }
        }
    }

    if changed {
        settings::write_settings(&window.app_handle(), new_settings);
    }
}

fn should_eagerly_initialize_local_backends(settings: &settings::AppSettings) -> bool {
    settings.transcription_provider == settings::TranscriptionProvider::Local
}

fn timed_startup<T>(label: &str, operation: impl FnOnce() -> T) -> T {
    let started = std::time::Instant::now();
    let result = operation();
    let elapsed = started.elapsed();
    if elapsed >= std::time::Duration::from_millis(100) {
        log::info!("Startup step '{label}' completed in {elapsed:?}");
    } else {
        log::debug!("Startup step '{label}' completed in {elapsed:?}");
    }
    result
}

fn initialize_core_logic(app_handle: &AppHandle) {
    platform_shortcuts::install(app_handle);
    llm_reasoning::init(app_handle);
    recording_model_loading::install(app_handle);
    let speech_only = webview_mode::webviews_disabled();

    // On macOS, creating the input state and registering shortcuts needs the
    // Accessibility permission, so the frontend calls `initialize_enigo` and
    // `initialize_shortcuts` once the user can grant it. The speech-only runtime
    // has no frontend and initializes them here.
    #[cfg(target_os = "macos")]
    let defer_input_init = !speech_only;
    #[cfg(not(target_os = "macos"))]
    let defer_input_init = false;

    // Initialize the input state (Enigo singleton for keyboard/mouse simulation)
    if !defer_input_init {
        match timed_startup("input state", input::EnigoState::new) {
            Ok(enigo_state) => {
                app_handle.manage(enigo_state);
            }
            // macOS needs the Accessibility permission first. On Linux the input
            // backend can be missing (for example Wayland without XWayland); a
            // failed paste then reports an error instead of the app crashing.
            Err(error) if cfg!(any(target_os = "macos", target_os = "linux")) => {
                log::warn!("Input state unavailable: {error}");
            }
            Err(error) => panic!("Failed to initialize input state (Enigo): {error}"),
        }
    }
    app_handle.manage(tray::TrayState::new());

    let current_settings = settings::get_settings(app_handle);
    overlay::update_recording_overlay_enabled_cache(
        current_settings.recording_overlay_enabled && !speech_only,
    );
    native_overlay::init(&current_settings);
    managers::transcription::apply_accelerator_settings(app_handle);
    app_handle.manage(
        managers::microphone_auto_switch::ManagedManualMicrophoneSelection::new(
            current_settings
                .last_manual_microphone
                .clone()
                .or(current_settings.selected_microphone.clone()),
        ),
    );
    crate::plus_overlay_state::set_error_overlay_auto_hide_ms(
        current_settings.error_overlay_auto_hide_ms,
    );

    // Native initialization runs only in workers, with Local pre-warmed below
    // on a background thread so GPU discovery cannot stall UI startup.
    if !should_eagerly_initialize_local_backends(&current_settings) {
        log::info!(
            "Deferring local transcribe.cpp backend initialization while provider is {:?}",
            current_settings.transcription_provider
        );
    }

    // Initialize the managers
    let recording_manager = Arc::new(
        timed_startup("recording manager", || AudioRecordingManager::new(app_handle))
            .expect("Failed to initialize recording manager"),
    );
    let model_manager = Arc::new(
        timed_startup("model manager", || ModelManager::new(app_handle))
            .expect("Failed to initialize model manager"),
    );
    let transcription_manager = Arc::new(
        timed_startup("transcription manager", || {
            TranscriptionManager::new(app_handle, model_manager.clone())
        })
            .expect("Failed to initialize transcription manager"),
    );
    let remote_stt_manager = Arc::new(
        timed_startup("remote STT manager", || RemoteSttManager::new(app_handle))
            .expect("Failed to initialize remote STT"),
    );
    let openai_realtime_whisper_manager = Arc::new(
        OpenAiRealtimeWhisperManager::new(app_handle)
            .expect("Failed to initialize OpenAI realtime Whisper STT"),
    );
    let gemini_realtime_manager = Arc::new(
        GeminiRealtimeManager::new(app_handle)
            .expect("Failed to initialize Gemini 3.5 Transcribe Live"),
    );
    let reson8_realtime_manager = Arc::new(
        Reson8RealtimeManager::new(app_handle).expect("Failed to initialize Reson8 realtime STT"),
    );
    let elevenlabs_realtime_manager = Arc::new(ElevenLabsRealtimeManager::new(app_handle));
    let soniox_realtime_manager = Arc::new(
        SonioxRealtimeManager::new(app_handle).expect("Failed to initialize Soniox realtime STT"),
    );
    let soniox_stt_manager =
        Arc::new(SonioxSttManager::new(app_handle).expect("Failed to initialize Soniox STT"));
    let deepgram_realtime_manager = Arc::new(
        DeepgramRealtimeManager::new(app_handle)
            .expect("Failed to initialize Deepgram realtime STT"),
    );
    let deepgram_stt_manager =
        Arc::new(DeepgramSttManager::new(app_handle).expect("Failed to initialize Deepgram STT"));
    let history_manager = Arc::new(
        timed_startup("history manager", || HistoryManager::new(app_handle))
            .expect("Failed to initialize history manager"),
    );
    let notes_manager = Arc::new(
        timed_startup("notes manager", || managers::notes::NotesManager::new(app_handle))
            .expect("Failed to initialize notes manager"),
    );
    let llm_operation_tracker = Arc::new(LlmOperationTracker::new());

    // Initialize key listener
    let key_listener_state = KeyListenerState::new(app_handle.clone());

    // Add managers to Tauri's managed state
    app_handle.manage(recording_manager.clone());
    app_handle.manage(model_manager.clone());
    app_handle.manage(Arc::new(commands::models::ModelDeletionState::default()));
    app_handle.manage(transcription_manager.clone());
    app_handle.manage(remote_stt_manager.clone());
    app_handle.manage(openai_realtime_whisper_manager.clone());
    app_handle.manage(gemini_realtime_manager.clone());
    app_handle.manage(reson8_realtime_manager.clone());
    app_handle.manage(elevenlabs_realtime_manager.clone());
    app_handle.manage(soniox_realtime_manager.clone());
    app_handle.manage(soniox_stt_manager.clone());
    app_handle.manage(deepgram_realtime_manager.clone());
    app_handle.manage(deepgram_stt_manager.clone());
    app_handle.manage(llm_operation_tracker.clone());
    app_handle.manage(history_manager.clone());
    app_handle.manage(notes_manager);
    app_handle.manage(key_listener_state);
    app_handle.manage(settings::DictationStatsEditState::default());
    history_manager.start_retention_cleanup();

    if !speech_only {
        let tts_history_manager = Arc::new(
            timed_startup("TTS history manager", || TtsHistoryManager::new(app_handle))
                .expect("Failed to initialize TTS history manager"),
        );
        let send_selected_text_history_manager = Arc::new(
            timed_startup("Send Selected Text history manager", || {
                SendSelectedTextHistoryManager::new(app_handle)
            })
                .expect("Failed to initialize Send Selected Text history manager"),
        );
        let connector_manager = Arc::new(
            timed_startup("connector manager", || ConnectorManager::new(app_handle))
                .expect("Failed to initialize connector manager"),
        );
        let tts_manager = timed_startup("Text-to-Speech manager", || TtsManager::new(app_handle))
            .expect("Failed to initialize Text-to-Speech manager");

        app_handle.manage(tts_history_manager);
        app_handle.manage(send_selected_text_history_manager);
        app_handle.manage(connector_manager.clone());
        app_handle.manage(tts_manager.clone());
        app_handle.manage(commands::tts::TtsOverlayRuntime::default());
        timed_startup("TTS overlay runtime", || {
            commands::tts::initialize_tts_overlay_runtime(app_handle)
        });
        commands::tts::install_tts_event_bridge(app_handle);
        if let Err(error) =
            timed_startup("TTS folder watcher", || tts_manager.sync_folder_watcher())
        {
            log::error!("Failed to initialize the TTS folder watcher: {error}");
        }

        // Initialize region capture state (Windows only)
        #[cfg(target_os = "windows")]
        app_handle.manage(std::sync::Mutex::new(
            region_capture::RegionCaptureState::default(),
        ));

        // Start the connector server for extension communication (if enabled)
        if current_settings.connector_enabled {
            if let Err(e) = connector_manager.start_server() {
                log::error!("Failed to start connector server: {}", e);
            }
        }
    } else {
        log::info!(
            "Speech-only runtime: skipped TTS, Connector, Send Selected Text, and Region Capture"
        );
    }

    // Open the feedback output once at startup rather than racing a fresh
    // WASAPI stream against microphone shutdown for every cue.
    timed_startup("audio feedback", || audio_feedback::init(app_handle));

    // Initialize the shortcuts
    if !defer_input_init {
        timed_startup("shortcuts", || shortcut::init_shortcuts(app_handle));
        app_handle.manage(commands::ShortcutsInitialized);
    }

    // SIGUSR1 (transcribe with post-processing) is macOS-only: on Linux,
    // WebKitGTK's garbage collector signals its own threads with it.
    #[cfg(target_os = "macos")]
    let signals = Signals::new(&[SIGUSR1, SIGUSR2]).unwrap();
    #[cfg(all(unix, not(target_os = "macos")))]
    let signals = Signals::new(&[SIGUSR2]).unwrap();
    // Set up SIGUSR1/SIGUSR2 signal handler for toggling transcription
    #[cfg(unix)]
    signal_handle::setup_signal_handler(app_handle.clone(), signals);

    // The macOS activation policy for a start-hidden launch is applied before
    // the event loop runs (see `apply_startup_activation_policy`), not here:
    // by the time `setup` runs the app has already launched as a Regular
    // (Dock) app, and demoting it at runtime is unreliable.
    // Get the current theme to set the appropriate initial icon
    let initial_theme = tray::get_current_theme(app_handle);

    // Choose the appropriate initial icon based on theme
    let initial_icon_path = tray::get_icon_path(initial_theme, tray::TrayIconState::Idle);

    #[cfg(target_os = "linux")]
    let tray_builder = TrayIconBuilder::with_id("aivorelay");
    #[cfg(not(target_os = "linux"))]
    let tray_builder = TrayIconBuilder::new();
    let tray_builder = tray_builder
        .icon(
            Image::from_path(
                app_handle
                    .path()
                    .resolve(initial_icon_path, tauri::path::BaseDirectory::Resource)
                    .unwrap(),
            )
            .unwrap(),
        )
        .tooltip(tray::tray_tooltip())
        .icon_as_template(true);
    // Windows notification-area convention: left click opens the app and the menu
    // is on the right button. Elsewhere (macOS menu bar, Linux) the menu stays on
    // left click.
    #[cfg(target_os = "windows")]
    let tray_builder = tray_builder.show_menu_on_left_click(false);
    let tray = tray_builder
        .on_tray_icon_event(|tray, event| match event {
            tauri::tray::TrayIconEvent::Enter { .. } => {
                tray::refresh_tray_menu(tray.app_handle(), None);
            }
            tauri::tray::TrayIconEvent::DoubleClick {
                button: tauri::tray::MouseButton::Left,
                ..
            } => {
                tray::refresh_tray_menu(tray.app_handle(), None);
                restart_with_webview_ui(tray.app_handle());
            }
            _ => {}
        })
        .on_menu_event(|app, event| {
            if tray_language::handle_menu_event(app, event.id.as_ref()) {
                return;
            }
            if let Some(selection) = tray::parse_microphone_menu_selection(event.id.as_ref()) {
                let app_clone = app.clone();
                std::thread::spawn(move || {
                    let result = match selection {
                        None => commands::audio::set_selected_microphone_blocking(
                            app_clone.clone(),
                            "default".to_string(),
                        ),
                        Some(device_index) => {
                            match commands::audio::get_available_microphones_blocking() {
                                Ok(devices) => {
                                    if let Some(device) = devices.into_iter().find(|device| {
                                        !device.is_default && device.index == device_index
                                    }) {
                                        commands::audio::set_selected_microphone_blocking(
                                            app_clone.clone(),
                                            device.name,
                                        )
                                    } else {
                                        log::warn!(
                                            "Tray microphone selection '{}' is no longer available.",
                                            device_index
                                        );
                                        tray::refresh_tray_menu(&app_clone, None);
                                        Ok(())
                                    }
                                }
                                Err(err) => {
                                    log::error!(
                                        "Failed to resolve tray microphone selection '{}': {}",
                                        device_index,
                                        err
                                    );
                                    tray::refresh_tray_menu(&app_clone, None);
                                    Ok(())
                                }
                            }
                        }
                    };

                    if let Err(err) = result {
                        log::error!("Failed to apply tray microphone selection: {}", err);
                        tray::refresh_tray_menu(&app_clone, None);
                    }
                });
                return;
            }

            if let Some(selection) = tray::parse_model_menu_selection(event.id.as_ref()) {
                let current_settings = settings::get_settings(app);
                match selection {
                    tray::TrayModelSelection::Local(model_id) => {
                        if current_settings.transcription_provider
                            == settings::TranscriptionProvider::Local
                            && model_id == current_settings.selected_model
                        {
                            return;
                        }

                        let app_clone = app.clone();
                        std::thread::spawn(move || {
                            match commands::models::switch_active_model(&app_clone, &model_id) {
                                Ok(()) => {
                                    log::info!("Model switched to {} via tray.", model_id);
                                }
                                Err(err) => {
                                    log::error!("Failed to switch model via tray: {}", err);
                                    tray::refresh_tray_menu(&app_clone, None);
                                }
                            }
                        });
                    }
                    tray::TrayModelSelection::RemoteOpenAiCompatible {
                        provider_preset,
                        model_id,
                    } => {
                        if current_settings.transcription_provider
                            == settings::TranscriptionProvider::RemoteOpenAiCompatible
                            && provider_preset == current_settings.remote_stt.provider_preset
                            && model_id == current_settings.remote_stt.model_id
                        {
                            return;
                        }

                        let mut updated_settings = current_settings;
                        updated_settings.transcription_provider =
                            settings::TranscriptionProvider::RemoteOpenAiCompatible;
                        updated_settings.remote_stt.provider_preset = provider_preset.clone();
                        if let Some(base_url) =
                            crate::url_security::remote_stt_base_url_for_preset(&provider_preset)
                        {
                            updated_settings.remote_stt.base_url = base_url.to_string();
                            updated_settings.remote_stt.allow_insecure_http = false;
                        }
                        updated_settings.remote_stt.model_id = model_id.clone();
                        settings::write_settings(app, updated_settings);
                        log::info!(
                            "Remote STT model switched to {}/{} via tray.",
                            provider_preset,
                            model_id
                        );
                        tray::refresh_tray_menu(app, None);
                    }
                    tray::TrayModelSelection::RemoteSoniox(model) => {
                        if current_settings.transcription_provider
                            == settings::TranscriptionProvider::RemoteSoniox
                            && model == current_settings.soniox_model
                        {
                            return;
                        }

                        let mut updated_settings = current_settings;
                        updated_settings.transcription_provider =
                            settings::TranscriptionProvider::RemoteSoniox;
                        updated_settings.soniox_model = model.clone();
                        settings::write_settings(app, updated_settings);
                        log::info!("Soniox model switched to {} via tray.", model);
                        tray::refresh_tray_menu(app, None);
                    }
                    tray::TrayModelSelection::RemoteDeepgram(model) => {
                        if current_settings.transcription_provider
                            == settings::TranscriptionProvider::RemoteDeepgram
                            && model == current_settings.deepgram_model
                        {
                            return;
                        }

                        let mut updated_settings = current_settings;
                        updated_settings.transcription_provider =
                            settings::TranscriptionProvider::RemoteDeepgram;
                        updated_settings.deepgram_model = model.clone();
                        settings::write_settings(app, updated_settings);
                        log::info!("Deepgram model switched to {} via tray.", model);
                        tray::refresh_tray_menu(app, None);
                    }
                }
                return;
            }

            match event.id.as_ref() {
                "active_notices" => {
                    restart_with_webview_ui(app);
                    notices::request_open(app);
                }
                "settings" => {
                    restart_with_webview_ui(app);
                }
                "enter_speech_only_mode" => {
                    restart_in_speech_only_mode(app);
                }
                tray::TRAY_SHORTCUT_GUIDE_SHOW_IN_MAIN_ID => {
                    let mut settings = settings::get_settings(app);
                    settings.show_tray_shortcut_guide_in_main_menu = true;
                    settings::write_settings(app, settings);
                    tray::refresh_tray_menu(app, None);
                }
                tray::TRAY_SHORTCUT_GUIDE_HIDE_FROM_MAIN_ID => {
                    let mut settings = settings::get_settings(app);
                    settings.show_tray_shortcut_guide_in_main_menu = false;
                    settings::write_settings(app, settings);
                    tray::refresh_tray_menu(app, None);
                }
                "check_updates" => {
                    let settings = settings::get_settings(app);
                    if settings::update_checks_effectively_enabled(&settings) {
                        let _ = webview_on_demand::request_ui(app, "check-for-updates", ());
                    }
                }
                "restart_troubleshoot" => {
                    #[cfg(debug_assertions)]
                    {
                        log::warn!("Ignoring tray restart request in dev mode; restart Dev-AivoRelay from the launching shell instead.");
                    }
                    #[cfg(not(debug_assertions))]
                    {
                        log::info!("Restart requested from tray troubleshooting item.");
                        app.request_restart();
                    }
                }
                "copy_last_transcript" => {
                    tray::copy_last_transcript(app);
                }
                "toggle_note_recording" => {
                    let app_clone = app.clone();
                    std::thread::spawn(move || {
                        if let Err(err) = actions::toggle_note_recording(&app_clone) {
                            log::warn!("Tray note recording toggle failed: {}", err);
                        }
                    });
                }
                "unload_model" => {
                    let transcription_manager = app.state::<Arc<TranscriptionManager>>();
                    let settings = settings::get_settings(app);
                    if settings.transcription_provider != settings::TranscriptionProvider::Local
                        && !transcription_manager.is_model_loaded()
                    {
                        log::warn!("No model is currently loaded.");
                        return;
                    }
                    transcription_manager.request_unload();
                    log::info!("Model unload requested via tray.");
                }
                "cancel" => {
                    crate::utils::cancel_from_user(app);
                }
                "quit" => {
                    APP_QUIT_REQUESTED.store(true, Ordering::SeqCst);
                    app.exit(0);
                }
                _ => {}
            }
        })
        .build(app_handle)
        .unwrap();
    app_handle.manage(tray);

    // Initialize tray menu with idle state
    timed_startup("initial tray snapshot", || {
        utils::update_tray_menu(app_handle, &utils::TrayIconState::Idle, None)
    });

    // Apply tray visibility setting on startup
    let settings = settings::get_settings(app_handle);
    if !settings.show_tray_icon && !webview_mode::webviews_disabled() {
        tray::set_tray_visibility(app_handle, false);
    } else if webview_mode::webviews_disabled() && !settings.show_tray_icon {
        log::warn!(
            "Keeping the tray icon visible in no-WebView mode so the UI can be restored safely"
        );
    }

    let tray_refresh_handle = app_handle.clone();
    app_handle.listen("model-state-changed", move |_| {
        tray::refresh_tray_menu(&tray_refresh_handle, None);
    });
    for event in ["active-profile-changed", "settings-changed", "models-updated"] {
        let handle = app_handle.clone();
        app_handle.listen(event, move |_| {
            tray::refresh_tray_menu(&handle, None);
        });
    }

    // A development executable lives under Cargo's target directory and must
    // never replace the installed application's OS autostart registration.
    #[cfg(not(debug_assertions))]
    {
        let settings = settings::get_settings(&app_handle);

        // Re-applied on every launch, so a transient failure heals itself and
        // must not block startup.
        // A Store (MSIX) install ignores a carried-over administrator option.
        let admin_task = settings.autostart_as_admin_enabled && distribution::allows_admin_autostart();
        let enabled = settings.autostart_enabled && !admin_task;
        // Enable normal autostart only if not running elevated via Task Scheduler;
        // disable it if the user opted out or elevated autostart handles it.
        if let Err(error) = autostart::set_enabled(&app_handle, enabled) {
            log::warn!("Failed to apply autostart setting (enabled={enabled}): {error}");
        }
    }

    #[cfg(debug_assertions)]
    if settings::get_settings(&app_handle).autostart_enabled {
        log::warn!("Skipping OS autostart registration for a development build");
    }

    // Create the recording overlay window (hidden by default)
    utils::create_recording_overlay(app_handle);
    // The live preview window is created on first use. Pre-creating it kept an
    // otherwise idle renderer process alive for the entire app session.
}

#[tauri::command]
#[specta::specta]
fn trigger_update_check(app: AppHandle) -> Result<(), String> {
    let settings = settings::get_settings(&app);
    if !settings::update_checks_effectively_enabled(&settings) {
        return Ok(());
    }
    app.emit("check-for-updates", ())
        .map_err(|e| e.to_string())?;
    Ok(())
}

/// Convert an unexpected panic on the headless worker into a normal CLI
/// failure. Without this guard the Tauri event loop remains alive after the
/// worker exits, leaving `--transcribe-file` hung indefinitely.
fn run_headless_guarded<F>(operation_name: &'static str, json_mode: bool, operation: F) -> i32
where
    F: FnOnce() -> i32,
{
    match std::panic::catch_unwind(std::panic::AssertUnwindSafe(operation)) {
        Ok(code) => code,
        Err(payload) => {
            let message = if let Some(message) = payload.downcast_ref::<&str>() {
                (*message).to_string()
            } else if let Some(message) = payload.downcast_ref::<String>() {
                message.clone()
            } else {
                "unknown panic".to_string()
            };
            let error = format!("{operation_name} panicked: {message}");
            if json_mode {
                println!(
                    "{}",
                    serde_json::json!({
                        "ok": false,
                        "operation": operation_name,
                        "error": error,
                        "exit_code": 1,
                    })
                );
            } else {
                eprintln!("error: {error}");
            }
            1
        }
    }
}

#[cfg(test)]
mod headless_guard_tests {
    use super::run_headless_guarded;

    #[test]
    fn preserves_normal_exit_codes() {
        assert_eq!(run_headless_guarded("test", false, || 2), 2);
    }

    #[test]
    fn converts_worker_panics_to_runtime_failures() {
        assert_eq!(
            run_headless_guarded("test", false, || panic!("simulated failure")),
            1
        );
    }
}

#[cfg(test)]
mod generated_typescript_tests {
    use super::normalize_generated_typescript;

    #[test]
    fn removes_spaces_and_tabs_without_changing_line_endings() {
        assert_eq!(
            normalize_generated_typescript("one  \ntwo\t\r\nthree  "),
            "one\ntwo\r\nthree"
        );
    }

    #[test]
    fn preserves_the_channel_import_without_the_conflicting_placeholder() {
        let channel_import = "import { Channel as TAURI_CHANNEL } from '@tauri-apps/api/core';";
        let command = "declare function run(onEvent: TAURI_CHANNEL<RunEvent>): void;";
        let source = format!(
            "{command}\r\nexport type TAURI_CHANNEL<TSend> = null\r\n{channel_import}\r\n"
        );
        assert_eq!(
            normalize_generated_typescript(&source),
            format!("{command}\r\n{channel_import}\r\n")
        );
    }
}

/// Headless one-shot transcription for `--transcribe-file` / `--list-devices`.
/// Returns a process exit code: 0 ok, 1 runtime failure, 2 bad input/usage.
fn run_headless_transcription(app: &AppHandle, args: &CliArgs) -> i32 {
    use managers::model::EngineType;
    use std::time::Instant;

    if args.list_devices {
        println!("whisper compute devices:");
        for device in managers::transcription::describe_compute_devices() {
            println!("  {}", device);
        }
        if args.transcribe_file.is_none() {
            return 0;
        }
    }

    let Some(wav) = args.transcribe_file.clone() else {
        return 0;
    };

    match hound::WavReader::open(&wav) {
        Ok(reader) => {
            let spec = reader.spec();
            if spec.sample_rate != 16_000
                || spec.channels != 1
                || spec.bits_per_sample != 16
                || spec.sample_format != hound::SampleFormat::Int
            {
                eprintln!(
                    "error: expected 16 kHz mono 16-bit PCM WAV, got {} Hz / {} ch / {}-bit {:?}",
                    spec.sample_rate, spec.channels, spec.bits_per_sample, spec.sample_format
                );
                return 2;
            }
        }
        Err(err) => {
            eprintln!("error: cannot open {}: {}", wav.display(), err);
            return 2;
        }
    }

    let samples = match crate::audio_toolkit::read_wav_samples(&wav) {
        Ok(samples) => samples,
        Err(err) => {
            eprintln!("error: failed to read {}: {}", wav.display(), err);
            return 2;
        }
    };
    let audio_secs = samples.len() as f64 / 16_000.0;

    let tm = app.state::<Arc<TranscriptionManager>>();
    let mm = app.state::<Arc<ModelManager>>();
    let settings = get_settings(app);
    let model_id = args
        .model
        .clone()
        .unwrap_or_else(|| settings.selected_model.clone());
    if model_id.trim().is_empty() {
        eprintln!("error: no model selected (pass --model or pick one in the app)");
        return 2;
    }

    let device_index = args.device_index;
    let requested_device = match device_index {
        Some(idx) => format!("index {}", idx),
        None => "settings".to_string(),
    };

    let engine_type = mm.get_model_info(&model_id).map(|model| model.engine_type);
    let supports_device_index = matches!(
        &engine_type,
        Some(EngineType::Whisper | EngineType::TranscribeCpp)
    );
    if device_index.is_some() && !supports_device_index {
        eprintln!(
            "warning: --device-index applies to local GGML/GGUF models only; ignored for '{}'",
            model_id
        );
    }

    let runs = args.repeat.unwrap_or(1).max(1);
    let load_start = Instant::now();
    if let Err(err) = tm.load_model_with_device(&model_id, device_index) {
        eprintln!("error: load failed: {}", err);
        return 1;
    }
    let load_ms = load_start.elapsed().as_millis() as u64;
    let bound_backend = match engine_type {
        Some(EngineType::Whisper) => {
            managers::transcription::describe_effective_whisper_device(device_index)
        }
        Some(EngineType::TranscribeCpp) => "transcribe.cpp".to_string(),
        _ => "onnx".to_string(),
    };

    let apply_custom_words_enabled = settings.custom_words_enabled;
    let mut times_ms = Vec::new();
    let mut text = String::new();
    for index in 0..runs {
        if !tm.is_model_loaded() {
            if let Err(err) = tm.load_model_with_device(&model_id, device_index) {
                eprintln!("error: reload before run {} failed: {}", index + 1, err);
                return 1;
            }
        }

        let started = Instant::now();
        match tm.transcribe(samples.clone(), apply_custom_words_enabled) {
            Ok(output) => text = output,
            Err(err) => {
                eprintln!("error: transcribe failed: {}", err);
                return 1;
            }
        }
        times_ms.push(started.elapsed().as_millis() as u64);
    }

    let best_ms = times_ms.iter().copied().min().unwrap_or(0);
    let rtf = if best_ms > 0 {
        audio_secs / (best_ms as f64 / 1000.0)
    } else {
        0.0
    };

    if args.json {
        println!(
            "{}",
            serde_json::json!({
                "model": model_id,
                "requested_device": requested_device,
                "bound_backend": bound_backend,
                "audio_secs": audio_secs,
                "load_ms": load_ms,
                "transcribe_ms": times_ms,
                "best_ms": best_ms,
                "rtf": rtf,
                "text": text,
            })
        );
    } else {
        println!(
            "model={} device={} backend={} audio={:.2}s load={}ms best={}ms rtf={:.2}x",
            model_id, requested_device, bound_backend, audio_secs, load_ms, best_ms, rtf,
        );
        println!("text: {}", text);
    }

    0
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run(cli_args: CliArgs) {
    // Avoid ggml-metal residency-set teardown assertions when a native engine
    // outlives the Tauri shutdown sequence. This must happen before
    // transcribe-cpp initializes its Metal device. Advanced users can restore
    // upstream residency behavior with AIVORELAY_METAL_RESIDENCY=1.
    #[cfg(target_os = "macos")]
    if std::env::var("AIVORELAY_METAL_RESIDENCY").as_deref() == Ok("1") {
        // ggml treats GGML_METAL_NO_RESIDENCY as presence-based, so remove an
        // inherited value as well when explicitly opting back in.
        std::env::remove_var("GGML_METAL_NO_RESIDENCY");
    } else {
        std::env::set_var("GGML_METAL_NO_RESIDENCY", "1");
    }

    // Pin glibc's dynamic mmap threshold before the first large allocation, so the
    // per-dictation audio buffers are returned to the OS on free instead of piling
    // up in malloc arenas. No-op off Linux/glibc.
    memory::init_allocator();

    tls::initialize();
    portable::init().expect("Failed to initialize app data storage");

    if cli_args.cancel && cli_file_conversion::request_headless_conversion_cancel() {
        return;
    }

    // Match the 8 MiB stack reserve used on the main thread and Unix defaults.
    // Rust spawns Tokio worker threads with a 2 MiB stack by default, which
    // unoptimized debug futures in the transcription pipeline can overflow.
    static TOKIO_RUNTIME: std::sync::OnceLock<tokio::runtime::Runtime> =
        std::sync::OnceLock::new();
    if TOKIO_RUNTIME.get().is_none() {
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .enable_all()
            .thread_stack_size(8 * 1024 * 1024)
            .build()
            .expect("Failed to initialize Tokio runtime");
        let handle = runtime.handle().clone();
        if TOKIO_RUNTIME.set(runtime).is_ok() {
            tauri::async_runtime::set(handle);
        }
    }

    // Headless commands must not perform GUI-only startup work such as
    // regenerating TypeScript bindings. In particular, a directly invoked
    // debug executable must behave the same regardless of its working
    // directory.
    let headless_mode = cli_args.transcribe_file.is_some()
        || cli_args.list_devices
        || cli_file_conversion::is_file_conversion_requested(&cli_args)
        || cli_local_tts::is_local_tts_requested(&cli_args)
        || cli_tts_history::is_tts_history_requested(&cli_args);
    let startup_recording = match cli_args.remote_command() {
        Some(command @ cli::RemoteCommand::Recording(
            cli::RecordingCommand::Start { .. } | cli::RecordingCommand::Toggle { .. },
        )) => Some(command),
        _ => None,
    };

    // Release keeps the existing RUST_LOG filter. Dev builds instead use the
    // process-local Dev Console Log Level selector below, so it can reliably
    // raise verbosity even when the launching shell has RUST_LOG=warn/error.
    #[cfg(not(debug_assertions))]
    let console_filter = build_console_filter();

    // `collect_commands!` accepts only command paths, not `#[cfg]` entries.
    // Keep the dev-only pair optional without duplicating the full handler list.
    macro_rules! app_commands {
        ($($dev_commands:tt)*) => {
            collect_commands![
        shortcut::change_binding,
        shortcut::reset_binding,
        shortcut::change_allow_shared_profile_shortcuts,
        shortcut::change_shared_shortcut_show_profile,
        shortcut::draft_profile_shortcut_conflict,
        shortcut::shared_shortcut_profile,
        shortcut::swap_shared_push_to_talk,
        shortcut::change_shortcut_hold_threshold_ms,
        shortcut::change_ptt_setting,
        shortcut::change_auto_shortcut_activation_setting,
        shortcut::change_preview_output_only_enabled_setting,
        shortcut::change_audio_feedback_setting,
        shortcut::change_result_ready_audio_feedback_setting,
        shortcut::change_audio_feedback_volume_setting,
        shortcut::change_sound_theme_setting,
        shortcut::change_start_hidden_setting,
        shortcut::change_never_launch_webview_setting,
        shortcut::change_unload_webview_on_close_setting,
        webview_on_demand::is_webview_unloaded_on_close,
        webview_on_demand::take_pending_ui_request,
        webview_on_demand::has_waiting_live_output,
        webview_on_demand::main_window_release_step,
        webview_on_demand::session_toasts,
        webview_on_demand::session_voice_results,
        shortcut::change_show_speech_only_mode_in_tray_setting,
        shortcut::change_autostart_setting,
        shortcut::is_admin_autostart_available,
        shortcut::is_current_user_administrator_account,
        shortcut::change_autostart_as_admin_setting,
        shortcut::get_admin_autostart_task_health,
        shortcut::repair_admin_autostart_task,
        shortcut::change_hide_admin_in_window_title_setting,
        shortcut::change_show_tray_shortcut_guide_setting,
        shortcut::change_translate_to_english_setting,
        shortcut::change_selected_language_setting,
        shortcut::change_transcription_provider_setting,
        shortcut::change_transcription_prompt_setting,
        shortcut::change_overlay_position_setting,
        shortcut::change_recording_overlay_enabled_setting,
        shortcut::change_auto_position_allow_reserved_areas_setting,
        shortcut::change_error_overlay_auto_hide_ms_setting,
        shortcut::change_error_feedback_enabled_setting,
        shortcut::apply_recording_overlay_appearance,
        shortcut::save_recording_overlay_user_preset,
        shortcut::delete_recording_overlay_user_preset,
        shortcut::change_recording_overlay_custom_enabled_setting,
        shortcut::change_recording_overlay_show_drag_grip_setting,
        shortcut::change_recording_overlay_entrance_animation_setting,
        shortcut::change_recording_overlay_exit_animation_setting,
        shortcut::change_low_memory_overlay_design_setting,
        shortcut::change_low_memory_overlay_enabled_setting,
        shortcut::change_low_memory_overlay_in_normal_mode_setting,
        shortcut::change_low_memory_overlay_color_setting,
        native_overlay::get_low_memory_overlay_preview,
        native_overlay::show_low_memory_overlay_demo,
        native_overlay::stop_low_memory_overlay_demo,
        shortcut::change_recording_overlay_theme_setting,
        shortcut::change_recording_overlay_background_mode_setting,
        shortcut::change_recording_overlay_material_mode_setting,
        shortcut::change_recording_overlay_centerpiece_mode_setting,
        shortcut::change_recording_overlay_animated_border_mode_setting,
        shortcut::change_recording_overlay_show_status_icon_setting,
        shortcut::change_recording_overlay_status_icon_style_setting,
        shortcut::change_recording_overlay_show_cancel_button_setting,
        shortcut::change_recording_overlay_cancel_button_invisible_setting,
        shortcut::change_recording_overlay_bar_count_setting,
        shortcut::change_recording_overlay_width_setting,
        shortcut::change_recording_overlay_bar_width_setting,
        shortcut::change_recording_overlay_bar_style_setting,
        shortcut::change_recording_overlay_accent_color_setting,
        shortcut::change_recording_overlay_status_icon_color_setting,
        shortcut::change_recording_overlay_cancel_icon_color_setting,
        shortcut::change_recording_overlay_surface_base_color_setting,
        shortcut::change_recording_overlay_body_background_color_setting,
        shortcut::change_recording_overlay_audio_reactive_scale_setting,
        shortcut::change_recording_overlay_audio_reactive_scale_max_percent_setting,
        shortcut::change_recording_overlay_voice_sensitivity_percent_setting,
        shortcut::change_recording_overlay_animation_softness_percent_setting,
        shortcut::change_recording_overlay_depth_parallax_percent_setting,
        shortcut::change_recording_overlay_opacity_percent_setting,
        shortcut::change_recording_overlay_silence_fade_setting,
        shortcut::change_recording_overlay_silence_opacity_percent_setting,
        shortcut::change_recording_overlay_decapitalize_indicator_mode_setting,
        shortcut::change_recording_overlay_decapitalize_indicator_custom_text_setting,
        shortcut::change_recording_overlay_decapitalize_indicator_font_family_setting,
        shortcut::change_recording_overlay_decapitalize_indicator_font_size_setting,
        shortcut::change_recording_overlay_decapitalize_indicator_color_setting,
        shortcut::change_soniox_live_preview_enabled_setting,
        shortcut::change_native_streaming_live_output_model_setting,
        shortcut::change_native_streaming_show_interim_longer_setting,
        shortcut::change_native_streaming_latency_preset_setting,
        shortcut::change_local_preview_auto_flush_enabled_setting,
        shortcut::change_local_preview_auto_flush_interval_setting,
        shortcut::change_local_preview_auto_flush_overlap_setting,
        shortcut::change_soniox_live_preview_sliding_lm_window_enabled_setting,
        shortcut::change_soniox_live_preview_sliding_lm_window_prompt_setting,
        shortcut::change_soniox_live_preview_sliding_lm_window_tail_words_setting,
        shortcut::change_soniox_live_preview_position_setting,
        shortcut::change_soniox_live_preview_custom_x_setting,
        shortcut::change_soniox_live_preview_custom_y_setting,
        shortcut::change_soniox_live_preview_cursor_offset_setting,
        shortcut::change_soniox_live_preview_size_setting,
        shortcut::change_soniox_live_preview_custom_width_setting,
        shortcut::change_soniox_live_preview_custom_height_setting,
        shortcut::change_soniox_live_preview_theme_setting,
        shortcut::change_soniox_live_preview_opacity_setting,
        shortcut::change_soniox_live_preview_font_color_setting,
        shortcut::change_soniox_live_preview_interim_font_color_setting,
        shortcut::change_soniox_live_preview_accent_color_setting,
        shortcut::change_soniox_live_preview_interim_opacity_setting,
        shortcut::change_soniox_live_preview_close_hotkey_setting,
        shortcut::change_soniox_live_preview_clear_hotkey_setting,
        shortcut::change_soniox_live_preview_flush_hotkey_setting,
        shortcut::change_soniox_live_preview_process_hotkey_setting,
        shortcut::change_soniox_live_preview_insert_hotkey_setting,
        shortcut::change_soniox_live_preview_delete_until_dot_or_comma_hotkey_setting,
        shortcut::change_soniox_live_preview_delete_until_dot_hotkey_setting,
        shortcut::change_soniox_live_preview_delete_last_word_hotkey_setting,
        shortcut::change_soniox_live_preview_show_clear_button_setting,
        shortcut::change_soniox_live_preview_show_flush_button_setting,
        shortcut::change_soniox_live_preview_show_process_button_setting,
        shortcut::change_soniox_live_preview_show_insert_button_setting,
        shortcut::change_soniox_live_preview_show_delete_until_dot_or_comma_button_setting,
        shortcut::change_soniox_live_preview_show_delete_until_dot_button_setting,
        shortcut::change_soniox_live_preview_show_delete_last_word_button_setting,
        shortcut::change_soniox_live_preview_ctrl_backspace_delete_last_word_setting,
        shortcut::change_soniox_live_preview_backspace_delete_last_char_setting,
        shortcut::change_soniox_live_preview_show_drag_grip_setting,
        shortcut::remember_soniox_live_preview_window_position,
        shortcut::remember_soniox_live_preview_window_size,
        shortcut::change_debug_mode_setting,
        shortcut::change_word_correction_threshold_setting,
        shortcut::change_paste_method_setting,
        shortcut::get_available_typing_tools,
        shortcut::change_typing_tool_setting,
        background_activity::get_background_activity,
        background_activity::stop_background_activity,
        background_activity::stop_all_background_clis,
        notices::get_active_notices,
        notices::dismiss_active_notice,
        notices::publish_ui_notice,
        shortcut::change_external_script_path_setting,
        shortcut::change_external_script_capture_stdout_setting,
        shortcut::change_paste_delay_ms_setting,
        shortcut::change_clipboard_handling_setting,
        shortcut::change_clipboard_history_allowed_setting,
        shortcut::change_auto_submit_setting,
        shortcut::change_transcription_output_settings,
        shortcut::change_auto_submit_key_setting,
        shortcut::change_convert_lf_to_crlf_setting,
        shortcut::change_remote_stt_base_url_setting,
        shortcut::change_remote_stt_provider_preset_setting,
        shortcut::change_remote_stt_allow_insecure_http_setting,
        shortcut::change_remote_stt_model_id_setting,
        shortcut::change_astra_reasoning_effort_setting,
        shortcut::change_astra_codex_process_mode_setting,
        shortcut::change_astra_codex_idle_timeout_setting,
        shortcut::change_astra_codex_fallback_cooldown_setting,
        shortcut::change_astra_fallback_chain_timeout_setting,
        shortcut::change_astra_fast_mode_setting,
        shortcut::change_llm_stt_audio_compression_setting,
        shortcut::change_llm_stt_stream_upload_setting,
        shortcut::change_astra_codex_api_fallback_setting,
        shortcut::change_astra_fallback_chain_setting,
        shortcut::get_astra_fallback_status,
        shortcut::get_astra_codex_fallback_profiles,
        shortcut::reset_astra_fallback_cooldown,
        shortcut::change_gemini_llm_antigravity_process_mode_setting,
        shortcut::change_gemini_llm_antigravity_idle_timeout_setting,
        shortcut::change_gemini_llm_antigravity_api_fallback_setting,
        shortcut::change_gemini_llm_antigravity_fallback_cooldown_setting,
        shortcut::change_gemini_llm_fallback_chain_timeout_setting,
        shortcut::change_gemini_llm_fallback_chain_setting,
        shortcut::get_gemini_llm_fallback_status,
        shortcut::add_llm_stt_prompt,
        shortcut::update_llm_stt_prompt,
        shortcut::get_llm_stt_prompt_update,
        shortcut::resolve_llm_stt_prompt_update,
        shortcut::delete_llm_stt_prompt,
        shortcut::set_llm_stt_selected_prompt,
        shortcut::change_openai_realtime_whisper_delay_setting,
        shortcut::change_openai_realtime_whisper_keywords_setting,
        shortcut::change_openai_realtime_whisper_flatten_enabled_setting,
        shortcut::change_soniox_model_setting,
        shortcut::change_soniox_timeout_setting,
        shortcut::change_soniox_live_enabled_setting,
        shortcut::change_soniox_language_hints_setting,
        shortcut::change_soniox_context_general_json_setting,
        shortcut::change_soniox_context_text_setting,
        shortcut::change_soniox_context_terms_setting,
        shortcut::change_soniox_use_profile_language_hint_only_setting,
        shortcut::change_soniox_language_hints_strict_setting,
        shortcut::change_gemini_language_code_setting,
        shortcut::change_gemini_custom_vocabulary_setting,
        shortcut::change_gemini_live_mode_setting,
        shortcut::change_gemini_dictation_mode_setting,
        shortcut::change_gemini_early_finalization_setting,
        shortcut::change_gemini_file_mode_setting,
        shortcut::change_gemini_file_diarization_setting,
        shortcut::change_soniox_endpoint_detection_setting,
        shortcut::change_soniox_max_endpoint_delay_ms_setting,
        shortcut::change_soniox_endpoint_sensitivity_setting,
        shortcut::change_soniox_language_identification_setting,
        shortcut::change_soniox_speaker_diarization_setting,
        shortcut::change_soniox_keepalive_interval_seconds_setting,
        shortcut::change_soniox_live_finalize_timeout_ms_setting,
        shortcut::change_soniox_live_instant_stop_setting,
        shortcut::change_soniox_optimize_delivery_preconnect_enabled_setting,
        shortcut::change_soniox_realtime_fuzzy_correction_enabled_setting,
        shortcut::change_soniox_realtime_keep_safety_buffer_enabled_setting,
        shortcut::reset_soniox_settings_to_defaults,
        shortcut::change_deepgram_model_setting,
        shortcut::change_deepgram_timeout_setting,
        shortcut::change_deepgram_live_enabled_setting,
        shortcut::change_deepgram_keepalive_interval_seconds_setting,
        shortcut::change_deepgram_live_finalize_timeout_ms_setting,
        shortcut::change_deepgram_live_instant_stop_setting,
        shortcut::change_deepgram_interim_results_setting,
        shortcut::change_deepgram_smart_format_setting,
        shortcut::change_deepgram_diarize_setting,
        shortcut::change_deepgram_endpointing_enabled_setting,
        shortcut::change_deepgram_endpointing_ms_setting,
        shortcut::reset_deepgram_settings_to_defaults,
        shortcut::change_elevenlabs_stt_no_verbatim_setting,
        shortcut::change_elevenlabs_stt_numbers_as_digits_setting,
        shortcut::change_elevenlabs_stt_tag_audio_events_setting,
        shortcut::change_elevenlabs_stt_zero_retention_setting,
        shortcut::change_remote_stt_debug_capture_setting,
        shortcut::change_remote_stt_debug_mode_setting,
        shortcut::change_remote_stt_unsafe_log_secrets_setting,
        shortcut::change_log_transcription_text_setting,
        shortcut::change_post_process_enabled_setting,
        shortcut::change_default_profile_post_process_enabled_setting,
        shortcut::change_post_process_live_stream_insert_setting,
        shortcut::change_post_process_skip_short_enabled_setting,
        shortcut::change_post_process_skip_short_min_words_setting,
        shortcut::change_post_process_reasoning_enabled_setting,
        shortcut::change_post_process_connection_warmup_setting,
        shortcut::change_post_process_reasoning_budget_setting,
        shortcut::change_ai_replace_reasoning_enabled_setting,
        shortcut::change_ai_replace_reasoning_budget_setting,
        shortcut::change_voice_command_reasoning_enabled_setting,
        shortcut::change_voice_command_reasoning_budget_setting,
        shortcut::change_voice_command_enabled_setting,
        shortcut::change_voice_command_llm_fallback_setting,
        shortcut::change_voice_command_system_prompt_setting,
        shortcut::change_voice_command_template_setting,
        shortcut::change_voice_command_keep_window_open_setting,
        shortcut::change_voice_command_auto_run_setting,
        shortcut::change_voice_command_auto_run_seconds_setting,
        shortcut::change_voice_command_default_threshold_setting,
        shortcut::change_voice_command_defaults_setting,
        shortcut::change_voice_commands_setting,
        shortcut::change_voice_command_use_levenshtein_setting,
        shortcut::change_voice_command_levenshtein_threshold_setting,
        shortcut::change_voice_command_use_phonetic_setting,
        shortcut::change_voice_command_phonetic_boost_setting,
        shortcut::change_voice_command_word_similarity_threshold_setting,
        shortcut::change_voice_command_min_phrase_completeness_setting,
        shortcut::change_post_process_base_url_setting,
        shortcut::change_post_process_custom_http_override_setting,
        shortcut::change_post_process_api_key_setting,
        shortcut::change_post_process_model_setting,
        commands::subscription_cli::cli_requires_opt_in,
        commands::subscription_cli::change_beta_cli_post_processing_enabled_setting,
        commands::subscription_cli::set_post_process_cli_options,
        commands::subscription_cli::set_astra_codex_path,
        commands::subscription_cli::set_antigravity_stt_path,
        commands::subscription_cli::discover_subscription_cli,
        commands::subscription_cli::check_subscription_cli,
        shortcut::set_post_process_provider,
        shortcut::fetch_post_process_models,
        shortcut::fetch_llm_models,
        shortcut::get_model_reasoning_status,
        shortcut::reset_learned_reasoning_mode,
        shortcut::add_post_process_prompt,
        shortcut::update_post_process_prompt,
        shortcut::delete_post_process_prompt,
        shortcut::set_post_process_selected_prompt,
        shortcut::change_custom_prompt_variables_setting,
        shortcut::change_post_process_benchmark_collapsed_setting,
        shortcut::change_post_process_benchmark_system_prompt_setting,
        shortcut::change_post_process_benchmark_user_message_setting,
        shortcut::change_post_process_benchmark_log_setting,
        shortcut::change_post_process_benchmark_use_selected_prompt_setting,
        shortcut::change_post_process_benchmark_stream_setting,
        shortcut::change_diarization_speaker_name_profiles_setting,
        shortcut::add_transcription_profile,
        shortcut::update_transcription_profile,
        shortcut::change_active_profile_stt_model_selection_override,
        shortcut::delete_transcription_profile,
        shortcut::get_active_profile,
        shortcut::set_active_profile,
        shortcut::cycle_to_next_profile,
        shortcut::change_profile_switch_overlay_enabled_setting,
        shortcut::change_automatic_app_profiles_enabled_setting,
        shortcut::change_recording_overlay_show_app_setting,
        shortcut::update_custom_words,
        shortcut::change_custom_words_enabled_setting,
        shortcut::change_custom_words_ngram_enabled_setting,
        shortcut::suspend_all_bindings,
        shortcut::resume_all_bindings,
        shortcut::suspend_binding,
        shortcut::resume_binding,
        shortcut_handy_keys::start_handy_keys_recording,
        shortcut_handy_keys::stop_handy_keys_recording,
        shortcut::change_mute_while_recording_setting,
        shortcut::change_mute_immediately_setting,
        shortcut::change_pause_media_while_recording_setting,
        shortcut::change_queue_recording_during_processing_setting,
        shortcut::change_save_cancelled_recordings_in_history_setting,
        shortcut::change_filter_silence_setting,
        shortcut::change_recording_auto_stop_enabled_setting,
        shortcut::change_recording_auto_stop_timeout_seconds_setting,
        shortcut::change_recording_auto_stop_paste_setting,
        shortcut::change_recording_silence_auto_stop_enabled_setting,
        shortcut::change_recording_silence_auto_stop_seconds_setting,
        shortcut::change_recording_spoken_end_word_enabled_setting,
        shortcut::change_recording_spoken_end_word_phrases_setting,
        shortcut::change_recording_spoken_end_word_strip_setting,
        shortcut::change_extra_recording_buffer_setting,
        shortcut::change_dictation_quick_tap_threshold_setting,
        shortcut::change_lazy_stream_close_setting,
        shortcut::change_ai_replace_system_prompt_setting,
        shortcut::change_ai_replace_user_prompt_setting,
        shortcut::change_ai_replace_max_chars_setting,
        shortcut::change_ai_replace_restore_on_error_setting,
        shortcut::change_ai_replace_protect_target_setting,
        shortcut::change_ai_replace_allow_no_selection_setting,
        shortcut::change_ai_replace_no_selection_system_prompt_setting,
        shortcut::change_ai_replace_no_selection_user_prompt_setting,
        shortcut::change_ai_replace_allow_quick_tap_setting,
        shortcut::change_ai_replace_quick_tap_threshold_ms_setting,
        shortcut::change_ai_replace_quick_tap_system_prompt_setting,
        shortcut::change_ai_replace_quick_tap_user_prompt_setting,
        shortcut::set_ai_replace_provider,
        shortcut::change_ai_replace_api_key_setting,
        shortcut::change_ai_replace_model_setting,
        shortcut::set_voice_command_provider,
        shortcut::change_voice_command_api_key_setting,
        shortcut::change_voice_command_model_setting,
        shortcut::change_send_to_extension_enabled_setting,
        shortcut::change_send_to_extension_push_to_talk_setting,
        shortcut::change_send_to_extension_with_selection_system_prompt_setting,
        shortcut::change_send_to_extension_with_selection_user_prompt_setting,
        shortcut::change_send_to_extension_with_selection_enabled_setting,
        shortcut::change_send_to_extension_with_selection_push_to_talk_setting,
        shortcut::change_send_to_extension_with_selection_allow_no_voice_setting,
        shortcut::change_send_to_extension_with_selection_quick_tap_threshold_ms_setting,
        shortcut::change_send_to_extension_with_selection_no_voice_system_prompt_setting,
        shortcut::change_ai_replace_selection_push_to_talk_setting,
        shortcut::change_voice_command_push_to_talk_setting,
        shortcut::change_connector_auto_open_enabled_setting,
        shortcut::change_connector_auto_open_url_setting,
        shortcut::change_connector_port_setting,
        shortcut::change_connector_password_setting,
        shortcut::rotate_connector_password_now,
        shortcut::change_connector_enabled_setting,
        shortcut::change_connector_allow_any_cors_setting,
        shortcut::change_connector_cors_setting,
        shortcut::change_connector_encryption_enabled_setting,
        shortcut::change_screenshot_capture_method_setting,
        shortcut::change_screenshot_capture_command_setting,
        shortcut::change_native_region_capture_mode_setting,
        shortcut::change_screenshot_folder_setting,
        shortcut::change_screenshot_require_recent_setting,
        shortcut::change_screenshot_timeout_seconds_setting,
        shortcut::change_screenshot_include_subfolders_setting,
        shortcut::change_screenshot_allow_no_voice_setting,
        shortcut::change_screenshot_no_voice_default_prompt_setting,
        shortcut::change_screenshot_quick_tap_threshold_ms_setting,
        shortcut::change_send_screenshot_to_extension_enabled_setting,
        shortcut::change_send_screenshot_to_extension_push_to_talk_setting,
        shortcut::change_annotate_screenshot_enabled_setting,
        shortcut::change_annotate_screenshot_push_to_talk_setting,
        shortcut::change_annotate_screenshot_paste_delay_ms_setting,
        shortcut::change_app_language_setting,
        shortcut::change_show_tray_icon_setting,
        shortcut::change_tray_icon_blinking_enabled_setting,
        shortcut::change_tray_icon_blink_on_recording_setting,
        shortcut::change_tray_icon_blink_on_processing_setting,
        shortcut::change_tray_icon_blink_frequency_hz_setting,
        shortcut::change_update_checks_setting,
        shortcut::change_first_start_wizard_skipped_setting,
        shortcut::change_beta_voice_commands_enabled_setting,
        shortcut::is_notes_available,
        shortcut::change_beta_notes_enabled_setting,
        shortcut::change_voice_button_show_aot_toggle_setting,
        shortcut::change_voice_button_single_click_close_setting,
        shortcut::change_text_replacements_enabled_setting,
        shortcut::change_text_replacements_setting,
        shortcut::preview_text_replacements,
        shortcut::change_text_replacements_before_llm_setting,
        shortcut::change_filler_word_filter_enabled_setting,
        settings::change_chinese_script_setting,
        recording_model_loading::get_recording_model_loading_state,
        shortcut::change_zero_width_filter_enabled_setting,
        shortcut::change_text_replacement_decapitalize_after_edit_key_enabled_setting,
        shortcut::change_text_replacement_decapitalize_after_edit_key_setting,
        shortcut::change_text_replacement_decapitalize_after_edit_secondary_key_enabled_setting,
        shortcut::change_text_replacement_decapitalize_after_edit_secondary_key_setting,
        shortcut::get_text_replacement_decapitalize_overlay_state,
        shortcut::change_text_replacement_decapitalize_timeout_ms_setting,
        shortcut::change_text_replacement_decapitalize_standard_post_recording_monitor_ms_setting,
        shortcut::change_output_whitespace_leading_mode_setting,
        shortcut::change_output_whitespace_trailing_mode_setting,
        shortcut::change_smart_spacing_enabled_setting,
        shortcut::change_smart_spacing_fix_case_setting,
        shortcut::change_smart_spacing_join_sentences_setting,
        shortcut::change_remember_window_size_setting,
        shortcut::change_remember_window_position_setting,
        shortcut::change_sidebar_pinned_setting,
        shortcut::change_sidebar_width_setting,
        shortcut::get_current_shortcut_engine,
        shortcut::set_shortcut_engine_setting,
        shortcut::get_tauri_incompatible_shortcuts,
        trigger_update_check,
        commands::cancel_operation,
        commands::get_app_dir_path,
        commands::is_portable,
        commands::get_portable_storage,
        commands::set_portable_storage,
        commands::get_plaintext_key_storage,
        commands::set_plaintext_key_storage,
        commands::get_app_settings,
        commands::take_settings_store_reset_notice,
        commands::consume_speech_only_recovery_notice,
        commands::get_default_settings,
        commands::get_log_dir_path,
        commands::asset_preview::prepare_transcribe_file_asset,
        commands::asset_preview::delete_transcribe_file_asset,
        commands::set_log_level,
        $($dev_commands)*
        commands::change_dictation_stats_enabled_setting,
        commands::get_dictation_stats_runtime_state,
        commands::begin_dictation_stats_edit_session,
        commands::cancel_dictation_stats_edit_session,
        commands::update_dictation_stats_counts,
        commands::reset_dictation_word_count,
        commands::reset_dictation_character_count,
        commands::reset_dictation_stats,
        commands::open_recordings_folder,
        commands::open_log_dir,
        commands::open_app_data_dir,
        commands::open_settings_section,
        commands::remote_stt::remote_stt_has_api_key,
        commands::remote_stt::open_elevenlabs_stt_settings,
        commands::remote_stt::stt_model_selections_readiness,
        commands::remote_stt::remote_stt_set_api_key,
        commands::remote_stt::remote_stt_save_wizard,
        commands::remote_stt::remote_stt_key_label,
        commands::remote_stt::fallback_keys_list,
        commands::remote_stt::remote_stt_key_reuse_offer,
        commands::remote_stt::remote_stt_reuse_saved_api_key,
        commands::remote_stt::remote_stt_clear_api_key,
        commands::api_keys::shared_api_keys_list,
        commands::api_keys::shared_api_key_add,
        commands::api_keys::shared_api_key_select,
        commands::api_keys::shared_api_key_rename,
        commands::api_keys::shared_api_key_replace,
        commands::api_keys::shared_api_key_delete,
        commands::remote_stt::soniox_has_api_key,
        commands::remote_stt::soniox_set_api_key,
        commands::remote_stt::soniox_clear_api_key,
        commands::remote_stt::deepgram_has_api_key,
        commands::remote_stt::deepgram_set_api_key,
        commands::remote_stt::deepgram_clear_api_key,
        commands::remote_stt::remote_stt_get_debug_dump,
        commands::remote_stt::remote_stt_clear_debug,
        commands::remote_stt::remote_stt_test_connection,
        commands::remote_stt::remote_stt_supports_translation,
        commands::remote_stt::remote_stt_model_supports_translation,
        commands::send_selected_text::get_send_selected_text_settings,
        commands::send_selected_text::create_send_selected_text_preset,
        commands::send_selected_text::update_send_selected_text_preset,
        commands::send_selected_text::delete_send_selected_text_preset,
        commands::send_selected_text::update_send_selected_text_options,
        commands::send_selected_text::run_send_selected_text_preset,
        commands::send_selected_text::trim_send_selected_text_json,
        commands::send_selected_text::get_send_selected_text_history,
        commands::send_selected_text::delete_send_selected_text_history_entry,
        commands::send_selected_text::clear_send_selected_text_history,
        commands::tts::update_tts_settings,
        commands::tts::tts_has_api_key,
        commands::tts::tts_set_api_key,
        commands::tts::tts_clear_api_key,
        commands::tts::tts_llm_has_api_key,
        commands::tts::tts_llm_set_api_key,
        commands::tts::tts_llm_clear_api_key,
        commands::tts::fetch_tts_llm_models,
        commands::tts::run_tts_llm_benchmark,
        commands::tts::get_local_tts_status,
        commands::tts::install_local_tts,
        commands::tts::cancel_local_tts_install,
        commands::tts::delete_local_tts,
        commands::tts::get_windows_tts_voice_catalog,
        commands::tts::get_tts_voice_catalog,
        commands::tts::preview_tts_voice,
        commands::tts::inspect_tts_text_file,
        commands::tts::convert_tts_text_file,
        commands::tts::list_tts_file_jobs,
        commands::tts::start_tts_file_job,
        commands::tts::resume_tts_file_job,
        commands::tts::discard_tts_file_job,
        commands::tts::export_tts_file_job_partial,
        commands::tts::scan_tts_batch_files,
        commands::tts::convert_tts_batch,
        commands::tts::get_active_tts_batch_progress,
        commands::tts::cancel_tts_batch,
        commands::tts::get_tts_overlay_state,
        commands::tts::reorder_tts_listen_queue,
        commands::tts::remove_tts_listen_queue_item,
        commands::tts::skip_tts_listen_queue_item,
        commands::tts::clear_tts_listen_queue,
        commands::tts::set_tts_listen_queue_expanded,
        commands::tts::cancel_tts_operation,
        commands::tts::tts_overlay_playback_state,
        commands::tts_history::get_tts_history_entries,
        commands::tts_history::get_tts_history_entry,
        commands::tts_history::get_tts_history_audio_path,
        commands::tts_history::delete_tts_history_entry,
        commands::tts_history::delete_tts_history_entry_detailed,
        commands::tts_history::delete_all_tts_history_entries,
        commands::tts_history::export_tts_history_audio,
        commands::tts_history::regenerate_tts_history_entry,
        commands::check_apple_intelligence_available,
        commands::is_update_checks_locked,
        commands::initialize_enigo,
        commands::initialize_shortcuts,
        commands::llm_has_stored_api_key,
        commands::post_processing::test_post_process_connection,
        commands::debug_show_error_overlay,
        commands::models::get_available_models,
        commands::model_storage::get_local_model_storage,
        commands::model_storage::estimate_local_model_cleanup,
        commands::model_storage::cleanup_local_model,
        commands::models::take_missing_model_selection_notice,
        commands::models::set_auto_switch_unavailable_model,
        commands::models::rescan_local_models,
        commands::models::download_model,
        commands::models::delete_model,
        commands::models::schedule_model_deletion,
        commands::models::cancel_model_deletion,
        commands::models::get_model_deletion_snapshot,
        commands::models::cancel_download,
        commands::models::set_active_model,
        commands::models::get_current_model,
        commands::models::get_transcription_model_status,
        commands::models::has_any_models_available,
        commands::models::get_active_gpu_vram_status,
        commands::audio::update_microphone_mode,
        commands::audio::get_available_microphones,
        commands::audio::get_microphone_channels,
        commands::audio::get_windows_microphone_permission_status,
        commands::audio::open_microphone_privacy_settings,
        commands::audio::set_selected_microphone,
        commands::audio::set_selected_channel,
        commands::audio::change_airpods_mode_setting,
        commands::audio::change_selected_microphone_auto_switch_enabled_setting,
        commands::audio::change_selected_microphone_name_pattern_setting,
        commands::audio::get_available_output_devices,
        commands::audio::set_selected_output_device,
        commands::audio::change_live_sound_capture_source_setting,
        commands::audio::play_test_sound,
        commands::audio::change_live_sound_speaker_diarization_setting,
        commands::audio::check_custom_sounds,
        commands::audio::set_clamshell_microphone,
        commands::audio::set_live_sound_microphone,
        commands::audio::is_recording,
        commands::audio::change_vad_threshold_setting,
        commands::audio::change_vad_backend_setting,
        commands::audio::change_dictation_whisper_chunking_setting,
        commands::audio::change_whisper_chunk_min_secs_setting,
        commands::audio::change_whisper_chunk_max_secs_setting,
        commands::audio::change_microphone_input_boost_db_setting,
        commands::audio::change_microphone_input_boost_for_device_setting,
        commands::audio::change_microphone_noise_cancellation_enabled_setting,
        commands::audio::prepare_microphone_dpdfnet4_model,
        commands::audio::change_microphone_noise_cancellation_method_setting,
        commands::live_sound_transcription::live_sound_transcription_start,
        commands::live_sound_transcription::live_sound_transcription_stop,
        commands::live_sound_transcription::live_sound_transcription_clear,
        commands::live_sound_transcription::live_sound_transcription_process,
        commands::live_sound_transcription::live_sound_transcription_close,
        commands::live_sound_transcription::get_live_sound_transcription_state,
        commands::live_sound_transcription::save_live_sound_transcript,
        commands::live_sound_transcription::set_live_sound_auto_stop_minutes,
        commands::live_sound_transcription::change_live_sound_transcription_provider,
        commands::live_sound_transcription::change_live_sound_model_selection,
        commands::live_sound_transcription::initialize_live_sound_model_settings,
        commands::live_sound_transcription::change_live_sound_gemini_mode,
        commands::live_sound_transcription::set_live_sound_soniox_endpoint_detection,
        commands::live_sound_transcription::set_live_sound_soniox_max_endpoint_delay_ms,
        commands::live_sound_transcription::set_live_sound_deepgram_endpointing_enabled,
        commands::live_sound_transcription::set_live_sound_deepgram_endpointing_ms,
        commands::transcription::set_model_unload_timeout,
        commands::transcription::change_whisper_accelerator_setting,
        commands::transcription::change_ort_accelerator_setting,
        commands::transcription::change_whisper_gpu_device,
        commands::transcription::get_available_accelerators,
        commands::transcription::unload_model_manually,
        commands::history::get_history_entries,
        commands::history::toggle_history_entry_saved,
        commands::history::get_audio_file_path,
        commands::history::delete_history_entry,
        commands::history::delete_all_history_entries,
        commands::history::retry_history_entry_transcription,
        commands::history::cancel_history_entry_transcription,
        commands::history::count_history_entries_removed_by_retention,
        commands::history::update_history_limit,
        commands::history::update_recording_retention_period,
        commands::benchmark::benchmark_start_recording,
        commands::benchmark::benchmark_stop_recording,
        commands::benchmark::benchmark_import_history_entry,
        commands::benchmark::benchmark_get_state,
        commands::benchmark::benchmark_get_clip_wav,
        commands::benchmark::benchmark_update_clip,
        commands::benchmark::benchmark_delete_clip,
        commands::benchmark::benchmark_delete_result,
        commands::benchmark::benchmark_clear_results,
        commands::benchmark::benchmark_run_single,
        commands::benchmark::benchmark_run_batch,
        commands::benchmark::benchmark_cancel_run,
        commands::connector::connector_get_status,
        commands::connector::connector_is_online,
        commands::connector::connector_start_server,
        commands::connector::connector_stop_server,
        commands::connector::connector_queue_message,
        commands::connector::connector_cancel_message,
        commands::connector::connector_export_bundled_extension,
        commands::region_capture::region_capture_get_data,
        commands::region_capture::region_capture_confirm,
        commands::region_capture::region_capture_confirm_annotated,
        commands::region_capture::region_capture_cancel,
        commands::voice_command::execute_voice_command,
        commands::voice_command::test_voice_command_mock,
        commands::voice_activation_button::spawn_voice_activation_button_window,
        commands::voice_activation_button::voice_activation_button_get_push_to_talk,
        commands::voice_activation_button::voice_activation_button_get_show_aot_toggle,
        commands::voice_activation_button::voice_activation_button_get_single_click_close,
        commands::voice_activation_button::voice_activation_button_press,
        commands::voice_activation_button::voice_activation_button_release,
        commands::file_transcription::transcribe_audio_file,
        commands::file_transcription::save_file_transcription_to_history,
        commands::audio::get_system_preferred_languages,
        commands::language_detection::get_language_detection_config,
        commands::language_detection::set_language_detection_config,
        commands::language_detection::language_detector_downloaded,
        commands::language_detection::get_language_detector_download_status,
        commands::language_detection::open_model_downloads,
        commands::language_detection::get_local_language_detection_status,
        commands::language_detection::download_language_detector,
        commands::language_detection::cancel_language_detector_download,
        commands::file_transcription::cancel_file_transcription,
        commands::file_transcription::initialize_file_transcription_model_settings,
        commands::file_transcription::change_file_soniox_speaker_diarization_setting,
        commands::file_transcription::change_file_soniox_language_hints_setting,
        commands::file_transcription::change_file_soniox_language_identification_setting,
        commands::file_transcription::change_file_deepgram_diarization_setting,
        commands::file_transcription::change_file_deepgram_multichannel_setting,
        commands::file_transcription::change_file_transcription_model_selection,
        commands::file_transcription::get_file_transcription_recording_state,
        commands::file_transcription::change_file_transcription_chunking_mode_setting,
        commands::file_transcription::change_file_transcription_chunking_max_minutes_setting,
        commands::file_transcription::change_file_gemini_language_setting,
        commands::file_transcription::change_file_gemini_vocabulary_setting,
        commands::file_transcription::reapply_transcription_speaker_names,
        commands::key_listener::key_listener_start,
        commands::key_listener::key_listener_stop,
        commands::key_listener::key_listener_register_shortcut,
        commands::key_listener::key_listener_unregister_shortcut,
        commands::notes::get_notes_state,
        commands::notes::set_note_draft,
        commands::notes::set_notes_default_folder,
        commands::notes::set_notes_default_format,
        commands::notes::save_note,
        commands::notes::list_saved_note_copies,
        commands::notes::read_saved_note_copy,
        commands::notes::import_saved_note_copy_to_app,
        commands::notes::export_saved_note_copy,
        commands::notes::delete_saved_note_copy,
        commands::notes::start_note_recording_command,
        commands::notes::stop_note_recording_command,
        commands::notes::cancel_note_recording_command,
        commands::notes::get_note_stt_status,
        actions::preview_close_action,
        live_output_buffer::show_pending_live_output_preview,
        live_output_buffer::discard_pending_live_output,
        actions::preview_clear_action,
        actions::preview_insert_action,
        actions::preview_llm_process_action,
        actions::run_llm_post_process_benchmark,
        actions::preview_flush_action,
        actions::preview_delete_until_dot_or_comma_action,
        actions::preview_delete_until_dot_action,
        actions::preview_delete_last_word_action,
        actions::preview_delete_last_char_action,
        actions::retry_last_remote_transcription,
        plus_overlay_state::dismiss_error_overlay,
        overlay::apply_recording_overlay_custom_position,
        overlay::remember_recording_overlay_window_position,
        overlay::reset_recording_overlay_manual_position,
        overlay::get_recording_overlay_appearance,
        overlay::get_soniox_live_preview_state,
        overlay::get_soniox_live_preview_appearance,
        overlay::get_preview_output_mode_state,
        overlay::preview_soniox_live_preview_window,
        overlay::close_soniox_live_preview_demo_window,
        helpers::clamshell::is_laptop,
            ]
        };
    }

    #[cfg(debug_assertions)]
    let specta_builder = Builder::<tauri::Wry>::new().commands(app_commands!(
        commands::get_dev_console_log_level,
        commands::set_dev_console_log_level,
    ));

    #[cfg(not(debug_assertions))]
    let specta_builder = Builder::<tauri::Wry>::new().commands(app_commands!());

    #[cfg(debug_assertions)]
    if !headless_mode {
        let bindings_path =
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../src/bindings.ts");
        specta_builder
            .export(
                Typescript::default().bigint(BigIntExportBehavior::Number),
                &bindings_path,
            )
            .expect("Failed to export typescript bindings");
        normalize_generated_typescript_file(&bindings_path)
            .expect("Failed to normalize generated typescript bindings");
    }

    // mut is required on macOS where we add the nspanel plugin
    #[allow(unused_mut)]
    let mut builder = tauri::Builder::default()
        .device_event_filter(tauri::DeviceEventFilter::Always)
        .plugin(
            LogBuilder::new()
                .level(log::LevelFilter::Trace) // Set to most verbose level globally
                .timezone_strategy(TimezoneStrategy::UseLocal)
                .max_file_size(500_000)
                // Keep the previous logs too: a failure flood must not erase
                // the startup lines that explain it. Bounded to 4 x 500 KB.
                .rotation_strategy(RotationStrategy::KeepSome(3))
                .clear_targets()
                .targets([
                    // In a release build this respects RUST_LOG. In Dev Mode
                    // the visible, process-local selector controls terminal
                    // verbosity instead. In headless mode stdout carries the
                    // result, so logs go to stderr for easy parsing.
                    Target::new(if headless_mode {
                        TargetKind::Stderr
                    } else {
                        TargetKind::Stdout
                    })
                    .filter(move |metadata| {
                        #[cfg(debug_assertions)]
                        {
                            metadata.level()
                                <= level_filter_from_u8(
                                    DEV_CONSOLE_LOG_LEVEL.load(Ordering::Relaxed),
                                )
                        }

                        #[cfg(not(debug_assertions))]
                        {
                            console_filter.enabled(metadata)
                        }
                    }),
                    // File logs respect the user's settings (stored in FILE_LOG_LEVEL atomic)
                    Target::new(if let Some(data_dir) = portable::data_dir() {
                        TargetKind::Folder {
                            path: data_dir.join("logs"),
                            file_name: Some("aivorelay".into()),
                        }
                    } else {
                        TargetKind::LogDir {
                            file_name: Some("aivorelay".into()),
                        }
                    })
                    .filter(|metadata| {
                        let file_level = FILE_LOG_LEVEL.load(Ordering::Relaxed);
                        metadata.level() <= level_filter_from_u8(file_level)
                    }),
                ])
                .build(),
        );

    #[cfg(target_os = "macos")]
    {
        builder = builder.plugin(tauri_nspanel::init());
    }

    if !headless_mode {
        builder = builder.plugin(tauri_plugin_single_instance::init(|app, args, _cwd| {
            match CliArgs::try_parse_from(args) {
                Ok(args) => {
                    if let Err(error) = args.validate_remote_command() {
                        log::warn!("Invalid second-instance command: {error}");
                    } else if let Some(command) = args.remote_command() {
                        remote_control::dispatch(app, command);
                    } else if !remote_control::is_core_ready() {
                        log::info!("Ignoring a relaunch while the app is still starting");
                    } else {
                        // Relaunching is the natural "where did my icon go?" moment.
                        #[cfg(target_os = "macos")]
                        tray::recreate_tray_icon(app);
                        show_main_window(app);
                    }
                }
                Err(error) => log::warn!("Failed to parse second-instance command: {error}"),
            }
        }));
    }

    #[cfg(not(target_os = "linux"))]
    let builder = builder.plugin(tauri_plugin_global_shortcut::Builder::new().build());

    #[cfg_attr(not(target_os = "macos"), allow(unused_mut))]
    let mut app = builder
        .plugin(tauri_plugin_fs::init())
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_process::init())
        .plugin(tauri_plugin_updater::Builder::new().build())
        .plugin(tauri_plugin_os::init())
        .plugin(tauri_plugin_clipboard_manager::init())
        .plugin(tauri_plugin_macos_permissions::init())
        .plugin(tauri_plugin_opener::init())
        .plugin(tauri_plugin_store::Builder::default().build())
        .plugin(tauri_plugin_autostart::init(
            MacosLauncher::LaunchAgent,
            Some(vec![]),
        ))
        .manage(Mutex::new(ShortcutToggleStates::default()))
        .manage(Mutex::new(session_manager::SessionState::default()))
        .manage(recording_auto_stop::new_managed_state())
        .manage(recording_silence_auto_stop::new_managed_state())
        .manage(notices::NoticeStore::default())
        .manage(
            std::sync::Mutex::new(std::collections::HashSet::<String>::new())
                as shortcut::RdevShortcutsSet,
        )
        .manage(std::sync::Mutex::new(settings::ShortcutEngine::default())
            as shortcut::ActiveShortcutEngine)
        .setup(move |app| {
            #[cfg(target_os = "windows")]
            app.manage(media_key_shortcuts::WindowsMediaKeyState::default());
            background_activity::init(app.handle());
            output_dispatch::set_main_thread();
            secure_keys::init(app.handle());
            settings::move_api_keys_out_of_settings(app.handle());
            let startup_settings = settings::get_settings(app.handle());
            managers::subscription_cli::configure(&startup_settings);
            managers::remote_stt_keys::init(app.handle());
            managers::remote_stt_keys::migrate_previous_release_keys(
                &startup_settings.remote_stt,
            );
            managers::remote_stt_keys::shared::name_saved_keys();
            // A None backend must not even construct the X11 hotkey manager.
            // Store is initialized by this point, so read the persisted choice
            // before dynamically installing the Linux shortcut plugin.
            #[cfg(target_os = "linux")]
            {
                let requested = settings::get_settings(app.handle()).shortcut_engine;
                let active = if requested == settings::ShortcutEngine::None {
                    settings::ShortcutEngine::None
                } else { settings::ShortcutEngine::Tauri };
                *app.state::<shortcut::ActiveShortcutEngine>().lock()
                    .map_err(|_| "Shortcut engine state lock is unavailable")? = active;
                if active != settings::ShortcutEngine::None {
                    app.handle().plugin(tauri_plugin_global_shortcut::Builder::new().build())?;
                }
            }
            // History playback on Linux reads recordings through the file plugin.
            // Scope it to the real recordings folder, which moves in portable mode.
            #[cfg(target_os = "linux")]
            {
                use tauri_plugin_fs::FsExt;
                match portable::app_data_dir(app.handle()) {
                    Ok(dir) => {
                        if let Err(error) = app.fs_scope().allow_directory(dir.join("recordings"), true) {
                            log::warn!("Could not allow the recordings folder for playback: {error}");
                        }
                    }
                    Err(error) => log::warn!("Could not resolve the app data folder: {error}"),
                }
            }
            #[cfg(target_os = "windows")]
            log::info!(
                "Vulkan layer policy: VK_LOADER_LAYERS_DISABLE={:?}, AIVORELAY_KEEP_VULKAN_IMPLICIT_LAYERS={:?}",
                std::env::var_os("VK_LOADER_LAYERS_DISABLE"),
                std::env::var_os("AIVORELAY_KEEP_VULKAN_IMPLICIT_LAYERS"),
            );

            #[cfg(target_os = "linux")]
            log::info!(
                "Linux display/compute policy: GDK_BACKEND={:?}, AIVORELAY_GDK_BACKEND={:?}, DISABLE_GAMESCOPE_WSI={:?} (set by AivoRelay: {})",
                std::env::var_os("GDK_BACKEND"),
                std::env::var_os("AIVORELAY_GDK_BACKEND"),
                std::env::var_os("DISABLE_GAMESCOPE_WSI"),
                utils::gamescope_wsi_disabled_by_aivorelay(),
            );

            if headless_mode {
                let app_handle = app.handle().clone();
                if cli_local_tts::is_local_tts_requested(&cli_args) {
                    let handle = app_handle.clone();
                    let args = cli_args.clone();
                    std::thread::spawn(move || {
                        let code = run_headless_guarded("tts_local", args.json, || {
                            cli_local_tts::run_local_tts(&handle, &args)
                        });
                        use std::io::Write;
                        let _ = std::io::stdout().flush();
                        let _ = std::io::stderr().flush();
                        std::process::exit(code);
                    });
                    return Ok(());
                }
                if cli_tts_history::is_tts_history_requested(&cli_args) {
                    let handle = app_handle.clone();
                    let args = cli_args.clone();
                    std::thread::spawn(move || {
                        let code = run_headless_guarded("tts_history", args.json, || {
                            cli_tts_history::run_tts_history(&handle, &args)
                        });
                        use std::io::Write;
                        let _ = std::io::stdout().flush();
                        let _ = std::io::stderr().flush();
                        std::process::exit(code);
                    });
                    return Ok(());
                }
                if cli_file_conversion::is_file_conversion_requested(&cli_args) {
                    let handle = app_handle.clone();
                    let args = cli_args.clone();
                    std::thread::spawn(move || {
                        let cancel_listener =
                            cli_file_conversion::start_headless_cancel_listener(&handle)
                                .map_err(|error| eprintln!("warning: {error}"))
                                .ok();
                        let code = run_headless_guarded("file_conversion", args.json, || {
                            cli_file_conversion::run_file_conversion(&handle, &args)
                        });
                        drop(cancel_listener);
                        if let Some(tm) = handle.try_state::<Arc<TranscriptionManager>>() {
                            let _ = tm.unload_model();
                        }
                        use std::io::Write;
                        let _ = std::io::stdout().flush();
                        let _ = std::io::stderr().flush();
                        std::process::exit(code);
                    });
                    return Ok(());
                }

                let model_manager = Arc::new(
                    ModelManager::new(&app_handle).expect("Failed to initialize model manager"),
                );
                let transcription_manager = Arc::new(
                    TranscriptionManager::new(&app_handle, model_manager.clone())
                        .expect("Failed to initialize transcription manager"),
                );
                app_handle.manage(model_manager);
                app_handle.manage(transcription_manager);
                managers::transcription::apply_accelerator_settings(&app_handle);
                managers::transcription::report_compute_devices();

                let handle = app_handle.clone();
                let args = cli_args.clone();
                std::thread::spawn(move || {
                    let code = run_headless_guarded("file_transcription", args.json, || {
                        run_headless_transcription(&handle, &args)
                    });
                    if let Some(tm) = handle.try_state::<Arc<TranscriptionManager>>() {
                        let _ = tm.unload_model();
                    }
                    use std::io::Write;
                    let _ = std::io::stdout().flush();
                    let _ = std::io::stderr().flush();
                    std::process::exit(code);
                });
                return Ok(());
            }

            let settings = get_settings(app.handle());
            webview_mode::initialize(settings.never_launch_webview, settings.unload_webview_on_close);

            let tauri_log_level: tauri_plugin_log::LogLevel = settings.log_level.into();
            let file_log_level: log::Level = tauri_log_level.into();
            // Store the file log level in the atomic for the filter to use.
            FILE_LOG_LEVEL.store(file_log_level.to_level_filter() as u8, Ordering::Relaxed);
            log::info!("App distribution: {:?}; installation: {:?}", distribution::edition(), distribution::installation());
            let app_handle = app.handle().clone();

            // GUI process only: headless CLI paths returned above and workers never reach setup.
            managers::astra_stt::configure_codex_process(
                &settings,
                managers::subscription_cli::pool::Trigger::AppStart,
            );
            managers::gemini_llm_stt::initialize_process_mode(&settings);

            if webview_mode::webviews_disabled() {
                log::info!(
                    "Starting in 'Never launch WebView' mode; WebView interfaces are disabled"
                );
                #[cfg(target_os = "windows")]
                webview_mode::create_clipboard_owner_window(&app_handle)?;
                timed_startup("core logic", || initialize_core_logic(&app_handle));
                remote_control::mark_core_ready();
                log::info!("Speech-only runtime: skipped accelerator pre-warm");
                return Ok(());
            }

            commands::asset_preview::spawn_stale_preview_cleanup(&app_handle);
            if webview_mode::on_demand() {
                webview_on_demand::track_session_events(&app_handle);
                log::info!("The interface is unloaded whenever the main window is closed");
                #[cfg(target_os = "windows")]
                webview_mode::create_clipboard_owner_window(&app_handle)?;
            }
            if !webview_mode::on_demand() || !settings.start_hidden {
                create_main_window(&app_handle, &settings, true)?;
            }

            timed_startup("core logic", || initialize_core_logic(&app_handle));
            remote_control::mark_core_ready();

            if should_eagerly_initialize_local_backends(&settings) {
                // The first call into transcribe.cpp's device registry loads the
                // Metal/Vulkan backend and probes devices. Preserve the background
                // pre-warm for Local, but do not pay that cost for remote STT.
                std::thread::spawn(|| {
                    crate::managers::transcription::report_compute_devices();
                    let _ = crate::managers::transcription::get_available_accelerators();
                });
            } else {
                log::info!("Skipping local GPU accelerator pre-warm for remote transcription");
            }

            // Show the main window only when the user has not configured a hidden start.
            // On macOS a hidden start without a tray icon would leave the Dock as the
            // only way back in, so the window is shown anyway
            // (keep in sync with `apply_startup_activation_policy`).
            #[cfg(target_os = "macos")]
            let tray_unavailable = !settings.show_tray_icon;
            #[cfg(not(target_os = "macos"))]
            let tray_unavailable = false;
            if !settings.start_hidden || tray_unavailable {
                show_main_window(&app_handle);
            }

            Ok(())
        })
        .on_window_event(|window, event| match event {
            tauri::WindowEvent::Resized(_) => {
                save_main_window_geometry(window, true, false);
            }
            tauri::WindowEvent::Moved(_) => {
                save_main_window_geometry(window, false, true);
            }
            tauri::WindowEvent::CloseRequested { api, .. } => {
                #[cfg(target_os = "windows")]
                if window.label() == "region_capture" {
                    region_capture::on_region_window_closed(&window.app_handle());
                    return;
                }

                // Only the main window should be hidden-to-tray on close.
                // Auxiliary windows (e.g. voice activation button) must be allowed to close.
                if window.label() == "main" {
                    save_main_window_geometry(window, true, true);

                    if APP_QUIT_REQUESTED.load(Ordering::SeqCst) {
                        return;
                    }

                    let settings = get_settings(&window.app_handle());
                    if !settings.show_tray_icon {
                        window.app_handle().exit(0);
                        return;
                    }

                    api.prevent_close();
                    match window.hide() {
                        Ok(()) => webview_on_demand::main_window_closed(window.app_handle()),
                        Err(err) => log::error!("Failed to hide the main window: {err}"),
                    }
                    #[cfg(target_os = "macos")]
                    {
                        let res = window
                            .app_handle()
                            .set_activation_policy(tauri::ActivationPolicy::Accessory);
                        if let Err(e) = res {
                            log::error!("Failed to set activation policy: {}", e);
                        }
                    }
                }
            }
            tauri::WindowEvent::Destroyed =>
            {
                if window.label() == "main" {
                    webview_on_demand::main_window_destroyed(window.app_handle());
                }
                #[cfg(target_os = "windows")]
                if window.label() == "region_capture" {
                    region_capture::on_region_window_closed(&window.app_handle());
                }
            }
            tauri::WindowEvent::ThemeChanged(theme) => {
                log::info!("Theme changed to: {:?}", theme);
                // Refresh the icon for the new appearance without losing an
                // active Recording or Transcribing tray state.
                tray::refresh_tray_icon(&window.app_handle());
            }
            _ => {}
        })
        .invoke_handler(specta_builder.invoke_handler())
        .build(tauri::generate_context!())
        .expect("error while building tauri application");

    // Must sit between build() and run(): the policy has to be in place before
    // the event loop starts.
    #[cfg(target_os = "macos")]
    apply_startup_activation_policy(&mut app, headless_mode);

    #[cfg_attr(not(target_os = "macos"), allow(unused_variables))]
    app.run(move |app, event| {
        match &event {
            tauri::RunEvent::Ready => {
                // A cold start must wait for the recording coordinator from setup.
                if let Some(command) = startup_recording {
                    remote_control::dispatch(app, command);
                }
            }
            tauri::RunEvent::ExitRequested { code: None, api, .. } => {
                // Rebuilding the webviews after a WebView2 crash briefly leaves
                // the app without windows; that is not "all windows closed".
                // Neither is an interface that is unloaded on purpose.
                if webview_recovery::is_recovering()
                    || (webview_mode::on_demand() && !APP_QUIT_REQUESTED.load(Ordering::SeqCst))
                {
                    api.prevent_exit();
                }
            }
            tauri::RunEvent::Exit => {
                // Actual exit (tray Quit, restart, last window closed without tray);
                // close-to-tray only hides the window and never reaches here.
                managers::astra_stt::shutdown_codex();
            }
            #[cfg(target_os = "macos")]
            tauri::RunEvent::Reopen { .. } => {
                // Fired when the already-running bundle is launched again from
                // Spotlight/Finder or the Dock icon is clicked. If the window is
                // hidden the user is likely looking for a tray icon that
                // vanished: recreate it. A visible window just gets focus.
                let window_visible = app
                    .get_webview_window("main")
                    .and_then(|window| window.is_visible().ok())
                    .unwrap_or(false);
                if !window_visible {
                    tray::recreate_tray_icon(app);
                }
                show_main_window(app);
            }
            _ => {}
        }
    });
}

/// App context for tests. `tauri::test` does not compile against the tauri-utils
/// that tauri-build 2.7 needs. The identifier keeps tests off the real app data.
#[cfg(test)]
pub(crate) fn test_app_context() -> tauri::Context<tauri::Wry> {
    let mut context = tauri::generate_context!(test = true);
    context.config_mut().identifier = "fi.maxits.aivorelay.tests".into();
    context
}

/// One windowless app shared by the tests that need an `AppHandle`.
#[cfg(test)]
pub(crate) fn test_app_handle() -> &'static tauri::AppHandle {
    static APP: std::sync::OnceLock<tauri::AppHandle> = std::sync::OnceLock::new();
    APP.get_or_init(|| {
        crate::tls::initialize();
        let builder = tauri::Builder::default();
        // `any_thread` exists only on Windows and Linux; macOS tests must stay on
        // the main thread.
        #[cfg(any(target_os = "windows", target_os = "linux"))]
        let builder = builder.any_thread();
        let app = builder.build(test_app_context()).expect("test app");
        let handle = app.handle().clone();
        std::mem::forget(app);
        handle
    })
}
