import { useWebviewBusy } from "@/hooks/useWebviewBusy";
import React, { useEffect, useMemo, useState } from "react";
import { SttDetails } from "../remote-stt/SttDetails";
import { useTranslation } from "react-i18next";
import { open } from "@tauri-apps/plugin-dialog";
import { type } from "@tauri-apps/plugin-os";
import { openUrl } from "@tauri-apps/plugin-opener";
import { useSettings } from "@/hooks/useSettings";
import { checkCli, cliSettings, discoverCli, installHints, probeSequence, reportKey, saveAntigravitySttPath, saveAstraPath,
  useCliReports, type CliKind, type Surface } from "@/lib/subscriptionCli";
import { navigateToSettingsAnchor } from "@/lib/anchorNavigation";
import { useNavigationStore } from "@/stores/navigationStore";

export const openCliSettings = (section: "debug" | "postprocessing" | "models") =>
  navigateToSettingsAnchor({
    activateSection: () => useNavigationStore.getState().setSection(section),
    targetId: { debug: "settings-beta-cli-post-processing", postprocessing: "post_processing-llm-provider",
      models: "settings-astra-cli-path" }[section],
    readyId: section === "models" ? "settings-astra-stt" : undefined,
    fallbackId: section === "models" ? "settings-astra-stt" : undefined,
    block: section === "models" ? "center" : "start",
  });

