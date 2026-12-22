import { useEffect, useRef } from "react";
import { useTranslation } from "react-i18next";
import { commands } from "@/bindings";
import { sessionToast as toast } from "@/lib/sessionToast";
import { globalSttSelection, isLlmSttSelection } from "@/lib/sttModelSelection";
import { openAstraModelSettings } from "@/lib/transcriptionProfileNavigation";

/**
 * Shows one startup toast while an edited built-in LLM STT prompt is in use and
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
        if ((await commands.getAstraPromptUpdate()) === null) return;
        const result = await commands.getAppSettings();
        if (result.status !== "ok") return;
        const selected = result.data.astra_selected_prompt_id ?? "astra_default_prompt";
        if (
          selected !== "astra_default_prompt" ||
          !isLlmSttSelection(globalSttSelection(result.data))
        ) {
          return;
        }
        toast.warning(t("settings.advanced.remoteStt.astra.prompt.update.title"), {
          duration: 30000,
          description: t("settings.advanced.remoteStt.astra.prompt.update.toast"),
          action: {
            label: t("settings.advanced.remoteStt.astra.prompt.update.open"),
            onClick: openAstraModelSettings,
          },
        });
      } catch (error) {
        console.error("Failed to check the LLM STT prompt version:", error);
      }
    })();
  }, [enabled, t]);
};
