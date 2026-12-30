import { create } from "zustand";
import { subscribeWithSelector } from "zustand/middleware";
import type {
  AppSettings as GeneratedSettings,
  AudioDevice,
  ModelUnloadTimeout,
  RecordingRetentionPeriod,
  VadBackend,
} from "@/bindings";
import { commands } from "@/bindings";
import {
  RECORDING_OVERLAY_STYLE_SETTING_ENTRIES,
  DEFAULT_RECORDING_OVERLAY_STYLE_CONFIG,
  type RecordingOverlayStyleConfig,
} from "@/overlay/recordingOverlayStyleConfig";
import { invoke } from "@tauri-apps/api/core";
import { invalidateModelDownloadActivationIntent } from "@/lib/modelDownloadActivation";
import { getActiveProfilePostProcessingEnabled } from "@/lib/postProcessingAvailability";
import { sessionToast as toast } from "@/lib/sessionToast";
import type { ProfileOutputSettings } from "@/lib/profileOutputSettings";

export type ChineseScript = "as_transcribed" | "simplified" | "traditional" | "traditional_tw" | "traditional_hk";
export type MicrophoneNoiseCancellationMethod = "rnnoise" | "dpdfnet4";
export const LOW_MEMORY_OVERLAY_DESIGNS = [
  "neon_bars",
  "light_ink",
  "ember_bars",
  "dot_matrix",
  "vu_meter",
  "ribbon",
  "flow_wave",
  "paper_wave",
  "aurora",
  "heartbeat",
  "phosphor",
  "helix",
  "pulse_orb",
  "halo_ring",
  "ripple",
  "eclipse",
  "liquid_blob",
  "tiny_dot",
  "hairline",
  "constellation",
] as const;
export type LowMemoryOverlayDesign = (typeof LOW_MEMORY_OVERLAY_DESIGNS)[number];
export type { CustomPromptVariable } from "@/bindings";
export type Settings = GeneratedSettings & {
  ai_replace_protect_target?: boolean;
  unload_webview_on_close?: boolean;
  low_memory_overlay_enabled?: boolean;
  low_memory_overlay_design?: LowMemoryOverlayDesign;
  low_memory_overlay_in_normal_mode?: boolean;
  /** `#RRGGBB`, or empty for the own colors of the design. */
  low_memory_overlay_color?: string;
  allow_shared_profile_shortcuts?: boolean;
  shared_shortcut_show_profile?: boolean;
  shortcut_hold_threshold_ms?: number;
  chinese_script?: ChineseScript;
  dictation_whisper_chunking?: boolean;
  external_script_capture_stdout?: boolean;
  microphone_noise_cancellation_method?: MicrophoneNoiseCancellationMethod;
  mute_immediately?: boolean;
  recording_silence_auto_stop_enabled?: boolean;
  recording_silence_auto_stop_seconds?: number;
  smart_spacing_enabled?: boolean;
  smart_spacing_fix_case?: boolean;
  smart_spacing_join_sentences?: boolean;
  transcription_output_defaults?: ProfileOutputSettings;
  post_process_skip_short_enabled?: boolean;
  post_process_skip_short_min_words?: number;
};

const withActiveProfilePostProcessingEnabled = (
  settings: Settings,
  enabled: boolean,
  activeProfileId = settings.active_profile_id || "default",
): Settings => {
  const profiles = settings.transcription_profiles ?? [];
  const hasActiveCustomProfile =
    activeProfileId !== "default" &&
    profiles.some((profile) => profile.id === activeProfileId);

  if (!hasActiveCustomProfile) {
    return { ...settings, post_process_enabled: enabled };
  }

  return {
    ...settings,
    transcription_profiles: profiles.map((profile) =>
      profile.id === activeProfileId
        ? { ...profile, llm_post_process_enabled: enabled }
        : profile,
    ),
  };
};

interface SettingsStore {
  settings: Settings | null;
  defaultSettings: Settings | null;
  isLoading: boolean;
  isUpdating: Record<string, boolean>;
  audioDevices: AudioDevice[];
  outputDevices: AudioDevice[];
  customSounds: { start: boolean; stop: boolean };
  postProcessModelOptions: Record<string, string[]>;

  // Actions
  initialize: () => Promise<void>;
  loadDefaultSettings: () => Promise<void>;
  updateSetting: <K extends keyof Settings>(
    key: K,
    value: Settings[K],
    options?: { throwOnError?: boolean },
  ) => Promise<void>;
  applyRecordingOverlayStyle: (config: RecordingOverlayStyleConfig) => Promise<void>;
  saveRecordingOverlayUserPreset: (name: string) => Promise<void>;
  deleteRecordingOverlayUserPreset: (id: string) => Promise<void>;
  resetSetting: (key: keyof Settings) => Promise<void>;
  refreshSettings: () => Promise<void>;
  refreshAudioDevices: () => Promise<void>;
  refreshOutputDevices: () => Promise<void>;
  updateMicrophoneInputBoostForDevice: (
    deviceName: string,
    db: number,
  ) => Promise<void>;
  updateBinding: (id: string, binding: string) => Promise<void>;
  resetBinding: (id: string) => Promise<void>;
  getSetting: <K extends keyof Settings>(key: K) => Settings[K] | undefined;
  isUpdatingKey: (key: string) => boolean;
  playTestSound: (soundType: "start" | "stop") => Promise<void>;
  checkCustomSounds: () => Promise<void>;
  setPostProcessProvider: (providerId: string) => Promise<void>;
  updatePostProcessSetting: (
    settingType: "base_url" | "api_key" | "model",
    providerId: string,
    value: string,
  ) => Promise<void>;
  updatePostProcessBaseUrl: (
    providerId: string,
    baseUrl: string,
  ) => Promise<void>;
  updatePostProcessApiKey: (
    providerId: string,
    apiKey: string,
  ) => Promise<void>;
  updatePostProcessModel: (providerId: string, model: string) => Promise<void>;
  fetchPostProcessModels: (providerId: string) => Promise<string[]>;
  fetchLlmModels: (
    feature: "post_processing" | "ai_replace" | "voice_command",
  ) => Promise<string[]>;
  setPostProcessModelOptions: (providerId: string, models: string[] | null) => void;
  setTranscriptionProvider: (providerId: string) => Promise<void>;
  updateRemoteSttBaseUrl: (baseUrl: string) => Promise<void>;
  updateRemoteSttModelId: (modelId: string) => Promise<void>;
  updateRemoteSttDebugCapture: (enabled: boolean) => Promise<void>;
  updateRemoteSttDebugMode: (mode: string) => Promise<void>;
  updateRemoteSttUnsafeLogSecrets: (enabled: boolean) => Promise<void>;
  setAiReplaceProvider: (providerId: string | null) => Promise<void>;
  updateAiReplaceApiKey: (providerId: string, apiKey: string) => Promise<void>;
  updateAiReplaceModel: (providerId: string, model: string) => Promise<void>;
  setVoiceCommandProvider: (providerId: string | null) => Promise<void>;
  updateVoiceCommandApiKey: (
    providerId: string,
    apiKey: string,
  ) => Promise<void>;
  updateVoiceCommandModel: (providerId: string, model: string) => Promise<void>;

  // Internal state setters
  setSettings: (settings: Settings | null) => void;
  setDefaultSettings: (defaultSettings: Settings | null) => void;
  setLoading: (loading: boolean) => void;
  setUpdating: (key: string, updating: boolean) => void;
  setAudioDevices: (devices: AudioDevice[]) => void;
  setOutputDevices: (devices: AudioDevice[]) => void;
  setCustomSounds: (sounds: { start: boolean; stop: boolean }) => void;
}

// Note: Default settings are now fetched from Rust via commands.getDefaultSettings()
// This ensures platform-specific defaults (like overlay_position, shortcuts, paste_method) work correctly

const DEFAULT_AUDIO_DEVICE: AudioDevice = {
  index: "default",
  name: "Default",
  is_default: true,
};

const normalizeModelUnloadTimeout = (
  value: string | null | undefined,
): ModelUnloadTimeout | undefined => {
  switch (value) {
    case "min2":
      return "min_2";
    case "min5":
      return "min_5";
    case "min10":
      return "min_10";
    case "min15":
      return "min_15";
    case "hour1":
      return "hour_1";
    case "sec5":
      return "sec_5";
    default:
      return value as ModelUnloadTimeout | undefined;
  }
};

// The backend stores and returns `days3`, while the generated type says `days_3`.
const normalizeRecordingRetentionPeriod = (
  value: string | null | undefined,
): RecordingRetentionPeriod | undefined => {
  switch (value) {
    case "days3":
      return "days_3";
    case "weeks2":
      return "weeks_2";
    case "months3":
      return "months_3";
    default:
      return value as RecordingRetentionPeriod | undefined;
  }
};

const DEFAULT_MICROPHONE_INPUT_BOOST_DEVICE_KEY = "__default__";
const MAX_MICROPHONE_INPUT_BOOST_DB = 17;

// Most backend setting commands perform a whole-settings read/modify/write.
// Keep frontend persistence ordered so two normal UI changes cannot both read
// the same snapshot and let the later completion erase the earlier field.
let settingsPersistenceQueue: Promise<void> = Promise.resolve();
let settingsReadId = 0;
let lastAppliedSettingsRead = 0;

type OptimisticSettingUpdate = {
  confirmedValue: unknown;
  latestToken: symbol;
  pending: number;
};

const optimisticSettingUpdates = new Map<string, OptimisticSettingUpdate>();

const beginOptimisticSettingUpdate = (key: string, currentValue: unknown) => {
  let update = optimisticSettingUpdates.get(key);
  if (!update) {
    update = { confirmedValue: currentValue, latestToken: Symbol(key), pending: 0 };
    optimisticSettingUpdates.set(key, update);
  }
  const token = Symbol(key);
  update.latestToken = token;
  update.pending += 1;
  return token;
};

const finishOptimisticSettingUpdate = (
  key: string,
  token: symbol,
  succeeded: boolean,
  value: unknown,
) => {
  const update = optimisticSettingUpdates.get(key);
  if (!update) return { shouldRollback: false, value: undefined };

  if (succeeded) update.confirmedValue = value;
  const result = {
    shouldRollback: !succeeded && update.latestToken === token,
    value: update.confirmedValue,
  };
  update.pending -= 1;
  if (update.pending === 0) optimisticSettingUpdates.delete(key);
  return result;
};

const persistSettingInOrder = <T>(operation: () => Promise<T>): Promise<T> => {
  const result = settingsPersistenceQueue.then(operation, operation);
  settingsPersistenceQueue = result.then(
    () => undefined,
    () => undefined,
  );
  return result;
};

/** A completed write can enqueue another while the page is unloading. */
export const settingsPersistenceSettled = async (): Promise<void> => {
  let pending;
  do {
    pending = settingsPersistenceQueue;
    await pending;
  } while (pending !== settingsPersistenceQueue);
};

const persistRemoteSttSetting = (
  operation: () => Promise<unknown>,
  refreshSettings: () => Promise<unknown>,
) => persistSettingInOrder(operation).then(async (result) => {
  if (
    result &&
    typeof result === "object" &&
    "status" in result &&
    (result as any).status === "error"
  ) {
    throw new Error(String((result as any).error));
  }
  await refreshSettings();
});

const microphoneInputBoostDeviceKey = (deviceName: string) => {
  const normalized = deviceName.trim();
  if (!normalized || normalized.toLowerCase() === "default") {
    return DEFAULT_MICROPHONE_INPUT_BOOST_DEVICE_KEY;
  }
  return normalized;
};

