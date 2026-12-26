import { useWebviewBusy } from "@/hooks/useWebviewBusy";
import React, { useEffect, useState } from "react";
import { useTranslation } from "react-i18next";
import type { LLMPrompt } from "@/bindings";

import { Button } from "../ui/Button";
import { Input } from "../ui/Input";
import { NameSortedDropdown } from "../ui/NameSortedDropdown";
import { SettingContainer } from "../ui/SettingContainer";
import { Textarea } from "../ui/Textarea";
import { TextFileActions } from "../ui/TextFileActions";

interface PromptEditorProps {
  title: string;
  description: string;
  descriptionMode?: "inline" | "tooltip";
  grouped?: boolean;
  prompts: LLMPrompt[];
  selectedId: string;
  selectDisabled?: boolean;
  sortKey: string;
  fileName: string;
  instructionsPlaceholder: string;
  tip: React.ReactNode;
  footer?: React.ReactNode;
  /** Text pre-filled into the draft when the user starts a new prompt. */
  createSeedText: string;
  canDelete: (promptId: string) => boolean;
  onSelect: (promptId: string) => void;
  /** Resolves true when the prompt was created. */
  onCreate: (name: string, text: string) => Promise<boolean>;
  onUpdate: (promptId: string, name: string, text: string) => Promise<void>;
  onDelete: (promptId: string) => Promise<void>;
}

