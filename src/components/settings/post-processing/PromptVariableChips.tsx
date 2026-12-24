import React, { useEffect, useRef, useState } from "react";
import { useTranslation } from "react-i18next";
import { useSettings } from "@/hooks/useSettings";
import {
  formatPromptVariablePlaceholder,
  openCustomPromptVariablesSection,
} from "@/lib/promptVariables";
import { CopyFeedbackIcon } from "@/components/ui/CopyFeedbackIcon";

interface PromptVariableChipsProps {
  /** Show a clickable link navigating to the Custom Prompt Variables settings section. */
  showManageLink?: boolean;
  /** Optional click handler to insert the placeholder directly; otherwise copies to clipboard. */
  onInsert?: (placeholder: string) => void;
  className?: string;
}

const buildValuePreview = (value: string, maxChars = 120): string => {
  const compact = value.replace(/\s+/g, " ").trim();
  if (!compact) return "";
  return compact.length > maxChars
    ? `${compact.slice(0, maxChars - 1)}…`
    : compact;
};

export const PromptVariableChips: React.FC<PromptVariableChipsProps> = ({
  showManageLink = false,
  onInsert,
  className = "",
}) => {
  const { t } = useTranslation();
  const { getSetting } = useSettings();
  const variables = getSetting("custom_prompt_variables") ?? [];

  const [copiedId, setCopiedId] = useState<string | null>(null);
  const [burstById, setBurstById] = useState<Record<string, number>>({});
  const resetTimerRef = useRef<number | null>(null);

  useEffect(() => {
    return () => {
      if (resetTimerRef.current !== null) {
        window.clearTimeout(resetTimerRef.current);
      }
    };
  }, []);

  const handleChipClick = async (id: string, name: string) => {
    const placeholder = formatPromptVariablePlaceholder(name);
    if (onInsert) {
      onInsert(placeholder);
      return;
    }
    try {
      await navigator.clipboard.writeText(placeholder);
      setCopiedId(id);
      setBurstById((prev) => ({ ...prev, [id]: (prev[id] ?? 0) + 1 }));
      if (resetTimerRef.current !== null) {
        window.clearTimeout(resetTimerRef.current);
      }
      resetTimerRef.current = window.setTimeout(() => {
        setCopiedId((current) => (current === id ? null : current));
      }, 1500);
    } catch (error) {
      console.error("Failed to copy prompt variable placeholder:", error);
    }
  };

  if (variables.length === 0) {
    if (!showManageLink) {
      return null;
    }
    return (
      <div
        className={`flex flex-wrap items-center gap-1.5 text-xs text-(--ink-3,#a0a0a0) ${className}`}
      >
        <span>
          {t(
            "settings.postProcessing.customVariables.chips.emptyHint",
            "Need reusable context across prompts?",
          )}
        </span>
        <button
          type="button"
          onClick={openCustomPromptVariablesSection}
          className="cursor-pointer font-medium text-(--accent-soft,#ff9dbc) underline decoration-current/50 underline-offset-2 hover:text-white hover:decoration-current"
        >
          {t(
            "settings.postProcessing.customVariables.chips.openSettings",
            "Configure Custom Prompt Variables",
          )}
        </button>
      </div>
    );
  }

  return (
    <div className={`space-y-1.5 ${className}`}>
      <div className="flex flex-wrap items-center gap-x-2 gap-y-1 text-xs text-(--ink-3,#a0a0a0)">
        <span>
          {t(
            "settings.postProcessing.customVariables.chips.label",
            "Custom variables (click to copy):",
          )}
        </span>
        {showManageLink && (
          <button
            type="button"
            onClick={openCustomPromptVariablesSection}
            className="cursor-pointer font-medium text-(--accent-soft,#ff9dbc) underline decoration-current/50 underline-offset-2 hover:text-white hover:decoration-current"
          >
            {t(
              "settings.postProcessing.customVariables.chips.manage",
              "Manage variables",
            )}
          </button>
        )}
      </div>
      <div className="flex flex-wrap gap-1.5">
        {variables.map((variable) => {
          const placeholder = formatPromptVariablePlaceholder(variable.name);
          const isCopied = copiedId === variable.id;
          const preview = buildValuePreview(variable.value);
          const tooltipText = !variable.enabled
            ? t(
                "settings.postProcessing.customVariables.chips.disabledTooltip",
                "{{placeholder}} is disabled (expands to empty text). Click to copy.",
                { placeholder },
              )
            : preview
              ? t(
                  "settings.postProcessing.customVariables.chips.copyWithPreview",
                  "Click to copy {{placeholder}} — {{preview}}",
                  { placeholder, preview },
                )
              : t(
                  "settings.postProcessing.customVariables.chips.copyTooltip",
                  "Click to copy {{placeholder}}",
                  { placeholder },
                );

          return (
            <button
              key={variable.id}
              type="button"
              onClick={() => void handleChipClick(variable.id, variable.name)}
              title={tooltipText}
              className={`inline-flex items-center gap-1.5 rounded-md border px-2 py-0.5 font-mono text-xs transition-colors cursor-pointer ${
                variable.enabled
                  ? "border-(--line,#3a3a3a) bg-(--panel,#1a1a1a)/80 text-(--accent-soft,#ff9dbc) hover:border-(--accent,#ff4d8d)/60 hover:bg-(--raised,#242424)"
                  : "border-(--line-faint,#2c2c2c) bg-(--panel,#1a1a1a)/40 text-(--ink-3,#a0a0a0) line-through hover:border-(--line,#3a3a3a)"
              }`}
            >
              <span className="wrap-anywhere">{placeholder}</span>
              {!onInsert && (
                <CopyFeedbackIcon
                  copied={isCopied}
                  burstKey={burstById[variable.id] ?? 0}
                  size={12}
                />
              )}
            </button>
          );
        })}
      </div>
    </div>
  );
};