// A silent revert is not enough here: the user must know the old value still applies.
const SETTINGS_WITH_SAVE_ERROR_TOAST = new Set<string>([
  "voice_command_auto_run",
  "voice_command_auto_run_seconds",
  "voice_command_defaults",
  "voice_commands",
  "elevenlabs_stt_zero_retention",
  "clipboard_history_allowed",
  "history_limit",
  "recording_retention_period",
]);

const settingUpdaters: {
  [K in keyof Settings]?: (value: Settings[K]) => Promise<unknown>;
} = {
  low_memory_overlay_design: (design) =>
    invoke<void>("change_low_memory_overlay_design_setting", { design }),
  low_memory_overlay_enabled: (enabled) =>
    invoke<void>("change_low_memory_overlay_enabled_setting", { enabled }),
  low_memory_overlay_in_normal_mode: (enabled) =>
    invoke<void>("change_low_memory_overlay_in_normal_mode_setting", { enabled }),
  low_memory_overlay_color: (color) =>
    invoke<void>("change_low_memory_overlay_color_setting", { color }),
  microphone_noise_cancellation_method: (method) =>
    invoke<void>("change_microphone_noise_cancellation_method_setting", {
      method: method ?? "rnnoise",
    }),
  always_on_microphone: (value) =>
    commands.updateMicrophoneMode(value as boolean),
  audio_feedback: (value) =>
    commands.changeAudioFeedbackSetting(value as boolean),
  result_ready_audio_feedback: (value) =>
    commands.changeResultReadyAudioFeedbackSetting(value as boolean),
  audio_feedback_volume: (value) =>
    commands.changeAudioFeedbackVolumeSetting(value as number),
  sound_theme: (value) => commands.changeSoundThemeSetting(value as string),
  start_hidden: (value) => commands.changeStartHiddenSetting(value as boolean),
  unload_webview_on_close: (value) =>
    invoke<void>("change_unload_webview_on_close_setting", { enabled: value as boolean }),
  never_launch_webview: (value) =>
    commands.changeNeverLaunchWebviewSetting(value as boolean),
  show_speech_only_mode_in_tray: (value) =>
    commands.changeShowSpeechOnlyModeInTraySetting(value as boolean),
  autostart_enabled: (value) =>
    commands.changeAutostartSetting(value as boolean),
  autostart_as_admin_enabled: (value) =>
    commands.changeAutostartAsAdminSetting(value as boolean),
  hide_admin_in_window_title: (value) =>
    commands.changeHideAdminInWindowTitleSetting(value as boolean),
  show_tray_icon: (value) =>
    commands.changeShowTrayIconSetting(value as boolean),
  tray_icon_blinking_enabled: (value) =>
    commands.changeTrayIconBlinkingEnabledSetting(value as boolean),
  tray_icon_blink_on_recording: (value) =>
    commands.changeTrayIconBlinkOnRecordingSetting(value as boolean),
  tray_icon_blink_on_processing: (value) =>
    commands.changeTrayIconBlinkOnProcessingSetting(value as boolean),
  tray_icon_blink_frequency_hz: (value) =>
    commands.changeTrayIconBlinkFrequencyHzSetting(value as number),
  update_checks_enabled: (value) =>
    commands.changeUpdateChecksSetting(value as boolean),
  shared_shortcut_show_profile: (value) =>
    invoke("change_shared_shortcut_show_profile", { enabled: value }),
  allow_shared_profile_shortcuts: (value) =>
    invoke("change_allow_shared_profile_shortcuts", { enabled: value }),
  shortcut_hold_threshold_ms: (value) =>
    invoke("change_shortcut_hold_threshold_ms", { valueMs: value }),
  push_to_talk: (value) => commands.changePttSetting(value as boolean),
  auto_shortcut_activation: (value) =>
    commands.changeAutoShortcutActivationSetting(value as boolean),
  selected_microphone: (value) =>
    commands.setSelectedMicrophone(
      (value as string) === "Default" || value === null
        ? "default"
        : (value as string),
    ),
  selected_channel: async (value) => {
    const result = await commands.setSelectedChannel(
      (value as number | null | undefined) ?? null,
    );
    if (result.status === "error") {
      throw new Error(result.error);
    }
  },
  clamshell_microphone: (value) =>
    commands.setClamshellMicrophone(
      (value as string) === "Default" ? "default" : (value as string),
    ),
  live_sound_microphone: (value) =>
    commands.setLiveSoundMicrophone(
      (value as string) === "Default" || value === null
        ? "default"
        : (value as string),
    ),
  selected_output_device: (value) =>
    commands.setSelectedOutputDevice(
      (value as string) === "Default" || value === null
        ? "default"
        : (value as string),
    ),
  recording_retention_period: (value) =>
    commands.updateRecordingRetentionPeriod(value as string),
  model_unload_timeout: (value) => commands.setModelUnloadTimeout(value as any),
  translate_to_english: (value) =>
    commands.changeTranslateToEnglishSetting(value as boolean),
  chinese_script: (value) =>
    invoke("change_chinese_script_setting", { script: value, profileId: null }),
  selected_language: (value) =>
    commands.changeSelectedLanguageSetting(value as string),
  overlay_position: (value) =>
    commands.changeOverlayPositionSetting(value as string),
  custom_words: (value) => commands.updateCustomWords(value as string[]),
  custom_words_enabled: (value) =>
    commands.changeCustomWordsEnabledSetting(value as boolean),
  word_correction_threshold: (value) =>
    commands.changeWordCorrectionThresholdSetting(value as number),
  paste_method: (value) => commands.changePasteMethodSetting(value as string),
  typing_tool: (value) => commands.changeTypingToolSetting(value as string),
  external_script_capture_stdout: (value) =>
    invoke("change_external_script_capture_stdout_setting", { enabled: Boolean(value) }),
  external_script_path: (value) =>
    commands.changeExternalScriptPathSetting((value as string | null) ?? null),
  paste_delay_ms: (value) =>
    commands.changePasteDelayMsSetting(Math.round(value as number)),
  clipboard_handling: (value) =>
    commands.changeClipboardHandlingSetting(value as string),
  clipboard_history_allowed: (value) =>
    commands.changeClipboardHistoryAllowedSetting(value as boolean),
  auto_submit: (value) => commands.changeAutoSubmitSetting(value as boolean),
  auto_submit_key: (value) =>
    commands.changeAutoSubmitKeySetting(value as string),
  history_limit: (value) => commands.updateHistoryLimit(value as number),
  post_process_enabled: (value) =>
    invoke("change_post_process_enabled_setting", { enabled: value, profileId: null }),
  post_process_selected_prompt_id: (value) =>
    commands.setPostProcessSelectedPrompt(value as string),
  astra_selected_prompt_id: (value) =>
    commands.setLlmSttSelectedPrompt("astra", value as string),
  gemini_neon_prompts: (value) =>
    commands.setLlmSttSelectedPrompt("gemini_neon", value?.selected_id ?? ""),
  gemini_helium_prompts: (value) =>
    commands.setLlmSttSelectedPrompt("gemini_helium", value?.selected_id ?? ""),
  post_process_benchmark_collapsed: (value) =>
    commands.changePostProcessBenchmarkCollapsedSetting(value as boolean),
  post_process_benchmark_system_prompt: (value) =>
    commands.changePostProcessBenchmarkSystemPromptSetting(value as string),
  post_process_benchmark_user_message: (value) =>
    commands.changePostProcessBenchmarkUserMessageSetting(value as string),
  post_process_benchmark_log: (value) =>
    commands.changePostProcessBenchmarkLogSetting(value as any),
  post_process_benchmark_use_selected_prompt: (value) =>
    commands.changePostProcessBenchmarkUseSelectedPromptSetting(
      value as boolean,
    ),
  post_process_benchmark_stream: (value) =>
    commands.changePostProcessBenchmarkStreamSetting(value as boolean),
  // The global value belongs to the Default profile; custom profiles keep their own.
  post_process_live_stream_insert: (value) =>
    commands.changePostProcessLiveStreamInsertSetting(value as boolean, "default"),
  ai_replace_system_prompt: (value) =>
    commands.changeAiReplaceSystemPromptSetting(value as string),
  ai_replace_user_prompt: (value) =>
    commands.changeAiReplaceUserPromptSetting(value as string),
  ai_replace_max_chars: (value) =>
    commands.changeAiReplaceMaxCharsSetting(value as number),
  ai_replace_protect_target: (value) =>
    invoke("change_ai_replace_protect_target_setting", { enabled: value as boolean }),
  ai_replace_restore_on_error: (value) =>
    invoke("change_ai_replace_restore_on_error_setting", {
      enabled: value as boolean,
    }),
  ai_replace_allow_no_selection: (value) =>
    commands.changeAiReplaceAllowNoSelectionSetting(value as boolean),
  ai_replace_no_selection_system_prompt: (value) =>
    commands.changeAiReplaceNoSelectionSystemPromptSetting(value as string),
  ai_replace_no_selection_user_prompt: (value) =>
    invoke("change_ai_replace_no_selection_user_prompt_setting", {
      prompt: value as string,
    }),
  ai_replace_allow_quick_tap: (value) =>
    commands.changeAiReplaceAllowQuickTapSetting(value as boolean),
  ai_replace_quick_tap_threshold_ms: (value) =>
    commands.changeAiReplaceQuickTapThresholdMsSetting(value as number),
  ai_replace_quick_tap_system_prompt: (value) =>
    commands.changeAiReplaceQuickTapSystemPromptSetting(value as string),
  ai_replace_quick_tap_user_prompt: (value) =>
    invoke("change_ai_replace_quick_tap_user_prompt_setting", {
      prompt: value as string,
    }),
  send_to_extension_enabled: (value) =>
    commands.changeSendToExtensionEnabledSetting(value as boolean),
  send_to_extension_push_to_talk: (value) =>
    commands.changeSendToExtensionPushToTalkSetting(value as boolean),
  send_to_extension_with_selection_system_prompt: (value) =>
    commands.changeSendToExtensionWithSelectionSystemPromptSetting(
      value as string,
    ),
  send_to_extension_with_selection_user_prompt: (value) =>
    commands.changeSendToExtensionWithSelectionUserPromptSetting(
      value as string,
    ),
  send_to_extension_with_selection_enabled: (value) =>
    commands.changeSendToExtensionWithSelectionEnabledSetting(value as boolean),
  send_to_extension_with_selection_push_to_talk: (value) =>
    commands.changeSendToExtensionWithSelectionPushToTalkSetting(
      value as boolean,
    ),
  send_to_extension_with_selection_allow_no_voice: (value) =>
    commands.changeSendToExtensionWithSelectionAllowNoVoiceSetting(
      value as boolean,
    ),
  send_to_extension_with_selection_quick_tap_threshold_ms: (value) =>
    commands.changeSendToExtensionWithSelectionQuickTapThresholdMsSetting(
      value as number,
    ),
  send_to_extension_with_selection_no_voice_system_prompt: (value) =>
    commands.changeSendToExtensionWithSelectionNoVoiceSystemPromptSetting(
      value as string,
    ),
  ai_replace_selection_push_to_talk: (value) =>
    commands.changeAiReplaceSelectionPushToTalkSetting(value as boolean),
  voice_command_push_to_talk: (value) =>
    commands.changeVoiceCommandPushToTalkSetting(value as boolean),
  connector_auto_open_enabled: (value) =>
    commands.changeConnectorAutoOpenEnabledSetting(value as boolean),
  connector_auto_open_url: (value) =>
    commands.changeConnectorAutoOpenUrlSetting(value as string),
  connector_enabled: (value) =>
    commands.changeConnectorEnabledSetting(value as boolean),
  connector_encryption_enabled: (value) =>
    commands.changeConnectorEncryptionEnabledSetting(value as boolean),
  connector_allow_any_cors: (value) =>
    commands.changeConnectorAllowAnyCorsSetting(value as boolean),
  connector_port: (value) =>
    commands.changeConnectorPortSetting(value as number),
  connector_cors: (value) =>
    commands.changeConnectorCorsSetting(value as string),
  connector_password: (value) =>
    commands.changeConnectorPasswordSetting(value as string),
  screenshot_capture_method: (value) =>
    commands.changeScreenshotCaptureMethodSetting(value as any),
  screenshot_capture_command: (value) =>
    commands.changeScreenshotCaptureCommandSetting(value as string),
  screenshot_folder: (value) =>
    commands.changeScreenshotFolderSetting(value as string),
  screenshot_require_recent: (value) =>
    commands.changeScreenshotRequireRecentSetting(value as boolean),
  screenshot_timeout_seconds: (value) =>
    commands.changeScreenshotTimeoutSecondsSetting(value as number),
  screenshot_include_subfolders: (value) =>
    commands.changeScreenshotIncludeSubfoldersSetting(value as boolean),
  send_screenshot_to_extension_enabled: (value) =>
    commands.changeSendScreenshotToExtensionEnabledSetting(value as boolean),
  send_screenshot_to_extension_push_to_talk: (value) =>
    commands.changeSendScreenshotToExtensionPushToTalkSetting(value as boolean),
  screenshot_allow_no_voice: (value) =>
    commands.changeScreenshotAllowNoVoiceSetting(value as boolean),
  screenshot_quick_tap_threshold_ms: (value) =>
    commands.changeScreenshotQuickTapThresholdMsSetting(value as number),
  screenshot_no_voice_default_prompt: (value) =>
    commands.changeScreenshotNoVoiceDefaultPromptSetting(value as string),
  mute_while_recording: (value) =>
    commands.changeMuteWhileRecordingSetting(value as boolean),
  mute_immediately: (value) =>
    invoke("change_mute_immediately_setting", { enabled: Boolean(value) }),
  filter_silence: (value) =>
    commands.changeFilterSilenceSetting(value as boolean),
  log_level: (value) => commands.setLogLevel(value as any),
  log_transcription_text: (value) =>
    commands.changeLogTranscriptionTextSetting(value as boolean),
  app_language: (value) => commands.changeAppLanguageSetting(value as string),
  transcription_provider: (value) =>
    commands.changeTranscriptionProviderSetting(value as string),
  soniox_model: (value) => commands.changeSonioxModelSetting(value as string),
  soniox_timeout_seconds: (value) =>
    commands.changeSonioxTimeoutSetting(Math.round(value as number)),
  vad_threshold: (value) => commands.changeVadThresholdSetting(value as number),
  vad_backend: (value) => commands.changeVadBackendSetting(value as VadBackend),
  dictation_whisper_chunking: (value) =>
    invoke<void>("change_dictation_whisper_chunking_setting", {
      enabled: value ?? false,
    }),
  whisper_chunk_min_secs: (value) =>
    commands.changeWhisperChunkMinSecsSetting(Math.round(value as number)),
  whisper_chunk_max_secs: (value) =>
    commands.changeWhisperChunkMaxSecsSetting(Math.round(value as number)),
  remember_window_size: (value) =>
    commands.changeRememberWindowSizeSetting(value as boolean),
  remember_window_position: (value) =>
    commands.changeRememberWindowPositionSetting(value as boolean),
};