/** Prompt picker with edit / create / delete, shared by every prompt list. */
export const PromptEditor: React.FC<PromptEditorProps> = ({
  title,
  description,
  descriptionMode = "inline",
  grouped = true,
  prompts,
  selectedId,
  selectDisabled = false,
  sortKey,
  fileName,
  instructionsPlaceholder,
  tip,
  footer,
  createSeedText,
  canDelete,
  onSelect,
  onCreate,
  onUpdate,
  onDelete,
}) => {
  const { t } = useTranslation();
  const [isCreating, setIsCreating] = useState(false);
  const [isSaving, setIsSaving] = useState(false);
  const [draftName, setDraftName] = useState("");
  const [draftText, setDraftText] = useState("");

  const selectedPrompt =
    prompts.find((prompt) => prompt.id === selectedId) || null;

  useEffect(() => {
    if (isCreating) return;

    if (selectedPrompt) {
      setDraftName(selectedPrompt.name);
      setDraftText(selectedPrompt.prompt);
    } else {
      setDraftName("");
      setDraftText("");
    }
  }, [isCreating, selectedId, selectedPrompt?.name, selectedPrompt?.prompt]);

  const handleSelect = (promptId: string | null) => {
    if (!promptId) return;
    onSelect(promptId);
    setIsCreating(false);
  };

  // The save callbacks refresh the selected prompt. Edits made before
  // that refresh finishes would be overwritten by the selection effect.
  const save = async (operation: () => Promise<void>) => {
    if (isSaving) return;
    setIsSaving(true);
    try {
      await operation();
    } finally {
      setIsSaving(false);
    }
  };

  const handleCreate = async () => {
    if (!draftName.trim() || !draftText.trim()) return;
    if (await onCreate(draftName.trim(), draftText.trim())) {
      setIsCreating(false);
    }
  };

  const handleUpdate = async () => {
    if (!selectedId || !draftName.trim() || !draftText.trim()) return;
    await onUpdate(selectedId, draftName.trim(), draftText.trim());
  };

  const handleDelete = async () => {
    if (!selectedId) return;
    await onDelete(selectedId);
    setIsCreating(false);
  };

  const handleCancelCreate = () => {
    setIsCreating(false);
    if (selectedPrompt) {
      setDraftName(selectedPrompt.name);
      setDraftText(selectedPrompt.prompt);
    } else {
      setDraftName("");
      setDraftText("");
    }
  };

  const handleStartCreate = () => {
    setIsCreating(true);
    setDraftName("");
    setDraftText(createSeedText);
  };

  const hasPrompts = prompts.length > 0;
  const isCreatePromptReady = !!draftName.trim() && !!draftText.trim();
  const isDirty =
    !!selectedPrompt &&
    (draftName.trim() !== selectedPrompt.name ||
      draftText.trim() !== selectedPrompt.prompt.trim());
  useWebviewBusy(isSaving || (isCreating ? !!draftName || draftText !== createSeedText : isDirty));

  const fields = (
    <>
      <div className="space-y-2 flex flex-col">
        <label className="text-sm font-semibold">
          {t("settings.postProcessing.prompts.promptLabel")}
        </label>
        <Input
          type="text"
          value={draftName}
          onChange={(e) => setDraftName(e.target.value)}
          placeholder={t(
            "settings.postProcessing.prompts.promptLabelPlaceholder",
          )}
          variant="compact"
        />
      </div>

      <div className="space-y-2 flex flex-col">
        <label className="text-sm font-semibold">
          {t("settings.postProcessing.prompts.promptInstructions")}
        </label>
        <Textarea
          value={draftText}
          onChange={(e) => setDraftText(e.target.value)}
          placeholder={instructionsPlaceholder}
        />
        <TextFileActions
          value={draftText}
          defaultFileName={fileName}
          onOpen={setDraftText}
        />
        <p className="text-xs text-mid-gray/70">{tip}</p>
        {footer}
      </div>
    </>
  );

  return (
    <SettingContainer
      title={title}
      description={description}
      descriptionMode={descriptionMode}
      layout="stacked"
      grouped={grouped}
    >
      <fieldset disabled={isSaving} className="min-w-0 space-y-3">
        <div className="flex gap-2 min-w-0">
          <NameSortedDropdown
            sortKey={sortKey}
            selectedValue={selectedId || null}
            options={prompts.map((p) => ({
              value: p.id,
              label: p.name,
            }))}
            onSelect={(value) => handleSelect(value)}
            placeholder={
              prompts.length === 0
                ? t("settings.postProcessing.prompts.noPrompts")
                : t("settings.postProcessing.prompts.selectPrompt")
            }
            disabled={selectDisabled || isCreating}
            className="flex-1 min-w-0"
          />
          <Button
            onClick={handleStartCreate}
            variant="primary"
            size="md"
            disabled={isCreating}
            className="shrink-0"
          >
            {t("settings.postProcessing.prompts.createNew")}
          </Button>
        </div>

        {!isCreating && hasPrompts && selectedPrompt && (
          <div className="space-y-3">
            {fields}
            <div className="flex gap-2 pt-2">
              <Button
                onClick={() => void save(handleUpdate)}
                variant="primary"
                size="md"
                disabled={!draftName.trim() || !draftText.trim() || !isDirty}
              >
                {t("settings.postProcessing.prompts.updatePrompt")}
              </Button>
              <Button
                onClick={() => void save(handleDelete)}
                variant="secondary"
                size="md"
                disabled={!selectedId || !canDelete(selectedId)}
              >
                {t("settings.postProcessing.prompts.deletePrompt")}
              </Button>
            </div>
          </div>
        )}

        {!isCreating && !selectedPrompt && (
          <div className="p-3 bg-mid-gray/5 rounded border border-mid-gray/20">
            <p className="text-sm text-mid-gray">
              {hasPrompts
                ? t("settings.postProcessing.prompts.selectToEdit")
                : t("settings.postProcessing.prompts.createFirst")}
            </p>
          </div>
        )}

        {isCreating && (
          <div className="space-y-3">
            {fields}
            <div className="flex gap-2 pt-2">
              <div
                className={`create-prompt-button-shell ${
                  isCreatePromptReady ? "create-prompt-button-shell--ready" : ""
                }`}
              >
                <Button
                  onClick={() => void save(handleCreate)}
                  variant="primary"
                  size="md"
                  disabled={!isCreatePromptReady}
                >
                  {t("settings.postProcessing.prompts.createPrompt")}
                </Button>
              </div>
              <Button
                onClick={handleCancelCreate}
                variant="secondary"
                size="md"
              >
                {t("settings.postProcessing.prompts.cancel")}
              </Button>
            </div>
          </div>
        )}
      </fieldset>
    </SettingContainer>
  );
};
