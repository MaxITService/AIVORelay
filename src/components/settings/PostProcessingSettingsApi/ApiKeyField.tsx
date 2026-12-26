import { useWebviewBusy } from "@/hooks/useWebviewBusy";
import React, { useCallback, useEffect, useState } from "react";
import { useTranslation } from "react-i18next";
import { invoke } from "@tauri-apps/api/core";

import { ApiKeyEditor, StoredApiKeyDisplay } from "../ApiKeyControls";

type LlmApiKeyFeature = "post_processing" | "ai_replace" | "voice_command";

interface ApiKeyFieldProps {
  onBlur: (value: string) => void | Promise<void>;
  disabled: boolean;
  placeholder?: string;
  className?: string;
  secureStorage: {
    feature: LlmApiKeyFeature;
    providerId: string;
  };
}

export const ApiKeyField: React.FC<ApiKeyFieldProps> = React.memo(
  ({
    onBlur,
    disabled,
    placeholder,
    className = "",
    secureStorage,
  }) => {
    const { t } = useTranslation();
    const [localValue, setLocalValue] = useState("");
    useWebviewBusy(!!localValue);
    const [hasSecureKey, setHasSecureKey] = useState(false);
    const [hasSecureStatusLoaded, setHasSecureStatusLoaded] = useState(false);
    const [isEditingSecureKey, setIsEditingSecureKey] = useState(false);
    const [isCheckingSecureStatus, setIsCheckingSecureStatus] = useState(false);

    const secureFeature = secureStorage.feature;
    const secureProviderId = secureStorage.providerId.trim();
    const containerClassName = `flex-1 min-w-[320px] ${className}`.trim();

    const loadSecureStatus = useCallback(async () => {
      setIsCheckingSecureStatus(true);
      try {
        const hasStoredKey = await invoke<boolean>("llm_has_stored_api_key", {
          feature: secureFeature,
          providerId: secureProviderId,
        });
        setHasSecureKey(Boolean(hasStoredKey));
      } catch (error) {
        console.error("Failed to check secure API key status:", error);
        setHasSecureKey(false);
      } finally {
        setIsCheckingSecureStatus(false);
        setHasSecureStatusLoaded(true);
      }
    }, [secureFeature, secureProviderId]);

    useEffect(() => {
      void loadSecureStatus();
    }, [loadSecureStatus]);

    useEffect(() => {
      if (!hasSecureStatusLoaded) {
        return;
      }
      if (!hasSecureKey) {
        setIsEditingSecureKey(false);
      }
    }, [hasSecureKey, hasSecureStatusLoaded]);

    const handleStartReplace = () => {
      setLocalValue("");
      setIsEditingSecureKey(true);
    };

    const handleCancelReplace = () => {
      setLocalValue("");
      setIsEditingSecureKey(false);
    };

    const handleSaveReplace = async () => {
      const trimmed = localValue.trim();
      if (!trimmed || disabled || isCheckingSecureStatus) return;

      await Promise.resolve(onBlur(trimmed));
      setLocalValue("");
      await loadSecureStatus();
      setIsEditingSecureKey(false);
    };

    const handleClearStoredKey = async () => {
      if (disabled || isCheckingSecureStatus) return;

      await Promise.resolve(onBlur(""));
      setLocalValue("");
      setIsEditingSecureKey(false);
      await loadSecureStatus();
    };

    const handleSaveLocalValue = async () => {
      if (disabled || !localValue.trim()) return;

      await Promise.resolve(onBlur(localValue));
      setLocalValue("");
      await loadSecureStatus();
    };

    const showStoredKeyState =
      hasSecureStatusLoaded &&
      hasSecureKey &&
      !isEditingSecureKey;

    if (showStoredKeyState) {
      return (
        <div className={`flex flex-col gap-2 ${containerClassName}`}>
          <StoredApiKeyDisplay
            disabled={disabled}
            loading={isCheckingSecureStatus}
            onDelete={handleClearStoredKey}
            onReplace={handleStartReplace}
          />
        </div>
      );
    }

    const showReplaceEditor =
      hasSecureKey && isEditingSecureKey;

    if (showReplaceEditor) {
      return (
        <div className={`flex flex-col gap-2 ${containerClassName}`}>
          <ApiKeyEditor
            disabled={disabled}
            loading={isCheckingSecureStatus}
            value={localValue}
            onChange={setLocalValue}
            onSave={handleSaveReplace}
            onCancel={handleCancelReplace}
            placeholder={placeholder}
            showCancel
            hint={t("settings.advanced.remoteStt.apiKey.replaceHint")}
          />
        </div>
      );
    }

    return (
      <div className={`flex flex-col gap-2 ${containerClassName}`}>
        <ApiKeyEditor
          disabled={disabled}
          loading={isCheckingSecureStatus}
          value={localValue}
          onBlur={() => {
            void handleSaveLocalValue();
          }}
          onChange={setLocalValue}
          onSave={handleSaveLocalValue}
          placeholder={placeholder}
          saveDisabled={!localValue.trim()}
          hint={
            hasSecureStatusLoaded && !hasSecureKey
              ? t("settings.advanced.remoteStt.apiKey.statusMissing")
              : undefined
          }
        />
      </div>
    );
  },
);

ApiKeyField.displayName = "ApiKeyField";