(settingUpdaters as any).soniox_live_enabled = (value: any) =>
  invoke("change_soniox_live_enabled_setting", { enabled: value });
(settingUpdaters as any).show_tray_shortcut_guide = (value: any) =>
  invoke("change_show_tray_shortcut_guide_setting", { enabled: value });
(settingUpdaters as any).tts = (value: any) =>
  invoke("update_tts_settings", { settings: value });
settingUpdaters.error_overlay_auto_hide_ms = (value) =>
  invoke("change_error_overlay_auto_hide_ms_setting", {
    valueMs: Math.round(Number(value)),
  });
(settingUpdaters as any).error_feedback_enabled = (value: any) =>
  invoke("change_error_feedback_enabled_setting", { enabled: value });
(settingUpdaters as any).recording_overlay_enabled = (value: any) =>
  invoke("change_recording_overlay_enabled_setting", {
    enabled: Boolean(value),
  });
(settingUpdaters as any).soniox_language_hints = (value: any) =>
  invoke("change_soniox_language_hints_setting", { hints: value });
(settingUpdaters as any).soniox_context_general_json = (value: any) =>
  invoke("change_soniox_context_general_json_setting", { generalJson: value });
(settingUpdaters as any).soniox_context_text = (value: any) =>
  invoke("change_soniox_context_text_setting", { text: value });
(settingUpdaters as any).soniox_context_terms = (value: any) =>
  invoke("change_soniox_context_terms_setting", { terms: value });
(settingUpdaters as any).soniox_use_profile_language_hint_only = (value: any) =>
  invoke("change_soniox_use_profile_language_hint_only_setting", {
    enabled: value,
  });
(settingUpdaters as any).soniox_language_hints_strict = (value: any) =>
  invoke("change_soniox_language_hints_strict_setting", { enabled: value });
(settingUpdaters as any).gemini_language_code = (value: any) =>
  invoke("change_gemini_language_code_setting", { language: value });
(settingUpdaters as any).gemini_custom_vocabulary = (value: any) =>
  invoke("change_gemini_custom_vocabulary_setting", { terms: value });
(settingUpdaters as any).gemini_live_mode = (value: any) =>
  invoke("change_gemini_live_mode_setting", { mode: value });
(settingUpdaters as any).gemini_file_mode = (value: any) =>
  invoke("change_gemini_file_mode_setting", { mode: value });
(settingUpdaters as any).gemini_file_diarization = (value: any) =>
  invoke("change_gemini_file_diarization_setting", { enabled: value });
(settingUpdaters as any).annotate_screenshot_enabled = (value: any) =>
  invoke("change_annotate_screenshot_enabled_setting", { enabled: value });
(settingUpdaters as any).annotate_screenshot_push_to_talk = (value: any) =>
  invoke("change_annotate_screenshot_push_to_talk_setting", {
    enabled: value,
  });
(settingUpdaters as any).annotate_screenshot_paste_delay_ms = (value: any) =>
  invoke("change_annotate_screenshot_paste_delay_ms_setting", {
    delayMs: value,
  });
(settingUpdaters as any).soniox_enable_endpoint_detection = (value: any) =>
  invoke("change_soniox_endpoint_detection_setting", { enabled: value });
(settingUpdaters as any).soniox_max_endpoint_delay_ms = (value: any) =>
  invoke("change_soniox_max_endpoint_delay_ms_setting", { delayMs: value });
(settingUpdaters as any).soniox_endpoint_sensitivity = (value: any) =>
  invoke("change_soniox_endpoint_sensitivity_setting", { sensitivity: value });
(settingUpdaters as any).soniox_enable_language_identification = (value: any) =>
  invoke("change_soniox_language_identification_setting", { enabled: value });
(settingUpdaters as any).soniox_enable_speaker_diarization = (value: any) =>
  invoke("change_soniox_speaker_diarization_setting", { enabled: value });
(settingUpdaters as any).soniox_keepalive_interval_seconds = (value: any) =>
  invoke("change_soniox_keepalive_interval_seconds_setting", {
    seconds: value,
  });
(settingUpdaters as any).soniox_live_finalize_timeout_ms = (value: any) =>
  invoke("change_soniox_live_finalize_timeout_ms_setting", {
    timeoutMs: value,
  });
(settingUpdaters as any).soniox_live_instant_stop = (value: any) =>
  invoke("change_soniox_live_instant_stop_setting", { enabled: value });
(settingUpdaters as any).soniox_optimize_delivery_preconnect_enabled = (
  value: any,
) =>
  invoke("change_soniox_optimize_delivery_preconnect_enabled_setting", {
    enabled: value,
  });
(settingUpdaters as any).deepgram_model = (value: any) =>
  invoke("change_deepgram_model_setting", { model: value });
(settingUpdaters as any).deepgram_timeout_seconds = (value: any) =>
  invoke("change_deepgram_timeout_setting", {
    timeoutSeconds: Math.round(Number(value)),
  });
(settingUpdaters as any).deepgram_live_enabled = (value: any) =>
  invoke("change_deepgram_live_enabled_setting", { enabled: value });
(settingUpdaters as any).deepgram_keepalive_interval_seconds = (value: any) =>
  invoke("change_deepgram_keepalive_interval_seconds_setting", {
    seconds: value,
  });
(settingUpdaters as any).deepgram_live_finalize_timeout_ms = (value: any) =>
  invoke("change_deepgram_live_finalize_timeout_ms_setting", {
    timeoutMs: value,
  });
(settingUpdaters as any).deepgram_live_instant_stop = (value: any) =>
  invoke("change_deepgram_live_instant_stop_setting", { enabled: value });
(settingUpdaters as any).deepgram_interim_results = (value: any) =>
  invoke("change_deepgram_interim_results_setting", { enabled: value });
(settingUpdaters as any).deepgram_smart_format = (value: any) =>
  invoke("change_deepgram_smart_format_setting", { enabled: value });
(settingUpdaters as any).deepgram_diarize = (value: any) =>
  invoke("change_deepgram_diarize_setting", { enabled: value });
(settingUpdaters as any).deepgram_endpointing_enabled = (value: any) =>
  invoke("change_deepgram_endpointing_enabled_setting", { enabled: value });
(settingUpdaters as any).deepgram_endpointing_ms = (value: any) =>
  invoke("change_deepgram_endpointing_ms_setting", { valueMs: value });
(settingUpdaters as any).astra_codex_process_mode = (value: any) =>
  invoke("change_astra_codex_process_mode_setting", { mode: value });
(settingUpdaters as any).astra_codex_idle_timeout_minutes = (value: any) =>
  invoke("change_astra_codex_idle_timeout_setting", { minutes: value });
(settingUpdaters as any).astra_fast_mode = (value: any) =>
  invoke("change_astra_fast_mode_setting", { enabled: value });
(settingUpdaters as any).llm_stt_audio_compression = (value: any) =>
  invoke("change_llm_stt_audio_compression_setting", { compression: value });
(settingUpdaters as any).llm_stt_stream_upload = (value: any) =>
  invoke("change_llm_stt_stream_upload_setting", { enabled: value });
(settingUpdaters as any).astra_codex_api_fallback = (value: any) =>
  invoke("change_astra_codex_api_fallback_setting", { enabled: value });
(settingUpdaters as any).astra_codex_fallback_cooldown_hours = (value: any) =>
  invoke("change_astra_codex_fallback_cooldown_setting", { hours: value });
(settingUpdaters as any).astra_fallback_chain_timeout_minutes = (value: any) =>
  invoke("change_astra_fallback_chain_timeout_setting", { minutes: value });
(settingUpdaters as any).gemini_llm_antigravity_process_mode = (value: any) =>
  invoke("change_gemini_llm_antigravity_process_mode_setting", { mode: value });
(settingUpdaters as any).gemini_llm_antigravity_idle_timeout_minutes = (value: any) =>
  invoke("change_gemini_llm_antigravity_idle_timeout_setting", { minutes: value });
(settingUpdaters as any).gemini_llm_antigravity_api_fallback = (value: any) =>
  invoke("change_gemini_llm_antigravity_api_fallback_setting", { enabled: value });
(settingUpdaters as any).gemini_llm_antigravity_fallback_cooldown_hours = (value: any) =>
  invoke("change_gemini_llm_antigravity_fallback_cooldown_setting", { hours: value });
(settingUpdaters as any).gemini_llm_fallback_chain_timeout_minutes = (value: any) =>
  invoke("change_gemini_llm_fallback_chain_timeout_setting", { minutes: value });
