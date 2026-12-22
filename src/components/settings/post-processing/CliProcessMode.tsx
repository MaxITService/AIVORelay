import React from "react";
import { useTranslation } from "react-i18next";
import { Select } from "../../ui/Select";
import { SettingContainer } from "../../ui/SettingContainer";
import type { Mode } from "@/lib/subscriptionCli";

export const CliProcessMode = ({ astra, gemini, grouped = true, descriptionMode = "inline", mode, minutes,
  disabled, onMode, onMinutes, onBlur }: {
  astra?: boolean; gemini?: boolean; grouped?: boolean; descriptionMode?: "inline" | "tooltip";
  mode: string; minutes: string; disabled?: boolean;
  onMode: (mode: Mode) => void; onMinutes: (minutes: string) => void; onBlur?: () => void;
}) => {
  const { t } = useTranslation();
  const dictation = astra || gemini;
  const prefix = "settings.advanced.remoteStt.astra";
  const geminiPrefix = "settings.advanced.remoteStt.geminiLlm.process";
  return <>
    <SettingContainer id={astra ? "settings-astra-codex-mode" : gemini ? "settings-gemini-antigravity-mode" : undefined}
      title={t(gemini ? geminiPrefix + ".title" : prefix + ".codexProcessMode.title")}
      description={t(astra ? prefix + ".codexProcessMode.description" : gemini ? geminiPrefix + ".description" : "settings.postProcessing.cli.modeDescription")}
      descriptionMode={descriptionMode} grouped={grouped} layout="stacked">
      <Select value={mode} options={[
        { value: "on_press", label: t(dictation ? prefix + ".codexProcessMode.onPress" : "settings.postProcessing.cli.modeOnPress") },
        { value: "idle_timeout", label: t(dictation ? prefix + ".codexProcessMode.idleTimeout" : "settings.postProcessing.cli.modeIdleTimeout", { minutes: minutes || "10" }) },
        { value: "always", label: t(dictation ? prefix + ".codexProcessMode.always" : "settings.postProcessing.cli.modeAlways") },
      ]} onChange={value => value && onMode(value as Mode)} disabled={disabled} isClearable={false} className="w-full" />
    </SettingContainer>
    {mode === "idle_timeout" && <SettingContainer
      title={t(prefix + ".codexIdleTimeout.title")}
      description={t(astra ? prefix + ".codexIdleTimeout.description" : gemini ? geminiPrefix + ".idleDescription" : "settings.postProcessing.cli.idleDescription")}
      descriptionMode={descriptionMode} grouped={grouped} layout="stacked">
      <input type="number" className="w-full rounded border border-mid-gray/40 bg-transparent p-2"
        aria-label={t(prefix + ".codexIdleTimeout.title")} min={1} max={240} placeholder="10"
        value={minutes} onChange={event => onMinutes(event.target.value)} onBlur={onBlur} />
    </SettingContainer>}
  </>;
};
