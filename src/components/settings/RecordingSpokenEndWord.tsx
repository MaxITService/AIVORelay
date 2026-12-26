import { useWebviewBusy } from "@/hooks/useWebviewBusy";
import React, { useState } from "react";
import { Trans, useTranslation } from "react-i18next";
import { X } from "lucide-react";
import { isComposingKeyEvent } from "@/lib/utils/keyboard";
import { openActiveTranscriptionProfile } from "@/lib/transcriptionProfileNavigation";
import { useNavigationStore } from "@/stores/navigationStore";
import { useSettings } from "../../hooks/useSettings";
import { ToggleSwitch } from "../ui/ToggleSwitch";
import { Input } from "../ui/Input";
import { Button } from "../ui/Button";
import { SettingContainer } from "../ui/SettingContainer";
import { ExperimentalTag } from "../ui/ExperimentalTag";

interface RecordingSpokenEndWordProps {
  descriptionMode?: "tooltip" | "inline";
  grouped?: boolean;
}

/** Mirrors the backend matching: phrases with the same words are duplicates. */
const phraseKey = (phrase: string): string =>
  phrase
    .toLowerCase()
    .replace(/ё/g, "е")
    .replace(/[^\p{L}\p{M}\p{N}'’-]+/gu, " ")
    .trim();

const linkClassName =
  "text-(--accent,#ff4d8d) underline underline-offset-2 cursor-pointer";

export const RecordingSpokenEndWord: React.FC<RecordingSpokenEndWordProps> = ({
  descriptionMode = "inline",
  grouped = false,
}) => {
  const { t } = useTranslation();
  const { getSetting, updateSetting, isUpdating } = useSettings();
  const [draft, setDraft] = useState("");
  useWebviewBusy(!!draft);

  const enabled =
    getSetting("recording_spoken_end_word_enabled" as any) ?? false;
  const phrases =
    (getSetting("recording_spoken_end_word_phrases" as any) as
      | string[]
      | undefined) ?? ["over"];
  const strip = getSetting("recording_spoken_end_word_strip" as any) ?? true;
  const savingPhrases = isUpdating("recording_spoken_end_word_phrases" as any);

  const savePhrases = (next: string[]) =>
    updateSetting("recording_spoken_end_word_phrases" as any, next as any);

  const addPhrases = () => {
    if (savingPhrases) return;
    const next = [...phrases];
    const seen = new Set(next.map(phraseKey));
    for (const part of draft.split(/[,;，、]/)) {
      const phrase = part.replace(/\s+/g, " ").trim();
      const key = phraseKey(phrase);
      if (/[\p{L}\p{N}]/u.test(key) && !seen.has(key)) {
        seen.add(key);
        next.push(phrase);
      }
    }
    setDraft("");
    if (next.length !== phrases.length) {
      savePhrases(next);
    }
  };

  const handleKeyDown = (event: React.KeyboardEvent) => {
    if (isComposingKeyEvent(event.nativeEvent)) return;
    if (event.key === "Enter") {
      event.preventDefault();
      addPhrases();
    }
  };

  return (
    <div className="flex flex-col">
      <SettingContainer
        id="settings-recording-spoken-end-word"
        title={<>{t("settings.advanced.spokenEndWord.title")} <ExperimentalTag /></>}
        description={t("settings.advanced.spokenEndWord.description")}
        descriptionMode={descriptionMode}
        grouped={grouped}
        layout="horizontal"
      >
        <ToggleSwitch
          checked={enabled}
          onChange={(checked) =>
            updateSetting("recording_spoken_end_word_enabled" as any, checked)
          }
          disabled={isUpdating("recording_spoken_end_word_enabled" as any)}
        />
      </SettingContainer>

      {enabled && (
        <div className="pl-4 ml-6 border-l-2 border-surface-highlight multi:border-(--line) py-2 space-y-4 relative -top-2">
          <SettingContainer
            id="settings-recording-spoken-end-word-phrases"
            title={t("settings.advanced.spokenEndWord.phrasesTitle")}
            description={t("settings.advanced.spokenEndWord.phrasesDescription")}
            descriptionMode={descriptionMode}
            grouped={true}
            layout="stacked"
          >
            <div className="space-y-2">
              <div className="flex items-center gap-2">
                <Input
                  type="text"
                  className="flex-1 min-w-0"
                  value={draft}
                  onChange={(event) => setDraft(event.target.value)}
                  onKeyDown={handleKeyDown}
                  placeholder={t("settings.advanced.spokenEndWord.placeholder")}
                  variant="compact"
                  disabled={savingPhrases}
                />
                <Button
                  onClick={addPhrases}
                  disabled={!draft.trim() || savingPhrases}
                  variant="primary"
                  size="md"
                >
                  {t("settings.advanced.spokenEndWord.add")}
                </Button>
              </div>
              {phrases.length > 0 ? (
                <div className="flex flex-wrap gap-1">
                  {phrases.map((phrase) => (
                    <Button
                      key={phrase}
                      onClick={() => {
                        if (savingPhrases) return;
                        savePhrases(phrases.filter((other) => other !== phrase));
                      }}
                      variant="secondary"
                      size="sm"
                      className="inline-flex items-center gap-1"
                      aria-label={t("settings.advanced.spokenEndWord.remove", {
                        phrase,
                      })}
                    >
                      <span className="wrap-anywhere">{phrase}</span>
                      <X className="w-3 h-3 shrink-0" />
                    </Button>
                  ))}
                </div>
              ) : (
                <p className="text-xs text-text/70">
                  {t("settings.advanced.spokenEndWord.empty")}
                </p>
              )}
            </div>
          </SettingContainer>

          <SettingContainer
            id="settings-recording-spoken-end-word-strip"
            title={t("settings.advanced.spokenEndWord.stripTitle")}
            description={t("settings.advanced.spokenEndWord.stripDescription")}
            descriptionMode={descriptionMode}
            grouped={true}
            layout="horizontal"
          >
            <ToggleSwitch
              checked={strip}
              onChange={(checked) =>
                updateSetting("recording_spoken_end_word_strip" as any, checked)
              }
              disabled={isUpdating("recording_spoken_end_word_strip" as any)}
            />
          </SettingContainer>

          <p className="px-6 text-xs text-text/70">
            <Trans
              i18nKey="settings.advanced.spokenEndWord.note"
              components={{
                mode: (
                  <button
                    type="button"
                    className={linkClassName}
                    onClick={openActiveTranscriptionProfile}
                  />
                ),
                models: (
                  <button
                    type="button"
                    className={linkClassName}
                    onClick={() =>
                      useNavigationStore.getState().setSection("models")
                    }
                  />
                ),
              }}
            />
          </p>
        </div>
      )}
    </div>
  );
};
