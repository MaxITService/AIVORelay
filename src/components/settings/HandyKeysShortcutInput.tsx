import React, { useCallback, useEffect, useRef, useState } from "react";
import { listen } from "@tauri-apps/api/event";
import { invoke } from "@tauri-apps/api/core";
import { type } from "@tauri-apps/plugin-os";
import { useTranslation } from "react-i18next";
import {
  formatKeyCombination,
  isModifierOnlyShortcut,
  type OSType,
} from "../../lib/utils/keyboard";
import { useSettings } from "../../hooks/useSettings";
import { ShortcutActions } from "../ui/ShortcutActions";
import { Keycaps } from "../ui/Keycaps";
import { SettingContainer } from "../ui/SettingContainer";
import { sessionToast as toast } from "@/lib/sessionToast";
import { showShortcutSetErrorToast } from "../../lib/utils/shortcutEngineErrorToast";
import { listenForPressOutside } from "../../lib/pressOutside";

interface HandyKeysShortcutInputProps {
  descriptionMode?: "inline" | "tooltip";
  grouped?: boolean;
  shortcutId: string;
  disabled?: boolean;
  title?: string;
  description?: string;
  /** Draft mode: record into this value instead of a saved binding. */
  draftBinding?: string;
  onDraftBindingChange?: (binding: string) => void;
}

interface HandyKeysEvent {
  modifiers: string[];
  key: string | null;
  is_key_down: boolean;
  hotkey_string: string;
}

