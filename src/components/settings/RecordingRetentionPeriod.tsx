import React from "react";
import { useTranslation } from "react-i18next";
import { Dropdown } from "../ui/Dropdown";
import { SettingContainer } from "../ui/SettingContainer";
import { useSettings } from "../../hooks/useSettings";
import { RecordingRetentionPeriod } from "@/bindings";

interface RecordingRetentionPeriodProps {
  onChange: (period: RecordingRetentionPeriod) => void;
  descriptionMode?: "inline" | "tooltip";
  grouped?: boolean;
}

export const RecordingRetentionPeriodSelector: React.FC<RecordingRetentionPeriodProps> =
  React.memo(({ onChange, descriptionMode = "tooltip", grouped = false }) => {
    const { t } = useTranslation();
    const { getSetting, isUpdating } = useSettings();

    const selectedRetentionPeriod =
      getSetting("recording_retention_period") || "never";
    const historyLimit = getSetting("history_limit") ?? 5;

    const retentionOptions = [
      { value: "never", label: t("settings.history.recordingRetention.never") },
      {
        value: "preserve_limit",
        label: t("settings.history.recordingRetention.preserveLimit", {
          count: Number(historyLimit),
        }),
      },
      {
        value: "days_3",
        label: t("settings.history.recordingRetention.days3"),
      },
      {
        value: "weeks_2",
        label: t("settings.history.recordingRetention.weeks2"),
      },
      {
        value: "months_3",
        label: t("settings.history.recordingRetention.months3"),
      },
    ];

    return (
      <SettingContainer
        id="settings-recording-retention"
        title={t("settings.history.recordingRetention.title")}
        description={t("settings.history.recordingRetention.description")}
        descriptionMode={descriptionMode}
        grouped={grouped}
      >
        <Dropdown
          options={retentionOptions}
          selectedValue={selectedRetentionPeriod}
          onSelect={(period) => onChange(period as RecordingRetentionPeriod)}
          placeholder={t("settings.history.recordingRetention.placeholder")}
          disabled={isUpdating("recording_retention_period")}
        />
      </SettingContainer>
    );
  });

RecordingRetentionPeriodSelector.displayName =
  "RecordingRetentionPeriodSelector";
