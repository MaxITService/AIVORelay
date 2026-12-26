import { shortcutMessage } from "@/lib/utils/shortcutEngineErrorToast";
import { sessionToast as toast } from "@/lib/sessionToast";
import { cliSettings, requiresOptIn } from "@/lib/subscriptionCli";
import { openCliSettings } from "../post-processing/CliStatusPanel";
import React, { useEffect, useState } from "react";
import { Trans, useTranslation } from "react-i18next";
import { type } from "@tauri-apps/plugin-os";
import { AlertTriangle } from "lucide-react";
import { LogDirectory } from "./LogDirectory";
import { SettingsDirectory } from "./SettingsDirectory";
import { LogLevelSelector } from "./LogLevelSelector";
import { DevConsoleLogLevelSelector } from "./DevConsoleLogLevelSelector";
import { ShortcutEngineSelector } from "./ShortcutEngineSelector";
import { LinuxShortcutBackend } from "./LinuxShortcutBackend";
import { SettingsGroup } from "../../ui/SettingsGroup";
import { SettingContainer } from "../../ui/SettingContainer";
import { AlwaysOnMicrophone } from "../AlwaysOnMicrophone";
import { SoundPicker } from "../SoundPicker";
import { LazyStreamClose } from "./LazyStreamClose";
import { AirPodsMode } from "./AirPodsMode";
import { RecordingBuffer } from "./RecordingBuffer";
import { DictationQuickTapThreshold } from "./DictationQuickTapThreshold";
import { CommittedNumberInput } from "../text-to-speech/CommittedNumberInput";
import { ClamshellMicrophoneSelector } from "../ClamshellMicrophoneSelector";
import { UpdateChecksToggle } from "../UpdateChecksToggle";
import { ToggleSwitch } from "../../ui/ToggleSwitch";
import { ConfirmationModal } from "../../ui/ConfirmationModal";
import { useSettings } from "../../../hooks/useSettings";
import { OPEN_FIRST_START_WIZARD_EVENT } from "../../../constants/appEvents";
import { SessionToastHistory } from "./SessionToastHistory";
import {
  isNotesAvailable,
  notesAvailability,
} from "../../../lib/notesAvailability";