(settingUpdaters as any).elevenlabs_stt_no_verbatim = (value: any) =>
  invoke("change_elevenlabs_stt_no_verbatim_setting", { enabled: value });
(settingUpdaters as any).elevenlabs_stt_numbers_as_digits = (value: any) =>
  invoke("change_elevenlabs_stt_numbers_as_digits_setting", { enabled: value });
(settingUpdaters as any).elevenlabs_stt_tag_audio_events = (value: any) =>
  invoke("change_elevenlabs_stt_tag_audio_events_setting", { enabled: value });
(settingUpdaters as any).elevenlabs_stt_zero_retention = (value: any) =>
  invoke("change_elevenlabs_stt_zero_retention_setting", { enabled: value });
(settingUpdaters as any).openai_realtime_whisper_delay = (value: any) =>
  invoke("change_openai_realtime_whisper_delay_setting", { delay: value });
(settingUpdaters as any).openai_realtime_whisper_keywords = (value: any) =>
  invoke("change_openai_realtime_whisper_keywords_setting", {
    keywords: String(value),
  });
(settingUpdaters as any).openai_realtime_whisper_flatten_enabled = (
  value: any,
) =>
  invoke("change_openai_realtime_whisper_flatten_enabled_setting", {
    enabled: Boolean(value),
  });
(settingUpdaters as any).soniox_realtime_fuzzy_correction_enabled = (
  value: any,
) =>
  invoke("change_soniox_realtime_fuzzy_correction_enabled_setting", {
    enabled: value,
  });
(settingUpdaters as any).soniox_realtime_keep_safety_buffer_enabled = (
  value: any,
) =>
  invoke("change_soniox_realtime_keep_safety_buffer_enabled_setting", {
    enabled: value,
  });
(settingUpdaters as any).dictation_stats_enabled = (value: any) =>
  invoke("change_dictation_stats_enabled_setting", { enabled: Boolean(value) });
(settingUpdaters as any).custom_prompt_variables = (value: any) =>
  invoke("change_custom_prompt_variables_setting", { variables: value });

// Fork-specific settings not yet present in generated bindings.
(settingUpdaters as any).recording_auto_stop_enabled = (value: any) =>
  invoke("change_recording_auto_stop_enabled_setting", { enabled: value });
(settingUpdaters as any).pause_media_while_recording = (value: any) =>
  invoke("change_pause_media_while_recording_setting", {
    enabled: Boolean(value),
  });
(settingUpdaters as any).queue_recording_during_processing = (value: any) =>
  invoke("change_queue_recording_during_processing_setting", {
    enabled: Boolean(value),
  });
(settingUpdaters as any).save_cancelled_recordings_in_history = (value: any) =>
  invoke("change_save_cancelled_recordings_in_history_setting", {
    enabled: Boolean(value),
  });
(settingUpdaters as any).file_transcription_chunking_mode = (value: any) =>
  invoke("change_file_transcription_chunking_mode_setting", { mode: value });
(settingUpdaters as any).file_transcription_chunking_max_minutes = (
  value: any,
) =>
  invoke("change_file_transcription_chunking_max_minutes_setting", {
    minutes: Number(value),
  });
(settingUpdaters as any).microphone_input_boost_db = (value: any) =>
  invoke("change_microphone_input_boost_db_setting", {
    db: Number(value),
  });
(settingUpdaters as any).microphone_noise_cancellation_enabled = (value: any) =>
  invoke("change_microphone_noise_cancellation_enabled_setting", {
    enabled: Boolean(value),
  });
(settingUpdaters as any).recording_auto_stop_timeout_seconds = (value: any) =>
  invoke("change_recording_auto_stop_timeout_seconds_setting", {
    seconds: value,
  });
(settingUpdaters as any).whisper_accelerator = (value: any) =>
  commands.changeWhisperAcceleratorSetting(value as any);
(settingUpdaters as any).ort_accelerator = (value: any) =>
  commands.changeOrtAcceleratorSetting(value as any);
(settingUpdaters as any).whisper_gpu_device = (value: any) =>
  commands.changeWhisperGpuDevice(value == null ? null : String(value));
(settingUpdaters as any).recording_auto_stop_paste = (value: any) =>
  invoke("change_recording_auto_stop_paste_setting", { paste: value });
(settingUpdaters as any).recording_silence_auto_stop_enabled = (value: any) =>
  invoke("change_recording_silence_auto_stop_enabled_setting", {
    enabled: Boolean(value),
  });
(settingUpdaters as any).recording_silence_auto_stop_seconds = (value: any) =>
  invoke("change_recording_silence_auto_stop_seconds_setting", {
    seconds: Number(value),
  });
(settingUpdaters as any).recording_spoken_end_word_enabled = (value: any) =>
  invoke("change_recording_spoken_end_word_enabled_setting", {
    enabled: Boolean(value),
  });
(settingUpdaters as any).recording_spoken_end_word_phrases = (value: any) =>
  invoke("change_recording_spoken_end_word_phrases_setting", {
    phrases: value,
  });
(settingUpdaters as any).recording_spoken_end_word_strip = (value: any) =>
  invoke("change_recording_spoken_end_word_strip_setting", {
    strip: Boolean(value),
  });
(settingUpdaters as any).extra_recording_buffer_ms = (value: any) =>
  invoke("change_extra_recording_buffer_setting", {
    valueMs: Math.round(Number(value)),
  });
(settingUpdaters as any).dictation_quick_tap_threshold_ms = (value: any) =>
  invoke("change_dictation_quick_tap_threshold_setting", {
    valueMs: Math.round(Number(value)),
  });
(settingUpdaters as any).airpods_mode = (value: any) =>
  invoke("change_airpods_mode_setting", { enabled: Boolean(value) });
(settingUpdaters as any).lazy_stream_close = (value: any) =>
  invoke("change_lazy_stream_close_setting", { enabled: Boolean(value) });
(settingUpdaters as any).native_region_capture_mode = (value: any) =>
  invoke("change_native_region_capture_mode_setting", { mode: value });
(settingUpdaters as any).beta_cli_post_processing_enabled = (enabled: boolean) =>
  invoke("change_beta_cli_post_processing_enabled_setting", { enabled });
(settingUpdaters as any).beta_voice_commands_enabled = (value: any) =>
  invoke("change_beta_voice_commands_enabled_setting", { enabled: value });
(settingUpdaters as any).beta_notes_enabled = (value: any) =>
  invoke("change_beta_notes_enabled_setting", { enabled: Boolean(value) });
(settingUpdaters as any).voice_button_show_aot_toggle = (value: any) =>
  invoke("change_voice_button_show_aot_toggle_setting", { enabled: value });
(settingUpdaters as any).voice_button_single_click_close = (value: any) =>
  invoke("change_voice_button_single_click_close_setting", { enabled: value });
(settingUpdaters as any).soniox_live_preview_enabled = (value: any) =>
  invoke("change_soniox_live_preview_enabled_setting", { enabled: value });
(settingUpdaters as any).native_streaming_show_interim_longer = (value: any) =>
  invoke("change_native_streaming_show_interim_longer_setting", {
    enabled: value,
  });
(settingUpdaters as any).local_preview_auto_flush_enabled = (
  value: any,
) =>
  invoke("change_local_preview_auto_flush_enabled_setting", {
    enabled: value,
  });
(settingUpdaters as any).local_preview_auto_flush_interval_ms = (
  value: any,
) =>
  invoke("change_local_preview_auto_flush_interval_setting", {
    intervalMs: value,
  });
(settingUpdaters as any).local_preview_auto_flush_overlap_ms = (
  value: any,
) =>
  invoke("change_local_preview_auto_flush_overlap_setting", {
    overlapMs: value,
  });
(settingUpdaters as any).soniox_live_preview_sliding_lm_window_enabled = (
  value: any,
) =>
  invoke("change_soniox_live_preview_sliding_lm_window_enabled_setting", {
    enabled: value,
  });
(settingUpdaters as any).soniox_live_preview_sliding_lm_window_prompt = (
  value: any,
) =>
  invoke("change_soniox_live_preview_sliding_lm_window_prompt_setting", {
    prompt: value,
  });
(settingUpdaters as any).soniox_live_preview_sliding_lm_window_tail_words = (
  value: any,
) =>
  invoke("change_soniox_live_preview_sliding_lm_window_tail_words_setting", {
    tailWords: value,
  });
(settingUpdaters as any).soniox_live_preview_position = (value: any) =>
  invoke("change_soniox_live_preview_position_setting", { position: value });
(settingUpdaters as any).soniox_live_preview_custom_x_px = (value: any) =>
  invoke("change_soniox_live_preview_custom_x_setting", { xPx: value });
(settingUpdaters as any).soniox_live_preview_custom_y_px = (value: any) =>
  invoke("change_soniox_live_preview_custom_y_setting", { yPx: value });
(settingUpdaters as any).soniox_live_preview_cursor_offset_px = (value: any) =>
  invoke("change_soniox_live_preview_cursor_offset_setting", {
    distancePx: value,
  });
(settingUpdaters as any).soniox_live_preview_size = (value: any) =>
  invoke("change_soniox_live_preview_size_setting", { size: value });
(settingUpdaters as any).soniox_live_preview_custom_width_px = (value: any) =>
  invoke("change_soniox_live_preview_custom_width_setting", { widthPx: value });
(settingUpdaters as any).soniox_live_preview_custom_height_px = (value: any) =>
  invoke("change_soniox_live_preview_custom_height_setting", {
    heightPx: value,
  });
(settingUpdaters as any).soniox_live_preview_theme = (value: any) =>
  invoke("change_soniox_live_preview_theme_setting", { theme: value });
(settingUpdaters as any).soniox_live_preview_opacity_percent = (value: any) =>
  invoke("change_soniox_live_preview_opacity_setting", {
    opacityPercent: value,
  });
(settingUpdaters as any).soniox_live_preview_font_color = (value: any) =>
  invoke("change_soniox_live_preview_font_color_setting", { color: value });
(settingUpdaters as any).soniox_live_preview_interim_font_color = (
  value: any,
) =>
  invoke("change_soniox_live_preview_interim_font_color_setting", {
    color: value,
  });
(settingUpdaters as any).soniox_live_preview_accent_color = (value: any) =>
  invoke("change_soniox_live_preview_accent_color_setting", { color: value });
(settingUpdaters as any).soniox_live_preview_interim_opacity_percent = (
  value: any,
) =>
  invoke("change_soniox_live_preview_interim_opacity_setting", {
    opacityPercent: value,
  });
(settingUpdaters as any).soniox_live_preview_close_hotkey = (value: any) =>
  invoke("change_soniox_live_preview_close_hotkey_setting", { hotkey: value });
(settingUpdaters as any).soniox_live_preview_clear_hotkey = (value: any) =>
  invoke("change_soniox_live_preview_clear_hotkey_setting", { hotkey: value });
(settingUpdaters as any).soniox_live_preview_flush_hotkey = (value: any) =>
  invoke("change_soniox_live_preview_flush_hotkey_setting", { hotkey: value });
(settingUpdaters as any).soniox_live_preview_process_hotkey = (value: any) =>
  invoke("change_soniox_live_preview_process_hotkey_setting", {
    hotkey: value,
  });
(settingUpdaters as any).soniox_live_preview_insert_hotkey = (value: any) =>
  invoke("change_soniox_live_preview_insert_hotkey_setting", { hotkey: value });
(settingUpdaters as any).soniox_live_preview_delete_until_dot_or_comma_hotkey =
  (value: any) =>
    invoke(
      "change_soniox_live_preview_delete_until_dot_or_comma_hotkey_setting",
      {
        hotkey: value,
      },
    );