export const CliStatusPanel = ({ kind, surface, path, draft, change, profile, folder, changeFolder }: {
  profile: string | null; folder: string; changeFolder: (folder: string) => void;
  kind: CliKind; surface: Surface; path: string | null; draft: string; change: (path: string) => void;
}) => {
  const { t } = useTranslation(undefined, { keyPrefix: "settings.postProcessing.cli" });
  const windows = type() === "windows";
  const stt = surface !== "post_processing";
  const hints = installHints(windows)[kind];
  const next = useMemo(probeSequence, []);
  const key = reportKey(kind, surface, path, profile);
  const [choices, setChoices] = useState<[string[], string[]]>([[], []]);
  const pending = draft.trim() !== (path ?? "") || folder.trim() !== (profile ?? "");
  const report = useCliReports(state => state[key]);
  const [checking, setChecking] = useState(false);
  useWebviewBusy(checking);
  const [failed, setFailed] = useState(false);

  const probe = React.useCallback(async (force: boolean) => {
    const current = next();
    setChecking(true);
    setFailed(false);
    useCliReports.setState({ [key]: undefined });
    try {
      if (kind !== "antigravity") {
        void discoverCli(kind, surface).then(items => {
          if (current()) setChoices(items);
        }).catch(() => { if (current()) setFailed(true); });
      }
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

  const browse = async (directory: boolean) => {
    try {
      const selected = await open({ multiple: false, directory,
        filters: windows && !directory ? [{ name: "CLI", extensions: ["exe", "cmd"] }] : undefined });
      if (selected) (directory ? changeFolder : change)(selected);
    } catch { setFailed(true); }
  };

  const caption = (item: string) => {
    const extension = item.match(/[/\\]openai\.chatgpt-([^/\\]+)[/\\]/i);
    if (extension) return `VS Code ${extension[1]} · ${item}`;
    if (/[/\\]node_modules[/\\]@openai[/\\]/i.test(item)) return `npm · ${item}`;
    return item;
  };

  const profileCaption = (item: string) => {
    const name = item.split(/[/\\]/).filter(Boolean).pop();
    return name && name !== item ? `${name} · ${item}` : item;
  };

  const picker = (value: string, paths: string[], update: (path: string) => void,
    label: string, automatic: string | null | undefined, describe = caption) =>
    <label className="block min-w-0">{label}
      <select className="mt-1 w-full rounded border border-mid-gray/40 bg-background p-2"
        value={value} title={value || automatic || undefined} onChange={event => update(event.target.value)}>
        <option value="">{t("auto")}{automatic && ` · ${describe(automatic)}`}</option>
        {value && !paths.includes(value) && <option value={value}>{describe(value)}</option>}
        {paths.map(item => <option key={item} value={item}>{describe(item)}</option>)}
      </select>
    </label>;

  const details = (<>
      {report?.profile && <p>{t("profile")} · {report.profile}</p>}
      {report?.path && <p>{t("resolvedPath")} · {report.path} {report.source && t(`source.${report.source}`)}</p>}
      {report?.version && <p>{t("version")} · {report.version}</p>}
  </>);
  const { t: translate } = useTranslation();
  return <div className="space-y-2 text-sm">
    {kind === "antigravity" && !stt && <p>{t("userMessageOnly")}</p>}
    <SttDetails inline={!stt} label={translate("settings.advanced.remoteStt.sections.cli")}>
    {kind !== "antigravity" && picker(draft, choices[0], change, t("installation"), choices[0][0])}
    <label className="block">{t("path")}
      <input id={surface === "astra" ? "settings-astra-cli-path" : undefined}
        className="mt-1 w-full rounded border border-mid-gray/40 bg-transparent p-2"
        placeholder={t("auto")} value={draft} onChange={event => change(event.target.value)} />
    </label>
    {/* A missing environment override can block Auto even when other folders exist. */}
    {kind !== "antigravity" && picker(folder, choices[1], changeFolder,
      t("profile"), profile ? null : report?.profile, profileCaption)}
    <div className="flex flex-wrap gap-4">
      <button type="button" className="underline" onClick={() => void browse(false)}>{t("browse")}</button>
      {kind !== "antigravity" && <button type="button" className="underline"
        onClick={() => void browse(true)}>{t("browseProfile")}</button>}
      <button type="button" className="underline" disabled={checking || pending}
        onClick={() => void probe(true)}>{t("recheck")}</button>
    </div>
      {stt && !pending && <div className="select-text break-all">{details}</div>}
    </SttDetails>
    <div role="status" className="select-text break-all">
      {pending ? t("pending") : report?.reason === "profile_unavailable" ? t("profileUnavailable")
        : checking ? t("checking") : report ? t(`status.${report.status}`) : t("unchecked")}
      {!stt && !pending && details}
    </div>
    {!checking && !pending && report?.reason !== "profile_unavailable" && report?.status !== "ready" && <div className="space-y-1 select-text break-words text-xs">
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

/** CLI setup for a speech-to-text sign-in route; it shares the executable with post-processing. */
export const SttCliSettings = ({ surface }: { surface: Exclude<Surface, "post_processing"> }) => {
  const kind = surface === "astra" ? "codex" : "antigravity";
  const { settings, refreshSettings } = useSettings();
  const { t } = useTranslation(undefined, { keyPrefix: "settings.postProcessing.cli" });
  const saved = cliSettings(settings)?.post_process_cli?.[kind];
  const path = saved?.path ?? null;
  const profile = saved?.profile ?? null;
  const [folder, setFolder] = useState(profile ?? "");
  useEffect(() => setFolder(profile ?? ""), [profile]);
  const [draft, setDraft] = useState(path ?? "");
  const [busy, setBusy] = useState(false);
  useWebviewBusy(busy || draft.trim() !== (path ?? "") || folder.trim() !== (profile ?? ""));
  const [failed, setFailed] = useState(false);
  useEffect(() => setDraft(path ?? ""), [path]);
  const save = async () => {
    setBusy(true);
    setFailed(false);
    try {
      await (surface === "astra" ? saveAstraPath(draft.trim() || null, folder.trim() || null)
        : saveAntigravitySttPath(draft.trim() || null));
      await refreshSettings();
    } catch { setFailed(true); } finally { setBusy(false); }
  };
  return <fieldset disabled={busy} className="min-w-0 space-y-3">
    <CliStatusPanel kind={kind} surface={surface} path={path} draft={draft} change={setDraft}
      profile={profile} folder={folder} changeFolder={setFolder} />
    <button type="button" className="underline" disabled={draft.trim() === (path ?? "") && folder.trim() === (profile ?? "")} onClick={save}>{t("save")}</button>
    {failed && <p role="alert">{t("saveFailed")}</p>}
    {settings?.post_process_providers?.some(p => p.id === `cli_${kind}`) &&
      <button type="button" className="ml-4 underline" onClick={() => openCliSettings("postprocessing")}>{t("openProvider")}</button>}
  </fieldset>;
};
