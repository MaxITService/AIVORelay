import React, { useEffect, useRef, useState } from "react";
import { createPortal } from "react-dom";
import { Activity as Pulse, Mic, Terminal, X } from "lucide-react";
import { useTranslation } from "react-i18next";
import { navigateToSettingsAnchor } from "@/lib/anchorNavigation";
import { sessionToast } from "@/lib/sessionToast";
import { Tooltip } from "@/components/ui/Tooltip";
import { autoStop, background, type Owner } from "@/stores/backgroundActivityStore";
import { useNavigationStore } from "@/stores/navigationStore";

const destinations = {
  microphone: ["debug", "settings-always-on-microphone"],
  astra: ["models", "settings-astra-codex-mode"],
  gemini_stt: ["models", "settings-gemini-antigravity-mode"],
  post_process: ["postprocessing", "post_processing-llm-provider"],
} as const;
const cliNames = { codex: "Codex", claude: "Claude Code", antigravity: "Antigravity" };
const button = "cursor-pointer rounded border border-mid-gray/40 px-2 py-1 hover:bg-white/10 disabled:cursor-not-allowed disabled:opacity-50";

export const BackgroundActivityChip: React.FC = () => {
  const { t } = useTranslation(undefined, { keyPrefix: "footer.background" });
  const { items } = background.useSnapshot();
  const [open, setOpen] = useState(false);
  const [now, setNow] = useState(Date.now);
  const trigger = useRef<HTMLButtonElement>(null);
  const panel = useRef<HTMLDivElement>(null);
  const close = useRef<HTMLButtonElement>(null);
  const dismiss = () => { setOpen(false); trigger.current?.focus(); };
  useEffect(background.connect, []);
  useEffect(() => { if (!items.length) setOpen(false); }, [items.length]);
  useEffect(() => {
    if (!open) return;
    close.current?.focus();
    setNow(Date.now());
    const clock = window.setInterval(() => setNow(Date.now()), 1000);
    const key = (event: KeyboardEvent) => {
      if (event.key !== "Escape" || event.isComposing || event.defaultPrevented) return;
      event.preventDefault();
      event.stopPropagation();
      dismiss();
    };
    const outside = (event: MouseEvent) => {
      if (!panel.current?.contains(event.target as Node) && !trigger.current?.contains(event.target as Node)) setOpen(false);
    };
    document.addEventListener("keydown", key);
    document.addEventListener("mousedown", outside);
    return () => {
      window.clearInterval(clock);
      document.removeEventListener("keydown", key);
      document.removeEventListener("mousedown", outside);
    };
  }, [open]);

  if (!items.length) return null;
  const ownerName = (owner: Owner) => t({ astra: "astra", gemini_stt: "geminiStt", post_process: "postProcessing" }[owner]);
  const settings = (owner: Owner | "microphone") => {
    const [section, targetId] = destinations[owner];
    setOpen(false);
    // Speech-to-text controls live inside a model row, which must appear first.
    const sttRow = { astra: "settings-astra-stt", gemini_stt: "settings-gemini-neon-stt" }[owner as string];
    navigateToSettingsAnchor({
      activateSection: () => useNavigationStore.getState().setSection(section),
      targetId,
      readyId: sttRow,
      fallbackId: sttRow,
    });
  };
  const stop = (id?: string) => {
    void background.stop(id).catch(() => sessionToast.error(t("stopFailed")));
  };
  const clis = items.filter(item => item.kind);
  return <>
    <button ref={trigger} type="button" aria-expanded={open} aria-controls="background-activity"
      aria-label={t("count", { count: items.length })} title={t("tooltip")}
      className="inline-flex shrink-0 items-center gap-1 rounded border border-mid-gray/30 px-2 py-1 text-[10px] hover:bg-white/10"
      onClick={() => setOpen(!open)}>
      <Pulse className="h-3 w-3" aria-hidden="true" />
      <span className="hidden min-[900px]:inline">{t("label")}</span>{items.length}
    </button>
    {open && createPortal(<div ref={panel} id="background-activity" role="region" aria-label={t("title")}
      className="fixed bottom-14 right-4 z-[80] max-h-[65vh] w-[min(430px,calc(100vw-32px))] overflow-y-auto rounded-lg border border-mid-gray/30 bg-(--panel,#1a1a1a) p-3 text-xs text-text shadow-xl">
      <div className="flex items-center justify-between gap-2">
        <strong className="text-sm">{t("title")}</strong>
        <button ref={close} type="button" onClick={dismiss} aria-label={t("close")}><X size={16} /></button>
      </div>
      <p className="my-2 text-mid-gray">{t("tooltip")}</p>
      {items.map(item => {
        const name = item.kind ? cliNames[item.kind] : t("microphone");
        const Icon = item.kind ? Terminal : Mic;
        const expiry = autoStop(item, now);
        const owners = new Set(item.policies.map(p => p.owner));
        if (item.started_by) owners.add(item.started_by);
        if (item.active_owner) owners.add(item.active_owner);
        const startedText = item.started_by
          ? t("startedBy." + item.trigger, { owner: ownerName(item.started_by) })
          : t("started." + item.trigger);
        const stopTooltip = item.kind
          ? t("stopCliTooltip", { name })
          : t("stopMicTooltip");
        const autoStopText = expiry.includes(":")
          ? t("idleRemaining", { time: expiry })
          : t(expiry);
        const footerMeta = [
          autoStopText,
          item.pid && t("process", { pid: item.pid }),
          item.ram_bytes && t("ram", { size: Math.round(item.ram_bytes / 1048576) }),
        ].filter(Boolean).join(" · ");
        return <section key={item.id} className="space-y-1.5 break-words border-t border-mid-gray/25 py-3">
          <div className="flex items-center gap-2">
            <Icon size={15} aria-hidden="true" /><strong>{name}</strong>
            <span className="rounded bg-white/[0.06] px-1.5 py-0.5 text-[11px] text-mid-gray">{t("state." + item.state)}</span>
            <span className="flex-1" />
            <Tooltip content={stopTooltip} position="top">
              <button type="button" className={button} disabled={item.state === "stopping"}
                aria-label={t("stop") + " " + name + (item.pid ? " " + item.pid : "")}
                onClick={() => stop(item.id)}>{t("stop")}</button>
            </Tooltip>
          </div>
          <p className="text-(--ink-2,#d4d4d4)">{[startedText,
            item.profile && t("profile", { profile: item.profile }),
            new Date(item.started_ms).toLocaleString()].filter(Boolean).join(" · ")}</p>
          {item.active_owner && (
            <p className="text-(--ink,#f5f5f5)">{t("current", { owner: ownerName(item.active_owner) })}</p>
          )}
          {!item.kind && (
            <p className="text-(--ink-2,#d4d4d4)">
              {t("capture")}{" · "}
              <button type="button" className="cursor-pointer text-(--accent-soft,#ff8ebb) underline underline-offset-2 hover:text-(--accent-soft,#ffd1e6)"
                onClick={() => settings("microphone")}>{t("openSettings")}</button>
            </p>
          )}
          {Array.from(owners, owner => {
            const policy = item.policies.find(p => p.owner === owner);
            return <div key={owner} className="text-(--ink-2,#d4d4d4)">
              <span className="text-mid-gray">{t("keepRunningLabel")} </span>
              <button type="button" className="cursor-pointer font-medium text-(--ink,#f5f5f5) underline decoration-mid-gray/60 underline-offset-2 hover:text-(--accent-soft,#ffd1e6)"
                title={t("openSettings")} onClick={() => settings(owner)}>{ownerName(owner)}</button>
              {policy && <span>{" — " + t("mode." + policy.mode, { minutes: policy.minutes })}</span>}
              {" · "}
              <button type="button" className="cursor-pointer text-(--accent-soft,#ff8ebb) underline underline-offset-2 hover:text-(--accent-soft,#ffd1e6)"
                onClick={() => settings(owner)}>{t("openSettings")}</button>
            </div>;
          })}
          <p className="text-[11px] text-mid-gray">{footerMeta}</p>
        </section>;
      })}
      {!!clis.length && <div className="flex items-center justify-between gap-3 border-t border-mid-gray/25 pt-2">
        <span className="text-mid-gray">{t("stopAllHint")}</span>
        <Tooltip content={t("stopAllHint")} position="top">
          <button className={button + " shrink-0"} type="button"
            disabled={clis.every(item => item.state === "stopping")} onClick={() => stop()}>{t("stopAllClis")}</button>
        </Tooltip>
      </div>}
    </div>, document.body)}
  </>;
};
