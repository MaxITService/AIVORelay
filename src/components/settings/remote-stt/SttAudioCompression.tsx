import React from "react";
import { useTranslation } from "react-i18next";
import type { LlmAudioCompression } from "@/bindings";
import { sessionToast as toast } from "@/lib/sessionToast";
import { useSettings } from "../../../hooks/useSettings";
import { Select } from "../../ui/Select";
import { SettingContainer } from "../../ui/SettingContainer";

const LEVELS: LlmAudioCompression[] = [
  "original",
  "high",
  "balanced",
  "compact",
  "smallest",
];

/** Global compression level of recordings sent to the audio LLMs. */
export const SttAudioCompression: React.FC<{
  /** The Antigravity sign-in always gets the uncompressed recording. */
  antigravity: boolean;
  /** The Codex sign-in has no uncompressed resend. */
  codex: boolean;
  grouped: boolean;
  descriptionMode: "inline" | "tooltip";
}> = ({ antigravity, codex, grouped, descriptionMode }) => {
  const { t } = useTranslation();
  const { settings, updateSetting, isUpdating } = useSettings();
  const prefix = "settings.advanced.remoteStt.audioCompression";
  return (
    <SettingContainer
      title={t(`${prefix}.title`)}
      description={t(`${prefix}.description`)}
      descriptionMode={descriptionMode}
      grouped={grouped}
      layout="stacked"
    >
      <Select
        value={settings?.llm_stt_audio_compression ?? "balanced"}
        options={LEVELS.map((level) => ({
          value: level,
          label: t(`${prefix}.levels.${level}`),
        }))}
        onChange={(value) =>
          value &&
          void updateSetting(
            "llm_stt_audio_compression",
            value as LlmAudioCompression,
            { throwOnError: true },
          ).catch((error) => toast.error(String(error)))
        }
        disabled={isUpdating("llm_stt_audio_compression")}
        isClearable={false}
        className="w-full"
      />
      <p className="mt-2 text-xs text-text/60">
        {t(settings?.llm_stt_audio_compression === "original" ? `${prefix}.codecOriginal` : `${prefix}.codec`)}
      </p>
      {!codex && (
        <p className="mt-2 text-xs text-text/60">
          {t(antigravity ? `${prefix}.antigravityHint` : `${prefix}.hint`)}
        </p>
      )}
    </SettingContainer>
  );
};
