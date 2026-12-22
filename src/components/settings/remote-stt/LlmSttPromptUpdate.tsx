import { useEffect, useState } from "react";
import { useTranslation } from "react-i18next";
import { commands, type LlmSttModel } from "@/bindings";
import { getLlmSttPrompts } from "@/lib/astraPrompt";
import { sessionToast as toast } from "@/lib/sessionToast";
import { useSettings } from "../../../hooks/useSettings";
import { Button } from "../../ui/Button";
import { SttDetails } from "./SttDetails";

/** Offers the model's new built-in prompt to users who edited the previous one. */
export function LlmSttPromptUpdate({ model }: { model: LlmSttModel }) {
  const { t } = useTranslation();
  const { settings, refreshSettings } = useSettings();
  const version = getLlmSttPrompts(settings, model).defaultVersion;
  const [newPrompt, setNewPrompt] = useState<string | null>(null);
  const [saving, setSaving] = useState(false);
  const text = (key: string) => t(`settings.advanced.remoteStt.astra.prompt.update.${key}`);

  useEffect(() => {
    let disposed = false;
    commands
      .getLlmSttPromptUpdate(model)
      .then((prompt) => {
        if (!disposed) setNewPrompt(prompt);
      })
      .catch((error) => console.error("Failed to check the LLM STT prompt version:", error));
    return () => {
      disposed = true;
    };
  }, [model, version]);

  if (newPrompt === null) return null;

  const resolve = async (backupName: string | null) => {
    setSaving(true);
    try {
      const result = await commands.resolveLlmSttPromptUpdate(model, backupName);
      if (result.status === "error") throw new Error(result.error);
      await refreshSettings();
      if (backupName !== null) toast.success(text("done"));
    } catch (error) {
      console.error("Failed to update the LLM STT prompt:", error);
      toast.error(text("failed"));
    } finally {
      setSaving(false);
    }
  };

  return (
    <div className="mx-4 my-2 space-y-2 rounded-lg border border-amber-400/35 bg-amber-400/10 p-3 text-xs text-amber-100">
      <p className="text-sm font-medium">{text("title")}</p>
      <p>{text("description")}</p>
      <SttDetails label={text("show")}>
        <p className="whitespace-pre-wrap px-2 select-text">{newPrompt}</p>
      </SttDetails>
      <div className="flex flex-wrap gap-2">
        <Button size="sm" disabled={saving} onClick={() => void resolve(text("backupName"))}>
          {text("apply")}
        </Button>
        <Button size="sm" variant="secondary" disabled={saving} onClick={() => void resolve(null)}>
          {text("keep")}
        </Button>
      </div>
    </div>
  );
}
