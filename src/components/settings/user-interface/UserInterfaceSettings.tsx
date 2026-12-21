import { AppLanguageSelector } from "../AppLanguageSelector";
import { InterfaceThemeSelector } from "../InterfaceThemeSelector";
import { AppearancePicker } from "@/components/workspace/AppearancePicker";
import { useIsWorkspace } from "@/lib/uiTheme";
import { t as uiText } from "i18next";
import React from "react";
import { type } from "@tauri-apps/plugin-os";
import { invoke } from "@tauri-apps/api/core";
import { sessionToast as toast } from "@/lib/sessionToast";
import { SettingsGroup } from "../../ui/SettingsGroup";
import { SettingContainer } from "../../ui/SettingContainer";
import { Collapse } from "../../ui/Collapse";
import { HandyShortcut } from "../HandyShortcut";
import { ToggleSwitch } from "../../ui/ToggleSwitch";
import { Dropdown } from "../../ui/Dropdown";
import { Slider } from "../../ui/Slider";
import { Input } from "../../ui/Input";
import { Textarea } from "../../ui/Textarea";
import { TellMeMore } from "../../ui/TellMeMore";
import { useTranslation } from "react-i18next";
import { useSettings } from "../../../hooks/useSettings";
import { useModels } from "../../../hooks/useModels";
import { ShowTrayIcon } from "../ShowTrayIcon";
import { ShowTrayShortcutGuide } from "../ShowTrayShortcutGuide";
import { RecordingOverlaySettings } from "./RecordingOverlaySettings";
import type { OSType } from "../../../lib/utils/keyboard";
import {
  formatPreviewHotkeyForDisplay,
  normalizePreviewHotkeyString,
} from "../../../lib/utils/previewHotkeys";
import { Info } from "lucide-react";
import { HotkeyCapture } from "../../ui/HotkeyCapture";
import { InfoTooltip } from "../../ui/InfoTooltip";
import { commands } from "@/bindings";
import { getShortcutAnchorId } from "@/lib/shortcutAnchors";
import { getNativeDirectOutputModelId } from "@/lib/postProcessingAvailability";
import type { ExtendedTranscriptionProfile } from "../ProfileSettingsForm";
import { profileUpdatePayload } from "../profileSettingsPayload";

const SONIOX_LIVE_PREVIEW_CURSOR_OFFSET_MIN = 24;
const SONIOX_LIVE_PREVIEW_CURSOR_OFFSET_MAX = 320;
const SONIOX_LIVE_PREVIEW_CUSTOM_COORD_MIN = -10000;
const SONIOX_LIVE_PREVIEW_CUSTOM_COORD_MAX = 10000;
const SONIOX_LIVE_PREVIEW_CUSTOM_WIDTH_MIN = 320;
const SONIOX_LIVE_PREVIEW_CUSTOM_WIDTH_MAX = 2200;
const SONIOX_LIVE_PREVIEW_CUSTOM_HEIGHT_MIN = 100;
const SONIOX_LIVE_PREVIEW_CUSTOM_HEIGHT_MAX = 1400;
const LOCAL_PREVIEW_AUTO_FLUSH_INTERVAL_MIN_MS = 1000;
const LOCAL_PREVIEW_AUTO_FLUSH_INTERVAL_MAX_MS = 30000;
const LOCAL_PREVIEW_AUTO_FLUSH_OVERLAP_MIN_MS = 0;
const LOCAL_PREVIEW_AUTO_FLUSH_OVERLAP_MAX_MS = 2000;
const SLIDING_LM_WINDOW_TAIL_WORDS_MIN = 20;
const SLIDING_LM_WINDOW_TAIL_WORDS_MAX = 240;
const LIVE_PREVIEW_SETTINGS_COLLAPSED_KEY =
  "aivorelay.userInterface.livePreview.collapsed";
const DEFAULT_SLIDING_LM_WINDOW_PROMPT =
  "You are inside a speech recognition live preview system.\n" +
  "Rewrite ONLY the editable tail so it fits naturally after the stable context.\n" +
  "Stitch chunk boundaries, fix punctuation and capitalization, remove repeated boundary artifacts and hallucinated tails, and preserve the original meaning and language.\n" +
  "Return ONLY the corrected final text for the editable tail. Do not explain, quote, or use JSON.\n\n" +
  "Language: ${language}\n" +
  "Profile: ${profile_name}\n" +
  "Current app: ${current_app}\n\n" +
  "Stable context before editable tail:\n${stable_context}\n\n" +
  "Current full preview:\n${current_preview}\n\n" +
  "Editable tail to return corrected:\n${editable_tail}\n\n" +
  "Newest deterministic chunk:\n${new_chunk}\n\n" +
  "Deterministic notes:\n${deterministic_notes}";

type PreviewActionButtonConfig = {
  id:
    | "close"
    | "clear"
    | "flush"
    | "process"
    | "insert"
    | "delete_until_dot_or_comma"
    | "delete_until_dot"
    | "delete_last_word";
  title: string;
  description: string;
  hotkeyKey: string;
  showVisualKey?: string;
};

const PREVIEW_ACTION_BUTTON_CONFIGS: PreviewActionButtonConfig[] = [
  {
    id: "close",
    get title() { return uiText("uiText.Close_X_0fd9970"); },
    get description() { return uiText("uiText.Hotkey_for_the_X_button_a4c538f"); },
    hotkeyKey: "soniox_live_preview_close_hotkey",
  },
  {
    id: "clear",
    get title() { return uiText("uiText.Clear_all_c043160"); },
    get description() { return uiText("uiText.Clears_preview_text_without_ending_5833430"); },
    hotkeyKey: "soniox_live_preview_clear_hotkey",
    showVisualKey: "soniox_live_preview_show_clear_button",
  },
  {
    id: "flush",
    get title() { return uiText("uiText.Flush_7c936d7"); },
    get description() { return uiText("uiText.Insert_current_preview_text_and_d9ade83"); },
    hotkeyKey: "soniox_live_preview_flush_hotkey",
    showVisualKey: "soniox_live_preview_show_flush_button",
  },
  {
    id: "process",
    get title() { return uiText("uiText.Processing_via_LLM_3911165"); },
    get description() { return uiText("uiText.Run_manual_LLM_processing_on_2845a43"); },
    hotkeyKey: "soniox_live_preview_process_hotkey",
    showVisualKey: "soniox_live_preview_show_process_button",
  },
  {
    id: "insert",
    get title() { return uiText("uiText.Insert_95802da"); },
    get description() { return uiText("uiText.Insert_text_and_finish_the_6a75d95"); },
    hotkeyKey: "soniox_live_preview_insert_hotkey",
    showVisualKey: "soniox_live_preview_show_insert_button",
  },
  {
    id: "delete_until_dot_or_comma",
    get title() { return uiText("uiText.Delete_to_1ab42d5"); },
    get description() { return uiText("uiText.Finalize_current_preview_text_if_f56e183"); },
    hotkeyKey: "soniox_live_preview_delete_until_dot_or_comma_hotkey",
    showVisualKey: "soniox_live_preview_show_delete_until_dot_or_comma_button",
  },
  {
    id: "delete_until_dot",
    get title() { return uiText("uiText.Delete_to_d23d9e0"); },
    get description() { return uiText("uiText.Finalize_current_preview_text_if_55c09f8"); },
    hotkeyKey: "soniox_live_preview_delete_until_dot_hotkey",
    showVisualKey: "soniox_live_preview_show_delete_until_dot_button",
  },
  {
    id: "delete_last_word",
    get title() { return uiText("uiText.Delete_last_word_fe2e55b"); },
    get description() { return uiText("uiText.Delete_the_last_word_from_5dc1057"); },
    hotkeyKey: "soniox_live_preview_delete_last_word_hotkey",
    showVisualKey: "soniox_live_preview_show_delete_last_word_button",
  },
];

function clampToRange(value: number, min: number, max: number): number {
  return Math.min(max, Math.max(min, Math.round(value)));
}

interface LivePreviewSubsectionProps {
  title: string;
  description?: string;
  disabled?: boolean;
  children: React.ReactNode;
}

const LivePreviewSubsection: React.FC<LivePreviewSubsectionProps> = ({
  title,
  description,
  disabled = false,
  children,
}) => (
  <section
    className={`px-6 py-4 ${disabled ? "opacity-50 pointer-events-none" : ""}`}
  >
    <div className="mb-3">
      <h3 className="text-xs font-bold uppercase tracking-widest text-(--accent-soft,#ff8ebb) multi:normal-case multi:tracking-[inherit]">
        {title}
      </h3>
      {description && (
        <p className="mt-1 text-xs leading-relaxed text-(--ink-3,#a0a0a0)">
          {description}
        </p>
      )}
    </div>
    <div className="-mx-6 space-y-1">{children}</div>
  </section>
);