(settingUpdaters as any).soniox_live_preview_delete_until_dot_hotkey = (
  value: any,
) =>
  invoke("change_soniox_live_preview_delete_until_dot_hotkey_setting", {
    hotkey: value,
  });
(settingUpdaters as any).soniox_live_preview_delete_last_word_hotkey = (
  value: any,
) =>
  invoke("change_soniox_live_preview_delete_last_word_hotkey_setting", {
    hotkey: value,
  });
(settingUpdaters as any).soniox_live_preview_show_clear_button = (value: any) =>
  invoke("change_soniox_live_preview_show_clear_button_setting", {
    enabled: value,
  });
(settingUpdaters as any).soniox_live_preview_show_flush_button = (value: any) =>
  invoke("change_soniox_live_preview_show_flush_button_setting", {
    enabled: value,
  });
(settingUpdaters as any).soniox_live_preview_show_process_button = (
  value: any,
) =>
  invoke("change_soniox_live_preview_show_process_button_setting", {
    enabled: value,
  });
(settingUpdaters as any).soniox_live_preview_show_insert_button = (
  value: any,
) =>
  invoke("change_soniox_live_preview_show_insert_button_setting", {
    enabled: value,
  });
(
  settingUpdaters as any
).soniox_live_preview_show_delete_until_dot_or_comma_button = (value: any) =>
  invoke(
    "change_soniox_live_preview_show_delete_until_dot_or_comma_button_setting",
    {
      enabled: value,
    },
  );
(settingUpdaters as any).soniox_live_preview_show_delete_until_dot_button = (
  value: any,
) =>
  invoke("change_soniox_live_preview_show_delete_until_dot_button_setting", {
    enabled: value,
  });
(settingUpdaters as any).soniox_live_preview_show_delete_last_word_button = (
  value: any,
) =>
  invoke("change_soniox_live_preview_show_delete_last_word_button_setting", {
    enabled: value,
  });
(settingUpdaters as any).soniox_live_preview_ctrl_backspace_delete_last_word = (
  value: any,
) =>
  invoke("change_soniox_live_preview_ctrl_backspace_delete_last_word_setting", {
    enabled: value,
  });
(settingUpdaters as any).soniox_live_preview_backspace_delete_last_char = (
  value: any,
) =>
  invoke("change_soniox_live_preview_backspace_delete_last_char_setting", {
    enabled: value,
  });
(settingUpdaters as any).recording_overlay_custom_enabled = (value: any) =>
  invoke("change_recording_overlay_custom_enabled_setting", {
    enabled: value,
  });
(settingUpdaters as any).recording_overlay_show_drag_grip = (value: any) =>
  invoke("change_recording_overlay_show_drag_grip_setting", {
    enabled: value,
  });
(settingUpdaters as any).recording_overlay_entrance_animation = (value: any) =>
  commands.changeRecordingOverlayEntranceAnimationSetting(String(value));
(settingUpdaters as any).recording_overlay_exit_animation = (value: any) =>
  commands.changeRecordingOverlayExitAnimationSetting(String(value));
(settingUpdaters as any).recording_overlay_theme = (value: any) =>
  commands.changeRecordingOverlayThemeSetting(String(value));
(settingUpdaters as any).recording_overlay_background_mode = (value: any) =>
  commands.changeRecordingOverlayBackgroundModeSetting(String(value));
(settingUpdaters as any).recording_overlay_material_mode = (value: any) =>
  commands.changeRecordingOverlayMaterialModeSetting(String(value));
(settingUpdaters as any).recording_overlay_centerpiece_mode = (value: any) =>
  commands.changeRecordingOverlayCenterpieceModeSetting(String(value));
(settingUpdaters as any).recording_overlay_animated_border_mode = (
  value: any,
) => commands.changeRecordingOverlayAnimatedBorderModeSetting(String(value));
(settingUpdaters as any).recording_overlay_show_status_icon = (value: any) =>
  commands.changeRecordingOverlayShowStatusIconSetting(Boolean(value));
(settingUpdaters as any).recording_overlay_status_icon_style = (value: any) =>
  invoke("change_recording_overlay_status_icon_style_setting", {
    style: String(value),
  });
(settingUpdaters as any).recording_overlay_show_cancel_button = (value: any) =>
  invoke("change_recording_overlay_show_cancel_button_setting", {
    enabled: Boolean(value),
  });
(settingUpdaters as any).recording_overlay_cancel_button_invisible = (value: any) =>
  invoke("change_recording_overlay_cancel_button_invisible_setting", {
    enabled: Boolean(value),
  });
(settingUpdaters as any).recording_overlay_bar_count = (value: any) =>
  commands.changeRecordingOverlayBarCountSetting(Number(value));
(settingUpdaters as any).recording_overlay_width_px = (value: any) =>
  invoke("change_recording_overlay_width_setting", {
    widthPx: Number(value),
  });
(settingUpdaters as any).recording_overlay_bar_width_px = (value: any) =>
  commands.changeRecordingOverlayBarWidthSetting(Number(value));
(settingUpdaters as any).recording_overlay_bar_style = (value: any) =>
  commands.changeRecordingOverlayBarStyleSetting(String(value));
(settingUpdaters as any).recording_overlay_accent_color = (value: any) =>
  commands.changeRecordingOverlayAccentColorSetting(String(value));
(settingUpdaters as any).recording_overlay_status_icon_color = (value: any) =>
  invoke("change_recording_overlay_status_icon_color_setting", {
    color: String(value),
  });
(settingUpdaters as any).recording_overlay_cancel_icon_color = (value: any) =>
  invoke("change_recording_overlay_cancel_icon_color_setting", {
    color: String(value),
  });
(settingUpdaters as any).recording_overlay_surface_base_color = (value: any) =>
  invoke("change_recording_overlay_surface_base_color_setting", {
    color: String(value),
  });
(settingUpdaters as any).recording_overlay_body_background_color = (
  value: any,
) =>
  invoke("change_recording_overlay_body_background_color_setting", {
    color: String(value),
  });
(settingUpdaters as any).recording_overlay_audio_reactive_scale = (
  value: any,
) => commands.changeRecordingOverlayAudioReactiveScaleSetting(Boolean(value));
(settingUpdaters as any).recording_overlay_audio_reactive_scale_max_percent = (
  value: any,
) =>
  commands.changeRecordingOverlayAudioReactiveScaleMaxPercentSetting(
    Number(value),
  );
(settingUpdaters as any).recording_overlay_voice_sensitivity_percent = (
  value: any,
) =>
  invoke("change_recording_overlay_voice_sensitivity_percent_setting", {
    value: Number(value),
  });
(settingUpdaters as any).recording_overlay_animation_softness_percent = (
  value: any,
) =>
  commands.changeRecordingOverlayAnimationSoftnessPercentSetting(Number(value));
(settingUpdaters as any).recording_overlay_depth_parallax_percent = (
  value: any,
) => commands.changeRecordingOverlayDepthParallaxPercentSetting(Number(value));
(settingUpdaters as any).recording_overlay_opacity_percent = (value: any) =>
  commands.changeRecordingOverlayOpacityPercentSetting(Number(value));
(settingUpdaters as any).recording_overlay_silence_fade = (value: any) =>
  commands.changeRecordingOverlaySilenceFadeSetting(Boolean(value));
(settingUpdaters as any).recording_overlay_silence_opacity_percent = (
  value: any,
) => commands.changeRecordingOverlaySilenceOpacityPercentSetting(Number(value));
(settingUpdaters as any).recording_overlay_decapitalize_indicator_mode = (
  value: any,
) =>
  invoke("change_recording_overlay_decapitalize_indicator_mode_setting", {
    mode: String(value),
  });
(settingUpdaters as any).recording_overlay_decapitalize_indicator_custom_text =
  (value: any) =>
    invoke(
      "change_recording_overlay_decapitalize_indicator_custom_text_setting",
      {
        text: String(value),
      },
    );
(settingUpdaters as any).recording_overlay_decapitalize_indicator_font_family =
  (value: any) =>
    invoke(
      "change_recording_overlay_decapitalize_indicator_font_family_setting",
      {
        fontFamily: String(value),
      },
    );
(settingUpdaters as any).recording_overlay_decapitalize_indicator_font_size_px =
  (value: any) =>
    invoke(
      "change_recording_overlay_decapitalize_indicator_font_size_setting",
      {
        sizePx: Number(value),
      },
    );
(settingUpdaters as any).recording_overlay_decapitalize_indicator_color = (
  value: any,
) =>
  invoke("change_recording_overlay_decapitalize_indicator_color_setting", {
    color: String(value),
  });
(settingUpdaters as any).auto_position_allow_reserved_areas = (value: any) =>
  invoke("change_auto_position_allow_reserved_areas_setting", {
    enabled: value,
  });
(settingUpdaters as any).soniox_live_preview_show_drag_grip = (value: any) =>
  invoke("change_soniox_live_preview_show_drag_grip_setting", {
    enabled: value,
  });

// Extended Thinking / Reasoning settings
(settingUpdaters as any).post_process_reasoning_enabled = (value: any) =>
  invoke("change_post_process_reasoning_enabled_setting", { enabled: value });
(settingUpdaters as any).post_process_connection_warmup = (value: any) =>
  invoke("change_post_process_connection_warmup_setting", { enabled: value });
(settingUpdaters as any).post_process_skip_short_enabled = (value: any) =>
  invoke("change_post_process_skip_short_enabled_setting", {
    enabled: Boolean(value),
  });
(settingUpdaters as any).post_process_skip_short_min_words = (value: any) =>
  invoke("change_post_process_skip_short_min_words_setting", {
    minWords: Math.round(Number(value)),
  });
(settingUpdaters as any).post_process_reasoning_budget = (value: any) =>
  invoke("change_post_process_reasoning_budget_setting", { budget: value });
(settingUpdaters as any).ai_replace_reasoning_enabled = (value: any) =>
  invoke("change_ai_replace_reasoning_enabled_setting", { enabled: value });
(settingUpdaters as any).ai_replace_reasoning_budget = (value: any) =>
  invoke("change_ai_replace_reasoning_budget_setting", { budget: value });
(settingUpdaters as any).voice_command_reasoning_enabled = (value: any) =>
  invoke("change_voice_command_reasoning_enabled_setting", { enabled: value });
(settingUpdaters as any).voice_command_reasoning_budget = (value: any) =>
  invoke("change_voice_command_reasoning_budget_setting", { budget: value });

// Voice Command Center settings
(settingUpdaters as any).voice_command_enabled = (value: any) =>
  invoke("change_voice_command_enabled_setting", { enabled: value });
(settingUpdaters as any).voice_command_llm_fallback = (value: any) =>
  invoke("change_voice_command_llm_fallback_setting", { enabled: value });
(settingUpdaters as any).voice_command_system_prompt = (value: any) =>
  invoke("change_voice_command_system_prompt_setting", { prompt: value });
(settingUpdaters as any).voice_command_template = (value: any) =>
  invoke("change_voice_command_template_setting", { template: value });
(settingUpdaters as any).voice_command_keep_window_open = (value: any) =>
  invoke("change_voice_command_keep_window_open_setting", { enabled: value });
(settingUpdaters as any).voice_command_auto_run = (value: any) =>
  invoke("change_voice_command_auto_run_setting", { enabled: value });
(settingUpdaters as any).voice_command_auto_run_seconds = (value: any) =>
  invoke("change_voice_command_auto_run_seconds_setting", { seconds: value });
(settingUpdaters as any).voice_command_default_threshold = (value: any) =>
  invoke("change_voice_command_default_threshold_setting", {
    threshold: value,
  });
