import React from "react";
import { useTranslation } from "react-i18next";
import { Select } from "../../ui/Select";
import { SettingContainer } from "../../ui/SettingContainer";
import { Tooltip } from "../../ui/Tooltip";
import type { Mode } from "@/lib/subscriptionCli";

export const CliProcessMode = ({ astra, gemini, grouped = true, descriptionMode = "inline", mode, minutes,
  disabled, inactiveReason, onMode, onMinutes, onBlur }: {
  astra?: boolean; gemini?: boolean; grouped?: boolean; descriptionMode?: "inline" | "tooltip";
  mode: string; minutes: string; disabled?: boolean;
  inactiveReason?: "stt" | "post";
  onMode?: (mode: Mode) => void; onMinutes?: (minutes: string) => void; onBlur?: () => void;
}) => {
  const { t } = useTranslation();
  const dictation = astra || gemini;
  const prefix = "settings.advanced.remoteStt.astra";
  const geminiPrefix = "settings.advanced.remoteStt.geminiLlm.process";
  const modeTitle = t(inactiveReason === "post" ? "settings.postProcessing.cli.inactiveCodexTitle"
    : gemini ? geminiPrefix + ".title" : prefix + ".codexProcessMode.title");
  const idleTitle = t(prefix + ".codexIdleTimeout.title");
  const inactiveTooltip = inactiveReason && t(inactiveReason === "stt"
    ? "settings.postProcessing.cli.inactiveCodexStt"
    : "settings.postProcessing.cli.inactiveCodexPost");
  const controlsDisabled = disabled || Boolean(inactiveReason);
  const withInactiveTooltip = (control: React.ReactNode, label: string) => inactiveTooltip
    ? <Tooltip content={inactiveTooltip} className="block" tabIndex={0} triggerRole="group"
        ariaLabel={label} ariaDisabled>
        <span className="pointer-events-none block">{control}</span>
      </Tooltip>
    : control;

  return <>
    <SettingContainer id={astra ? "settings-astra-codex-mode" : gemini ? "settings-gemini-antigravity-mode" : undefined}
      title={modeTitle}
      description={t(astra ? prefix + ".codexProcessMode.description" : gemini ? geminiPrefix + ".description" : "settings.postProcessing.cli.modeDescription")}
      descriptionMode={descriptionMode} grouped={grouped} layout="stacked">
      {withInactiveTooltip(<Select value={mode} options={[
        { value: "on_press", label: t(dictation ? prefix + ".codexProcessMode.onPress" : "settings.postProcessing.cli.modeOnPress") },
        { value: "idle_timeout", label: t(dictation ? prefix + ".codexProcessMode.idleTimeout" : "settings.postProcessing.cli.modeIdleTimeout", { minutes: minutes || "10" }) },
        { value: "always", label: t(dictation ? prefix + ".codexProcessMode.always" : "settings.postProcessing.cli.modeAlways") },
      ]} onChange={value => value && onMode?.(value as Mode)} disabled={controlsDisabled} isClearable={false}
        className={inactiveReason ? "w-full opacity-40" : "w-full"} />, modeTitle)}
    </SettingContainer>
    {mode === "idle_timeout" && <SettingContainer
      title={idleTitle}
      description={t(astra ? prefix + ".codexIdleTimeout.description" : gemini ? geminiPrefix + ".idleDescription" : "settings.postProcessing.cli.idleDescription")}
      descriptionMode={descriptionMode} grouped={grouped} layout="stacked">
      {withInactiveTooltip(<input type="number" className="w-full rounded border border-mid-gray/40 bg-transparent p-2 disabled:cursor-not-allowed disabled:opacity-40"
        aria-label={idleTitle} min={1} max={240} placeholder="10"
        value={minutes} disabled={controlsDisabled} onChange={event => onMinutes?.(event.target.value)}
        onBlur={controlsDisabled ? undefined : onBlur} />, idleTitle)}
    </SettingContainer>}
  </>;
};
