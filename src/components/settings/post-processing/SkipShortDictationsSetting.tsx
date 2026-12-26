import React, { useEffect, useState } from "react";
import { useTranslation } from "react-i18next";
import { useSettings } from "../../../hooks/useSettings";
import { Collapse } from "../../ui/Collapse";
import { ExperimentalTag } from "../../ui/ExperimentalTag";
import { Input } from "../../ui/Input";
import { SettingContainer } from "../../ui/SettingContainer";
import { ToggleSwitch } from "../../ui/ToggleSwitch";

const MIN_WORDS_DEFAULT = 15;
const MIN_WORDS_MIN = 1;
const MIN_WORDS_MAX = 500;

const clampMinWords = (value: number): number =>
  Math.min(MIN_WORDS_MAX, Math.max(MIN_WORDS_MIN, Math.round(value)));

interface SkipShortDictationsSettingProps {
  grouped?: boolean;
}

/** Toggle and minimum word threshold for skipping automatic LLM post-processing on short dictations. */
export const SkipShortDictationsSetting: React.FC<
  SkipShortDictationsSettingProps
> = React.memo(({ grouped = false }) => {
  const { t } = useTranslation();
  const { getSetting, updateSetting, isUpdating } = useSettings();

  const enabled = Boolean(getSetting("post_process_skip_short_enabled"));
  const storedRaw = getSetting("post_process_skip_short_min_words");
  const minWords =
    typeof storedRaw === "number" && Number.isFinite(storedRaw)
      ? clampMinWords(storedRaw)
      : MIN_WORDS_DEFAULT;

  const [draft, setDraft] = useState(String(minWords));
  const [isFocused, setIsFocused] = useState(false);

  useEffect(() => {
    if (!isFocused) {
      setDraft(String(minWords));
    }
  }, [isFocused, minWords]);

  const commitDraft = () => {
    const parsed = Number.parseInt(draft.trim(), 10);
    const nextValue = Number.isFinite(parsed)
      ? clampMinWords(parsed)
      : minWords;
    setDraft(String(nextValue));
    if (nextValue !== minWords) {
      void updateSetting("post_process_skip_short_min_words", nextValue);
    }
  };

  return (
    <div className="flex flex-col">
      <ToggleSwitch
        id="settings-postprocess-skip-short"
        checked={enabled}
        onChange={(checked) =>
          updateSetting("post_process_skip_short_enabled", checked)
        }
        isUpdating={isUpdating("post_process_skip_short_enabled")}
        label={t("settings.postProcessing.skipShort.title")}
        labelSuffix={<ExperimentalTag />}
        description={t("settings.postProcessing.skipShort.description", {
          count: minWords,
        })}
        descriptionMode="inline"
        grouped={grouped}
      />

      <Collapse open={enabled}>
        <div className="pl-4 ml-4 border-l-2 border-surface-highlight multi:border-(--line) pt-1 pb-2">
          <SettingContainer
            id="settings-postprocess-skip-short-min-words"
            title={t("settings.postProcessing.skipShort.minWords.title")}
            description={t(
              "settings.postProcessing.skipShort.minWords.description",
              { count: minWords },
            )}
            descriptionMode="inline"
            grouped={true}
            layout="horizontal"
          >
            <div className="flex items-center gap-2">
              <Input
                type="number"
                min={MIN_WORDS_MIN}
                max={MIN_WORDS_MAX}
                step={1}
                value={draft}
                onChange={(event) => setDraft(event.target.value)}
                onFocus={() => setIsFocused(true)}
                onBlur={() => {
                  setIsFocused(false);
                  commitDraft();
                }}
                onKeyDown={(event) => {
                  if (event.key === "Enter") {
                    commitDraft();
                  }
                }}
                className="w-24 text-right"
                variant="compact"
              />
              <span className="text-xs text-(--ink-3,#a0a0a0)">
                {t("settings.postProcessing.skipShort.minWords.unit", {
                  count: clampMinWords(Number.parseInt(draft, 10) || minWords),
                })}
              </span>
            </div>
          </SettingContainer>
        </div>
      </Collapse>
    </div>
  );
});

SkipShortDictationsSetting.displayName = "SkipShortDictationsSetting";