(settingUpdaters as any).voice_command_use_levenshtein = (value: any) =>
  invoke("change_voice_command_use_levenshtein_setting", { enabled: value });
(settingUpdaters as any).voice_command_levenshtein_threshold = (value: any) =>
  invoke("change_voice_command_levenshtein_threshold_setting", {
    threshold: value,
  });
(settingUpdaters as any).voice_command_use_phonetic = (value: any) =>
  invoke("change_voice_command_use_phonetic_setting", { enabled: value });
(settingUpdaters as any).voice_command_phonetic_boost = (value: any) =>
  invoke("change_voice_command_phonetic_boost_setting", { boost: value });
(settingUpdaters as any).voice_command_word_similarity_threshold = (
  value: any,
) =>
  invoke("change_voice_command_word_similarity_threshold_setting", {
    threshold: value,
  });
(settingUpdaters as any).voice_command_min_phrase_completeness = (value: any) =>
  invoke("change_voice_command_min_phrase_completeness_setting", {
    completeness: value,
  });
(settingUpdaters as any).voice_command_defaults = (value: any) =>
  commands.changeVoiceCommandDefaultsSetting(value);
(settingUpdaters as any).voice_commands = (value: any) =>
  invoke("change_voice_commands_setting", { commands: value });

// Transcription Profiles settings
(settingUpdaters as any).active_profile_id = (value: any) =>
  invoke("set_active_profile", { id: value });
(settingUpdaters as any).profile_switch_overlay_enabled = (value: any) =>
  invoke("change_profile_switch_overlay_enabled_setting", { enabled: value });
(settingUpdaters as any).automatic_app_profiles_enabled = (value: any) =>
  commands.changeAutomaticAppProfilesEnabledSetting(Boolean(value));
(settingUpdaters as any).recording_overlay_show_app = (value: any) =>
  commands.changeRecordingOverlayShowAppSetting(Boolean(value));
(settingUpdaters as any).diarization_speaker_name_profiles = (value: any) =>
  commands.changeDiarizationSpeakerNameProfilesSetting(value);
(settingUpdaters as any).preview_output_only_enabled = (value: any) =>
  invoke("change_preview_output_only_enabled_setting", { enabled: value });

// Clipboard / Paste settings
(settingUpdaters as any).convert_lf_to_crlf = (value: any) =>
  invoke("change_convert_lf_to_crlf_setting", { enabled: value });

// Text Replacement settings
(settingUpdaters as any).text_replacements_enabled = (value: any) =>
  invoke("change_text_replacements_enabled_setting", { enabled: value });
(settingUpdaters as any).text_replacements = (value: any) =>
  invoke("change_text_replacements_setting", { replacements: value });
(settingUpdaters as any).text_replacements_before_llm = (value: any) =>
  invoke("change_text_replacements_before_llm_setting", { enabled: value });
(settingUpdaters as any).filler_word_filter_enabled = (value: any) =>
  commands.changeFillerWordFilterEnabledSetting(value as boolean);
(settingUpdaters as any).zero_width_filter_enabled = (value: any) =>
  commands.changeZeroWidthFilterEnabledSetting(value as boolean);
(settingUpdaters as any).text_replacement_decapitalize_after_edit_key_enabled =
  (value: any) =>
    invoke(
      "change_text_replacement_decapitalize_after_edit_key_enabled_setting",
      { enabled: value },
    );
(settingUpdaters as any).text_replacement_decapitalize_after_edit_key = (
  value: any,
) =>
  invoke("change_text_replacement_decapitalize_after_edit_key_setting", {
    key: value,
  });
(
  settingUpdaters as any
).text_replacement_decapitalize_after_edit_secondary_key_enabled = (
  value: any,
) =>
  invoke(
    "change_text_replacement_decapitalize_after_edit_secondary_key_enabled_setting",
    { enabled: value },
  );
(
  settingUpdaters as any
).text_replacement_decapitalize_after_edit_secondary_key = (value: any) =>
  invoke(
    "change_text_replacement_decapitalize_after_edit_secondary_key_setting",
    { key: value },
  );
(settingUpdaters as any).text_replacement_decapitalize_timeout_ms = (
  value: any,
) =>
  invoke("change_text_replacement_decapitalize_timeout_ms_setting", {
    timeoutMs: value,
  });
(
  settingUpdaters as any
).text_replacement_decapitalize_standard_post_recording_monitor_ms = (
  value: any,
) =>
  invoke(
    "change_text_replacement_decapitalize_standard_post_recording_monitor_ms_setting",
    { timeoutMs: value },
  );
(settingUpdaters as any).output_whitespace_leading_mode = (value: any) =>
  commands.changeOutputWhitespaceLeadingModeSetting(value);
(settingUpdaters as any).output_whitespace_trailing_mode = (value: any) =>
  commands.changeOutputWhitespaceTrailingModeSetting(value);
(settingUpdaters as any).smart_spacing_enabled = (value: any) =>
  invoke("change_smart_spacing_enabled_setting", { enabled: value });
(settingUpdaters as any).smart_spacing_fix_case = (value: any) =>
  invoke("change_smart_spacing_fix_case_setting", { enabled: value });
(settingUpdaters as any).smart_spacing_join_sentences = (value: any) =>
  invoke("change_smart_spacing_join_sentences_setting", { enabled: value });
(settingUpdaters as any).custom_words_ngram_enabled = (value: any) =>
  invoke("change_custom_words_ngram_enabled_setting", { enabled: value });

// UI State settings
(settingUpdaters as any).sidebar_pinned = (value: any) =>
  invoke("change_sidebar_pinned_setting", { pinned: value });
(settingUpdaters as any).sidebar_width = (value: any) =>
  invoke("change_sidebar_width_setting", { width: value });
(settingUpdaters as any).selected_microphone_auto_switch_enabled = (
  value: any,
) =>
  invoke("change_selected_microphone_auto_switch_enabled_setting", {
    enabled: value,
  });
(settingUpdaters as any).selected_microphone_name_pattern = (value: any) =>
  invoke("change_selected_microphone_name_pattern_setting", {
    pattern: value,
  });

