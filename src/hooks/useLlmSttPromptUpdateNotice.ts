import { useEffect, useRef } from "react";
import { useTranslation } from "react-i18next";
import { commands } from "@/bindings";
import { sessionToast as toast } from "@/lib/sessionToast";
import { ASTRA_DEFAULT_PROMPT_ID, getLlmSttPrompts } from "@/lib/astraPrompt";
import { getLlmSttModel, globalSttSelection } from "@/lib/sttModelSelection";
import { openLlmSttPromptSettings } from "@/lib/transcriptionProfileNavigation";

/**
 * Shows one startup toast while the active model's edited built-in prompt is in use and
 * its update waits for the user. The toast only opens the prompt editor.
 */
export const useLlmSttPromptUpdateNotice = (enabled: boolean) => {
  const { t } = useTranslation();
  const checked = useRef(false);

  useEffect(() => {
    if (!enabled || checked.current) return;
    checked.current = true;

    void (async () => {
      try {
        const result = await commands.getAppSettings();
        if (result.status !== "ok") return;
        const model = getLlmSttModel(globalSttSelection(result.data));
        if (!model) return;
        const selected = getLlmSttPrompts(result.data, model).selectedId ?? ASTRA_DEFAULT_PROMPT_ID;
        if (selected !== ASTRA_DEFAULT_PROMPT_ID) return;
        if ((await commands.getLlmSttPromptUpdate(model)) === null) return;
        toast.warning(t("settings.advanced.remoteStt.astra.prompt.update.title"), {
          duration: 30000,
          description: t("settings.advanced.remoteStt.astra.prompt.update.toast"),
          action: {
            label: t("settings.advanced.remoteStt.astra.prompt.update.open"),
            onClick: () => openLlmSttPromptSettings(model),
          },
        });
      } catch (error) {
        console.error("Failed to check the LLM STT prompt version:", error);
      }
    })();
  }, [enabled, t]);
};