export const DebugSettings: React.FC = () => {
  const { t } = useTranslation();
  const {
    updateSetting,
    isUpdating,
    settings,
    refreshSettings,
    updateRemoteSttUnsafeLogSecrets,
  } = useSettings();
  const [cliOptIn, setCliOptIn] = useState(false);
  useEffect(() => { void requiresOptIn().then(setCliOptIn).catch(() => {}); }, []);
  const isLinux = type() === "linux";
  const holdMs = settings?.shortcut_hold_threshold_ms ?? 300;
  const isWindows = type() === "windows";

  // Modal states
  const [showVoiceCommandsWarning, setShowVoiceCommandsWarning] =
    useState(false);
  const [showSecretLoggingWarning, setShowSecretLoggingWarning] =
    useState(false);
  const [showNotesWarning, setShowNotesWarning] = useState(false);
  // Store builds and packaged installs never offer Notes; hide the toggle there.
  const [notesAvailable, setNotesAvailable] = useState(isNotesAvailable);
  useEffect(() => {
    void notesAvailability.then(setNotesAvailable);
  }, []);
  const [showTranscriptionLoggingWarning, setShowTranscriptionLoggingWarning] =
    useState(false);

  const betaVoiceCommandsEnabled =
    (settings as any)?.beta_voice_commands_enabled ?? false;
  const betaNotesEnabled = settings?.beta_notes_enabled ?? false;
  const unsafeLogSecrets = settings?.remote_stt?.unsafe_log_secrets ?? false;
  const logTranscriptionText = settings?.log_transcription_text ?? false;

  const handleVoiceCommandsToggle = (enabled: boolean) => {
    if (enabled) {
      setShowVoiceCommandsWarning(true);
    } else {
      void (async () => {
        await updateSetting("beta_voice_commands_enabled" as any, false);
        await refreshSettings();
      })();
    }
  };

  const handleOpenFirstStartWizard = () => {
    window.dispatchEvent(new Event(OPEN_FIRST_START_WIZARD_EVENT));
  };

  const handleSecretLoggingToggle = (enabled: boolean) => {
    if (enabled) {
      setShowSecretLoggingWarning(true);
    } else {
      void updateRemoteSttUnsafeLogSecrets(false);
    }
  };

  const handleTranscriptionLoggingToggle = (enabled: boolean) => {
    if (enabled) {
      setShowTranscriptionLoggingWarning(true);
    } else {
      void updateSetting("log_transcription_text", false);
    }
  };

  return (
    <div className="max-w-3xl w-full mx-auto space-y-6">
      <SessionToastHistory />

      <SettingsGroup title={t("settings.debug.title")}>
        <SettingsDirectory grouped={true} />
        <LogDirectory grouped={true} />
        <LogLevelSelector grouped={true} />
        {import.meta.env.DEV && <DevConsoleLogLevelSelector grouped={true} />}
        <ToggleSwitch
          id="settings-secret-logging"
          checked={unsafeLogSecrets}
          onChange={handleSecretLoggingToggle}
          isUpdating={isUpdating("remote_stt_unsafe_log_secrets")}
          label={t("settings.debug.unsafeSecretLogging.title")}
          description={t("settings.debug.unsafeSecretLogging.description")}
          descriptionMode="inline"
          grouped={true}
        />
        {unsafeLogSecrets && (
          <div className="mx-4 mb-3 p-3 bg-red-500/10 border border-red-500/40 rounded-lg">
            <div className="flex items-start gap-2">
              <AlertTriangle className="w-4 h-4 text-red-400 mt-0.5 flex-shrink-0" />
              <p className="text-xs font-semibold text-red-200/90">
                {t("settings.debug.unsafeSecretLogging.activeWarning")}
              </p>
            </div>
          </div>
        )}
        <ToggleSwitch
          id="settings-transcription-text-logging"
          checked={logTranscriptionText}
          onChange={handleTranscriptionLoggingToggle}
          isUpdating={isUpdating("log_transcription_text")}
          label={t("settings.debug.transcriptionTextLogging.title")}
          description={t("settings.debug.transcriptionTextLogging.description")}
          descriptionMode="inline"
          grouped={true}
        />
        {logTranscriptionText && (
          <div className="mx-4 mb-3 p-3 bg-red-500/10 border border-red-500/40 rounded-lg">
            <div className="flex items-start gap-2">
              <AlertTriangle className="w-4 h-4 text-red-400 mt-0.5 flex-shrink-0" />
              <p className="text-xs font-semibold text-red-200/90">
                {t("settings.debug.transcriptionTextLogging.activeWarning")}
              </p>
            </div>
          </div>
        )}
        <UpdateChecksToggle descriptionMode="tooltip" grouped={true} />
        <SoundPicker
          label={t("settings.debug.soundTheme.label")}
          description={t("settings.debug.soundTheme.description")}
        />
        <AlwaysOnMicrophone descriptionMode="tooltip" grouped={true} />
        <ClamshellMicrophoneSelector descriptionMode="tooltip" grouped={true} />
        <RecordingBuffer descriptionMode="tooltip" grouped={true} />
        <DictationQuickTapThreshold />
      </SettingsGroup>

      {/* Beta Features Section */}
      <SettingsGroup title={t("settings.debug.experimentalFeatures.title")}>
        <div className="px-3 pt-3">
          <div className="flex items-start gap-2 rounded-lg border border-yellow-500/30 bg-yellow-500/10 px-3 py-2.5">
            <AlertTriangle className="w-4 h-4 text-yellow-400 mt-0.5 flex-shrink-0" />
            <p className="text-sm text-yellow-200/90">
              {t("settings.debug.experimentalFeatures.warning")}
            </p>
          </div>
        </div>

        {cliOptIn && <SettingContainer id="settings-beta-cli-post-processing"
          title={t("settings.debug.experimentalFeatures.cliPostProcessing.title")}
          description={t("settings.debug.experimentalFeatures.cliPostProcessing.description")}
          descriptionMode="inline" grouped>
          <div className="flex items-center gap-3">
            <button type="button" className="text-sm underline" onClick={() => openCliSettings("postprocessing")}>
              {t("settings.postProcessing.cli.openProvider")}
            </button>
            <ToggleSwitch checked={cliSettings(settings)?.beta_cli_post_processing_enabled ?? false}
              disabled={isUpdating("beta_cli_post_processing_enabled")}
              onChange={enabled => void updateSetting("beta_cli_post_processing_enabled" as any, enabled)} />
          </div>
        </SettingContainer>}

        {notesAvailable && (
          <>
            <SettingContainer
              id="settings-beta-notes"
              title={t("settings.debug.notes.title")}
              description={t("settings.debug.notes.description")}
              descriptionMode="inline"
              grouped={true}
            >
              <ToggleSwitch
                checked={betaNotesEnabled}
                onChange={(enabled) =>
                  enabled
                    ? setShowNotesWarning(true)
                    : void updateSetting("beta_notes_enabled", false)
                }
                disabled={isUpdating("beta_notes_enabled")}
              />
            </SettingContainer>
            {betaNotesEnabled && (
              <div className="mx-4 mb-3 p-3 bg-red-500/10 border border-red-500/30 rounded-lg">
                <div className="flex items-start gap-2">
                  <AlertTriangle className="w-4 h-4 text-red-400 mt-0.5 flex-shrink-0" />
                  <p className="text-xs text-red-200/80">
                    {t("settings.debug.notes.warning")}
                  </p>
                </div>
              </div>
            )}
          </>
        )}

        {type() === "macos" && <AirPodsMode />}
        {isLinux && <LinuxShortcutBackend />}

        {/* Voice Commands Toggle - Windows only */}
        {isWindows && (
          <>
            <LazyStreamClose descriptionMode="tooltip" grouped={true} />
            <SettingContainer
              id="settings-beta-voice-commands"
              title={t("settings.debug.voiceCommands.title")}
              description={t("settings.debug.voiceCommands.description")}
              descriptionMode="inline"
              grouped={true}
            >
              <ToggleSwitch
                checked={betaVoiceCommandsEnabled}
                onChange={handleVoiceCommandsToggle}
                disabled={isUpdating("beta_voice_commands_enabled")}
              />
            </SettingContainer>
            {betaVoiceCommandsEnabled && (
              <div className="mx-4 mb-3 p-3 bg-red-500/10 border border-red-500/30 rounded-lg">
                <div className="flex items-start gap-2">
                  <AlertTriangle className="w-4 h-4 text-red-400 mt-0.5 flex-shrink-0" />
                  <div className="text-xs text-red-200/80">
                    <p className="font-semibold mb-1">
                      {t("settings.debug.voiceCommands.warningTitle")}
                    </p>
                    <p>
                      <Trans
                        i18nKey="settings.debug.voiceCommands.warningMessage"
                        components={{ strong: <strong /> }}
                      />
                    </p>
                  </div>
                </div>
              </div>
            )}

            {/* Shortcut Engine Selector - Windows only */}
            <ShortcutEngineSelector />
          </>
        )}
        <div id="settings-stt-stream-upload">
          <ToggleSwitch
            checked={(settings as any)?.llm_stt_stream_upload ?? false}
            isUpdating={isUpdating("llm_stt_stream_upload")}
            onChange={(enabled) => void updateSetting("llm_stt_stream_upload" as any, enabled)}
            label={t("settings.debug.sttStreamUpload.title")}
            description={t("settings.debug.sttStreamUpload.description")}
            descriptionMode="inline"
            grouped
          />
        </div>
        <div id="settings-shared-shortcut">
          <ToggleSwitch
            checked={settings?.allow_shared_profile_shortcuts ?? false}
            isUpdating={isUpdating("allow_shared_profile_shortcuts")}
            onChange={(enabled) => updateSetting("allow_shared_profile_shortcuts", enabled, { throwOnError: true })
              .catch(error => { toast.error(shortcutMessage(error, t)); })}
            label={t("sharedShortcut.title")}
            description={t("sharedShortcut.description", { holdMs })}
            descriptionMode="inline"
            grouped
          />
          <ToggleSwitch
            checked={settings?.shared_shortcut_show_profile ?? false}
            isUpdating={isUpdating("shared_shortcut_show_profile")}
            onChange={enabled => void updateSetting("shared_shortcut_show_profile", enabled)}
            label={t("sharedShortcut.showProfile")}
            description={t("sharedShortcut.showProfileHelp")}
            descriptionMode="inline"
            grouped
          />
          <SettingContainer
            id="settings-shortcut-hold-threshold"
            title={t("shortcutHoldThreshold.title")}
            description={t("shortcutHoldThreshold.description")}
            descriptionMode="inline"
            grouped
          >
            <CommittedNumberInput
              value={holdMs}
              min={50}
              max={1000}
              onCommit={(value) => updateSetting("shortcut_hold_threshold_ms", value)}
              disabled={isUpdating("shortcut_hold_threshold_ms")}
              aria-label={t("shortcutHoldThreshold.title")}
              className="w-24"
            />
          </SettingContainer>
        </div>
      </SettingsGroup>

      <SettingsGroup title={t("settings.debug.tools.title")}>
        <SettingContainer
          id="settings-first-start-wizard"
          title={t("settings.debug.firstStartWizard.title")}
          description={t("settings.debug.firstStartWizard.description")}
          descriptionMode="inline"
          grouped={true}
        >
          <button
            type="button"
            onClick={handleOpenFirstStartWizard}
            className="px-3 py-1.5 bg-(--raised,#2b2b2b) hover:bg-(--lifted,#3c3c3c) border border-(--line,#3c3c3c) rounded-lg text-xs text-gray-200 font-medium transition-colors"
          >
            {t("settings.debug.firstStartWizard.button")}
          </button>
        </SettingContainer>
      </SettingsGroup>

      {/* Confirmation modals for dangerous debug features */}
      <ConfirmationModal
        isOpen={showSecretLoggingWarning}
        onClose={() => setShowSecretLoggingWarning(false)}
        onConfirm={() => {
          setShowSecretLoggingWarning(false);
          void updateRemoteSttUnsafeLogSecrets(true);
        }}
        title={t("settings.debug.unsafeSecretLogging.confirmationTitle")}
        message={t("settings.debug.unsafeSecretLogging.confirmationMessage")}
        confirmText={t("settings.debug.unsafeSecretLogging.confirm")}
        cancelText={t("settings.debug.unsafeSecretLogging.cancel")}
        variant="danger"
      />

      <ConfirmationModal
        isOpen={showTranscriptionLoggingWarning}
        onClose={() => setShowTranscriptionLoggingWarning(false)}
        onConfirm={() => {
          setShowTranscriptionLoggingWarning(false);
          void updateSetting("log_transcription_text", true);
        }}
        title={t("settings.debug.transcriptionTextLogging.confirmationTitle")}
        message={t(
          "settings.debug.transcriptionTextLogging.confirmationMessage",
        )}
        confirmText={t("settings.debug.transcriptionTextLogging.confirm")}
        cancelText={t("settings.debug.transcriptionTextLogging.cancel")}
        variant="danger"
      />

      <ConfirmationModal
        isOpen={showNotesWarning}
        onClose={() => setShowNotesWarning(false)}
        onConfirm={() => {
          setShowNotesWarning(false);
          void updateSetting("beta_notes_enabled", true);
        }}
        title={t("settings.debug.notes.confirmationTitle")}
        message={t("settings.debug.notes.warning")}
        confirmText={t("settings.debug.notes.confirm")}
        cancelText={t("settings.debug.notes.cancel")}
        variant="danger"
      />

      <ConfirmationModal
        isOpen={showVoiceCommandsWarning}
        onClose={() => setShowVoiceCommandsWarning(false)}
        onConfirm={() => {
          void updateSetting("beta_voice_commands_enabled" as any, true);
        }}
        title={t("settings.debug.voiceCommands.confirmationTitle")}
        message={t("settings.debug.voiceCommands.confirmationMessage")}
        confirmText={t("settings.debug.voiceCommands.confirm")}
        cancelText={t("settings.debug.voiceCommands.cancel")}
        variant="danger"
      />
    </div>
  );
};
