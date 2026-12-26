import { useWebviewBusy } from "@/hooks/useWebviewBusy";
import React, { useEffect, useMemo, useRef, useState } from "react";
import { Trans, useTranslation } from "react-i18next";
import { confirm } from "@tauri-apps/plugin-dialog";
import { type as getOsType } from "@tauri-apps/plugin-os";
import { Pencil, Plus, Trash2, Variable } from "lucide-react";
import { useSettings } from "@/hooks/useSettings";
import type { CustomPromptVariable } from "@/stores/settingsStore";
import { useNavigationStore } from "@/stores/navigationStore";
import { navigateToSettingsAnchor } from "@/lib/anchorNavigation";
import { sessionToast as toast } from "@/lib/sessionToast";
import {
  CUSTOM_PROMPT_VARIABLES_ANCHOR_ID,
  formatPromptVariablePlaceholder,
  validatePromptVariableName,
  type PromptVariableValidationError,
} from "@/lib/promptVariables";
import { SettingsGroup } from "@/components/ui/SettingsGroup";
import { SettingContainer } from "@/components/ui/SettingContainer";
import { ExperimentalTag } from "@/components/ui/ExperimentalTag";
import { Button } from "@/components/ui/Button";
import { Input } from "@/components/ui/Input";
import { Textarea } from "@/components/ui/Textarea";
import { CopyFeedbackIcon } from "@/components/ui/CopyFeedbackIcon";

const isWindows = (() => {
  try {
    return getOsType() === "windows";
  } catch {
    return false;
  }
})();

const LINK_CLASS =
  "cursor-pointer font-medium text-(--accent-soft,#ff9dbc) underline decoration-current/50 underline-offset-2 hover:text-white hover:decoration-current";

const createVariableId = (): string => {
  if (typeof crypto !== "undefined" && typeof crypto.randomUUID === "function") {
    return `var_${crypto.randomUUID()}`;
  }
  return `var_${Date.now()}_${Math.random().toString(36).slice(2, 10)}`;
};

interface PlaceholderChipProps {
  name: string;
  disabled?: boolean;
  muted?: boolean;
}

const PlaceholderChip: React.FC<PlaceholderChipProps> = ({
  name,
  disabled = false,
  muted = false,
}) => {
  const { t } = useTranslation();
  const [copied, setCopied] = useState(false);
  const [burstKey, setBurstKey] = useState(0);
  const timerRef = useRef<number | null>(null);

  useEffect(() => {
    return () => {
      if (timerRef.current !== null) {
        window.clearTimeout(timerRef.current);
      }
    };
  }, []);

  const placeholder = formatPromptVariablePlaceholder(name);

  const handleCopy = async () => {
    if (disabled) return;
    try {
      await navigator.clipboard.writeText(placeholder);
      setCopied(true);
      setBurstKey((prev) => prev + 1);
      if (timerRef.current !== null) {
        window.clearTimeout(timerRef.current);
      }
      timerRef.current = window.setTimeout(() => setCopied(false), 1500);
    } catch (error) {
      console.error("Failed to copy variable placeholder:", error);
    }
  };

  return (
    <button
      type="button"
      onClick={() => void handleCopy()}
      disabled={disabled}
      title={
        disabled
          ? undefined
          : t(
              "settings.postProcessing.customVariables.chips.copyTooltip",
              "Click to copy {{placeholder}}",
              { placeholder },
            )
      }
      className={`inline-flex items-center gap-1.5 rounded-md border px-2 py-0.5 font-mono text-xs transition-colors ${
        disabled
          ? "cursor-default border-(--line-faint,#2c2c2c) bg-(--panel,#1a1a1a)/40 text-(--ink-3,#a0a0a0)"
          : muted
            ? "cursor-pointer border-(--line-faint,#2c2c2c) bg-(--panel,#1a1a1a)/50 text-(--ink-3,#9a9a9a) line-through hover:border-(--line,#3a3a3a)"
            : "cursor-pointer border-(--line,#3a3a3a) bg-(--panel,#1a1a1a)/85 text-(--accent-soft,#ff9dbc) hover:border-(--accent,#ff4d8d)/60 hover:bg-(--raised,#242424)"
      }`}
    >
      <span className="wrap-anywhere">{placeholder}</span>
      {!disabled && (
        <CopyFeedbackIcon copied={copied} burstKey={burstKey} size={12} />
      )}
    </button>
  );
};

