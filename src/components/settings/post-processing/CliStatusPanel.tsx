import React, { useEffect, useMemo, useState } from "react";
import { SttDetails } from "../remote-stt/SttDetails";
import { useTranslation } from "react-i18next";
import { open } from "@tauri-apps/plugin-dialog";
import { type } from "@tauri-apps/plugin-os";
import { openUrl } from "@tauri-apps/plugin-opener";
import { useSettings } from "@/hooks/useSettings";
import { checkCli, cliSettings, installHints, probeSequence, reportKey, saveAstraPath,
  useCliReports, type CliKind, type Surface } from "@/lib/subscriptionCli";
import { navigateToSettingsAnchor } from "@/lib/anchorNavigation";
import { useNavigationStore } from "@/stores/navigationStore";

export const openCliSettings = (section: "debug" | "postprocessing" | "models") =>
  navigateToSettingsAnchor({
    activateSection: () => useNavigationStore.getState().setSection(section),
    targetId: { debug: "settings-beta-cli-post-processing", postprocessing: "post_processing-llm-provider",
      models: "settings-astra-codex-mode" }[section],
  });

export const CliStatusPanel = ({ kind, surface, path, draft, change }: {
  kind: CliKind; surface: Surface; path: string | null; draft: string; change: (path: string) => void;
}) => {
  const { t } = useTranslation(undefined, { keyPrefix: "settings.postProcessing.cli" });
  const windows = type() === "windows";
  const hints = installHints(windows)[kind];
  const next = useMemo(probeSequence, []);
  const key = reportKey(kind, surface, path);
  const report = useCliReports(state => state[key]);
  const [checking, setChecking] = useState(false);
  const [failed, setFailed] = useState(false);

  const probe = React.useCallback(async (force: boolean) => {
    const current = next();
    setChecking(true);
    setFailed(false);
    useCliReports.setState({ [key]: undefined });
    try {
      const result = await checkCli(kind, surface, force);
      if (current()) useCliReports.setState({ [key]: result });
    } catch (error) {
      if (current() && error !== "cancelled" && error !== "disabled") setFailed(true);
    } finally {
      if (current()) setChecking(false);
    }
  }, [key, kind, surface, next]);

  useEffect(() => {
    void probe(false);
    return () => { next(); };
  }, [probe, next]);

  const browse = async () => {
    try {
      const selected = await open({ multiple: false, directory: false,
        filters: windows ? [{ name: "CLI", extensions: ["exe", "cmd"] }] : undefined });
      if (selected) change(selected);
    } catch { setFailed(true); }
  };

  const details = (<>
      {report?.path && <p>{t("resolvedPath")} · {report.path} {report.source && t(`source.${report.source}`)}</p>}
      {report?.version && <p>{t("version")} · {report.version}</p>}
  </>);
  const { t: translate } = useTranslation();
  return <div className="space-y-2 text-sm">
    {kind === "antigravity" && <p>{t("userMessageOnly")}</p>}
    <SttDetails inline={surface !== "astra"} label={translate("settings.advanced.remoteStt.sections.cli")}>
    <label className="block">{t("path")}
      <input className="mt-1 w-full rounded border border-mid-gray/40 bg-transparent p-2"
        placeholder={t("auto")} value={draft} onChange={event => change(event.target.value)} />
    </label>
    <div className="flex flex-wrap gap-4">
      <button type="button" className="underline" onClick={browse}>{t("browse")}</button>
      <button type="button" className="underline" disabled={checking || draft.trim() !== (path ?? "")}
        onClick={() => void probe(true)}>{t("recheck")}</button>
    </div>
      {surface === "astra" && details}
    </SttDetails>
    <div role="status" className="select-text break-all">
      {checking ? t("checking") : report ? t(`status.${report.status}`) : t("unchecked")}
      {surface !== "astra" && details}
    </div>
    {report?.status !== "ready" && <div className="space-y-1 select-text break-words text-xs">
      <code>{hints.install}</code>
      <div className="flex gap-4">
        <button type="button" className="underline" onClick={() => void navigator.clipboard.writeText(hints.install).catch(() => setFailed(true))}>{t("copyInstall")}</button>
        <button type="button" className="underline" onClick={() => void openUrl(hints.docs).catch(() => setFailed(true))}>{t("installDocs")}</button>
      </div>
      <p>{t("signIn")} <code>{hints.login}</code></p>
    </div>}
    {failed && <p role="alert">{t("actionFailed")}</p>}
  </div>;
};

export const AstraCliSettings = () => {
  const { settings, refreshSettings } = useSettings();
  const { t } = useTranslation(undefined, { keyPrefix: "settings.postProcessing.cli" });
  const path = cliSettings(settings)?.post_process_cli?.codex.path ?? null;
  const [draft, setDraft] = useState(path ?? "");
  const [busy, setBusy] = useState(false);
  const [failed, setFailed] = useState(false);
  useEffect(() => setDraft(path ?? ""), [path]);
  const save = async () => {
    setBusy(true);
    setFailed(false);
    try {
      await saveAstraPath(draft.trim() || null);
      await refreshSettings();
    } catch { setFailed(true); } finally { setBusy(false); }
  };
  return <fieldset disabled={busy} className="space-y-3">
    <CliStatusPanel kind="codex" surface="astra" path={path} draft={draft} change={setDraft} />
    <button type="button" className="underline" disabled={draft.trim() === (path ?? "")} onClick={save}>{t("save")}</button>
    {failed && <p role="alert">{t("saveFailed")}</p>}
    {settings?.post_process_providers?.some(p => p.id === "cli_codex") &&
      <button type="button" className="ml-4 underline" onClick={() => openCliSettings("postprocessing")}>{t("openProvider")}</button>}
  </fieldset>;
};
