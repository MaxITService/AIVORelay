import React from "react";
import { useTranslation } from "react-i18next";
import { type as getOsType } from "@tauri-apps/plugin-os";
import { useSettings } from "@/hooks/useSettings";
import { Collapse } from "@/components/ui/Collapse";
import { ExperimentalTag } from "@/components/ui/ExperimentalTag";
import { SettingsGroup } from "@/components/ui/SettingsGroup";
import { ToggleSwitch } from "@/components/ui/ToggleSwitch";

export const SmartSpacingSettings: React.FC = () => {
  const { t } = useTranslation();
  const { settings, updateSetting, isUpdating } = useSettings();

  // The text around the cursor can only be read on Windows.
  if (getOsType() !== "windows") return null;

  const enabled = settings?.smart_spacing_enabled ?? false;

  return (
    <SettingsGroup
      title={t("textReplacement.smartSpacing.title", "Smart Spacing & Capitalization")}
      description={t(
        "textReplacement.smartSpacing.description",
        "Join each dictation naturally with the text already around the cursor.",
      )}
    >
      <div className="px-4 py-3">
        <ToggleSwitch
          id="settings-smart-spacing"
          checked={enabled}
          onChange={(value) => updateSetting("smart_spacing_enabled", value)}
          isUpdating={isUpdating("smart_spacing_enabled")}
          label={t("textReplacement.smartSpacing.enable", "Fit dictation to the text around the cursor")}
          labelSuffix={<ExperimentalTag />}
          description={t(
            "textReplacement.smartSpacing.enableDescription",
            "Adds spaces only where needed, replacing the Output Whitespace settings in fields that can be read. Password fields and terminals are never read. Not used with opening keys or an external script.",
          )}
          descriptionMode="inline"
        />
      </div>

      <Collapse open={enabled}>
        <div className="px-4 py-3 border-t border-white/[0.05]">
          <ToggleSwitch
            id="settings-smart-spacing-fix-case"
            checked={settings?.smart_spacing_fix_case ?? true}
            onChange={(value) => updateSetting("smart_spacing_fix_case", value)}
            isUpdating={isUpdating("smart_spacing_fix_case")}
            label={t("textReplacement.smartSpacing.fixCase", "Fix capitalization")}
            description={t(
              "textReplacement.smartSpacing.fixCaseDescription",
              "Start in lowercase when continuing a sentence, and match the case of replaced text.",
            )}
            descriptionMode="inline"
          />
        </div>
        <div className="px-4 py-3 border-t border-white/[0.05]">
          <ToggleSwitch
            id="settings-smart-spacing-join-sentences"
            checked={settings?.smart_spacing_join_sentences ?? true}
            onChange={(value) => updateSetting("smart_spacing_join_sentences", value)}
            isUpdating={isUpdating("smart_spacing_join_sentences")}
            label={t("textReplacement.smartSpacing.joinSentences", "Join unfinished sentences")}
            description={t(
              "textReplacement.smartSpacing.joinSentencesDescription",
              "Remove the period at the end of your previous dictation when you continue its sentence.",
            )}
            descriptionMode="inline"
          />
        </div>
      </Collapse>
    </SettingsGroup>
  );
};