interface VariableFormProps {
  mode: "create" | "edit";
  initialName?: string;
  initialValue?: string;
  existingVariables: readonly CustomPromptVariable[];
  ignoreId?: string;
  isSaving: boolean;
  onSave: (name: string, value: string) => Promise<void>;
  onCancel: () => void;
}

const VariableForm: React.FC<VariableFormProps> = ({
  mode,
  initialName = "",
  initialValue = "",
  existingVariables,
  ignoreId,
  isSaving,
  onSave,
  onCancel,
}) => {
  const { t } = useTranslation();
  const [nameDraft, setNameDraft] = useState(initialName);
  const [valueDraft, setValueDraft] = useState(initialValue);
  const [touched, setTouched] = useState(false);
  useWebviewBusy(isSaving || nameDraft !== initialName || valueDraft !== initialValue);

  const validation = useMemo(
    () => validatePromptVariableName(nameDraft, existingVariables, ignoreId),
    [nameDraft, existingVariables, ignoreId],
  );

  const errorMessage = useMemo(() => {
    if (validation.valid) return null;
    if (validation.reason === "empty" && !touched) return null;

    const mapError = (reason: PromptVariableValidationError): string => {
      switch (reason) {
        case "empty":
          return t(
            "settings.postProcessing.customVariables.validation.empty",
            "Enter a variable name.",
          );
        case "invalid_chars":
          return t(
            "settings.postProcessing.customVariables.validation.invalidChars",
            "Use letters, digits, and underscores only, starting with a letter or underscore (e.g. about_me).",
          );
        case "reserved":
          return t(
            "settings.postProcessing.customVariables.validation.reserved",
            "{{placeholder}} is reserved for a built-in variable.",
            { placeholder: formatPromptVariablePlaceholder(validation.normalized) },
          );
        case "duplicate":
          return t(
            "settings.postProcessing.customVariables.validation.duplicate",
            "A variable named {{name}} already exists.",
            { name: validation.normalized },
          );
      }
    };

    return mapError(validation.reason);
  }, [t, touched, validation]);

  const isDirty =
    mode === "create" ||
    nameDraft.trim() !== initialName.trim() ||
    valueDraft !== initialValue;

  const canSubmit = validation.valid && isDirty && !isSaving;

  const handleSubmit = async (event: React.FormEvent) => {
    event.preventDefault();
    setTouched(true);
    if (!validation.valid || isSaving) return;
    await onSave(validation.normalized, valueDraft);
  };

  return (
    <form
      onSubmit={(e) => void handleSubmit(e)}
      className="space-y-3 rounded-lg border border-(--line,#363636) bg-(--well,#121212)/70 p-3.5"
    >
      <div className="space-y-1.5">
        <div className="flex flex-wrap items-center justify-between gap-2">
          <label className="text-xs font-semibold text-(--ink,#f5f5f5)">
            {t(
              "settings.postProcessing.customVariables.form.nameLabel",
              "Variable Name",
            )}
          </label>
          <div className="flex min-w-0 items-center gap-1.5 text-xs text-(--ink-3,#a0a0a0)">
            <span>
              {t(
                "settings.postProcessing.customVariables.form.previewLabel",
                "Placeholder:",
              )}
            </span>
            <PlaceholderChip
              name={validation.normalized || "variable_name"}
              disabled={!validation.valid}
            />
          </div>
        </div>
        <Input
          type="text"
          variant="compact"
          value={nameDraft}
          onChange={(e) => {
            setNameDraft(e.target.value);
            if (!touched && e.target.value.length > 0) {
              setTouched(true);
            }
          }}
          onBlur={() => setTouched(true)}
          placeholder={t(
            "settings.postProcessing.customVariables.form.namePlaceholder",
            "about_me",
          )}
          disabled={isSaving}
          className="w-full font-mono text-xs"
          autoFocus
        />
        {errorMessage && (
          <p className="wrap-anywhere text-xs text-red-400" role="alert">
            {errorMessage}
          </p>
        )}
      </div>

      <div className="space-y-1.5">
        <label className="text-xs font-semibold text-(--ink,#f5f5f5)">
          {t(
            "settings.postProcessing.customVariables.form.valueLabel",
            "Value",
          )}
        </label>
        <Textarea
          variant="compact"
          rows={4}
          value={valueDraft}
          onChange={(e) => setValueDraft(e.target.value)}
          placeholder={t(
            "settings.postProcessing.customVariables.form.valuePlaceholder",
            "Write reusable context, style rules, project notes, or contacts (supports multiple lines)...",
          )}
          disabled={isSaving}
          className="w-full min-h-[96px] text-xs leading-relaxed"
        />
      </div>

      <div className="flex items-center gap-2 pt-1">
        <Button
          type="submit"
          variant="primary"
          size="sm"
          disabled={!canSubmit}
        >
          {mode === "create"
            ? t(
                "settings.postProcessing.customVariables.form.addButton",
                "Add Variable",
              )
            : t(
                "settings.postProcessing.customVariables.form.saveButton",
                "Save Changes",
              )}
        </Button>
        <Button
          type="button"
          variant="secondary"
          size="sm"
          onClick={onCancel}
          disabled={isSaving}
        >
          {t("settings.postProcessing.prompts.cancel", "Cancel")}
        </Button>
      </div>
    </form>
  );
};

