import React from "react";
import { useTranslation } from "react-i18next";
import { Select } from "../../ui/Select";
import { SettingContainer } from "../../ui/SettingContainer";
import type { Mode } from "@/lib/subscriptionCli";

export const CliProcessMode = ({ astra, grouped = true, descriptionMode = "inline", mode, minutes,
  disabled, onMode, onMinutes, onBlur }: {
  astra?: boolean; grouped?: boolean; descriptionMode?: "inline" | "tooltip";
  mode: string; minutes: string; disabled?: boolean;
  onMode: (mode: Mode) => void; onMinutes: (minutes: string) => void; onBlur?: () => void;
}) => {
  const { t } = useTranslation();
  const prefix = "settings.advanced.remoteStt.astra";
  return <>
    <SettingContainer id={astra ? "settings-astra-codex-mode" : undefined}
      title={t(prefix + ".codexProcessMode.title")}
      description={t(astra ? prefix + ".codexProcessMode.description" : "settings.postProcessing.cli.modeDescription")}
      descriptionMode={descriptionMode} grouped={grouped} layout="stacked">
      <Select value={mode} options={[
        { value: "on_press", label: t(prefix + ".codexProcessMode.onPress") },
        { value: "idle_timeout", label: t(prefix + ".codexProcessMode.idleTimeout") },
        { value: "always", label: t(prefix + ".codexProcessMode.always") },
      ]} onChange={value => value && onMode(value as Mode)} disabled={disabled} isClearable={false} className="w-full" />
    </SettingContainer>
    {mode === "idle_timeout" && <SettingContainer
      title={t(prefix + ".codexIdleTimeout.title")}
      description={t(astra ? prefix + ".codexIdleTimeout.description" : "settings.postProcessing.cli.idleDescription")}
      descriptionMode={descriptionMode} grouped={grouped} layout="stacked">
      <input type="number" className="w-full rounded border border-mid-gray/40 bg-transparent p-2"
        aria-label={t(prefix + ".codexIdleTimeout.title")} min={1} max={240} placeholder="10"
        value={minutes} onChange={event => onMinutes(event.target.value)} onBlur={onBlur} />
    </SettingContainer>}
  </>;
};