export const HandyKeysShortcutInput: React.FC<HandyKeysShortcutInputProps> = ({
  descriptionMode = "tooltip",
  grouped = false,
  shortcutId,
  disabled = false,
  title,
  description,
  draftBinding,
  onDraftBindingChange,
}) => {
  const { t } = useTranslation();
  const { getSetting, updateBinding, resetBinding, isUpdating, isLoading } =
    useSettings();
  const [isRecording, setIsRecording] = useState(false);
  const [currentKeys, setCurrentKeys] = useState("");
  const [osType, setOsType] = useState<OSType>("unknown");
  const shortcutRef = useRef<HTMLDivElement | null>(null);
  const unlistenRef = useRef<(() => void) | null>(null);
  const currentKeysRef = useRef("");
  const isDraft = onDraftBindingChange !== undefined;
  const onDraftBindingChangeRef = useRef(onDraftBindingChange);

  const bindings = getSetting("bindings") || {};
  const configuredShortcutEngine =
    (getSetting("shortcut_engine") as string | undefined) ?? "handy_keys";

  useEffect(() => {
    onDraftBindingChangeRef.current = onDraftBindingChange;
  }, [onDraftBindingChange]);

  useEffect(() => {
    try {
      const detectedType = type();
      setOsType(
        detectedType === "macos" ||
          detectedType === "windows" ||
          detectedType === "linux"
          ? detectedType
          : "unknown",
      );
    } catch (error) {
      console.error("Error detecting OS type:", error);
      setOsType("unknown");
    }
  }, []);

  const stopRecordingSession = useCallback(async () => {
    if (unlistenRef.current) {
      unlistenRef.current();
      unlistenRef.current = null;
    }

    await invoke("stop_handy_keys_recording").catch(console.error);
    await invoke("resume_all_bindings").catch(console.error);
    setIsRecording(false);
    setCurrentKeys("");
    currentKeysRef.current = "";
  }, []);

  const cancelRecording = useCallback(async () => {
    if (!isRecording) return;

    await stopRecordingSession();
  }, [isRecording, stopRecordingSession]);

  useEffect(() => {
    if (!isRecording) return;

    let disposed = false;
    let committing = false;

    const setupListener = async () => {
      const unlisten = await listen<HandyKeysEvent>(
        "handy-keys-event",
        async (event) => {
          if (disposed || committing) return;

          const { hotkey_string, is_key_down } = event.payload;

          if (is_key_down && hotkey_string) {
            currentKeysRef.current = hotkey_string;
            setCurrentKeys(hotkey_string);
            return;
          }

          if (!is_key_down && currentKeysRef.current) {
            committing = true;
            const nextShortcut = currentKeysRef.current;

            try {
              if (isDraft) {
                onDraftBindingChangeRef.current?.(nextShortcut);
              } else {
                await updateBinding(shortcutId, nextShortcut);
              }

              if (
                osType === "windows" &&
                isModifierOnlyShortcut(nextShortcut)
              ) {
                toast.warning(
                  t("settings.general.shortcut.warnings.modifierOnly"),
                  { duration: 6000 },
                );
              }
            } catch (error) {
              showShortcutSetErrorToast(error, configuredShortcutEngine, t);
            }

            await stopRecordingSession();
          }
        },
      );

      unlistenRef.current = unlisten;
    };

    setupListener().catch((error) => {
      console.error("Failed to listen for handy-keys events:", error);
    });

    const handleEscape = (event: KeyboardEvent) => {
      if (event.key === "Escape") {
        event.preventDefault();
        cancelRecording().catch(console.error);
      }
    };

    window.addEventListener("keydown", handleEscape);

    return () => {
      disposed = true;
      window.removeEventListener("keydown", handleEscape);
      stopRecordingSession().catch(console.error);
    };
  }, [
    cancelRecording,
    isDraft,
    isRecording,
    osType,
    shortcutId,
    stopRecordingSession,
    t,
    updateBinding,
  ]);

  useEffect(() => {
    if (!isRecording) return;

    return listenForPressOutside(
      document,
      (node) => shortcutRef.current?.contains(node) ?? true,
      () => cancelRecording().catch(console.error),
    );
  }, [cancelRecording, isRecording]);

  const startRecording = async () => {
    if (isRecording) return;

    try {
      await invoke("start_handy_keys_recording", { bindingId: shortcutId });
      setIsRecording(true);
      setCurrentKeys("");
      currentKeysRef.current = "";
    } catch (error) {
      await invoke("resume_all_bindings").catch(console.error);
      showShortcutSetErrorToast(error, configuredShortcutEngine, t);
    }
  };

  const formatCurrentKeys = () => {
    if (!currentKeys) {
      return t("settings.general.shortcut.pressKeys");
    }
    return formatKeyCombination(currentKeys, osType);
  };

  if (isLoading && !isDraft) {
    return (
      <SettingContainer
        title={t("settings.general.shortcut.title")}
        description={t("settings.general.shortcut.description")}
        descriptionMode={descriptionMode}
        grouped={grouped}
      >
        <div className="text-sm text-mid-gray">
          {t("settings.general.shortcut.loading")}
        </div>
      </SettingContainer>
    );
  }

  if (Object.keys(bindings).length === 0 && !isDraft) {
    return (
      <SettingContainer
        title={t("settings.general.shortcut.title")}
        description={t("settings.general.shortcut.description")}
        descriptionMode={descriptionMode}
        grouped={grouped}
      >
        <div className="text-sm text-mid-gray">
          {t("settings.general.shortcut.none")}
        </div>
      </SettingContainer>
    );
  }

  const binding = isDraft
    ? { name: title ?? "", description: description ?? "", current_binding: draftBinding ?? "", default_binding: "" }
    : bindings[shortcutId];
  if (!binding) {
    return (
      <SettingContainer
        title={t("settings.general.shortcut.title")}
        description={t("settings.general.shortcut.notFound")}
        descriptionMode={descriptionMode}
        grouped={grouped}
      >
        <div className="text-sm text-mid-gray">
          {t("settings.general.shortcut.none")}
        </div>
      </SettingContainer>
    );
  }

  const translatedName = title ?? t(
    `settings.general.shortcut.bindings.${shortcutId}.name`,
    binding.name,
  );
  const translatedDescription = description ?? t(
    `settings.general.shortcut.bindings.${shortcutId}.description`,
    binding.description,
  );

  return (
    <SettingContainer
      title={translatedName}
      description={translatedDescription}
      descriptionMode={descriptionMode}
      grouped={grouped}
      disabled={disabled}
      layout="horizontal"
    >
      <div className="flex items-center space-x-1">
        {isRecording ? (
          <div
            ref={shortcutRef}
            role="status"
            aria-live="polite"
            className="shortcut-field shortcut-field--recording px-2 py-1 text-sm font-semibold border border-logo-primary bg-logo-primary/30 rounded min-w-[120px] text-center"
          >
            {formatCurrentKeys()}
          </div>
        ) : (
          <button
            type="button"
            className="shortcut-field px-2 py-1 text-sm font-semibold bg-mid-gray/10 border border-mid-gray/80 hover:bg-logo-primary/10 rounded cursor-pointer hover:border-logo-primary min-w-[120px] text-center"
            onClick={startRecording}
            disabled={disabled}
          >
            {binding.current_binding ? (
              <Keycaps
                combination={formatKeyCombination(binding.current_binding, osType)}
              />
            ) : (
              t("settings.general.shortcut.notSet")
            )}
          </button>
        )}
        <ShortcutActions
          value={binding.current_binding}
          defaultValue={binding.default_binding}
          osType={osType}
          disabled={disabled || isRecording || isUpdating(`binding_${shortcutId}`)}
          onClear={() => onDraftBindingChange
            ? onDraftBindingChange("")
            : updateBinding(shortcutId, "").catch(error => showShortcutSetErrorToast(error, configuredShortcutEngine, t))}
          onReset={() => resetBinding(shortcutId).catch(error => showShortcutSetErrorToast(error, configuredShortcutEngine, t))}
        />
      </div>
    </SettingContainer>
  );
};
