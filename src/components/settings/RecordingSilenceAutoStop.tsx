import React, { useEffect, useState } from "react";
import { useTranslation } from "react-i18next";
import { useSettings } from "../../hooks/useSettings";
import { ToggleSwitch } from "../ui/ToggleSwitch";
import { Input } from "../ui/Input";
import { SettingContainer } from "../ui/SettingContainer";
import { ExperimentalTag } from "../ui/ExperimentalTag";

const MIN_SILENCE_SECONDS = 1.0;
const MAX_SILENCE_SECONDS = 15.0;
const DEFAULT_SILENCE_SECONDS = 2.5;

const clampSilenceSeconds = (value: number): number => {
  if (!Number.isFinite(value)) {
    return DEFAULT_SILENCE_SECONDS;
  }
  const clamped = Math.min(
    MAX_SILENCE_SECONDS,
    Math.max(MIN_SILENCE_SECONDS, value),
  );
  return Math.round(clamped * 10) / 10;
};

interface RecordingSilenceAutoStopProps {
  descriptionMode?: "tooltip" | "inline";
  grouped?: boolean;
}

export const RecordingSilenceAutoStop: React.FC<
  RecordingSilenceAutoStopProps
> = ({ descriptionMode = "inline", grouped = false }) => {
  const { t } = useTranslation();
  const { getSetting, updateSetting, isUpdating } = useSettings();

  const enabled = getSetting("recording_silence_auto_stop_enabled") ?? false;
  const secondsRaw =
    getSetting("recording_silence_auto_stop_seconds") ??
    DEFAULT_SILENCE_SECONDS;
  const seconds = clampSilenceSeconds(Number(secondsRaw));

  const [draft, setDraft] = useState<string>(String(seconds));

  useEffect(() => {
    setDraft(String(seconds));
  }, [seconds]);

  const commitDraft = (raw: string) => {
    const parsed = parseFloat(raw);
    const next = clampSilenceSeconds(parsed);
    setDraft(String(next));
    if (next !== seconds) {
      updateSetting("recording_silence_auto_stop_seconds", next);
    }
  };

  const handleSecondsChange = (event: React.ChangeEvent<HTMLInputElement>) => {
    const raw = event.target.value;
    setDraft(raw);

    if (raw.trim() === "" || raw.endsWith(".")) {
      return;
    }

    const parsed = parseFloat(raw);
    if (
      Number.isFinite(parsed) &&
      parsed >= MIN_SILENCE_SECONDS &&
      parsed <= MAX_SILENCE_SECONDS
    ) {
      const normalized = clampSilenceSeconds(parsed);
      if (normalized !== seconds) {
        updateSetting("recording_silence_auto_stop_seconds", normalized);
      }
    }
  };

  const handleSecondsKeyDown = (
    event: React.KeyboardEvent<HTMLInputElement>,
  ) => {
    if (event.key === "Enter") {
      commitDraft(draft);
    }
  };

  return (
    <div className="flex flex-col">
      <SettingContainer
        id="settings-recording-silence-auto-stop"
        title={<>{t("settings.advanced.silenceAutoStop.title")} <ExperimentalTag /></>}
        description={t("settings.advanced.silenceAutoStop.description")}
        descriptionMode={descriptionMode}
        grouped={grouped}
        layout="horizontal"
      >
        <ToggleSwitch
          checked={enabled}
          onChange={(checked) =>
            updateSetting("recording_silence_auto_stop_enabled", checked)
          }
          disabled={isUpdating("recording_silence_auto_stop_enabled")}
        />
      </SettingContainer>

      {enabled && (
        <div className="pl-4 ml-6 border-l-2 border-surface-highlight multi:border-(--line) py-2 space-y-4 relative -top-2">
          <SettingContainer
            id="settings-recording-silence-auto-stop-seconds"
            title={t("settings.advanced.silenceAutoStop.durationTitle")}
            description={t(
              "settings.advanced.silenceAutoStop.durationDescription",
            )}
            descriptionMode={descriptionMode}
            grouped={true}
            layout="horizontal"
          >
            <div className="flex items-center space-x-2">
              <Input
                type="number"
                min={MIN_SILENCE_SECONDS}
                max={MAX_SILENCE_SECONDS}
                step={0.5}
                value={draft}
                onChange={handleSecondsChange}
                onBlur={() => commitDraft(draft)}
                onKeyDown={handleSecondsKeyDown}
                disabled={isUpdating("recording_silence_auto_stop_seconds")}
                className="w-24 text-right"
              />
              <span className="text-sm text-text/70">
                {t("settings.advanced.silenceAutoStop.seconds")}
              </span>
            </div>
          </SettingContainer>

          <p className="px-4 text-xs text-text/70">
            {t("settings.advanced.silenceAutoStop.note")}
          </p>
        </div>
      )}
    </div>
  );
};
