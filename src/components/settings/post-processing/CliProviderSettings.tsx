import { useWebviewBusy } from "@/hooks/useWebviewBusy";
import React, { useState } from "react";
import { useTranslation } from "react-i18next";
import { useSettings } from "@/hooks/useSettings";
import { apiRows, cliSettings, requiresOptIn, saveOptions, validFallback,
  type CliKind, type CliOptions } from "@/lib/subscriptionCli";
import { CliProcessMode } from "./CliProcessMode";
import { CliStatusPanel, openCliSettings } from "./CliStatusPanel";
import { ModelSelect } from "../PostProcessingSettingsApi/ModelSelect";
import type { usePostProcessProviderState } from "../PostProcessingSettingsApi/usePostProcessProviderState";

export const CliUnavailable = () => {
  const [restricted, setRestricted] = useState(false);
  const { t } = useTranslation();
  React.useEffect(() => { void requiresOptIn().then(setRestricted).catch(() => {}); }, []);
  return restricted ? <button type="button" className="mx-6 underline" onClick={() => openCliSettings("debug")}>
    {t("settings.postProcessing.cli.openDebug")}
  </button> : null;
};

type Props = { kind: CliKind; state: ReturnType<typeof usePostProcessProviderState>; inactiveCodex?: boolean };

export const CliProviderSettings = (props: Props) => {
  const { settings } = useSettings();
  const saved = cliSettings(settings)?.post_process_cli?.[props.kind];
  return saved ? <Editor key={props.kind} saved={saved} {...props} /> : null;
};

const Editor = ({ kind, state, saved, inactiveCodex }: Props & { saved: CliOptions }) => {
  const { settings, refreshSettings } = useSettings();
  const { t } = useTranslation();
  const c = (key: string) => t("settings.postProcessing.cli." + key);
  const [draft, setDraft] = useState(saved);
  const [minutes, setMinutes] = useState(String(saved.idle_timeout_minutes));
  const signature = JSON.stringify(saved);
  React.useEffect(() => {
    setDraft(saved);
    setMinutes(String(saved.idle_timeout_minutes));
    // Refreshes replace settings objects even when the saved options are unchanged.
  }, [signature]);
  const [busy, setBusy] = useState(false);
  const [failed, setFailed] = useState(false);
  const rows = apiRows(settings?.post_process_providers ?? []);
  const choice = draft.api_fallback;
  const valid = validFallback(choice, rows);
  const idle = !inactiveCodex && draft.process_mode === "idle_timeout";
  useWebviewBusy(() => busy || JSON.stringify(draft) !== signature || minutes !== String(saved.idle_timeout_minutes));
  const save = async () => {
    setBusy(true);
    setFailed(false);
    try {
      await saveOptions(kind, { ...draft, path: draft.path?.trim() || null, profile: draft.profile?.trim() || null,
        process_mode: inactiveCodex ? saved.process_mode : draft.process_mode,
        idle_timeout_minutes: idle ? Number(minutes) : saved.idle_timeout_minutes,
        api_fallback: choice && { ...choice, model: choice.model.trim() } });
      await refreshSettings();
    } catch { setFailed(true); } finally { setBusy(false); }
  };
  return <fieldset disabled={busy} className="min-w-0 space-y-4 px-6 pb-4 text-sm">
    <strong>{c("experimental")}</strong>
    <div id="post_processing-llm-model" tabIndex={-1} className="space-y-4">
      <div>{t("settings.postProcessing.api.model.title")}</div>
      <ModelSelect sortKey={"cli:" + kind} value={state.model} disabled={state.isModelUpdating}
        options={state.modelOptions.map(m => m.value === "default" ? { ...m, label: c("defaultModel") } : m)}
        onSelect={state.handleModelSelect} onCreate={state.handleModelCreate} onBlur={() => {}} className="w-full" />
    </div>
    <div id="post_processing-cli-status" tabIndex={-1}>
      <CliStatusPanel kind={kind} surface="post_processing" path={saved.path} draft={draft.path ?? ""}
        change={path => setDraft({ ...draft, path })} profile={saved.profile ?? null}
        folder={draft.profile ?? ""} changeFolder={profile => setDraft({ ...draft, profile })} />
    </div>
    {kind === "codex" && settings?.remote_stt?.provider_preset === "codex" &&
      <button type="button" className="underline" onClick={() => openCliSettings("models")}>{c("openAstra")}</button>}
    <CliProcessMode mode={inactiveCodex ? saved.process_mode : draft.process_mode}
      minutes={inactiveCodex ? String(saved.idle_timeout_minutes) : minutes}
      inactiveReason={inactiveCodex ? "post" : undefined}
      disabled={busy} onMinutes={setMinutes} onMode={process_mode => setDraft({ ...draft, process_mode })} />
    <div id="post_processing-cli-fallback" tabIndex={-1} className="space-y-4">
      <label className="block">{c("fallback.title")}
        <select className="ml-3 rounded bg-background p-2" value={choice ? "api" : "error"}
          onChange={e => setDraft({ ...draft, api_fallback: e.target.value === "api" ? { provider_id: "", model: "" } : null })}>
          <option value="error">{c("fallback.showError")}</option>
          <option value="api">{c("fallback.useApi")}</option>
        </select>
      </label>
      {choice && <>
        <p className="text-amber-400">{c("fallback.warning")}</p>
        <label className="block">{c("fallback.provider")}
          <select className="ml-3 rounded bg-background p-2" value={choice.provider_id}
            onChange={e => setDraft({ ...draft, api_fallback: { provider_id: e.target.value, model: "" } })}>
            <option value="">—</option>
            {rows.map(row => <option key={row.id} value={row.id}>{row.label}</option>)}
          </select>
        </label>
        <label className="block">{c("fallback.model")}
          <input className="ml-3 rounded border border-mid-gray/40 bg-transparent p-2" value={choice.model}
            onChange={e => setDraft({ ...draft, api_fallback: { ...choice, model: e.target.value } })} />
        </label>
        {!valid && <p>{c("fallback.invalid")}</p>}
      </>}
    </div>
    <button type="button" className="rounded border px-4 py-2 disabled:opacity-50" onClick={save}
      disabled={!valid || (idle && (!Number.isInteger(+minutes) || +minutes < 1 || +minutes > 240))}>{c("save")}</button>
    {failed && <p role="alert">{c("saveFailed")}</p>}
  </fieldset>;
};
