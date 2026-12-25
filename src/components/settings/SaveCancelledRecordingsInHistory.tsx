import React from "react";
import { Trans, useTranslation } from "react-i18next";
import { ToggleSwitch } from "../ui/ToggleSwitch";
import { ExperimentalTag } from "../ui/ExperimentalTag";
import { useSettings } from "../../hooks/useSettings";
import { useNavigationStore } from "../../stores/navigationStore";

interface SaveCancelledRecordingsInHistoryProps {
  descriptionMode?: "inline" | "tooltip";
  grouped?: boolean;
}

export const SaveCancelledRecordingsInHistory: React.FC<SaveCancelledRecordingsInHistoryProps> =
  React.memo(({ descriptionMode = "inline", grouped = false }) => {
    const { t } = useTranslation();
    const { getSetting, updateSetting, isUpdating } = useSettings();

    const saveCancelled =
      (getSetting as any)("save_cancelled_recordings_in_history") ?? false;

    const description =
      descriptionMode === "inline" ? (
        <Trans
          i18nKey="settings.advanced.saveCancelledRecordingsInHistory.description"
          components={{
            historyLink: (
              <button
                type="button"
                onClick={() => useNavigationStore.getState().setSection("history")}
                className="font-medium text-logo-primary underline underline-offset-2 transition-colors hover:no-underline cursor-pointer multi:text-(--accent)"
              />
            ),
          }}
        />
      ) : (
        t("settings.advanced.saveCancelledRecordingsInHistory.tooltipDescription")
      );

    return (
      <ToggleSwitch
        id="settings-save-cancelled-recordings-in-history"
        checked={saveCancelled}
        onChange={(enabled) =>
          updateSetting(
            "save_cancelled_recordings_in_history" as any,
            enabled as any,
          )
        }
        isUpdating={isUpdating("save_cancelled_recordings_in_history")}
        label={t("settings.advanced.saveCancelledRecordingsInHistory.label")}
        labelSuffix={<ExperimentalTag />}
        description={description}
        descriptionMode={descriptionMode}
        grouped={grouped}
      />
    );
  });
