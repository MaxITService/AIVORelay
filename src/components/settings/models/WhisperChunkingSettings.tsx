import React from "react";
import { useTranslation } from "react-i18next";
import { ChevronDown } from "lucide-react";
import { useSettings } from "@/hooks/useSettings";
import { ToggleSwitch } from "@/components/ui/ToggleSwitch";

export const WHISPER_CHUNKING_ANCHOR_ID = "settings-whisper-chunking";

/** Long-recording chunking controls, shown on the active Whisper model card. */
export const WhisperChunkingSettings: React.FC = () => {
  const { t } = useTranslation();
  const { settings, updateSetting, isUpdating } = useSettings();

  const minSecs = settings?.whisper_chunk_min_secs ?? 12;
  const maxSecs = settings?.whisper_chunk_max_secs ?? 28;

  const renderChunkSlider = (
    kind: "min" | "max",
    value: number,
    min: number,
    max: number,
    key: "whisper_chunk_min_secs" | "whisper_chunk_max_secs",
  ) => {
    const id = `settings-whisper-chunk-${kind}`;
    const label = t(
      kind === "min"
        ? "audioProcessing.whisperChunkMinLabel"
        : "audioProcessing.whisperChunkMaxLabel",
    );
    return (
      <div className="px-4 py-3 border-t border-white/[0.05]">
        <div className="flex items-center justify-between mb-1">
          <label htmlFor={id} className="text-sm text-ink">
            {label}
          </label>
          <span className="text-sm text-accent font-mono">
            {t("audioProcessing.whisperChunkSeconds", { secs: value })}
          </span>
        </div>
        <p className="text-xs text-ink-4 mb-2">
          {t(
            kind === "min"
              ? "audioProcessing.whisperChunkMinDescription"
              : "audioProcessing.whisperChunkMaxDescription",
          )}
        </p>
        {/* Never disable the slider on its own update: that would abort an
            in-progress drag after the first persisted value. */}
        <input
          id={id}
          type="range"
          min={min}
          max={max}
          step={1}
          value={value}
          onChange={(e) => updateSetting(key, parseInt(e.target.value, 10))}
          className="w-full h-2 bg-raised rounded-lg appearance-none cursor-pointer accent-accent"
        />
      </div>
    );
  };

  return (
    <details
      id={WHISPER_CHUNKING_ANCHOR_ID}
      tabIndex={-1}
      className="group rounded-lg border border-line bg-well overflow-hidden outline-none"
    >
      <summary className="flex cursor-pointer list-none items-center justify-between gap-3 px-3 py-2.5 text-xs text-ink-2 hover:bg-white/5 [&::-webkit-details-marker]:hidden">
        <span>{t("audioProcessing.whisperChunkSectionTitle")}</span>
        <ChevronDown className="h-4 w-4 text-ink-4 transition-transform group-open:rotate-180" />
      </summary>
      <div className="border-t border-line">
        <ToggleSwitch
          label={t("audioProcessing.whisperChunkingLabel")}
          description={t("audioProcessing.whisperChunkingDescription")}
          checked={settings?.dictation_whisper_chunking ?? false}
          onChange={(enabled) =>
            updateSetting("dictation_whisper_chunking", enabled)
          }
          isUpdating={isUpdating("dictation_whisper_chunking")}
          grouped
        />
        <p className="px-4 pb-2 text-xs text-ink-3">
          {t("audioProcessing.whisperChunkFileNote")}
        </p>
        {renderChunkSlider(
          "min",
          minSecs,
          5,
          Math.min(20, maxSecs - 1),
          "whisper_chunk_min_secs",
        )}
        {renderChunkSlider(
          "max",
          maxSecs,
          Math.max(15, minSecs + 1),
          40,
          "whisper_chunk_max_secs",
        )}
      </div>
    </details>
  );
};
