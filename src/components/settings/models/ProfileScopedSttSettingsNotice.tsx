import React from "react";
import { Info } from "lucide-react";
import { Trans, useTranslation } from "react-i18next";
import {
  getTranscriptionProfileAnchorId,
  openActiveTranscriptionProfile,
} from "@/lib/transcriptionProfileNavigation";
import { useSettingsStore } from "@/stores/settingsStore";

export type ProfileScopedSttFeature =
  | "language"
  | "translateToEnglish"
  | "systemPrompt"
  | "geminiLanguage"
  | "customVocabulary"
  | "strictLanguageHint"
  | "contextJson"
  | "contextText"
  | "contextTerms";

const FEATURE_FALLBACKS: Record<ProfileScopedSttFeature, string> = {
  language: "Language",
  translateToEnglish: "Translate to English",
  systemPrompt: "System prompt",
  geminiLanguage: "Gemini language",
  customVocabulary: "Custom vocabulary",
  strictLanguageHint: "Strict language hint",
  contextJson: "Context JSON",
  contextText: "Context text",
  contextTerms: "Context terms",
};

export const ProfileScopedSttSettingsNotice: React.FC<{
  features: ProfileScopedSttFeature[];
  className?: string;
}> = ({ features, className = "" }) => {
  const { t } = useTranslation();
  const activeProfileId = useSettingsStore(
    (state) => state.settings?.active_profile_id || "default",
  );

  if (features.length === 0) return null;

  return (
    <div
      className={`rounded-lg border border-(--line,#3d3d3d) bg-white/[0.03] px-3 py-3 text-(--ink-2,#cfcfcf) ${className}`}
    >
      <div className="flex items-start gap-2.5">
        <Info aria-hidden="true" className="mt-0.5 h-4 w-4 shrink-0 text-(--ink-3,#a0a0a0)" />
        <div className="min-w-0">
          <p className="text-xs font-semibold text-(--ink,#e0e0e0)">
            {t(
              "modelSelector.profileSettingsNotice.title",
              "This model has optional additional settings in transcription profiles",
            )}
          </p>
          <p className="mt-1 text-[11px] leading-snug text-(--ink-3,#a0a0a0)">
            <Trans
              i18nKey="modelSelector.profileSettingsNotice.description"
              defaults="Configure them if needed in <profileLink>Speech / Mic</profileLink> → Manage Profiles. Profile settings override or extend the model settings shown here."
              components={{
                profileLink: (
                  <a
                    href={`#${getTranscriptionProfileAnchorId(activeProfileId)}`}
                    onClick={(event) => {
                      event.preventDefault();
                      openActiveTranscriptionProfile();
                    }}
                    className="font-medium text-(--ink-2,#cfcfcf) underline decoration-white/40 underline-offset-2 transition-colors hover:text-white"
                  />
                ),
              }}
            />
          </p>
          <div className="mt-2 flex flex-wrap gap-1.5">
            {features.map((feature) => (
              <span
                key={feature}
                className="rounded-full border border-(--line,#3d3d3d) bg-white/5 px-2 py-0.5 text-[10px] font-medium text-(--ink-2,#cfcfcf)"
              >
                {t(
                  `modelSelector.profileSettingsNotice.features.${feature}`,
                  FEATURE_FALLBACKS[feature],
                )}
              </span>
            ))}
          </div>
        </div>
      </div>
    </div>
  );
};
