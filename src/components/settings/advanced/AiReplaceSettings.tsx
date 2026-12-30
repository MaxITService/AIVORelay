import { t as uiText } from "i18next";
import React from "react";
import { useTranslation } from "react-i18next";
import { useSettings } from "../../../hooks/useSettings";
import { usePersistedSettingText } from "../../../hooks/usePersistedSettingText";
import { Input } from "../../ui/Input";
import { SettingContainer } from "../../ui/SettingContainer";
import { Textarea } from "../../ui/Textarea";
import { ToggleSwitch } from "../../ui/ToggleSwitch";
import { TellMeMore } from "../../ui/TellMeMore";

interface AiReplaceSettingsProps {
  descriptionMode?: "tooltip" | "inline";
  grouped?: boolean;
}

export const AiReplaceSettings: React.FC<AiReplaceSettingsProps> = ({
  descriptionMode = "inline",
  grouped = false,
}) => {
  const { t } = useTranslation();
  const { getSetting, updateSetting, isUpdating } = useSettings();

  const systemPrompt = usePersistedSettingText("ai_replace_system_prompt");
  const userPrompt = usePersistedSettingText("ai_replace_user_prompt");
  const quickTapSystemPrompt = usePersistedSettingText("ai_replace_quick_tap_system_prompt");
  const noSelectionSystemPrompt = usePersistedSettingText(
    "ai_replace_no_selection_system_prompt",
  );
  const maxChars = getSetting("ai_replace_max_chars") ?? 20000;
  const allowNoSelection = getSetting("ai_replace_allow_no_selection") ?? true;

  const handleMaxCharsChange = (
    event: React.ChangeEvent<HTMLInputElement>,
  ) => {
    const value = parseInt(event.target.value, 10);
    if (!isNaN(value) && value > 0) {
      updateSetting("ai_replace_max_chars", value);
    }
  };

  const handleAllowNoSelectionChange = (checked: boolean) => {
    updateSetting("ai_replace_allow_no_selection", checked);
  };

  return (
    <>
      <TellMeMore title={t("settings.advanced.aiReplace.tellMeMore.title", "Tell me more: How to use AI Replace")}>
        <div className="space-y-3">
          <p>
            <strong>{uiText("uiText.Think_of_this_as_your_06654d1")}</strong>
          </p>
          <ol className="list-decimal list-inside space-y-1 ml-1 opacity-90">
            <li><strong>{uiText("uiText.Select_Text_26b6374")}</strong> {uiText("uiText.Highlight_any_text_in_any_f95ac95")}</li>
            <li><strong>{uiText("uiText.Trigger_0e84bec")}</strong> {uiText("uiText.Press_your_AI_Replace_shortcut_46f6fae")} <code>{"Ctrl+Shift+Insert"}</code>).</li>
            <li><strong>{uiText("uiText.Speak_e331420")}</strong> {uiText("uiText.Tell_the_AI_what_to_8cbc08c")}
              <ul className="list-disc list-inside ml-5 mt-1 text-text/80 text-xs">
                <li><em>{uiText("uiText.Fix_the_grammar_a8276fc")}</em></li>
                <li><em>{uiText("uiText.Make_this_sound_more_professional_61e9940")}</em></li>
                <li><em>{uiText("uiText.Translate_to_French_dbfb7cb")}</em></li>
              </ul>
            </li>
            <li><strong>{uiText("uiText.Watch_1e46998")}</strong> {uiText("uiText.The_text_disappears_and_is_d468c31")}</li>
          </ol>
          
          <div className="mt-4 p-3 bg-red-500/10 border border-red-500/20 rounded-md">
            <p className="font-semibold text-red-300 mb-1">{uiText("uiText.Configuration_Required_7d2543b")}</p>
            <p className="text-xs">
              {uiText("uiText.This_feature_requires_an_active_b7ff593")} <strong>{"LLM API"}</strong> {uiText("uiText.connection_to_process_instructions_Local_b7446fa")}<br/><br/>
              {uiText("uiText.Please_configure_an_API_Key_05831a8")} <span className="font-bold multi:text-(--accent)">{uiText("uiText.LLM_API_Relay_824d412")}</span> {uiText("uiText.settings_4fd2f8c")}
            </p>
          </div>

          <p className="pt-2">
            <strong>{uiText("uiText.Pro_Tip_Generating_New_Text_291ad90")}</strong><br/>
            {uiText("uiText.If_you_0ac5232")} <strong>{uiText("uiText.dont_b0d1d89")}</strong> {uiText("uiText.select_any_text_you_can_fb3c7b4")} <em>{uiText("uiText.Write_a_friendly_outofoffice_email_07dab66")}</em>).
          </p>
        </div>
      </TellMeMore>

      <ToggleSwitch
        label={t("settings.advanced.aiReplace.allowNoSelection.label")}
        description={t(
          "settings.advanced.aiReplace.allowNoSelection.description",
        )}
        descriptionMode={descriptionMode}
        grouped={grouped}
        checked={allowNoSelection}
        onChange={handleAllowNoSelectionChange}
        disabled={isUpdating("ai_replace_allow_no_selection")}
      />

      <ToggleSwitch
        label={t("settings.advanced.aiReplace.allowQuickTap.label")}
        description={t("settings.advanced.aiReplace.allowQuickTap.description")}
        descriptionMode={descriptionMode}
        grouped={grouped}
        checked={getSetting("ai_replace_allow_quick_tap") ?? true}
        onChange={(checked) => updateSetting("ai_replace_allow_quick_tap", checked)}
        disabled={isUpdating("ai_replace_allow_quick_tap")}
      />
      
      {getSetting("ai_replace_allow_quick_tap") && (
        <SettingContainer
          title={t("settings.advanced.aiReplace.quickTapSystemPrompt.title")}
          description={t("settings.advanced.aiReplace.quickTapSystemPrompt.description")}
          descriptionMode={descriptionMode}
          grouped={grouped}
          layout="stacked"
        >
          <Textarea
            value={quickTapSystemPrompt.draft}
            onChange={(e) => quickTapSystemPrompt.setDraft(e.target.value)}
            onBlur={quickTapSystemPrompt.persistDraft}
            className="w-full"
            rows={3}
          />
          <div className="mt-4 flex items-center space-x-2">
            <div className="flex-1">
              <div className="text-sm font-medium text-text">
                {t("settings.advanced.aiReplace.quickTapThreshold.title")}
              </div>
              <div className="text-xs text-text-muted multi:text-(--ink-4)">
                {t("settings.advanced.aiReplace.quickTapThreshold.description")}
              </div>
            </div>
            <Input
              type="number"
              min="100"
              max="2000"
              step="50"
              value={getSetting("ai_replace_quick_tap_threshold_ms") ?? 500}
              onChange={(e) => {
                const val = parseInt(e.target.value, 10);
                if (!isNaN(val) && val > 0) {
                  updateSetting("ai_replace_quick_tap_threshold_ms", val);
                }
              }}
              disabled={isUpdating("ai_replace_quick_tap_threshold_ms")}
              className="w-24"
            />
            <span className="text-sm text-text">
              {t("settings.advanced.aiReplace.quickTapThreshold.suffix")}
            </span>
          </div>
        </SettingContainer>
      )}

      {allowNoSelection && (
        <SettingContainer
          title={t("settings.advanced.aiReplace.noSelectionSystemPrompt.title")}
          description={t(
            "settings.advanced.aiReplace.noSelectionSystemPrompt.description",
          )}
          descriptionMode={descriptionMode}
          grouped={grouped}
          layout="stacked"
        >
          <Textarea
            value={noSelectionSystemPrompt.draft}
            onChange={(e) => noSelectionSystemPrompt.setDraft(e.target.value)}
            onBlur={noSelectionSystemPrompt.persistDraft}
            className="w-full"
          />
        </SettingContainer>
      )}

      <SettingContainer
        title={t("settings.advanced.aiReplace.systemPrompt.title")}
        description={t("settings.advanced.aiReplace.systemPrompt.description")}
        descriptionMode={descriptionMode}
        grouped={grouped}
        layout="stacked"
      >
        <Textarea
          value={systemPrompt.draft}
          onChange={(e) => systemPrompt.setDraft(e.target.value)}
          onBlur={systemPrompt.persistDraft}
          className="w-full"
        />
      </SettingContainer>
      <SettingContainer
        title={t("settings.advanced.aiReplace.userPrompt.title")}
        description={t("settings.advanced.aiReplace.userPrompt.description")}
        descriptionMode={descriptionMode}
        grouped={grouped}
        layout="stacked"
      >
        <Textarea
          value={userPrompt.draft}
          onChange={(e) => userPrompt.setDraft(e.target.value)}
          onBlur={userPrompt.persistDraft}
          className="w-full"
        />
      </SettingContainer>
      <SettingContainer
        title={t("settings.advanced.aiReplace.maxChars.title")}
        description={t("settings.advanced.aiReplace.maxChars.description")}
        descriptionMode={descriptionMode}
        grouped={grouped}
        layout="horizontal"
      >
        <div className="flex items-center space-x-2">
          <Input
            type="number"
            min="1"
            max="100000"
            value={maxChars}
            onChange={handleMaxCharsChange}
            disabled={isUpdating("ai_replace_max_chars")}
            className="w-24"
          />
          <span className="text-sm text-text">
            {t("settings.advanced.aiReplace.maxChars.suffix")}
          </span>
        </div>
      </SettingContainer>
    </>
  );
};
