import React from "react";
import { useTranslation } from "react-i18next";
import { RotateCcw, AlertTriangle } from "lucide-react";
import { useSettings } from "@/hooks/useSettings";
import { SettingsGroup } from "@/components/ui/SettingsGroup";
import { FilterSilence } from "@/components/settings/FilterSilence";
import { VadBackendSelector } from "@/components/settings/VadBackendSelector";
import { TellMeMore } from "@/components/ui/TellMeMore";
import { useModels } from "@/hooks/useModels";
import { navigateToSettingsAnchor } from "@/lib/anchorNavigation";
import { useNavigationStore } from "@/stores/navigationStore";
import { WHISPER_CHUNKING_ANCHOR_ID } from "@/components/settings/models/WhisperChunkingSettings";

export const AudioProcessingSettings: React.FC = () => {
  const { t } = useTranslation();
  const { settings, updateSetting, isUpdating } = useSettings();

  const handleResetVad = () => {
    updateSetting("vad_threshold", 0.3);
  };

  const { models, currentModel } = useModels();
  const hasWhisperModel = models.some(
    (model) =>
      model.engine_type === "Whisper" &&
      (model.is_downloaded || model.id === currentModel),
  );

  const openWhisperChunkingSettings = () => {
    navigateToSettingsAnchor({
      activateSection: () => useNavigationStore.getState().setSection("models"),
      targetId: WHISPER_CHUNKING_ANCHOR_ID,
      readyId: "settings-models",
      fallbackId: "settings-models",
      block: "center",
    });
  };

  return (
    <div className="max-w-3xl w-full mx-auto space-y-6 pb-12">
      <div className="px-4 py-3 bg-red-500/10 border border-red-500/30 rounded-lg">
        <div className="flex items-start gap-2">
          <AlertTriangle className="w-4 h-4 text-red-400 mt-0.5 flex-shrink-0" />
          <p className="text-sm text-red-300/90">
            {t(
              "audioProcessing.sonioxRealtimeBypassWarning",
              "Realtime dictation modes ignore silence removal and Voice Detection Sensitivity."
            )}
          </p>
        </div>
      </div>

      <SettingsGroup
        title={t("audioProcessing.title", "Speech Processing")}
        description={t(
          "audioProcessing.description",
          "Configure voice activity detection and speech artifact filtering."
        )}
      >
        <FilterSilence descriptionMode="tooltip" grouped={true} />
        <VadBackendSelector grouped={true} />

        {/* VAD Threshold */}
        <div id="settings-vad-sensitivity" tabIndex={-1} className="px-4 py-4 border-t border-white/[0.05] outline-none">
          <div className="flex items-center justify-between mb-2">
            <label className="text-sm text-(--ink,#f5f5f5)">
              {t("audioProcessing.vadThreshold", "Voice Detection Sensitivity")}
            </label>
            <div className="flex items-center gap-3">
              <span className="text-sm text-(--accent,#9b5de5) font-mono min-w-[24px] text-right">
                {(settings?.vad_threshold ?? 0.3).toFixed(1)}
              </span>
              <button
                onClick={handleResetVad}
                disabled={isUpdating("vad_threshold")}
                className="p-1.5 text-(--ink-4,#606060) hover:text-(--ink,#f5f5f5) transition-colors rounded-md hover:bg-(--lifted,#333333)"
                title={t("common.reset", "Reset")}
              >
                <RotateCcw className="w-3.5 h-3.5" />
              </button>
            </div>
          </div>
          
          {/* Never disable the slider on its own update: that would abort an
              in-progress drag after the first persisted value. */}
          <input
            type="range"
            min="0.1"
            max="0.9"
            step="0.1"
            value={settings?.vad_threshold ?? 0.3}
            onChange={(e) => updateSetting("vad_threshold", parseFloat(e.target.value))}
            className="w-full h-2 bg-(--raised,#252525) rounded-lg appearance-none cursor-pointer accent-(--accent,#9b5de5)"
          />
          
          <div className="flex justify-between text-xs text-(--ink-4,#606060) mt-2">
            <span>{t("audioProcessing.moreSensitive", "More sensitive")}</span>
            <span>{t("audioProcessing.lessSensitive", "Less sensitive")}</span>
          </div>
        </div>

        <div className="px-4 pt-3 border-t border-white/[0.05]">
          <TellMeMore
            title={t(
              "audioProcessing.vadHelpTitle",
              "Tell me more about voice detection sensitivity",
            )}
          >
            <div className="text-sm">
              <h4 className="font-medium text-(--ink,#f5f5f5) mb-2">
                {t("audioProcessing.vadExplanation", "Voice Activity Detection (VAD)")}
              </h4>
              <p className="text-(--ink-3,#b8b8b8) mb-3">
                {t(
                  "audioProcessing.vadDescription",
                  "VAD determines when you're speaking vs when there's silence or background noise. The threshold controls how confident the system must be before recording audio."
                )}
              </p>
              <div className="space-y-3">
                <div className="flex items-start gap-3 p-2 bg-(--raised,#252525) rounded">
                  <div className="px-2 py-1 bg-[#4ade80]/20 text-[#4ade80] rounded text-xs font-mono">0.3</div>
                  <div>
                    <p className="text-(--ink,#f5f5f5) font-medium text-xs">{t("audioProcessing.lowThreshold", "Low (Default)")}</p>
                    <p className="text-(--ink-4,#808080) text-xs">{t("audioProcessing.lowThresholdDesc", "Very sensitive — captures quiet speech but may include noise. Good for quiet environments.")}</p>
                  </div>
                </div>
                <div className="flex items-start gap-3 p-2 bg-(--raised,#252525) rounded">
                  <div className="px-2 py-1 bg-[#f59e0b]/20 text-[#f59e0b] rounded text-xs font-mono">0.5</div>
                  <div>
                    <p className="text-(--ink,#f5f5f5) font-medium text-xs">{t("audioProcessing.midThreshold", "Medium")}</p>
                    <p className="text-(--ink-4,#808080) text-xs">{t("audioProcessing.midThresholdDesc", "Balanced — reduces background noise while still capturing most speech.")}</p>
                  </div>
                </div>
                <div className="flex items-start gap-3 p-2 bg-(--raised,#252525) rounded">
                  <div className="px-2 py-1 bg-[#ef4444]/20 text-[#ef4444] rounded text-xs font-mono">0.7</div>
                  <div>
                    <p className="text-(--ink,#f5f5f5) font-medium text-xs">{t("audioProcessing.highThreshold", "High")}</p>
                    <p className="text-(--ink-4,#808080) text-xs">{t("audioProcessing.highThresholdDesc", "Conservative — only passes clear speech. Reduces stuttering artifacts but may miss quiet words.")}</p>
                  </div>
                </div>
              </div>
              <div className="mt-3 p-3 bg-(--raised,#252525) rounded border border-(--line-strong,#444444)">
                <p className="text-(--ink-3,#b8b8b8) text-xs">
                  <strong className="text-(--ink,#f5f5f5)">
                    {t("audioProcessing.tipTitle", "Tip:")}
                  </strong>{" "}
                  {t(
                    "audioProcessing.vadTip",
                    "If you're experiencing stuttering artifacts like 'wh wh wh why', try increasing this value to 0.5 or 0.6. The trade-off is that very quiet speech might get clipped."
                  )}
                </p>
              </div>
            </div>
          </TellMeMore>
        </div>

        {hasWhisperModel && (
          <p className="px-4 py-3 border-t border-white/[0.05] text-xs text-text/70">
            <button
              type="button"
              onClick={openWhisperChunkingSettings}
              className="font-medium text-primary underline underline-offset-2 transition-colors hover:text-primary/80 multi:text-(--accent) multi:hover:text-(--accent)/80"
            >
              {t("audioProcessing.whisperChunkMovedLink")}
            </button>
          </p>
        )}
      </SettingsGroup>
    </div>
  );
};

export default AudioProcessingSettings;