export const UserInterfaceSettings: React.FC = () => {
  const { t } = useTranslation();
  const { settings, updateSetting, isUpdating, getSetting, refreshSettings } = useSettings();
  const { models, currentModel } = useModels();
  const isWorkspace = useIsWorkspace();
  const osKind = type();
  const isWindows = osKind === "windows";
  const hotkeyOsType: OSType =
    osKind === "windows" || osKind === "macos" || osKind === "linux"
      ? osKind
      : "unknown";
  const [capturingPreviewHotkeyKey, setCapturingPreviewHotkeyKey] = React.useState<
    string | null
  >(null);
  const [previewActionsExpanded, setPreviewActionsExpanded] = React.useState(false);
  const [isPreviewDemoOpen, setIsPreviewDemoOpen] = React.useState(false);
  const [slidingLmPromptDraft, setSlidingLmPromptDraft] = React.useState(
    DEFAULT_SLIDING_LM_WINDOW_PROMPT,
  );
  const [isLivePreviewCollapsed, setIsLivePreviewCollapsed] =
    React.useState(false);

  React.useEffect(() => {
    try {
      if (window.localStorage.getItem(LIVE_PREVIEW_SETTINGS_COLLAPSED_KEY) === "true") {
        setIsLivePreviewCollapsed(true);
      }
    } catch {
      // Keep the section expanded when localStorage is unavailable.
    }
  }, []);

  const updateLivePreviewCollapsed = React.useCallback((collapsed: boolean) => {
    setIsLivePreviewCollapsed(collapsed);
    try {
      window.localStorage.setItem(
        LIVE_PREVIEW_SETTINGS_COLLAPSED_KEY,
        collapsed ? "true" : "false",
      );
    } catch {
      // UI preference only; ignoring storage errors preserves the toggle behavior.
    }
  }, []);

  const voiceButtonShowAotToggle =
    (settings as any)?.voice_button_show_aot_toggle ?? false;
  const voiceButtonSingleClickClose =
    (settings as any)?.voice_button_single_click_close ?? false;
  const sonioxLivePreviewEnabled =
    (settings as any)?.soniox_live_preview_enabled ?? false;
  const sonioxLivePreviewPosition =
    ((settings as any)?.soniox_live_preview_position ?? "bottom") as string;
  const sonioxLivePreviewCursorOffsetPx = Number(
    (settings as any)?.soniox_live_preview_cursor_offset_px ?? 96,
  );
  const sonioxLivePreviewCustomXPx = Number(
    (settings as any)?.soniox_live_preview_custom_x_px ?? 240,
  );
  const sonioxLivePreviewCustomYPx = Number(
    (settings as any)?.soniox_live_preview_custom_y_px ?? 120,
  );
  const sonioxLivePreviewSize =
    ((settings as any)?.soniox_live_preview_size ?? "medium") as string;
  const sonioxLivePreviewCustomWidthPx = Number(
    (settings as any)?.soniox_live_preview_custom_width_px ?? 760,
  );
  const sonioxLivePreviewCustomHeightPx = Number(
    (settings as any)?.soniox_live_preview_custom_height_px ?? 200,
  );
  const sonioxLivePreviewTheme =
    ((settings as any)?.soniox_live_preview_theme ?? "main_dark") as string;
  const sonioxLivePreviewOpacityPercent = Number(
    (settings as any)?.soniox_live_preview_opacity_percent ?? 88,
  );
  const sonioxLivePreviewFontColor =
    ((settings as any)?.soniox_live_preview_font_color ?? "#f5f5f5") as string;
  const sonioxLivePreviewInterimFontColor =
    ((settings as any)?.soniox_live_preview_interim_font_color ?? "#f5f5f5") as string;
  const sonioxLivePreviewAccentColor =
    ((settings as any)?.soniox_live_preview_accent_color ?? "#ff4d8d") as string;
  const sonioxLivePreviewInterimOpacityPercent = Number(
    (settings as any)?.soniox_live_preview_interim_opacity_percent ?? 58,
  );
  const sonioxLivePreviewShowDragGrip = Boolean(
    (settings as any)?.soniox_live_preview_show_drag_grip ?? true,
  );
  const localPreviewAutoFlushEnabled = Boolean(
    (settings as any)?.local_preview_auto_flush_enabled ?? true,
  );
  const localPreviewAutoFlushIntervalMs = Number(
    (settings as any)?.local_preview_auto_flush_interval_ms ?? 8000,
  );
  const localPreviewAutoFlushOverlapMs = Number(
    (settings as any)?.local_preview_auto_flush_overlap_ms ?? 750,
  );
  const selectedLocalModelId =
    currentModel || String((settings as any)?.selected_model ?? "");
  const selectedLocalModel = React.useMemo(
    () => models.find((model) => model.id === selectedLocalModelId),
    [models, selectedLocalModelId],
  );
  const usesHandyNativeLocalStreaming =
    (settings as any)?.transcription_provider === "local" &&
    selectedLocalModel?.engine_type === "TranscribeCpp" &&
    Boolean(selectedLocalModel?.supports_streaming);
  const nativeStreamingShowInterimLonger = Boolean(
    (settings as any)?.native_streaming_show_interim_longer ?? true,
  );
  const slidingLmWindowEnabled = Boolean(
    (settings as any)?.soniox_live_preview_sliding_lm_window_enabled ?? false,
  );
  const slidingLmWindowPrompt = String(
    (settings as any)?.soniox_live_preview_sliding_lm_window_prompt ??
      DEFAULT_SLIDING_LM_WINDOW_PROMPT,
  );
  const slidingLmWindowTailWords = Number(
    (settings as any)?.soniox_live_preview_sliding_lm_window_tail_words ?? 80,
  );
  const sonioxLivePreviewCtrlBackspaceDeleteLastWord = Boolean(
    (settings as any)?.soniox_live_preview_ctrl_backspace_delete_last_word ?? true,
  );
  const sonioxLivePreviewBackspaceDeleteLastChar = Boolean(
    (settings as any)?.soniox_live_preview_backspace_delete_last_char ?? true,
  );

  const previewActionsSummary = React.useMemo(() => {
    const parts: string[] = [];
    for (const config of PREVIEW_ACTION_BUTTON_CONFIGS) {
      const raw = String((settings as any)?.[config.hotkeyKey] ?? "");
      const normalized = normalizePreviewHotkeyString(raw);
      if (normalized) {
        const display = formatPreviewHotkeyForDisplay(normalized, hotkeyOsType);
        parts.push(`${config.title}: ${display}`);
      }
    }
    return parts.length > 0 ? parts.join(";  ") : "None set";
  }, [settings, hotkeyOsType]);

  React.useEffect(() => {
    setSlidingLmPromptDraft(slidingLmWindowPrompt);
  }, [slidingLmWindowPrompt]);

  const clearPreviewHotkey = (settingKey: string) => {
    void updateSetting(settingKey as any, "" as any);
    if (capturingPreviewHotkeyKey === settingKey) {
      setCapturingPreviewHotkeyKey(null);
    }
  };

  const handleSpawnVoiceButton = async () => {
    try {
      await invoke("spawn_voice_activation_button_window");
    } catch (error) {
      console.error("Failed to spawn voice activation button window:", error);
      toast.error(String(error));
    }
  };

  const updatePxSetting = (
    key: string,
    value: number,
    min: number,
    max: number,
  ) => {
    void updateSetting(key as any, clampToRange(value, min, max) as any);
  };

  React.useEffect(() => {
    if (!sonioxLivePreviewEnabled) {
      setIsPreviewDemoOpen(false);
    }
  }, [sonioxLivePreviewEnabled]);

  const handleTogglePreviewWindow = async () => {
    try {
      if (isPreviewDemoOpen) {
        await invoke("close_soniox_live_preview_demo_window");
        setIsPreviewDemoOpen(false);
      } else {
        await invoke("preview_soniox_live_preview_window");
        setIsPreviewDemoOpen(true);
      }
    } catch (error) {
      console.error("Failed to toggle live preview demo window:", error);
      const message =
        error instanceof Error
          ? error.message
          : typeof error === "string"
            ? error
            : isPreviewDemoOpen
              ? "Failed to close preview window."
              : "Failed to open preview window.";
      toast.error(message);
    }
  };

  return (
    <div className="max-w-3xl w-full mx-auto space-y-6">
      <SettingsGroup>
        <AppLanguageSelector descriptionMode="tooltip" grouped />
        <InterfaceThemeSelector descriptionMode="tooltip" grouped />
        {isWorkspace && <AppearancePicker />}
      </SettingsGroup>

      {/* Sidebar Customization Banner */}
      <div className="rounded-lg border border-(--accent,#ff4d8d)/30 bg-(--accent,#ff4d8d)/10 p-4">
        <div className="flex items-start gap-3">
          <Info className="w-5 h-5 text-(--accent,#ff4d8d) mt-0.5 flex-shrink-0" />
          <div className="space-y-1 text-sm text-text/80">
            <p className="font-medium text-text">
              {t("settings.userInterface.sidebarReorder.title")}
            </p>
            <p>
              {t("settings.userInterface.sidebarReorder.description")}
            </p>
          </div>
        </div>
      </div>

      <SettingsGroup title={t("settings.userInterface.title")}>
        <ShowTrayIcon
          id="tray-icon-settings"
          descriptionMode="tooltip"
          grouped={true}
        />
        <ShowTrayShortcutGuide descriptionMode="tooltip" grouped={true} />
      </SettingsGroup>

      <RecordingOverlaySettings />

      {isWindows && (
        <SettingsGroup
          id="live-preview-settings"
          title={uiText("uiText.Live_Preview_a62da90")}
          collapsible={true}
          collapsed={isLivePreviewCollapsed}
          onCollapsedChange={updateLivePreviewCollapsed}
        >
          <LivePreviewSubsection title={uiText("uiText.Overview_0efc2e6")}>
            <div className="px-6">
            <TellMeMore title={uiText("uiText.Tell_me_more_Live_Preview_d0ba230")}>
              <div className="space-y-3">
                <p>
                  <strong>{uiText("uiText.Output_to_Preview_is_the_7ff469d")}</strong>
                  {uiText("uiText.The_preview_window_holds_that_4096d94")}
                </p>

                <p>
                  <strong>{uiText("uiText.Basic_workflow_7ebf41c")}</strong>
                </p>
                <ol className="list-decimal list-inside space-y-1 ml-1 opacity-90">
                  <li>{uiText("uiText.Enable_20063ad")} <strong>{uiText("uiText.Live_Preview_Window_75858fe")}</strong> {uiText("uiText.in_this_section_086fe97")}</li>
                  <li>{uiText("uiText.Use_1d4d43c")} <strong>{uiText("uiText.Open_Preview_588022e")}</strong> {uiText("uiText.to_check_the_preview_window_0826a5c")}</li>
                  <li>{uiText("uiText.Start_dictation_using_your_normal_a1288c3")}</li>
                  <li>{uiText("uiText.Review_confirmed_and_draft_text_397fd15")}</li>
                  <li>{uiText("uiText.Use_1d4d43c")} <strong>{uiText("uiText.Insert_95802da")}</strong> {uiText("uiText.when_you_are_ready_to_bc534b2")}</li>
                </ol>

                <div className="p-3 bg-(--panel,#1a1a1a) border border-(--line,#333333) rounded-md space-y-2">
                  <p>
                    <strong>{uiText("uiText.Synchronized_with_active_profile_7195a1d")}</strong>
                  </p>
                  <p>
                    <strong>{uiText("uiText.Live_Preview_Window_75858fe")}</strong> {uiText("uiText.controls_the_active_profiles_preview_c48a5c2")} <strong>{uiText("uiText.Output_to_Preview_af9e38a")}</strong> {uiText("uiText.toggle_Changing_either_one_updates_a991945")}
                  </p>
                  <p>
                    {uiText("uiText.When_you_switch_profiles_this_96dc24a")}
                  </p>
                </div>

                <div className="p-3 bg-(--panel,#1a1a1a) border border-(--line,#333333) rounded-md space-y-2">
                  <p>
                    <strong>{uiText("uiText.Legacy_local_streaming_preview_ff64a53")}</strong>
                  </p>
                  <p>
                    {uiText("uiText.This_is_the_old_chunkbased_ae87427")}
                  </p>
                </div>
              </div>
            </TellMeMore>
            </div>
          </LivePreviewSubsection>
          <LivePreviewSubsection title={uiText("uiText.Workflow_d7a4841")}>
          <SettingContainer
            id="settings-preview-enabled"
            title={uiText("uiText.Live_Preview_Window_75858fe")}
            description={uiText("uiText.Shows_the_preview_window_for_79331a5")}
            descriptionMode="inline"
            grouped={true}
          >
            <ToggleSwitch
              checked={sonioxLivePreviewEnabled}
              onChange={async (enabled) => {
                const activeProfileId = (settings as any)?.active_profile_id ?? "default";
                const profiles = (settings?.transcription_profiles ?? []) as ExtendedTranscriptionProfile[];
                const activeProfile = activeProfileId === "default"
                  ? undefined : profiles.find((p) => p.id === activeProfileId);
                const nativeModelId = enabled ? getNativeDirectOutputModelId(
                  settings, activeProfile?.stt_model_selection_override,
                  (modelId) => models.find((model) => model.id === modelId),
                ) : null;
                if (nativeModelId) {
                  const result =
                    await commands.changeNativeStreamingLiveOutputModelSetting(
                      nativeModelId,
                      false,
                    );
                  if (result.status === "error") {
                    throw new Error(result.error);
                  }
                  toast.info(
                    t(
                      "modelSelector.nativeLiveOutput.directDisabledTitle",
                    ),
                    {
                      description: t(
                        "modelSelector.nativeLiveOutput.directDisabledDescription",
                        {
                          model:
                            models.find((model) => model.id === nativeModelId)?.name || nativeModelId,
                        },
                      ),
                    },
                  );
                }
                await updateSetting(
                  "soniox_live_preview_enabled" as any,
                  enabled as any,
                );
                if (activeProfileId === "default") {
                  await invoke("change_preview_output_only_enabled_setting", { enabled });
                } else if (activeProfile) {
                  await invoke("update_transcription_profile", {
                    payload: profileUpdatePayload(activeProfile, { preview_output_only_enabled: enabled }),
                  });
                }
                await refreshSettings();
              }}
              disabled={isUpdating("soniox_live_preview_enabled")}
            />
          </SettingContainer>
          </LivePreviewSubsection>
          <LivePreviewSubsection
            title={uiText("uiText.Preview_Controls_065fad5")}
            disabled={!sonioxLivePreviewEnabled}
          >
          <SettingContainer
            title={uiText("uiText.Preview_of_the_Preview_Window_0158a8e")}
            description={uiText("uiText.I_heard_you_like_previews_56820b2")}
            descriptionMode="inline"
            grouped={true}
          >
            <button
              type="button"
              onClick={handleTogglePreviewWindow}
              className="px-3 py-1.5 bg-(--raised,#2b2b2b) hover:bg-(--lifted,#3c3c3c) border border-(--line,#3c3c3c) rounded-lg text-xs text-gray-200 font-medium transition-colors"
            >
              {isPreviewDemoOpen ? uiText("uiText.Close_Preview_ed326dd") : uiText("uiText.Open_Preview_To_See_How_12e73c5")}
            </button>
          </SettingContainer>
            <div
              id={getShortcutAnchorId("preview_delete_last_word")}
              className="shortcut-settings-anchor px-6"
              tabIndex={-1}
              data-shortcut-id="preview_delete_last_word"
            >
            <button
              type="button"
              onClick={() => setPreviewActionsExpanded((prev) => !prev)}
              className="w-full flex items-center justify-between gap-2 text-left"
            >
              <div className="min-w-0">
                <h3 className="text-base font-semibold tracking-[0.08em] text-orange-400">
                  {uiText("uiText.Preview_Action_Buttons_4c00fc8")}
                </h3>
                {previewActionsExpanded ? (
                  <p className="text-xs text-(--ink-3,#a0a0a0) mt-0.5">
                    {uiText("uiText.Configure_hotkeys_and_button_visibility_178d1aa")}
                  </p>
                ) : (
                  <p className="text-xs text-orange-400 mt-0.5 truncate">
                    {previewActionsSummary}
                  </p>
                )}
              </div>
              <svg
                className={`w-4 h-4 text-orange-400 shrink-0 transition-transform duration-200 ${previewActionsExpanded ? "rotate-180" : ""}`}
                fill="none"
                stroke="currentColor"
                viewBox="0 0 24 24"
              >
                <path
                  strokeLinecap="round"
                  strokeLinejoin="round"
                  strokeWidth={2}
                  d="M19 9l-7 7-7-7"
                />
              </svg>
            </button>
            <Collapse open={previewActionsExpanded}>
            <div className="mt-3 w-full space-y-3">
              {PREVIEW_ACTION_BUTTON_CONFIGS.map((config) => {
                const hotkeyRaw = String((settings as any)?.[config.hotkeyKey] ?? "");
                const normalizedHotkey = normalizePreviewHotkeyString(hotkeyRaw);
                const showVisual = config.showVisualKey
                  ? Boolean((settings as any)?.[config.showVisualKey] ?? true)
                  : true;

                return (
                  <div
                    key={config.id}
                    className="rounded-md border border-(--line,#303030) bg-(--well,#151515)/70 px-3 py-2"
                  >
                    <div className="flex items-start justify-between gap-3">
                      <div className="min-w-0">
                        <div className="text-sm font-semibold text-(--ink,#f2f2f2)">
                          {config.title}
                        </div>
                        <div className="text-xs text-(--ink-3,#a0a0a0) mt-0.5">
                          {config.description}
                        </div>
                      </div>
                      {config.showVisualKey && (
                        <div className="flex items-center gap-2 shrink-0">
                          <span className="text-[11px] text-(--ink-3,#a0a0a0)">
                            {uiText("uiText.Show_visual_button_471dd49")}
                          </span>
                          <ToggleSwitch
                            checked={showVisual}
                            onChange={(enabled) =>
                              void updateSetting(
                                config.showVisualKey as any,
                                enabled as any,
                              )
                            }
                            disabled={
                              !sonioxLivePreviewEnabled ||
                              isUpdating(config.showVisualKey as string)
                            }
                          />
                        </div>
                      )}
                    </div>
                    <div className="mt-2">
                      <HotkeyCapture
                        value={normalizedHotkey}
                        isCapturing={capturingPreviewHotkeyKey === config.hotkeyKey}
                        onStartCapture={() => setCapturingPreviewHotkeyKey(config.hotkeyKey)}
                        onCaptured={(hotkey) => {
                          void updateSetting(config.hotkeyKey as any, hotkey as any);
                          setCapturingPreviewHotkeyKey(null);
                        }}
                        onCancel={() => setCapturingPreviewHotkeyKey(null)}
                        onClear={() => clearPreviewHotkey(config.hotkeyKey)}
                        disabled={!sonioxLivePreviewEnabled || isUpdating(config.hotkeyKey)}
                        osType={hotkeyOsType}
                      />
                    </div>
                  </div>
                );
              })}
            </div>
            </Collapse>
            </div>
          <SettingContainer
            id="settings-preview-delete-word"
            title="Ctrl+Backspace Deletes Last Word"
            description={uiText("uiText.When_the_preview_window_itself_fe3c99a")}
            descriptionMode="inline"
            grouped={true}
            disabled={!sonioxLivePreviewEnabled}
          >
            <ToggleSwitch
              checked={sonioxLivePreviewCtrlBackspaceDeleteLastWord}
              onChange={(enabled) =>
                void updateSetting(
                  "soniox_live_preview_ctrl_backspace_delete_last_word" as any,
                  enabled as any,
                )
              }
              disabled={
                !sonioxLivePreviewEnabled ||
                isUpdating("soniox_live_preview_ctrl_backspace_delete_last_word")
              }
            />
          </SettingContainer>
          <SettingContainer
            id="settings-preview-delete-character"
            title={uiText("uiText.Backspace_Deletes_Last_Character_2d94b58")}
            description={uiText("uiText.When_the_preview_window_is_b2e6554")}
            descriptionMode="inline"
            grouped={true}
            disabled={!sonioxLivePreviewEnabled}
          >
            <ToggleSwitch
              checked={sonioxLivePreviewBackspaceDeleteLastChar}
              onChange={(enabled) =>
                void updateSetting(
                  "soniox_live_preview_backspace_delete_last_char" as any,
                  enabled as any,
                )
              }
              disabled={
                !sonioxLivePreviewEnabled ||
                isUpdating("soniox_live_preview_backspace_delete_last_char")
              }
            />
          </SettingContainer>
          </LivePreviewSubsection>
          <LivePreviewSubsection
            title={uiText("uiText.Window_Position_Behavior_e7e5180")}
            disabled={!sonioxLivePreviewEnabled}
          >
          <SettingContainer
            id="settings-preview-drag-handle"
            title={uiText("uiText.Show_Drag_Grip_aef4bce")}
            description={uiText("uiText.Show_a_dotted_grip_strip_6a19546")}
            descriptionMode="inline"
            grouped={true}
            disabled={!sonioxLivePreviewEnabled}
          >
            <ToggleSwitch
              checked={sonioxLivePreviewShowDragGrip}
              onChange={(enabled) =>
                void updateSetting(
                  "soniox_live_preview_show_drag_grip" as any,
                  enabled as any,
                )
              }
              disabled={
                !sonioxLivePreviewEnabled ||
                isUpdating("soniox_live_preview_show_drag_grip")
              }
            />
          </SettingContainer>
            <div className="px-6">
            <TellMeMore title={uiText("uiText.Tell_me_more_Positioning_e36fdbe")}>
              <div className="space-y-2">
                <p>
                  <strong>{uiText("uiText.Near_Cursor_Dynamic_7820525")}</strong> {uiText("uiText.repositions_the_preview_when_a_5ed1850")}
                </p>
                <p>
                  <strong>{uiText("uiText.Cursor_Distance_49fdac2")}</strong> {uiText("uiText.controls_how_far_above_the_42dc7fb")}
                </p>
                <p>
                  <strong>{uiText("uiText.Custom_XY_px_56a07a5")}</strong> {uiText("uiText.pins_the_preview_to_exact_554f43f")}
                </p>
                <p>
                  {uiText("uiText.If_there_is_not_enough_7122c58")}
                </p>
              </div>
            </TellMeMore>
            </div>
          <SettingContainer
            id="settings-preview-position"
            title={uiText("uiText.Live_Preview_Position_228cc4b")}
            description={uiText("uiText.Choose_where_to_place_the_856d4ca")}
            descriptionMode="inline"
            grouped={true}
          >
            <Dropdown
              options={[
                { value: "bottom", get label() { return uiText("uiText.Bottom_cce7f2f"); } },
                { value: "top", get label() { return uiText("uiText.Top_cae0435"); } },
                { value: "near_cursor", get label() { return uiText("uiText.Near_Cursor_Dynamic_7820525"); } },
                { value: "custom_xy", get label() { return uiText("uiText.Custom_XY_px_56a07a5"); } },
              ]}
              selectedValue={sonioxLivePreviewPosition}
              onSelect={(value) =>
                void updateSetting(
                  "soniox_live_preview_position" as any,
                  value as any,
                )
              }
            />
          </SettingContainer>
          <SettingContainer
            id="settings-preview-cursor-distance"
            title={uiText("uiText.Cursor_Distance_Dynamic_Mode_3f78cd3")}
            description={uiText("uiText.Vertical_distance_from_cursor_to_286097c")}
            descriptionMode="inline"
            grouped={true}
            disabled={!sonioxLivePreviewEnabled || sonioxLivePreviewPosition !== "near_cursor"}
          >
            <div className="w-full flex items-center gap-3">
              <input
                type="range"
                min={SONIOX_LIVE_PREVIEW_CURSOR_OFFSET_MIN}
                max={SONIOX_LIVE_PREVIEW_CURSOR_OFFSET_MAX}
                step={1}
                value={clampToRange(
                  sonioxLivePreviewCursorOffsetPx,
                  SONIOX_LIVE_PREVIEW_CURSOR_OFFSET_MIN,
                  SONIOX_LIVE_PREVIEW_CURSOR_OFFSET_MAX,
                )}
                onChange={(event) =>
                  updatePxSetting(
                    "soniox_live_preview_cursor_offset_px",
                    Number.parseInt(event.target.value, 10),
                    SONIOX_LIVE_PREVIEW_CURSOR_OFFSET_MIN,
                    SONIOX_LIVE_PREVIEW_CURSOR_OFFSET_MAX,
                  )
                }
                disabled={
                  !sonioxLivePreviewEnabled ||
                  sonioxLivePreviewPosition !== "near_cursor" ||
                  isUpdating("soniox_live_preview_cursor_offset_px")
                }
                className="flex-grow h-2 rounded-full appearance-none cursor-pointer focus:outline-none focus:ring-2 focus:ring-(--accent,#ff4d8d)/40 disabled:opacity-40 disabled:cursor-not-allowed"
                style={{
                  background: `linear-gradient(to right, #ff4d8d ${
                    ((clampToRange(
                      sonioxLivePreviewCursorOffsetPx,
                      SONIOX_LIVE_PREVIEW_CURSOR_OFFSET_MIN,
                      SONIOX_LIVE_PREVIEW_CURSOR_OFFSET_MAX,
                    ) -
                      SONIOX_LIVE_PREVIEW_CURSOR_OFFSET_MIN) /
                      (SONIOX_LIVE_PREVIEW_CURSOR_OFFSET_MAX -
                        SONIOX_LIVE_PREVIEW_CURSOR_OFFSET_MIN)) *
                    100
                  }%, #333333 ${
                    ((clampToRange(
                      sonioxLivePreviewCursorOffsetPx,
                      SONIOX_LIVE_PREVIEW_CURSOR_OFFSET_MIN,
                      SONIOX_LIVE_PREVIEW_CURSOR_OFFSET_MAX,
                    ) -
                      SONIOX_LIVE_PREVIEW_CURSOR_OFFSET_MIN) /
                      (SONIOX_LIVE_PREVIEW_CURSOR_OFFSET_MAX -
                        SONIOX_LIVE_PREVIEW_CURSOR_OFFSET_MIN)) *
                    100
                  }%)`,
                }}
              />
              <Input
                type="number"
                min={SONIOX_LIVE_PREVIEW_CURSOR_OFFSET_MIN}
                max={SONIOX_LIVE_PREVIEW_CURSOR_OFFSET_MAX}
                step={1}
                value={clampToRange(
                  sonioxLivePreviewCursorOffsetPx,
                  SONIOX_LIVE_PREVIEW_CURSOR_OFFSET_MIN,
                  SONIOX_LIVE_PREVIEW_CURSOR_OFFSET_MAX,
                )}
                onChange={(event) => {
                  const parsed = Number.parseInt(event.target.value, 10);
                  if (Number.isNaN(parsed)) {
                    return;
                  }
                  updatePxSetting(
                    "soniox_live_preview_cursor_offset_px",
                    parsed,
                    SONIOX_LIVE_PREVIEW_CURSOR_OFFSET_MIN,
                    SONIOX_LIVE_PREVIEW_CURSOR_OFFSET_MAX,
                  );
                }}
                className="w-24"
                disabled={
                  !sonioxLivePreviewEnabled ||
                  sonioxLivePreviewPosition !== "near_cursor" ||
                  isUpdating("soniox_live_preview_cursor_offset_px")
                }
              />
            </div>
          </SettingContainer>
          {sonioxLivePreviewPosition === "custom_xy" && (
            <>
              <SettingContainer
                id="settings-preview-custom-x"
                title={uiText("uiText.Custom_X_px_68ecac9")}
                description={uiText("uiText.Absolute_X_screen_coordinate_of_21f2071")}
                descriptionMode="inline"
                grouped={true}
                disabled={!sonioxLivePreviewEnabled}
              >
                <div className="w-full flex items-center gap-3">
                  <input
                    type="range"
                    min={SONIOX_LIVE_PREVIEW_CUSTOM_COORD_MIN}
                    max={SONIOX_LIVE_PREVIEW_CUSTOM_COORD_MAX}
                    step={1}
                    value={clampToRange(
                      sonioxLivePreviewCustomXPx,
                      SONIOX_LIVE_PREVIEW_CUSTOM_COORD_MIN,
                      SONIOX_LIVE_PREVIEW_CUSTOM_COORD_MAX,
                    )}
                    onChange={(event) =>
                      updatePxSetting(
                        "soniox_live_preview_custom_x_px",
                        Number.parseInt(event.target.value, 10),
                        SONIOX_LIVE_PREVIEW_CUSTOM_COORD_MIN,
                        SONIOX_LIVE_PREVIEW_CUSTOM_COORD_MAX,
                      )
                    }
                    disabled={
                      !sonioxLivePreviewEnabled ||
                      isUpdating("soniox_live_preview_custom_x_px")
                    }
                    className="flex-grow h-2 rounded-full appearance-none cursor-pointer focus:outline-none focus:ring-2 focus:ring-(--accent,#ff4d8d)/40 disabled:opacity-40 disabled:cursor-not-allowed"
                    style={{
                      background: `linear-gradient(to right, #ff4d8d ${
                        ((clampToRange(
                          sonioxLivePreviewCustomXPx,
                          SONIOX_LIVE_PREVIEW_CUSTOM_COORD_MIN,
                          SONIOX_LIVE_PREVIEW_CUSTOM_COORD_MAX,
                        ) -
                          SONIOX_LIVE_PREVIEW_CUSTOM_COORD_MIN) /
                          (SONIOX_LIVE_PREVIEW_CUSTOM_COORD_MAX -
                            SONIOX_LIVE_PREVIEW_CUSTOM_COORD_MIN)) *
                        100
                      }%, #333333 ${
                        ((clampToRange(
                          sonioxLivePreviewCustomXPx,
                          SONIOX_LIVE_PREVIEW_CUSTOM_COORD_MIN,
                          SONIOX_LIVE_PREVIEW_CUSTOM_COORD_MAX,
                        ) -
                          SONIOX_LIVE_PREVIEW_CUSTOM_COORD_MIN) /
                          (SONIOX_LIVE_PREVIEW_CUSTOM_COORD_MAX -
                            SONIOX_LIVE_PREVIEW_CUSTOM_COORD_MIN)) *
                        100
                      }%)`,
                    }}
                  />
                  <Input
                    type="number"
                    min={SONIOX_LIVE_PREVIEW_CUSTOM_COORD_MIN}
                    max={SONIOX_LIVE_PREVIEW_CUSTOM_COORD_MAX}
                    step={1}
                    value={clampToRange(
                      sonioxLivePreviewCustomXPx,
                      SONIOX_LIVE_PREVIEW_CUSTOM_COORD_MIN,
                      SONIOX_LIVE_PREVIEW_CUSTOM_COORD_MAX,
                    )}
                    onChange={(event) => {
                      const parsed = Number.parseInt(event.target.value, 10);
                      if (Number.isNaN(parsed)) {
                        return;
                      }
                      updatePxSetting(
                        "soniox_live_preview_custom_x_px",
                        parsed,
                        SONIOX_LIVE_PREVIEW_CUSTOM_COORD_MIN,
                        SONIOX_LIVE_PREVIEW_CUSTOM_COORD_MAX,
                      );
                    }}
                    className="w-24"
                    disabled={
                      !sonioxLivePreviewEnabled ||
                      isUpdating("soniox_live_preview_custom_x_px")
                    }
                  />
                </div>
              </SettingContainer>
              <SettingContainer
                id="settings-preview-custom-y"
                title={uiText("uiText.Custom_Y_px_69f4cf8")}
                description={uiText("uiText.Absolute_Y_screen_coordinate_of_107e387")}
                descriptionMode="inline"
                grouped={true}
                disabled={!sonioxLivePreviewEnabled}
              >
                <div className="w-full flex items-center gap-3">
                  <input
                    type="range"
                    min={SONIOX_LIVE_PREVIEW_CUSTOM_COORD_MIN}
                    max={SONIOX_LIVE_PREVIEW_CUSTOM_COORD_MAX}
                    step={1}
                    value={clampToRange(
                      sonioxLivePreviewCustomYPx,
                      SONIOX_LIVE_PREVIEW_CUSTOM_COORD_MIN,
                      SONIOX_LIVE_PREVIEW_CUSTOM_COORD_MAX,
                    )}
                    onChange={(event) =>
                      updatePxSetting(
                        "soniox_live_preview_custom_y_px",
                        Number.parseInt(event.target.value, 10),
                        SONIOX_LIVE_PREVIEW_CUSTOM_COORD_MIN,
                        SONIOX_LIVE_PREVIEW_CUSTOM_COORD_MAX,
                      )
                    }
                    disabled={
                      !sonioxLivePreviewEnabled ||
                      isUpdating("soniox_live_preview_custom_y_px")
                    }
                    className="flex-grow h-2 rounded-full appearance-none cursor-pointer focus:outline-none focus:ring-2 focus:ring-(--accent,#ff4d8d)/40 disabled:opacity-40 disabled:cursor-not-allowed"
                    style={{
                      background: `linear-gradient(to right, #ff4d8d ${
                        ((clampToRange(
                          sonioxLivePreviewCustomYPx,
                          SONIOX_LIVE_PREVIEW_CUSTOM_COORD_MIN,
                          SONIOX_LIVE_PREVIEW_CUSTOM_COORD_MAX,
                        ) -
                          SONIOX_LIVE_PREVIEW_CUSTOM_COORD_MIN) /
                          (SONIOX_LIVE_PREVIEW_CUSTOM_COORD_MAX -
                            SONIOX_LIVE_PREVIEW_CUSTOM_COORD_MIN)) *
                        100
                      }%, #333333 ${
                        ((clampToRange(
                          sonioxLivePreviewCustomYPx,
                          SONIOX_LIVE_PREVIEW_CUSTOM_COORD_MIN,
                          SONIOX_LIVE_PREVIEW_CUSTOM_COORD_MAX,
                        ) -
                          SONIOX_LIVE_PREVIEW_CUSTOM_COORD_MIN) /
                          (SONIOX_LIVE_PREVIEW_CUSTOM_COORD_MAX -
                            SONIOX_LIVE_PREVIEW_CUSTOM_COORD_MIN)) *
                        100
                      }%)`,
                    }}
                  />
                  <Input
                    type="number"
                    min={SONIOX_LIVE_PREVIEW_CUSTOM_COORD_MIN}
                    max={SONIOX_LIVE_PREVIEW_CUSTOM_COORD_MAX}
                    step={1}
                    value={clampToRange(
                      sonioxLivePreviewCustomYPx,
                      SONIOX_LIVE_PREVIEW_CUSTOM_COORD_MIN,
                      SONIOX_LIVE_PREVIEW_CUSTOM_COORD_MAX,
                    )}
                    onChange={(event) => {
                      const parsed = Number.parseInt(event.target.value, 10);
                      if (Number.isNaN(parsed)) {
                        return;
                      }
                      updatePxSetting(
                        "soniox_live_preview_custom_y_px",
                        parsed,
                        SONIOX_LIVE_PREVIEW_CUSTOM_COORD_MIN,
                        SONIOX_LIVE_PREVIEW_CUSTOM_COORD_MAX,
                      );
                    }}
                    className="w-24"
                    disabled={
                      !sonioxLivePreviewEnabled ||
                      isUpdating("soniox_live_preview_custom_y_px")
                    }
                  />
                </div>
              </SettingContainer>
            </>
          )}
          </LivePreviewSubsection>
          <LivePreviewSubsection title={uiText("uiText.Size_b715234")} disabled={!sonioxLivePreviewEnabled}>
          <SettingContainer
            id="settings-preview-size"
            title={uiText("uiText.Live_Preview_Size_f4a1330")}
            description={uiText("uiText.Set_the_size_of_the_222901f")}
            descriptionMode="inline"
            grouped={true}
            disabled={!sonioxLivePreviewEnabled}
          >
            <Dropdown
              options={[
                { value: "small", get label() { return uiText("uiText.Small_c74fd97"); } },
                { value: "medium", get label() { return uiText("uiText.Medium_d404968"); } },
                { value: "large", get label() { return uiText("uiText.Large_738fd1d"); } },
                { value: "custom", get label() { return uiText("uiText.Custom_px_6183fca"); } },
              ]}
              selectedValue={sonioxLivePreviewSize}
              onSelect={(value) =>
                void updateSetting("soniox_live_preview_size" as any, value as any)
              }
              disabled={
                !sonioxLivePreviewEnabled || isUpdating("soniox_live_preview_size")
              }
            />
          </SettingContainer>
          {sonioxLivePreviewSize === "custom" && (
            <>
              <SettingContainer
                id="settings-preview-custom-width"
                title={uiText("uiText.Custom_Width_px_14e160c")}
                description={uiText("uiText.Manual_window_width_in_pixels_ee27c05")}
                descriptionMode="inline"
                grouped={true}
                disabled={!sonioxLivePreviewEnabled}
              >
                <div className="w-full flex items-center gap-3">
                  <input
                    type="range"
                    min={SONIOX_LIVE_PREVIEW_CUSTOM_WIDTH_MIN}
                    max={SONIOX_LIVE_PREVIEW_CUSTOM_WIDTH_MAX}
                    step={1}
                    value={clampToRange(
                      sonioxLivePreviewCustomWidthPx,
                      SONIOX_LIVE_PREVIEW_CUSTOM_WIDTH_MIN,
                      SONIOX_LIVE_PREVIEW_CUSTOM_WIDTH_MAX,
                    )}
                    onChange={(event) =>
                      updatePxSetting(
                        "soniox_live_preview_custom_width_px",
                        Number.parseInt(event.target.value, 10),
                        SONIOX_LIVE_PREVIEW_CUSTOM_WIDTH_MIN,
                        SONIOX_LIVE_PREVIEW_CUSTOM_WIDTH_MAX,
                      )
                    }
                    disabled={
                      !sonioxLivePreviewEnabled ||
                      isUpdating("soniox_live_preview_custom_width_px")
                    }
                    className="flex-grow h-2 rounded-full appearance-none cursor-pointer focus:outline-none focus:ring-2 focus:ring-(--accent,#ff4d8d)/40 disabled:opacity-40 disabled:cursor-not-allowed"
                    style={{
                      background: `linear-gradient(to right, #ff4d8d ${
                        ((clampToRange(
                          sonioxLivePreviewCustomWidthPx,
                          SONIOX_LIVE_PREVIEW_CUSTOM_WIDTH_MIN,
                          SONIOX_LIVE_PREVIEW_CUSTOM_WIDTH_MAX,
                        ) -
                          SONIOX_LIVE_PREVIEW_CUSTOM_WIDTH_MIN) /
                          (SONIOX_LIVE_PREVIEW_CUSTOM_WIDTH_MAX -
                            SONIOX_LIVE_PREVIEW_CUSTOM_WIDTH_MIN)) *
                        100
                      }%, #333333 ${
                        ((clampToRange(
                          sonioxLivePreviewCustomWidthPx,
                          SONIOX_LIVE_PREVIEW_CUSTOM_WIDTH_MIN,
                          SONIOX_LIVE_PREVIEW_CUSTOM_WIDTH_MAX,
                        ) -
                          SONIOX_LIVE_PREVIEW_CUSTOM_WIDTH_MIN) /
                          (SONIOX_LIVE_PREVIEW_CUSTOM_WIDTH_MAX -
                            SONIOX_LIVE_PREVIEW_CUSTOM_WIDTH_MIN)) *
                        100
                      }%)`,
                    }}
                  />
                  <Input
                    type="number"
                    min={SONIOX_LIVE_PREVIEW_CUSTOM_WIDTH_MIN}
                    max={SONIOX_LIVE_PREVIEW_CUSTOM_WIDTH_MAX}
                    step={1}
                    value={clampToRange(
                      sonioxLivePreviewCustomWidthPx,
                      SONIOX_LIVE_PREVIEW_CUSTOM_WIDTH_MIN,
                      SONIOX_LIVE_PREVIEW_CUSTOM_WIDTH_MAX,
                    )}
                    onChange={(event) => {
                      const parsed = Number.parseInt(event.target.value, 10);
                      if (Number.isNaN(parsed)) {
                        return;
                      }
                      updatePxSetting(
                        "soniox_live_preview_custom_width_px",
                        parsed,
                        SONIOX_LIVE_PREVIEW_CUSTOM_WIDTH_MIN,
                        SONIOX_LIVE_PREVIEW_CUSTOM_WIDTH_MAX,
                      );
                    }}
                    className="w-24"
                    disabled={
                      !sonioxLivePreviewEnabled ||
                      isUpdating("soniox_live_preview_custom_width_px")
                    }
                  />
                </div>
              </SettingContainer>
              <SettingContainer
                id="settings-preview-custom-height"
                title={uiText("uiText.Custom_Height_px_06cf969")}
                description={uiText("uiText.Manual_window_height_in_pixels_87153a4")}
                descriptionMode="inline"
                grouped={true}
                disabled={!sonioxLivePreviewEnabled}
              >
                <div className="w-full flex items-center gap-3">
                  <input
                    type="range"
                    min={SONIOX_LIVE_PREVIEW_CUSTOM_HEIGHT_MIN}
                    max={SONIOX_LIVE_PREVIEW_CUSTOM_HEIGHT_MAX}
                    step={1}
                    value={clampToRange(
                      sonioxLivePreviewCustomHeightPx,
                      SONIOX_LIVE_PREVIEW_CUSTOM_HEIGHT_MIN,
                      SONIOX_LIVE_PREVIEW_CUSTOM_HEIGHT_MAX,
                    )}
                    onChange={(event) =>
                      updatePxSetting(
                        "soniox_live_preview_custom_height_px",
                        Number.parseInt(event.target.value, 10),
                        SONIOX_LIVE_PREVIEW_CUSTOM_HEIGHT_MIN,
                        SONIOX_LIVE_PREVIEW_CUSTOM_HEIGHT_MAX,
                      )
                    }
                    disabled={
                      !sonioxLivePreviewEnabled ||
                      isUpdating("soniox_live_preview_custom_height_px")
                    }
                    className="flex-grow h-2 rounded-full appearance-none cursor-pointer focus:outline-none focus:ring-2 focus:ring-(--accent,#ff4d8d)/40 disabled:opacity-40 disabled:cursor-not-allowed"
                    style={{
                      background: `linear-gradient(to right, #ff4d8d ${
                        ((clampToRange(
                          sonioxLivePreviewCustomHeightPx,
                          SONIOX_LIVE_PREVIEW_CUSTOM_HEIGHT_MIN,
                          SONIOX_LIVE_PREVIEW_CUSTOM_HEIGHT_MAX,
                        ) -
                          SONIOX_LIVE_PREVIEW_CUSTOM_HEIGHT_MIN) /
                          (SONIOX_LIVE_PREVIEW_CUSTOM_HEIGHT_MAX -
                            SONIOX_LIVE_PREVIEW_CUSTOM_HEIGHT_MIN)) *
                        100
                      }%, #333333 ${
                        ((clampToRange(
                          sonioxLivePreviewCustomHeightPx,
                          SONIOX_LIVE_PREVIEW_CUSTOM_HEIGHT_MIN,
                          SONIOX_LIVE_PREVIEW_CUSTOM_HEIGHT_MAX,
                        ) -
                          SONIOX_LIVE_PREVIEW_CUSTOM_HEIGHT_MIN) /
                          (SONIOX_LIVE_PREVIEW_CUSTOM_HEIGHT_MAX -
                            SONIOX_LIVE_PREVIEW_CUSTOM_HEIGHT_MIN)) *
                        100
                      }%)`,
                    }}
                  />
                  <Input
                    type="number"
                    min={SONIOX_LIVE_PREVIEW_CUSTOM_HEIGHT_MIN}
                    max={SONIOX_LIVE_PREVIEW_CUSTOM_HEIGHT_MAX}
                    step={1}
                    value={clampToRange(
                      sonioxLivePreviewCustomHeightPx,
                      SONIOX_LIVE_PREVIEW_CUSTOM_HEIGHT_MIN,
                      SONIOX_LIVE_PREVIEW_CUSTOM_HEIGHT_MAX,
                    )}
                    onChange={(event) => {
                      const parsed = Number.parseInt(event.target.value, 10);
                      if (Number.isNaN(parsed)) {
                        return;
                      }
                      updatePxSetting(
                        "soniox_live_preview_custom_height_px",
                        parsed,
                        SONIOX_LIVE_PREVIEW_CUSTOM_HEIGHT_MIN,
                        SONIOX_LIVE_PREVIEW_CUSTOM_HEIGHT_MAX,
                      );
                    }}
                    className="w-24"
                    disabled={
                      !sonioxLivePreviewEnabled ||
                      isUpdating("soniox_live_preview_custom_height_px")
                    }
                  />
                </div>
              </SettingContainer>
            </>
          )}
          </LivePreviewSubsection>
          <LivePreviewSubsection title={uiText("uiText.Appearance_41def7a")} disabled={!sonioxLivePreviewEnabled}>
            <div className="px-6">
            <TellMeMore title={uiText("uiText.Tell_me_more_Appearance_b288b1a")}>
              <div className="space-y-2">
                <p>
                  <strong>{uiText("uiText.Theme_a797e30")}</strong> {uiText("uiText.selects_the_base_preview_palette_a3543ec")}
                </p>
                <p>
                  <strong>{uiText("uiText.Transparency_7cb338a")}</strong> {uiText("uiText.controls_panel_background_opacity_e5f6e6d")}
                </p>
                <p>
                  <strong>{uiText("uiText.Confirmed_Text_Color_05651a6")}</strong> {uiText("uiText.affects_stable_text_that_will_f2ac5ec")}
                </p>
                <p>
                  <strong>{uiText("uiText.Live_Draft_Color_e17352d")}</strong> {uiText("uiText.affects_text_that_may_still_ef491ba")}
                </p>
                <p>
                  <strong>{uiText("uiText.Accent_Color_2bef525")}</strong> {uiText("uiText.changes_the_header_and_accent_a0f5d49")}
                </p>
                <p>
                  <strong>{uiText("uiText.Live_Draft_Opacity_46890cb")}</strong> {uiText("uiText.controls_how_faded_the_draft_e272e6b")}
                </p>
              </div>
            </TellMeMore>
            </div>
          <SettingContainer
            id="settings-preview-theme"
            title={uiText("uiText.Live_Preview_Theme_74a0e69")}
            description={uiText("uiText.Use_the_appmatching_theme_by_04e3c00")}
            descriptionMode="inline"
            grouped={true}
            disabled={!sonioxLivePreviewEnabled}
          >
            <Dropdown
              options={[
                { value: "main_dark", get label() { return uiText("uiText.Main_App_Dark_3bd6b5d"); } },
                { value: "ocean", get label() { return uiText("uiText.Ocean_Glass_b4a470d"); } },
                { value: "light", get label() { return uiText("uiText.Light_a36ef8a"); } },
              ]}
              selectedValue={sonioxLivePreviewTheme}
              onSelect={(value) =>
                void updateSetting("soniox_live_preview_theme" as any, value as any)
              }
              disabled={
                !sonioxLivePreviewEnabled ||
                isUpdating("soniox_live_preview_theme")
              }
            />
          </SettingContainer>
          <Slider
            id="settings-preview-transparency"
            label={uiText("uiText.Live_Preview_Transparency_8e543ff")}
            description={uiText("uiText.Controls_panel_transparency_b2f44a7")}
            descriptionMode="inline"
            grouped={true}
            min={35}
            max={100}
            step={1}
            value={sonioxLivePreviewOpacityPercent}
            formatValue={(value) => `${Math.round(value)}%`}
            onChange={(value) =>
              void updateSetting(
                "soniox_live_preview_opacity_percent" as any,
                Math.round(value) as any,
              )
            }
            disabled={
              !sonioxLivePreviewEnabled ||
              isUpdating("soniox_live_preview_opacity_percent")
            }
          />
          <SettingContainer
            id="settings-preview-confirmed-color"
            title={uiText("uiText.Confirmed_Text_Color_05651a6")}
            description={uiText("uiText.Color_of_text_that_is_5b4f81a")}
            descriptionMode="inline"
            grouped={true}
            disabled={!sonioxLivePreviewEnabled}
          >
            <div className="flex items-center gap-3">
              <input
                type="color"
                value={sonioxLivePreviewFontColor}
                onChange={(event) =>
                  void updateSetting(
                    "soniox_live_preview_font_color" as any,
                    event.target.value as any,
                  )
                }
                disabled={
                  !sonioxLivePreviewEnabled ||
                  isUpdating("soniox_live_preview_font_color")
                }
                className="h-8 w-12 rounded border border-(--line,#3c3c3c) bg-transparent disabled:opacity-40"
              />
              <span className="text-xs text-(--ink-3,#a0a0a0) font-mono">
                {sonioxLivePreviewFontColor}
              </span>
            </div>
          </SettingContainer>
          <SettingContainer
            id="settings-preview-draft-color"
            title={uiText("uiText.Live_Draft_Color_e17352d")}
            description={uiText("uiText.Color_of_text_that_is_b63cc86")}
            descriptionMode="inline"
            grouped={true}
            disabled={!sonioxLivePreviewEnabled}
          >
            <div className="flex items-center gap-3">
              <input
                type="color"
                value={sonioxLivePreviewInterimFontColor}
                onChange={(event) =>
                  void updateSetting(
                    "soniox_live_preview_interim_font_color" as any,
                    event.target.value as any,
                  )
                }
                disabled={
                  !sonioxLivePreviewEnabled ||
                  isUpdating("soniox_live_preview_interim_font_color")
                }
                className="h-8 w-12 rounded border border-(--line,#3c3c3c) bg-transparent disabled:opacity-40"
              />
              <span className="text-xs text-(--ink-3,#a0a0a0) font-mono">
                {sonioxLivePreviewInterimFontColor}
              </span>
            </div>
          </SettingContainer>
          <SettingContainer
            id="settings-preview-accent-color"
            title={uiText("uiText.Live_Preview_Accent_Color_9c8e71c")}
            description={uiText("uiText.Header_and_accent_color_b0548e9")}
            descriptionMode="inline"
            grouped={true}
            disabled={!sonioxLivePreviewEnabled}
          >
            <div className="flex items-center gap-3">
              <input
                type="color"
                value={sonioxLivePreviewAccentColor}
                onChange={(event) =>
                  void updateSetting(
                    "soniox_live_preview_accent_color" as any,
                    event.target.value as any,
                  )
                }
                disabled={
                  !sonioxLivePreviewEnabled ||
                  isUpdating("soniox_live_preview_accent_color")
                }
                className="h-8 w-12 rounded border border-(--line,#3c3c3c) bg-transparent disabled:opacity-40"
              />
              <span className="text-xs text-(--ink-3,#a0a0a0) font-mono">
                {sonioxLivePreviewAccentColor}
              </span>
            </div>
          </SettingContainer>
          <Slider
            id="settings-preview-draft-opacity"
            label={uiText("uiText.Live_Draft_Opacity_46890cb")}
            description={uiText("uiText.How_faded_the_Live_Draft_e1b0739")}
            descriptionMode="inline"
            grouped={true}
            min={20}
            max={95}
            step={1}
            value={sonioxLivePreviewInterimOpacityPercent}
            formatValue={(value) => `${Math.round(value)}%`}
            onChange={(value) =>
              void updateSetting(
                "soniox_live_preview_interim_opacity_percent" as any,
                Math.round(value) as any,
              )
            }
            disabled={
              !sonioxLivePreviewEnabled ||
              isUpdating("soniox_live_preview_interim_opacity_percent")
            }
          />
          </LivePreviewSubsection>
          {usesHandyNativeLocalStreaming ? (
          <LivePreviewSubsection
            title={uiText("uiText.Handy_Native_Local_Streaming_acbb51c")}
            description={uiText("uiText.The_selected_local_model_uses_0aef04e")}
            disabled={!sonioxLivePreviewEnabled}
          >
          <SettingContainer
            title={uiText("uiText.Native_streaming_model_selected_70975e9")}
            description={`${selectedLocalModel?.name ?? "This model"} sends audio directly to Handy streaming while the Live Preview workflow is active. Legacy Auto Flush is not used for this model.`}
            descriptionMode="inline"
            grouped={true}
            disabled={!sonioxLivePreviewEnabled}
          >
            <span
              className="inline-flex items-center gap-1.5 rounded-full border border-yellow-300/30 bg-yellow-300/10 px-2.5 py-1 text-xs font-semibold text-yellow-200"
              title={uiText("uiText.Handy_native_streaming_9d238f2")}
            >
              <span aria-hidden="true">⚡</span>
              {uiText("uiText.Handy_streaming_8805dc4")}
            </span>
          </SettingContainer>
          <SettingContainer
            title={
              <div className="flex items-center gap-1">
                <span>{uiText("uiText.Show_interim_chunks_longer_gray_1d4e901")}</span>
                <InfoTooltip
                  wide={true}
                  content={
                    <>
                      <strong>{uiText("uiText.What_this_changes_2f75c24")}</strong>
                      <br />
                      {uiText("uiText.Some_native_streaming_models_first_7689c7d")}
                      <br />
                      <br />
                      <strong>{uiText("uiText.When_enabled_7730751")}</strong>
                      <br />
                      {uiText("uiText.Voxtral_keeps_its_tentative_tail_ef3829f")}
                      <br />
                      <br />
                      <strong>{uiText("uiText.Safety_db6e7e4")}</strong>
                      <br />
                      {uiText("uiText.This_affects_Preview_only_Gray_af2d9d6")}
                      <br />
                      <br />
                      {uiText("uiText.Models_that_publish_final_chunks_f4b7860")}
                    </>
                  }
                />
              </div>
            }
            description={uiText("uiText.Keep_the_models_tentative_prediction_0747ecb")}
            descriptionMode="inline"
            grouped={true}
            disabled={!sonioxLivePreviewEnabled}
          >
            <ToggleSwitch
              checked={nativeStreamingShowInterimLonger}
              onChange={(enabled) =>
                void updateSetting(
                  "native_streaming_show_interim_longer" as any,
                  enabled as any,
                )
              }
              disabled={
                !sonioxLivePreviewEnabled ||
                isUpdating("native_streaming_show_interim_longer")
              }
            />
          </SettingContainer>
          <div className="px-6 pt-2 text-xs leading-relaxed text-(--ink-4,#8f8f8f)">
            {uiText("uiText.Legacy_Auto_Flush_settings_are_4547bcb")}
          </div>
          </LivePreviewSubsection>
          ) : (
          <LivePreviewSubsection
            title={uiText("uiText.Legacy_Local_Streaming_Preview_2543255")}
            description={uiText("uiText.Old_chunkbased_local_preview_mode_5ad26de")}
            disabled={!sonioxLivePreviewEnabled}
          >
          <SettingContainer
            id="settings-preview-legacy-updates"
            title={uiText("uiText.Enable_Legacy_Local_Preview_Updates_2544dc5")}
            description={uiText("uiText.Use_the_old_local_autoflush_a5469e4")}
            descriptionMode="inline"
            grouped={true}
            disabled={!sonioxLivePreviewEnabled}
          >
            <ToggleSwitch
              checked={localPreviewAutoFlushEnabled}
              onChange={(enabled) =>
                void updateSetting(
                  "local_preview_auto_flush_enabled" as any,
                  enabled as any,
                )
              }
              disabled={
                !sonioxLivePreviewEnabled ||
                isUpdating("local_preview_auto_flush_enabled")
              }
            />
          </SettingContainer>
          <Slider
            id="settings-preview-legacy-period"
            label={uiText("uiText.Legacy_Update_Period_4786667")}
            description={uiText("uiText.How_often_the_legacy_local_f1a266d")}
            descriptionMode="inline"
            grouped={true}
            min={LOCAL_PREVIEW_AUTO_FLUSH_INTERVAL_MIN_MS}
            max={LOCAL_PREVIEW_AUTO_FLUSH_INTERVAL_MAX_MS}
            step={500}
            value={clampToRange(
              localPreviewAutoFlushIntervalMs,
              LOCAL_PREVIEW_AUTO_FLUSH_INTERVAL_MIN_MS,
              LOCAL_PREVIEW_AUTO_FLUSH_INTERVAL_MAX_MS,
            )}
            formatValue={(value) => `${(value / 1000).toFixed(1)} s`}
            onChange={() => {}}
            onChangeComplete={(value) =>
              void updateSetting(
                "local_preview_auto_flush_interval_ms" as any,
                clampToRange(
                  value,
                  LOCAL_PREVIEW_AUTO_FLUSH_INTERVAL_MIN_MS,
                  LOCAL_PREVIEW_AUTO_FLUSH_INTERVAL_MAX_MS,
                ) as any,
              )
            }
            disabled={
              !sonioxLivePreviewEnabled ||
              !localPreviewAutoFlushEnabled ||
              isUpdating("local_preview_auto_flush_interval_ms")
            }
          />
          <Slider
            id="settings-preview-legacy-overlap"
            label={uiText("uiText.Legacy_Chunk_Overlap_ff030e4")}
            description={uiText("uiText.Audio_kept_as_context_across_ff28e24")}
            descriptionMode="inline"
            grouped={true}
            min={LOCAL_PREVIEW_AUTO_FLUSH_OVERLAP_MIN_MS}
            max={LOCAL_PREVIEW_AUTO_FLUSH_OVERLAP_MAX_MS}
            step={100}
            value={clampToRange(
              localPreviewAutoFlushOverlapMs,
              LOCAL_PREVIEW_AUTO_FLUSH_OVERLAP_MIN_MS,
              LOCAL_PREVIEW_AUTO_FLUSH_OVERLAP_MAX_MS,
            )}
            formatValue={(value) => `${Math.round(value)} ms`}
            onChange={() => {}}
            onChangeComplete={(value) =>
              void updateSetting(
                "local_preview_auto_flush_overlap_ms" as any,
                clampToRange(
                  value,
                  LOCAL_PREVIEW_AUTO_FLUSH_OVERLAP_MIN_MS,
                  LOCAL_PREVIEW_AUTO_FLUSH_OVERLAP_MAX_MS,
                ) as any,
              )
            }
            disabled={
              !sonioxLivePreviewEnabled ||
              !localPreviewAutoFlushEnabled ||
              isUpdating("local_preview_auto_flush_overlap_ms")
            }
          />
          <SettingContainer
            id="settings-preview-sliding-lm"
            title={uiText("uiText.Sliding_LM_Window_43141c1")}
            description={uiText("uiText.After_deterministic_autoflush_updates_the_afb23ed")}
            descriptionMode="inline"
            grouped={true}
            disabled={!sonioxLivePreviewEnabled || !localPreviewAutoFlushEnabled}
          >
            <ToggleSwitch
              checked={slidingLmWindowEnabled}
              onChange={(enabled) =>
                void updateSetting(
                  "soniox_live_preview_sliding_lm_window_enabled" as any,
                  enabled as any,
                )
              }
              disabled={
                !sonioxLivePreviewEnabled ||
                !localPreviewAutoFlushEnabled ||
                isUpdating("soniox_live_preview_sliding_lm_window_enabled")
              }
            />
          </SettingContainer>
          <Slider
            id="settings-preview-sliding-lm-tail"
            label={uiText("uiText.Sliding_LM_Editable_Tail_4f2b270")}
            description={uiText("uiText.How_many_recent_words_the_6125733")}
            descriptionMode="inline"
            grouped={true}
            min={SLIDING_LM_WINDOW_TAIL_WORDS_MIN}
            max={SLIDING_LM_WINDOW_TAIL_WORDS_MAX}
            step={10}
            value={clampToRange(
              slidingLmWindowTailWords,
              SLIDING_LM_WINDOW_TAIL_WORDS_MIN,
              SLIDING_LM_WINDOW_TAIL_WORDS_MAX,
            )}
            formatValue={(value) => `${Math.round(value)} words`}
            onChange={() => {}}
            onChangeComplete={(value) =>
              void updateSetting(
                "soniox_live_preview_sliding_lm_window_tail_words" as any,
                clampToRange(
                  value,
                  SLIDING_LM_WINDOW_TAIL_WORDS_MIN,
                  SLIDING_LM_WINDOW_TAIL_WORDS_MAX,
                ) as any,
              )
            }
            disabled={
              !sonioxLivePreviewEnabled ||
              !localPreviewAutoFlushEnabled ||
              !slidingLmWindowEnabled ||
              isUpdating("soniox_live_preview_sliding_lm_window_tail_words")
            }
          />
          <SettingContainer
            id="settings-preview-sliding-lm-prompt"
            title={uiText("uiText.Sliding_LM_Prompt_082f117")}
            description={uiText("uiText.Available_variables_stablecontext_editabletai_42f34db")}
            descriptionMode="inline"
            grouped={true}
            disabled={
              !sonioxLivePreviewEnabled ||
              !localPreviewAutoFlushEnabled ||
              !slidingLmWindowEnabled
            }
          >
            <div className="w-full max-w-[520px] space-y-2">
              <Textarea
                value={slidingLmPromptDraft}
                onChange={(event) => setSlidingLmPromptDraft(event.target.value)}
                onBlur={() => {
                  if (slidingLmPromptDraft !== slidingLmWindowPrompt) {
                    void updateSetting(
                      "soniox_live_preview_sliding_lm_window_prompt" as any,
                      slidingLmPromptDraft as any,
                    );
                  }
                }}
                disabled={
                  !sonioxLivePreviewEnabled ||
                  !localPreviewAutoFlushEnabled ||
                  !slidingLmWindowEnabled ||
                  isUpdating("soniox_live_preview_sliding_lm_window_prompt")
                }
                className="w-full min-h-[220px] font-mono text-xs"
              />
              <button
                type="button"
                onClick={() => {
                  setSlidingLmPromptDraft(DEFAULT_SLIDING_LM_WINDOW_PROMPT);
                  void updateSetting(
                    "soniox_live_preview_sliding_lm_window_prompt" as any,
                    DEFAULT_SLIDING_LM_WINDOW_PROMPT as any,
                  );
                }}
                disabled={
                  !sonioxLivePreviewEnabled ||
                  !localPreviewAutoFlushEnabled ||
                  !slidingLmWindowEnabled ||
                  isUpdating("soniox_live_preview_sliding_lm_window_prompt")
                }
                className="px-3 py-1.5 bg-(--raised,#2b2b2b) hover:bg-(--lifted,#3c3c3c) disabled:opacity-50 border border-(--line,#3c3c3c) rounded-lg text-xs text-gray-200 font-medium transition-colors"
              >
                {uiText("uiText.Reset_prompt_0a300af")}
              </button>
            </div>
          </SettingContainer>
          <div className="px-6 pt-2 text-xs leading-relaxed text-(--ink-4,#8f8f8f)">
            <p className="font-semibold text-(--ink-3,#b8b8b8)">
              {uiText("uiText.What_to_expect_when_this_8517c2c")}
            </p>
            <p className="mt-1">
              {uiText("uiText.While_you_keep_recording_local_67e6b2d")}
            </p>
            <p className="mt-2">
              {uiText("uiText.This_is_a_slidingwindow_experiment_ed2d4e1")}
            </p>
            <p className="mt-2 font-semibold text-(--ink-3,#b8b8b8)">
              {uiText("uiText.Recommended_starting_points_fcfd2c5")}
            </p>
            <ul className="mt-1 list-disc space-y-1 pl-5">
              <li>
                {uiText("uiText.Balanced_68_s_period_7001000_9b19fbb")}
              </li>
              <li>
                {uiText("uiText.Faster_feedback_254_s_period_f6d0c29")}
              </li>
              <li>
                {uiText("uiText.Safer_long_dictation_1012_s_e6acc72")}
              </li>
            </ul>
            <p className="mt-2">
              {uiText("uiText.Example_if_you_speak_continuously_a22425e")}
            </p>
          </div>
          </LivePreviewSubsection>
          )}
        </SettingsGroup>
      )}

      {isWindows && (
        <SettingsGroup
          id="settings-voice-activation-button"
          title={t(
            "settings.userInterface.voiceActivationButton.title",
            "Voice Activation Button",
          )}
        >
          <SettingContainer
            title={t(
              "settings.userInterface.voiceActivationButton.spawnTitle",
              "Spawn Voice Activation Button",
            )}
            description={t(
              "settings.userInterface.voiceActivationButton.spawnDescription",
              "Open a floating on-screen voice activation button window.",
            )}
            descriptionMode="inline"
            grouped={true}
          >
            <button
              type="button"
              onClick={handleSpawnVoiceButton}
              className="px-3 py-1.5 bg-(--raised,#2b2b2b) hover:bg-(--lifted,#3c3c3c) border border-(--line,#3c3c3c) rounded-lg text-xs text-gray-200 font-medium transition-colors"
            >
              {t(
                "settings.userInterface.voiceActivationButton.spawnAction",
                "Spawn button",
              )}
            </button>
          </SettingContainer>
          <div className="mx-3 rounded-lg border border-amber-500/25 bg-amber-500/10 px-3 py-2 text-xs leading-relaxed text-amber-200/90">
            {t(
              "settings.userInterface.voiceActivationButton.manualProfileNotice",
              "This button always uses the profile selected manually, and its recording overlay omits the active-application indicator. Automatic application profiles apply only to the main Transcribe hotkey because clicking this window changes the active Windows application.",
            )}
          </div>
          <SettingContainer
            id="settings-voice-button-always-on-top"
            title={uiText("uiText.Show_AOT_Toggle_in_Button_9e4e7ec")}
            description={uiText("uiText.Show_the_bottom_alwaysontop_control_23fafbe")}
            descriptionMode="inline"
            grouped={true}
          >
            <ToggleSwitch
              checked={voiceButtonShowAotToggle}
              onChange={(enabled) =>
                void updateSetting(
                  "voice_button_show_aot_toggle" as any,
                  enabled as any,
                )
              }
              disabled={isUpdating("voice_button_show_aot_toggle")}
            />
          </SettingContainer>
          <SettingContainer
            id="settings-voice-button-single-click-close"
            title={uiText("uiText.Pressing_x_once_not_twice_13bfe6a")}
            description={uiText("uiText.When_enabled_one_click_on_b398e5e")}
            descriptionMode="inline"
            grouped={true}
          >
            <ToggleSwitch
              checked={voiceButtonSingleClickClose}
              onChange={(enabled) =>
                void updateSetting(
                  "voice_button_single_click_close" as any,
                  enabled as any,
                )
              }
              disabled={isUpdating("voice_button_single_click_close")}
            />
          </SettingContainer>
          <HandyShortcut shortcutId="spawn_button" grouped={true} />
        </SettingsGroup>
      )}

      <SettingsGroup title={t("settings.advanced.window.title")}>
        <ToggleSwitch
          id="settings-remember-window-size"
          checked={getSetting("remember_window_size") ?? true}
          onChange={(enabled) => updateSetting("remember_window_size", enabled)}
          isUpdating={isUpdating("remember_window_size")}
          label={t("settings.advanced.window.rememberSize.label")}
          description={t("settings.advanced.window.rememberSize.description")}
          descriptionMode="tooltip"
          grouped={true}
        />
        <ToggleSwitch
          id="settings-remember-window-position"
          checked={getSetting("remember_window_position") ?? true}
          onChange={(enabled) => updateSetting("remember_window_position", enabled)}
          isUpdating={isUpdating("remember_window_position")}
          label={t("settings.advanced.window.rememberPosition.label")}
          description={t("settings.advanced.window.rememberPosition.description")}
          descriptionMode="tooltip"
          grouped={true}
        />
      </SettingsGroup>
    </div>
  );
};