const CustomPromptVariablesSettingsComponent: React.FC = () => {
  const { t } = useTranslation();
  const { settings, getSetting, updateSetting, isUpdating } = useSettings();
  const variables = getSetting("custom_prompt_variables") ?? [];
  const isSaving = isUpdating("custom_prompt_variables");

  const [isAdding, setIsAdding] = useState(false);
  const [editingId, setEditingId] = useState<string | null>(null);

  const voiceCommandsEnabled =
    isWindows && (settings?.beta_voice_commands_enabled ?? false);

  const openPostProcessPrompts = () => {
    navigateToSettingsAnchor({
      activateSection: () =>
        useNavigationStore.getState().setSection("postprocessing"),
      targetId: "settings-postprocess-prompts",
      block: "center",
      updateHash: false,
    });
  };

  const openAiReplace = () => {
    useNavigationStore.getState().setSection("aiReplace");
  };

  const openVoiceCommands = () => {
    useNavigationStore.getState().setSection("voiceCommands");
  };

  const openLlmStt = () => {
    navigateToSettingsAnchor({
      activateSection: () => useNavigationStore.getState().setSection("models"),
      targetId: "settings-models",
      block: "start",
      updateHash: false,
    });
  };

  const persistVariables = async (
    nextVariables: CustomPromptVariable[],
  ): Promise<boolean> => {
    try {
      await updateSetting("custom_prompt_variables", nextVariables, {
        throwOnError: true,
      });
      return true;
    } catch (error) {
      toast.error(String(error));
      return false;
    }
  };

  const handleAdd = async (name: string, value: string) => {
    const next: CustomPromptVariable[] = [
      ...variables,
      {
        id: createVariableId(),
        name,
        value,
        enabled: true,
      },
    ];
    if (await persistVariables(next)) {
      setIsAdding(false);
    }
  };

  const handleUpdate = async (id: string, name: string, value: string) => {
    const next = variables.map((item) =>
      item.id === id ? { ...item, name, value } : item,
    );
    if (await persistVariables(next)) {
      setEditingId(null);
    }
  };

  const handleToggleEnabled = async (id: string) => {
    const next = variables.map((item) =>
      item.id === id ? { ...item, enabled: !item.enabled } : item,
    );
    await persistVariables(next);
  };

  const handleDelete = async (variable: CustomPromptVariable) => {
    const placeholder = formatPromptVariablePlaceholder(variable.name);
    if (variable.value.trim().length > 0) {
      const accepted = await confirm(
        t(
          "settings.postProcessing.customVariables.deleteConfirm",
          "Delete variable {{placeholder}}? Prompts referencing it will keep the literal placeholder text.",
          { placeholder },
        ),
      );
      if (!accepted) return;
    }
    const next = variables.filter((item) => item.id !== variable.id);
    if (await persistVariables(next)) {
      if (editingId === variable.id) {
        setEditingId(null);
      }
    }
  };

  const scopeDescription = (
    <Trans
      i18nKey={
        voiceCommandsEnabled
          ? "settings.postProcessing.customVariables.scopeWithVoiceCommands"
          : isWindows
            ? "settings.postProcessing.customVariables.scopeWindows"
            : "settings.postProcessing.customVariables.scopeCrossPlatform"
      }
      defaults={
        voiceCommandsEnabled
          ? "Define reusable text blocks once and reference them as ${name} across <prompts>Post-Processing</prompts>, <aiReplace>AI Replace</aiReplace>, <voiceCommands>Voice Commands</voiceCommands>, and <llmStt>LLM STT</llmStt> prompts."
          : isWindows
            ? "Define reusable text blocks once and reference them as ${name} across <prompts>Post-Processing</prompts>, <aiReplace>AI Replace</aiReplace>, and <llmStt>LLM STT</llmStt> prompts."
            : "Define reusable text blocks once and reference them as ${name} across <prompts>Post-Processing</prompts> and <llmStt>LLM STT</llmStt> prompts."
      }
      components={{
        prompts: (
          <button
            type="button"
            className={LINK_CLASS}
            onClick={openPostProcessPrompts}
          />
        ),
        aiReplace: (
          <button
            type="button"
            className={LINK_CLASS}
            onClick={openAiReplace}
          />
        ),
        voiceCommands: (
          <button
            type="button"
            className={LINK_CLASS}
            onClick={openVoiceCommands}
          />
        ),
        llmStt: (
          <button
            type="button"
            className={LINK_CLASS}
            onClick={openLlmStt}
          />
        ),
      }}
    />
  );

  return (
    <SettingsGroup
      id={CUSTOM_PROMPT_VARIABLES_ANCHOR_ID}
      title={t(
        "settings.postProcessing.customVariables.title",
        "Custom Prompt Variables",
      )}
    >
      <SettingContainer
        title={
          <>
            {t(
              "settings.postProcessing.customVariables.cardTitle",
              "Reusable Prompt Variables",
            )}{" "}
            <ExperimentalTag />
          </>
        }
        description={t(
          "settings.postProcessing.customVariables.cardDescription",
          "Store personal context, style rules, project details, or contact names in one place. Disabled variables expand to empty text, and built-in variables always take precedence.",
        )}
        descriptionMode="inline"
        layout="stacked"
        grouped={true}
      >
        <div className="space-y-3">
          <div className="flex flex-wrap items-center justify-between gap-2">
            <p className="text-xs leading-relaxed text-(--ink-3,#a0a0a0)">
              {scopeDescription}
            </p>
            <Button
              type="button"
              variant="primary"
              size="sm"
              disabled={isAdding || isSaving}
              onClick={() => {
                setEditingId(null);
                setIsAdding(true);
              }}
              className="inline-flex shrink-0 items-center gap-1.5"
            >
              <Plus className="h-3.5 w-3.5" aria-hidden="true" />
              <span>
                {t(
                  "settings.postProcessing.customVariables.addNew",
                  "Add Variable",
                )}
              </span>
            </Button>
          </div>

          {isAdding && (
            <VariableForm
              mode="create"
              existingVariables={variables}
              isSaving={isSaving}
              onSave={handleAdd}
              onCancel={() => setIsAdding(false)}
            />
          )}

          {variables.length === 0 && !isAdding ? (
            <div className="rounded-lg border border-dashed border-(--line,#333333) bg-(--well,#101010)/40 px-4 py-4 text-xs text-(--ink-3,#a0a0a0)">
              <div className="flex items-start gap-2.5">
                <Variable
                  className="mt-0.5 h-4 w-4 shrink-0 text-(--ink-3,#9a9a9a)"
                  aria-hidden="true"
                />
                <div className="space-y-1.5">
                  <p className="text-(--ink-2,#d8d8d8)">
                    {t(
                      "settings.postProcessing.customVariables.emptyTitle",
                      "No custom variables yet.",
                    )}
                  </p>
                  <p className="leading-relaxed">
                    {t(
                      "settings.postProcessing.customVariables.emptyExamples",
                      "Create variables such as ${about_me}, ${style_rules}, ${project_context}, or ${contacts} to keep shared instructions in one place.",
                    )}
                  </p>
                </div>
              </div>
            </div>
          ) : (
            <div className="space-y-2">
              {variables.map((variable) => {
                const isEditing = editingId === variable.id;
                if (isEditing) {
                  return (
                    <VariableForm
                      key={variable.id}
                      mode="edit"
                      initialName={variable.name}
                      initialValue={variable.value}
                      existingVariables={variables}
                      ignoreId={variable.id}
                      isSaving={isSaving}
                      onSave={(name, value) =>
                        handleUpdate(variable.id, name, value)
                      }
                      onCancel={() => setEditingId(null)}
                    />
                  );
                }

                return (
                  <div
                    key={variable.id}
                    className={`rounded-lg border px-3.5 py-2.5 transition-colors ${
                      variable.enabled
                        ? "border-(--line,#333333) bg-(--well,#101010)/55"
                        : "border-(--line-faint,#282828) bg-(--well,#101010)/30"
                    }`}
                  >
                    <div className="flex flex-wrap items-center justify-between gap-2">
                      <div className="flex flex-wrap items-center gap-2 min-w-0">
                        <button
                          type="button"
                          role="switch"
                          aria-checked={variable.enabled}
                          aria-label={t(
                            "settings.postProcessing.customVariables.toggleAria",
                            "Toggle variable {{name}}",
                            { name: variable.name },
                          )}
                          disabled={isSaving}
                          onClick={() => void handleToggleEnabled(variable.id)}
                          className={`relative inline-flex h-5 w-9 shrink-0 items-center rounded-full border transition-colors cursor-pointer disabled:opacity-50 ${
                            variable.enabled
                              ? "border-(--accent,#ff4d8d)/60 bg-(--accent-fill,#9b5de5)"
                              : "border-(--ink-4,#888888) bg-(--raised,#333333)"
                          }`}
                        >
                          <span
                            className={`inline-block h-3.5 w-3.5 rounded-full shadow transition-transform ${
                              variable.enabled
                                ? "translate-x-4 bg-(--on-fill,#ffffff)"
                                : "translate-x-0.5 bg-(--ink-4,#888888)"
                            }`}
                          />
                        </button>
                        <PlaceholderChip
                          name={variable.name}
                          muted={!variable.enabled}
                        />
                        {!variable.enabled && (
                          <span className="rounded bg-white/[0.06] px-1.5 py-0.5 text-[11px] text-(--ink-3,#a0a0a0)">
                            {t(
                              "settings.postProcessing.customVariables.disabledBadge",
                              "Disabled (expands to empty)",
                            )}
                          </span>
                        )}
                      </div>

                      <div className="flex items-center gap-1 shrink-0">
                        <button
                          type="button"
                          onClick={() => {
                            setIsAdding(false);
                            setEditingId(variable.id);
                          }}
                          disabled={isSaving}
                          title={t(
                            "settings.postProcessing.customVariables.edit",
                            "Edit variable",
                          )}
                          aria-label={t(
                            "settings.postProcessing.customVariables.edit",
                            "Edit variable",
                          )}
                          className="rounded p-1.5 text-(--ink-3,#a0a0a0) transition-colors hover:bg-white/[0.06] hover:text-(--ink,#f5f5f5) cursor-pointer disabled:opacity-40"
                        >
                          <Pencil className="h-3.5 w-3.5" aria-hidden="true" />
                        </button>
                        <button
                          type="button"
                          onClick={() => void handleDelete(variable)}
                          disabled={isSaving}
                          title={t(
                            "settings.postProcessing.customVariables.delete",
                            "Delete variable",
                          )}
                          aria-label={t(
                            "settings.postProcessing.customVariables.delete",
                            "Delete variable",
                          )}
                          className="rounded p-1.5 text-(--ink-3,#a0a0a0) transition-colors hover:bg-red-500/10 hover:text-red-400 cursor-pointer disabled:opacity-40"
                        >
                          <Trash2 className="h-3.5 w-3.5" aria-hidden="true" />
                        </button>
                      </div>
                    </div>

                    {variable.value ? (
                      <pre className="mt-2 max-h-24 overflow-auto whitespace-pre-wrap break-words font-sans text-xs leading-relaxed text-(--ink-2,#d0d0d0)">
                        {variable.value}
                      </pre>
                    ) : (
                      <p className="mt-1.5 text-xs italic text-(--ink-3,#a0a0a0)">
                        {t(
                          "settings.postProcessing.customVariables.emptyValue",
                          "(empty value)",
                        )}
                      </p>
                    )}
                  </div>
                );
              })}
            </div>
          )}
        </div>
      </SettingContainer>
    </SettingsGroup>
  );
};

export const CustomPromptVariablesSettings = React.memo(
  CustomPromptVariablesSettingsComponent,
);
CustomPromptVariablesSettings.displayName = "CustomPromptVariablesSettings";
