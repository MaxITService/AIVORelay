import React from "react";
import { useTranslation } from "react-i18next";
import { type as getOsType } from "@tauri-apps/plugin-os";
import { useSettings } from "../../hooks/useSettings";
import { Input } from "../ui/Input";
import { SettingContainer } from "../ui/SettingContainer";
import { ExperimentalTag } from "../ui/ExperimentalTag";
import { SettingsGroup } from "../ui/SettingsGroup";
import { ToggleSwitch } from "../ui/ToggleSwitch";
import { HandyShortcut } from "./HandyShortcut";

const MAX_PASTE_DELAY_MS = 5000;

export const AnnotateScreenshotSettings: React.FC = () => {
  const { t } = useTranslation();
  const { getSetting, updateSetting, isUpdating } = useSettings();

  // The annotation overlay is implemented for Windows only.
  if (getOsType() !== "windows") return null;

  const enabled = getSetting("annotate_screenshot_enabled" as any) ?? false;
  const pushToTalk =
    getSetting("annotate_screenshot_push_to_talk" as any) ?? false;
  const pasteDelayMs = Number(
    getSetting("annotate_screenshot_paste_delay_ms" as any) ?? 300,
  );

  const handlePasteDelayChange = (
    event: React.ChangeEvent<HTMLInputElement>,
  ) => {
    const value = parseInt(event.target.value, 10);
    if (!isNaN(value)) {
      updateSetting(
        "annotate_screenshot_paste_delay_ms" as any,
        Math.min(MAX_PASTE_DELAY_MS, Math.max(0, value)),
      );
    }
  };

  return (
    <SettingsGroup
      id="settings-annotate-screenshot-group"
      title={t("settings.advanced.annotateScreenshot.title")}
    >
      <SettingContainer
        id="settings-annotate-screenshot"
        title={<>{t("settings.advanced.annotateScreenshot.enableLabel")} <ExperimentalTag /></>}
        description={t("settings.advanced.annotateScreenshot.enableDescription")}
        descriptionMode="tooltip"
        grouped={true}
        layout="horizontal"
      >
        <ToggleSwitch
          checked={enabled}
          onChange={(checked) =>
            updateSetting("annotate_screenshot_enabled" as any, checked)
          }
          disabled={isUpdating("annotate_screenshot_enabled" as any)}
        />
      </SettingContainer>

      {enabled && (
        <>
          <HandyShortcut
            shortcutId="annotate_screenshot"
            descriptionMode="tooltip"
            grouped={true}
          />
          <SettingContainer
            id="settings-annotate-screenshot-push-to-talk"
            title={t("settings.advanced.annotateScreenshot.pushToTalkLabel")}
            description={t(
              "settings.advanced.annotateScreenshot.pushToTalkDescription",
            )}
            descriptionMode="tooltip"
            grouped={true}
            layout="horizontal"
          >
            <ToggleSwitch
              checked={pushToTalk}
              onChange={(checked) =>
                updateSetting(
                  "annotate_screenshot_push_to_talk" as any,
                  checked,
                )
              }
              disabled={isUpdating("annotate_screenshot_push_to_talk" as any)}
            />
          </SettingContainer>
          <SettingContainer
            id="settings-annotate-screenshot-paste-delay"
            title={t("settings.advanced.annotateScreenshot.pasteDelayLabel")}
            description={t(
              "settings.advanced.annotateScreenshot.pasteDelayDescription",
            )}
            descriptionMode="tooltip"
            grouped={true}
            layout="horizontal"
          >
            <div className="flex items-center space-x-2">
              <Input
                type="number"
                min={0}
                max={MAX_PASTE_DELAY_MS}
                step={50}
                value={pasteDelayMs}
                onChange={handlePasteDelayChange}
                disabled={isUpdating(
                  "annotate_screenshot_paste_delay_ms" as any,
                )}
                className="w-24 text-right"
              />
              <span className="text-sm text-text/70">
                {t("settings.advanced.annotateScreenshot.milliseconds")}
              </span>
            </div>
          </SettingContainer>
        </>
      )}
    </SettingsGroup>
  );
};