export const useSettingsStore = create<SettingsStore>()(
  subscribeWithSelector((set, get) => ({
    settings: null,
    defaultSettings: null,
    isLoading: true,
    isUpdating: {},
    audioDevices: [],
    outputDevices: [],
    customSounds: { start: false, stop: false },
    postProcessModelOptions: {},

    // Internal setters
    setSettings: (settings) => set({ settings }),
    setDefaultSettings: (defaultSettings) => set({ defaultSettings }),
    setLoading: (isLoading) => set({ isLoading }),
    setUpdating: (key, updating) =>
      set((state) => ({
        isUpdating: { ...state.isUpdating, [key]: updating },
      })),
    setAudioDevices: (audioDevices) => set({ audioDevices }),
    setOutputDevices: (outputDevices) => set({ outputDevices }),
    setCustomSounds: (customSounds) => set({ customSounds }),

    // Getters
    getSetting: (key) => get().settings?.[key],
    isUpdatingKey: (key) => get().isUpdating[key] || false,

    // Load settings from store
    refreshSettings: async () => {
      try {
        // A refresh inside a Remote STT save used to replace optimistic
        // edits still waiting behind it. Read after writes, and retry if
        // another edit was queued while the snapshot was in flight.
        let result;
        let readId;
        for (;;) {
          const queue = settingsPersistenceQueue;
          await queue;
          if (queue !== settingsPersistenceQueue) continue;
          readId = ++settingsReadId;
          result = await commands.getAppSettings();
          if (readId < lastAppliedSettingsRead) return;
          if (queue === settingsPersistenceQueue) break;
        }
        if (result.status === "ok") {
          lastAppliedSettingsRead = readId;
          const settings = result.data;
          const normalizedSettings: Settings = {
            ...settings,
            always_on_microphone: settings.always_on_microphone ?? false,
            selected_microphone: settings.selected_microphone ?? "Default",
            selected_channel: settings.selected_channel ?? null,
            selected_microphone_auto_switch_enabled:
              (settings as any).selected_microphone_auto_switch_enabled ??
              false,
            selected_microphone_name_pattern:
              (settings as any).selected_microphone_name_pattern ?? "",
            clamshell_microphone: settings.clamshell_microphone ?? "Default",
            live_sound_microphone: settings.live_sound_microphone ?? "Default",
            selected_output_device:
              settings.selected_output_device ?? "Default",
            model_unload_timeout: normalizeModelUnloadTimeout(
              settings.model_unload_timeout as string | undefined,
            ),
            recording_retention_period: normalizeRecordingRetentionPeriod(
              settings.recording_retention_period as string | undefined,
            ),
          };
          set({ settings: normalizedSettings, isLoading: false });
        } else {
          console.error("Failed to load settings:", result.error);
          set({ isLoading: false });
        }
      } catch (error) {
        console.error("Failed to load settings:", error);
        set({ isLoading: false });
      }
    },

    // Load audio devices
    refreshAudioDevices: async () => {
      try {
        const result = await commands.getAvailableMicrophones();
        if (result.status === "ok") {
          const devicesWithDefault = [
            DEFAULT_AUDIO_DEVICE,
            ...result.data.filter(
              (d) => d.name !== "Default" && d.name !== "default",
            ),
          ];
          set({ audioDevices: devicesWithDefault });
        } else {
          set({ audioDevices: [DEFAULT_AUDIO_DEVICE] });
        }
      } catch (error) {
        console.error("Failed to load audio devices:", error);
        set({ audioDevices: [DEFAULT_AUDIO_DEVICE] });
      }
    },

    // Load output devices
    refreshOutputDevices: async () => {
      try {
        const result = await commands.getAvailableOutputDevices();
        if (result.status === "ok") {
          const devicesWithDefault = [
            DEFAULT_AUDIO_DEVICE,
            ...result.data.filter(
              (d) => d.name !== "Default" && d.name !== "default",
            ),
          ];
          set({ outputDevices: devicesWithDefault });
        } else {
          set({ outputDevices: [DEFAULT_AUDIO_DEVICE] });
        }
      } catch (error) {
        console.error("Failed to load output devices:", error);
        set({ outputDevices: [DEFAULT_AUDIO_DEVICE] });
      }
    },

    updateMicrophoneInputBoostForDevice: async (
      deviceName: string,
      db: number,
    ) => {
      const { setUpdating } = get();
      const deviceKey = microphoneInputBoostDeviceKey(deviceName);
      const updateKey = `microphone_input_boost_db_by_device:${deviceKey}`;
      const sanitized = Number.isFinite(db)
        ? Math.max(0, Math.min(MAX_MICROPHONE_INPUT_BOOST_DB, db))
        : 0;
      const originalSettings = get().settings;
      const originalLegacyBoost = Number(
        ((originalSettings as any)?.microphone_input_boost_db ?? 0) as number,
      );
      const originalBoostMap = {
        ...(((originalSettings as any)?.microphone_input_boost_db_by_device ??
          {}) as Record<string, number>),
      };

      setUpdating(updateKey, true);

      try {
        set((state) => {
          if (!state.settings) {
            return state;
          }

          const nextBoostMap = {
            ...(((state.settings as any)?.microphone_input_boost_db_by_device ??
              {}) as Record<string, number>),
          };

          if (sanitized <= 0) {
            delete nextBoostMap[deviceKey];
          } else {
            nextBoostMap[deviceKey] = sanitized;
          }

          return {
            settings: {
              ...state.settings,
              microphone_input_boost_db: 0,
              microphone_input_boost_db_by_device: nextBoostMap,
            } as any,
          };
        });

        await invoke("change_microphone_input_boost_for_device_setting", {
          deviceName,
          db: sanitized,
        });
      } catch (error) {
        console.error(
          `Failed to update microphone input boost for ${deviceName}:`,
          error,
        );
        set((state) => ({
          settings: state.settings
            ? ({
                ...state.settings,
                microphone_input_boost_db: originalLegacyBoost,
                microphone_input_boost_db_by_device: originalBoostMap,
              } as any)
            : state.settings,
        }));
      } finally {
        setUpdating(updateKey, false);
      }
    },

    // Play a test sound
    playTestSound: async (soundType: "start" | "stop") => {
      try {
        await commands.playTestSound(soundType);
      } catch (error) {
        console.error(`Failed to play test sound (${soundType}):`, error);
      }
    },

    checkCustomSounds: async () => {
      try {
        const sounds = await commands.checkCustomSounds();
        get().setCustomSounds(sounds);
      } catch (error) {
        console.error("Failed to check custom sounds:", error);
      }
    },

    // Update a specific setting
    updateSetting: async <K extends keyof Settings>(
      key: K,
      value: Settings[K],
      options?: { throwOnError?: boolean },
    ) => {
      const updateKey = String(key);
      const needsValidation = key === "microphone_noise_cancellation_method";
      if (needsValidation && get().isUpdating[updateKey]) return;
      if (get().isUpdating.recording_overlay_appearance && (
        updateKey === "recording_overlay_custom_enabled" ||
        RECORDING_OVERLAY_STYLE_SETTING_ENTRIES(DEFAULT_RECORDING_OVERLAY_STYLE_CONFIG)
          .some(([appearanceKey]) => appearanceKey === updateKey)
      )) {
        if (options?.throwOnError) {
          throw new Error("Wait for the overlay appearance update to finish.");
        }
        return;
      }
      const { setUpdating } = get();
      const originalValue = get().settings?.[key];
      const updatesActiveProfilePostProcessing = key === "post_process_enabled";
      const targetProfileId = get().settings?.active_profile_id || "default";
      const originalActiveProfilePostProcessing =
        updatesActiveProfilePostProcessing
          ? getActiveProfilePostProcessingEnabled(get().settings)
          : false;
      const optimisticUpdateKey = updatesActiveProfilePostProcessing
        ? `profile-post-process:${targetProfileId}`
        : `setting:${String(key)}`;
      const optimisticUpdateToken = beginOptimisticSettingUpdate(
        optimisticUpdateKey,
        updatesActiveProfilePostProcessing ? originalActiveProfilePostProcessing : originalValue,
      );
      let optimisticUpdateFinished = false;

      setUpdating(updateKey, true);

      try {
        if (needsValidation && value === "dpdfnet4") {
          await invoke<void>("prepare_microphone_dpdfnet4_model");
        }
        if (!needsValidation) {
          set((state) => ({
            settings: state.settings
              ? updatesActiveProfilePostProcessing
                ? withActiveProfilePostProcessingEnabled(
                    state.settings,
                    Boolean(value),
                    targetProfileId,
                  )
                : { ...state.settings, [key]: value }
              : null,
          }));
        }

        const updater = settingUpdaters[key];
        if (updater) {
          const result = await persistSettingInOrder(() =>
            updatesActiveProfilePostProcessing
              ? invoke("change_post_process_enabled_setting", {
                  enabled: Boolean(value),
                  profileId: targetProfileId,
                })
              : updater(value),
          );
          if (
            result &&
            typeof result === "object" &&
            "status" in result &&
            (result as any).status === "error"
          ) {
            throw new Error(String((result as any).error));
          }
          finishOptimisticSettingUpdate(optimisticUpdateKey, optimisticUpdateToken, true, value);
          optimisticUpdateFinished = true;
          if (String(key) === "beta_cli_post_processing_enabled") await get().refreshSettings();
          if (needsValidation) {
            set((state) => ({
              settings: state.settings ? { ...state.settings, [key]: value } : null,
            }));
          }
        } else if (key !== "bindings" && key !== "selected_model") {
          const error = new Error(
            `No persistence handler for setting: ${String(key)}`,
          );
          toast.error(error.message);
          throw error;
        } else {
          finishOptimisticSettingUpdate(optimisticUpdateKey, optimisticUpdateToken, true, value);
          optimisticUpdateFinished = true;
        }
      } catch (error) {
        console.error(`Failed to update setting ${String(key)}:`, error);
        if (key === "vad_backend") {
          toast.error(String(error));
        } else if (!options?.throwOnError && SETTINGS_WITH_SAVE_ERROR_TOAST.has(updateKey)) {
          toast.error(error instanceof Error ? error.message : String(error));
        }
        const rollback = optimisticUpdateFinished
          ? { shouldRollback: false, value: undefined }
          : finishOptimisticSettingUpdate(optimisticUpdateKey, optimisticUpdateToken, false, undefined);
        set((state) => {
          if (!state.settings || needsValidation) return state;

          if (updatesActiveProfilePostProcessing) {
            if (!rollback.shouldRollback) return state;
            if (targetProfileId !== "default" && !state.settings.transcription_profiles?.some(
              (profile) => profile.id === targetProfileId,
            )) return state;
            return getActiveProfilePostProcessingEnabled({
              ...state.settings, active_profile_id: targetProfileId,
            }) ===
              Boolean(value)
              ? {
                  settings: withActiveProfilePostProcessingEnabled(
                    state.settings,
                    Boolean(rollback.value),
                    targetProfileId,
                  ),
                }
              : state;
          }

          return rollback.shouldRollback && Object.is(state.settings[key], value)
            ? { settings: { ...state.settings, [key]: rollback.value as Settings[K] } }
            : state;
        });
        if (options?.throwOnError) {
          throw error;
        }
      } finally {
        setUpdating(updateKey, false);
      }
    },

    applyRecordingOverlayStyle: async (config) => {
      if (get().isUpdating.recording_overlay_appearance) {
        throw new Error("An overlay appearance update is already in progress.");
      }
      const entries = RECORDING_OVERLAY_STYLE_SETTING_ENTRIES(config);
      const { setUpdating } = get();
      setUpdating("recording_overlay_appearance", true);
      try {
        const saved = await persistSettingInOrder(() => invoke<Settings>(
          "apply_recording_overlay_appearance",
          { appearance: Object.fromEntries(entries) },
        ));
        set((state) => {
          if (!state.settings) return state;
          const appearance = Object.fromEntries(entries.map(([key]) => [
            key, saved[key as keyof Settings],
          ]));
          return { settings: { ...state.settings, ...appearance } };
        });
      } finally {
        setUpdating("recording_overlay_appearance", false);
      }
    },

    saveRecordingOverlayUserPreset: async (name) => {
      const { setUpdating } = get();
      setUpdating("recording_overlay_user_presets", true);
      try {
        // Queued after pending appearance writes, so the snapshot includes them.
        const saved = await persistSettingInOrder(() => invoke<Settings>(
          "save_recording_overlay_user_preset",
          { name },
        ));
        set((state) => state.settings ? {
          settings: {
            ...state.settings,
            recording_overlay_user_presets: saved.recording_overlay_user_presets,
          },
        } : state);
      } finally {
        setUpdating("recording_overlay_user_presets", false);
      }
    },

    deleteRecordingOverlayUserPreset: async (id) => {
      const { setUpdating } = get();
      setUpdating("recording_overlay_user_presets", true);
      try {
        const saved = await persistSettingInOrder(() => invoke<Settings>(
          "delete_recording_overlay_user_preset",
          { id },
        ));
        set((state) => state.settings ? {
          settings: {
            ...state.settings,
            recording_overlay_user_presets: saved.recording_overlay_user_presets,
          },
        } : state);
      } finally {
        setUpdating("recording_overlay_user_presets", false);
      }
    },

    // Reset a setting to its default value
    resetSetting: async (key) => {
      const { defaultSettings } = get();
      if (defaultSettings) {
        const defaultValue = defaultSettings[key];
        if (defaultValue !== undefined) {
          await get().updateSetting(key, defaultValue as any);
        }
      }
    },

    // Update a specific binding
    updateBinding: async (id, binding) => {
      const { settings, setUpdating } = get();
      const updateKey = `binding_${id}`;
      const originalBinding = settings?.bindings?.[id]?.current_binding;

      setUpdating(updateKey, true);

      try {
        // Optimistic update
        set((state) => ({
          settings: state.settings
            ? {
                ...state.settings,
                bindings: {
                  ...state.settings.bindings,
                  [id]: {
                    ...state.settings.bindings[id]!,
                    current_binding: binding,
                  },
                },
              }
            : null,
        }));

        const result = await commands.changeBinding(id, binding);

        // Check if the command executed successfully
        if (result.status === "error") {
          throw new Error(result.error);
        }

        // Check if the binding change was successful
        if (!result.data.success) {
          throw new Error(result.data.error || "Failed to update binding");
        }
      } catch (error) {
        console.error(`Failed to update binding ${id}:`, error);

        // Rollback on error
        if (originalBinding !== undefined && get().settings) {
          set((state) => ({
            settings: state.settings
              ? {
                  ...state.settings,
                  bindings: {
                    ...state.settings.bindings,
                    [id]: {
                      ...state.settings.bindings[id]!,
                      current_binding: originalBinding,
                    },
                  },
                }
              : null,
          }));
        }

        // Re-throw to let the caller know it failed
        throw error;
      } finally {
        setUpdating(updateKey, false);
      }
    },

    // Reset a specific binding
    resetBinding: async (id) => {
      const { setUpdating, refreshSettings } = get();
      const updateKey = `binding_${id}`;

      setUpdating(updateKey, true);

      try {
        const result = await commands.resetBinding(id);
        if (result.status === "error") throw new Error(result.error);
        if (!result.data.success) throw new Error(result.data.error ?? "Reset failed");
        await refreshSettings();
      } catch (error) {
        throw error;
      } finally {
        setUpdating(updateKey, false);
      }
    },

    setPostProcessProvider: async (providerId) => {
      const {
        settings,
        setUpdating,
        refreshSettings,
        setPostProcessModelOptions,
      } = get();
      const updateKey = "post_process_provider_id";
      const previousId = settings?.post_process_provider_id ?? null;

      setUpdating(updateKey, true);

      if (settings && !providerId.startsWith("cli_")) {
        set((state) => ({
          settings: state.settings
            ? { ...state.settings, post_process_provider_id: providerId }
            : null,
        }));
      }

      // Clear cached model options for the new provider so the dropdown
      // doesn't show stale models from a previous fetch or base_url.
      setPostProcessModelOptions(providerId, null);

      try {
        const result = await commands.setPostProcessProvider(providerId);
        if (result.status === "error") throw new Error(result.error);
        await refreshSettings();
      } catch (error) {
        console.error("Failed to set post-process provider:", error);
        if (previousId !== null) {
          set((state) => ({
            settings: state.settings
              ? { ...state.settings, post_process_provider_id: previousId }
              : null,
          }));
        }
        throw error;
      } finally {
        setUpdating(updateKey, false);
      }
    },

    setTranscriptionProvider: async (providerId) => {
      // A provider change is an explicit user choice and must not be
      // overwritten by a model download that finishes a moment later.
      invalidateModelDownloadActivationIntent();
      await get().updateSetting(
        "transcription_provider",
        providerId as Settings["transcription_provider"],
        { throwOnError: true },
      );
    },

    // Generic updater for post-processing provider settings
    updatePostProcessSetting: async (
      settingType: "base_url" | "api_key" | "model",
      providerId: string,
      value: string,
    ) => {
      const { setUpdating, refreshSettings } = get();
      const updateKey = `post_process_${settingType}:${providerId}`;

      setUpdating(updateKey, true);

      try {
        let result;
        if (settingType === "base_url") {
          result = await commands.changePostProcessBaseUrlSetting(providerId, value);
        } else if (settingType === "api_key") {
          result = await commands.changePostProcessApiKeySetting(providerId, value);
        } else {
          result = await commands.changePostProcessModelSetting(providerId, value);
        }
        if (result.status === "error") throw new Error(result.error);
        // Clear cached models when API key changes - user should click refresh after
        if (settingType === "api_key") get().setPostProcessModelOptions(providerId, null);
        await refreshSettings();
      } catch (error) {
        console.error(
          `Failed to update post-process ${settingType.replace("_", " ")}:`,
          error,
        );
        throw error;
      } finally {
        setUpdating(updateKey, false);
      }
    },

    updatePostProcessBaseUrl: async (providerId, baseUrl) => {
      const { setUpdating, refreshSettings } = get();
      const updateKey = `post_process_base_url:${providerId}`;

      setUpdating(updateKey, true);

      try {
        // Persist the new base URL first.
        const urlResult = await commands.changePostProcessBaseUrlSetting(
          providerId,
          baseUrl,
        );
        if (urlResult.status === "error") {
          console.error("Failed to persist base URL:", urlResult.error);
          throw new Error(urlResult.error);
        }

        // Reset the stored model since the previous value is almost certainly
        // invalid for the new endpoint (e.g. switching Custom from Groq to
        // Cerebras). Only proceed if the reset succeeds.
        const modelResult = await commands.changePostProcessModelSetting(
          providerId,
          "",
        );
        if (modelResult.status === "error") {
          console.error("Failed to reset model setting:", modelResult.error);
          throw new Error(modelResult.error);
        }

        // Clear cached model options only after both backend writes succeed.
        get().setPostProcessModelOptions(providerId, null);

        // Single refresh after both backend writes.
        await refreshSettings();
      } catch (error) {
        console.error("Failed to update post-process base URL:", error);
        throw error;
      } finally {
        setUpdating(updateKey, false);
      }
    },

    updatePostProcessApiKey: async (providerId, apiKey) => {
      return get().updatePostProcessSetting("api_key", providerId, apiKey);
    },

    updatePostProcessModel: async (providerId, model) => {
      return get().updatePostProcessSetting("model", providerId, model);
    },

    fetchPostProcessModels: async (providerId) => {
      const updateKey = `post_process_models_fetch:${providerId}`;
      const { setUpdating, setPostProcessModelOptions } = get();

      setUpdating(updateKey, true);

      try {
        // Call Tauri backend command instead of fetch
        const result = await commands.fetchPostProcessModels(providerId);
        if (result.status === "ok") {
          setPostProcessModelOptions(providerId, result.data);
          return result.data;
        } else {
          console.error("Failed to fetch models:", result.error);
          return [];
        }
      } catch (error) {
        console.error("Failed to fetch models:", error);
        // Don't cache empty array on error - let user retry
        return [];
      } finally {
        setUpdating(updateKey, false);
      }
    },

    setPostProcessModelOptions: (providerId, models) =>
      set((state) => {
        const options = { ...state.postProcessModelOptions };
        if (models === null) delete options[providerId];
        else options[providerId] = models;
        return { postProcessModelOptions: options };
      }),

    fetchLlmModels: async (
      feature: "post_processing" | "ai_replace" | "voice_command",
    ) => {
      const { setUpdating, setPostProcessModelOptions, settings } = get();

      // Get the effective provider ID for this feature
      const effectiveProviderId =
        feature === "ai_replace"
          ? settings?.ai_replace_provider_id ||
            settings?.post_process_provider_id ||
            "openai"
          : feature === "voice_command"
            ? settings?.voice_command_provider_id ||
              settings?.post_process_provider_id ||
              "openai"
            : settings?.post_process_provider_id || "openai";

      const updateKey = `llm_models_fetch:${feature}:${effectiveProviderId}`;

      setUpdating(updateKey, true);

      try {
        const result = await commands.fetchLlmModels(feature);
        if (result.status === "ok") {
          // Store models under the effective provider ID for this feature
          setPostProcessModelOptions(effectiveProviderId, result.data);
          return result.data;
        } else {
          console.error("Failed to fetch LLM models:", result.error);
          return [];
        }
      } catch (error) {
        console.error("Failed to fetch LLM models:", error);
        return [];
      } finally {
        setUpdating(updateKey, false);
      }
    },

    setAiReplaceProvider: async (providerId: string | null) => {
      const { settings, setUpdating, refreshSettings } = get();
      const updateKey = "ai_replace_provider_id";
      const previousId = settings?.ai_replace_provider_id ?? null;

      setUpdating(updateKey, true);

      if (settings) {
        set((state) => ({
          settings: state.settings
            ? { ...state.settings, ai_replace_provider_id: providerId }
            : null,
        }));
      }

      try {
        const result = await commands.setAiReplaceProvider(providerId);
        if (result.status === "error") throw new Error(result.error);
        await refreshSettings();
      } catch (error) {
        console.error("Failed to set AI Replace provider:", error);
        if (settings) {
          set((state) => ({
            settings: state.settings
              ? { ...state.settings, ai_replace_provider_id: previousId }
              : null,
          }));
        }
        throw error;
      } finally {
        setUpdating(updateKey, false);
      }
    },

    updateAiReplaceApiKey: async (providerId: string, apiKey: string) => {
      const { setUpdating, refreshSettings } = get();
      const updateKey = `ai_replace_api_key:${providerId}`;

      setUpdating(updateKey, true);

      try {
        const result = await commands.changeAiReplaceApiKeySetting(providerId, apiKey);
        if (result.status === "error") throw new Error(result.error);
        get().setPostProcessModelOptions(providerId, null);
        await refreshSettings();
      } catch (error) {
        console.error("Failed to update AI Replace API key:", error);
        throw error;
      } finally {
        setUpdating(updateKey, false);
      }
    },

    updateAiReplaceModel: async (providerId: string, model: string) => {
      const { setUpdating, refreshSettings } = get();
      const updateKey = `ai_replace_model:${providerId}`;

      setUpdating(updateKey, true);

      try {
        const result = await commands.changeAiReplaceModelSetting(providerId, model);
        if (result.status === "error") throw new Error(result.error);
        await refreshSettings();
      } catch (error) {
        console.error("Failed to update AI Replace model:", error);
        throw error;
      } finally {
        setUpdating(updateKey, false);
      }
    },

    setVoiceCommandProvider: async (providerId: string | null) => {
      const { settings, setUpdating, refreshSettings } = get();
      const updateKey = "voice_command_provider_id";
      const previousId = settings?.voice_command_provider_id ?? null;

      setUpdating(updateKey, true);

      if (settings) {
        set((state) => ({
          settings: state.settings
            ? { ...state.settings, voice_command_provider_id: providerId }
            : null,
        }));
      }

      try {
        const result = await commands.setVoiceCommandProvider(providerId);
        if (result.status === "error") throw new Error(result.error);
        await refreshSettings();
      } catch (error) {
        console.error("Failed to set Voice Command provider:", error);
        if (settings) {
          set((state) => ({
            settings: state.settings
              ? { ...state.settings, voice_command_provider_id: previousId }
              : null,
          }));
        }
        throw error;
      } finally {
        setUpdating(updateKey, false);
      }
    },

    updateVoiceCommandApiKey: async (providerId: string, apiKey: string) => {
      const { setUpdating, refreshSettings } = get();
      const updateKey = `voice_command_api_key:${providerId}`;

      setUpdating(updateKey, true);

      try {
        const result = await commands.changeVoiceCommandApiKeySetting(providerId, apiKey);
        if (result.status === "error") throw new Error(result.error);
        get().setPostProcessModelOptions(providerId, null);
        await refreshSettings();
      } catch (error) {
        console.error("Failed to update Voice Command API key:", error);
        throw error;
      } finally {
        setUpdating(updateKey, false);
      }
    },

    updateVoiceCommandModel: async (providerId: string, model: string) => {
      const { setUpdating, refreshSettings } = get();
      const updateKey = `voice_command_model:${providerId}`;

      setUpdating(updateKey, true);

      try {
        const result = await commands.changeVoiceCommandModelSetting(providerId, model);
        if (result.status === "error") throw new Error(result.error);
        await refreshSettings();
      } catch (error) {
        console.error("Failed to update Voice Command model:", error);
        throw error;
      } finally {
        setUpdating(updateKey, false);
      }
    },

    updateRemoteSttBaseUrl: async (baseUrl) => {
      const { setUpdating, refreshSettings } = get();
      const updateKey = "remote_stt_base_url";

      setUpdating(updateKey, true);
      try {
        await persistRemoteSttSetting(
          () => commands.changeRemoteSttBaseUrlSetting(baseUrl),
          refreshSettings,
        );
      } catch (error) {
        console.error("Failed to update remote STT base URL:", error);
        throw error;
      } finally {
        setUpdating(updateKey, false);
      }
    },

    updateRemoteSttModelId: async (modelId) => {
      const { setUpdating, refreshSettings } = get();
      const updateKey = "remote_stt_model_id";

      setUpdating(updateKey, true);
      try {
        await persistRemoteSttSetting(
          () => commands.changeRemoteSttModelIdSetting(modelId),
          refreshSettings,
        );
      } catch (error) {
        console.error("Failed to update remote STT model ID:", error);
        throw error;
      } finally {
        setUpdating(updateKey, false);
      }
    },

    updateRemoteSttDebugCapture: async (enabled) => {
      const { setUpdating, refreshSettings } = get();
      const updateKey = "remote_stt_debug_capture";

      setUpdating(updateKey, true);
      try {
        await persistRemoteSttSetting(
          () => commands.changeRemoteSttDebugCaptureSetting(enabled),
          refreshSettings,
        );
      } catch (error) {
        console.error("Failed to update remote STT debug capture:", error);
      } finally {
        setUpdating(updateKey, false);
      }
    },

    updateRemoteSttDebugMode: async (mode) => {
      const { setUpdating, refreshSettings } = get();
      const updateKey = "remote_stt_debug_mode";

      setUpdating(updateKey, true);
      try {
        await persistRemoteSttSetting(
          () => commands.changeRemoteSttDebugModeSetting(mode),
          refreshSettings,
        );
      } catch (error) {
        console.error("Failed to update remote STT debug mode:", error);
      } finally {
        setUpdating(updateKey, false);
      }
    },

    updateRemoteSttUnsafeLogSecrets: async (enabled) => {
      const { setUpdating, refreshSettings } = get();
      const updateKey = "remote_stt_unsafe_log_secrets";

      setUpdating(updateKey, true);
      try {
        await persistRemoteSttSetting(
          () => commands.changeRemoteSttUnsafeLogSecretsSetting(enabled),
          refreshSettings,
        );
      } catch (error) {
        console.error("Failed to update unsafe Remote STT secret logging:", error);
      } finally {
        setUpdating(updateKey, false);
      }
    },

    // Load default settings from Rust
    loadDefaultSettings: async () => {
      try {
        const result = await commands.getDefaultSettings();
        if (result.status === "ok") {
          set({
            defaultSettings: {
              ...result.data,
              model_unload_timeout: normalizeModelUnloadTimeout(
                result.data.model_unload_timeout as string | undefined,
              ),
            },
          });
        } else {
          console.error("Failed to load default settings:", result.error);
        }
      } catch (error) {
        console.error("Failed to load default settings:", error);
      }
    },

    // Initialize everything
    initialize: async () => {
      const {
        refreshSettings,
        refreshAudioDevices,
        refreshOutputDevices,
        checkCustomSounds,
        loadDefaultSettings,
      } = get();
      await Promise.all([
        loadDefaultSettings(),
        refreshSettings(),
        refreshAudioDevices(),
        refreshOutputDevices(),
        checkCustomSounds(),
      ]);
    },
  })),
);
