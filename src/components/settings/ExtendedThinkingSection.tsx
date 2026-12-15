import React from "react";
import { useTranslation } from "react-i18next";
import { Brain } from "lucide-react";
import { SettingContainer } from "../ui/SettingContainer";
import { ToggleSwitch } from "../ui/ToggleSwitch";
import { Input } from "../ui/Input";
import { Button } from "../ui/Button";
import { useSettings } from "../../hooks/useSettings";
import { useModelReasoningStatus } from "../../hooks/useModelReasoningStatus";
import { describeExtendedThinking } from "./extendedThinkingState";

interface ExtendedThinkingSectionProps {
  /** Key prefix for settings: "post_process", "ai_replace", or "voice_command" */
  settingPrefix: "post_process" | "ai_replace" | "voice_command";
  /** Whether to show in grouped mode */
  grouped?: boolean;
  /** Provider and model the setting applies to; used to explain model limits. */
  providerId?: string | null;
  model?: string | null;
}

/**
 * Reusable Extended Thinking configuration section.
 * Shows a toggle for enabling reasoning and a number input for the token budget.
 * Used in Post-Processing, AI Replace, and Voice Commands settings.
 */
export const ExtendedThinkingSection: React.FC<ExtendedThinkingSectionProps> = ({
  settingPrefix,
  grouped = true,
  providerId,
  model,
}) => {
  const { t } = useTranslation();
  const { getSetting, updateSetting, isUpdating } = useSettings();

  // Build setting keys dynamically
  const enabledKey = `${settingPrefix}_reasoning_enabled` as any;
  const budgetKey = `${settingPrefix}_reasoning_budget` as any;

  const isEnabled = (getSetting(enabledKey) as boolean) || false;
  const budget = (getSetting(budgetKey) as number) || 2048;
  const { status, reset } = useModelReasoningStatus(providerId, model);
  const view = describeExtendedThinking(isEnabled, status);

  const handleEnabledChange = (enabled: boolean) => {
    updateSetting(enabledKey, enabled);
  };

  const handleBudgetChange = (value: string) => {
    const numValue = parseInt(value, 10);
    // Allow typing any valid number (validation happens on blur)
    if (!isNaN(numValue) && numValue > 0) {
      updateSetting(budgetKey, numValue);
    }
  };

  return (
    <div className="space-y-2">
      {/* Extended Thinking Toggle */}
      <SettingContainer
        id={`${settingPrefix}-thinking`}
        title={t("settings.extendedThinking.title")}
        description={t("settings.extendedThinking.description")}
        descriptionMode="tooltip"
        layout="horizontal"
        grouped={grouped}
      >
        <div className="flex items-center gap-2">
          <Brain className="w-4 h-4 text-purple-400" />
          <ToggleSwitch
            checked={view.checked}
            onChange={handleEnabledChange}
            disabled={view.locked || isUpdating(enabledKey)}
            isUpdating={isUpdating(enabledKey)}
          />
        </div>
      </SettingContainer>

      {(view.note || view.showLearnedNotice) && (
        <div className="space-y-1 px-4 text-xs text-text/60">
          {view.note === "mandatory" && (
            <p>
              {t("settings.extendedThinking.mandatory")}
              {view.effort ? ` (${view.effort})` : ""}
            </p>
          )}
          {view.note === "providerDefault" && (
            <p>{t("settings.extendedThinking.providerDefault")}</p>
          )}
          {view.showLearnedNotice && (
            <p className="flex items-center gap-2">
              <span>{t("settings.extendedThinking.learned")}</span>
              <Button variant="ghost" size="sm" onClick={() => void reset()}>
                {t("settings.extendedThinking.reset")}
              </Button>
            </p>
          )}
        </div>
      )}

      {/* Token Budget input - only shown when enabled */}
      {view.showBudget && (
        <SettingContainer
          id={`${settingPrefix}-thinking-budget`}
          title={t("settings.extendedThinking.budget.title")}
          description={t("settings.extendedThinking.budget.description")}
          descriptionMode="tooltip"
          layout="horizontal"
          grouped={grouped}
        >
          <div className="flex items-center gap-2">
            <Input
              type="number"
              value={budget}
              onChange={(e) => handleBudgetChange(e.target.value)}
              onBlur={(e) => {
                // Ensure minimum of 1024 on blur
                const numValue = parseInt(e.target.value, 10);
                if (isNaN(numValue) || numValue < 1024) {
                  updateSetting(budgetKey, 1024);
                }
              }}
              min={1024}
              step={256}
              disabled={isUpdating(budgetKey)}
              className="w-28"
              variant="compact"
            />
            <span className="text-xs text-text/50">
              {t("settings.extendedThinking.budget.tokens")}
            </span>
          </div>
        </SettingContainer>
      )}
    </div>
  );
};
