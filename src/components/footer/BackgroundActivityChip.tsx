import React, { useEffect, useRef, useState } from "react";
import { createPortal } from "react-dom";
import { Activity as Pulse, Mic, Terminal, X } from "lucide-react";
import { useTranslation } from "react-i18next";
import { navigateToSettingsAnchor } from "@/lib/anchorNavigation";
import { sessionToast } from "@/lib/sessionToast";
import { autoStop, background, type Owner } from "@/stores/backgroundActivityStore";
import { useNavigationStore } from "@/stores/navigationStore";

const destinations = {
  microphone: ["debug", "settings-always-on-microphone"],
  astra: ["models", "settings-astra-codex-mode"],
  post_process: ["postprocessing", "post_processing-llm-provider"],
} as const;
const cliNames = { codex: "Codex", claude: "Claude", antigravity: "Antigravity" };
const button = "rounded border border-mid-gray/40 px-2 py-1 hover:bg-white/10 disabled:opacity-50";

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
  const ownerName = (owner: Owner) => t(owner === "astra" ? "astra" : "postProcessing");
  const settings = (owner: Owner | "microphone") => {
    const [section, targetId] = destinations[owner];
    setOpen(false);
    navigateToSettingsAnchor({
      activateSection: () => useNavigationStore.getState().setSection(section),
      targetId,
      readyId: owner === "astra" ? "settings-astra-stt" : undefined,
      fallbackId: owner === "astra" ? "settings-astra-stt" : undefined,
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
      className="fixed bottom-14 right-4 z-[80] max-h-[65vh] w-[min(430px,calc(100vw-32px))] overflow-y-auto rounded-lg border border-mid-gray/30 bg-[#1a1a1a] p-3 text-xs text-text shadow-xl">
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
        return <section key={item.id} className="space-y-1 break-words border-t border-mid-gray/25 py-3">
          <div className="flex items-center gap-2">
            <Icon size={15} aria-hidden="true" /><strong>{name}</strong>
            <span className="flex-1">{t("state." + item.state)}</span>
            <button type="button" className={button} disabled={item.state === "stopping"}
              aria-label={t("stop") + " " + name + (item.pid ? " " + item.pid : "")}
              onClick={() => stop(item.id)}>{t("stop")}</button>
          </div>
          <p>{[item.started_by && ownerName(item.started_by), t("trigger." + item.trigger),
            item.profile && t("profile", { profile: item.profile }),
            t("since", { time: new Date(item.started_ms).toLocaleString() })].filter(Boolean).join(" · ")}</p>
          <p>{[item.pid && t("process", { pid: item.pid }), !item.kind && t("capture"),
            item.ram_bytes && t("ram", { size: Math.round(item.ram_bytes / 1048576) }),
            item.active_owner && t("current", { owner: ownerName(item.active_owner) })].filter(Boolean).join(" · ")}</p>
          {Array.from(owners, owner => {
            const policy = item.policies.find(p => p.owner === owner);
            return <div key={owner}>
              <button type="button" className="underline" title={t("openSettings")} onClick={() => settings(owner)}>{ownerName(owner)}</button>
              {policy && " · " + t("mode." + policy.mode, { minutes: policy.minutes })}
            </div>;
          })}
          {!item.kind && <button type="button" className="underline" onClick={() => settings("microphone")}>{t("openSettings")}</button>}
          <p className="text-mid-gray">{expiry.includes(":") ? t("idleRemaining", { time: expiry }) : t(expiry)}</p>
        </section>;
      })}
      {!!clis.length && <div className="flex items-center justify-between gap-3 border-t border-mid-gray/25 pt-2">
        <span className="text-mid-gray">{t("stopAllHint")}</span>
        <button className={button + " shrink-0"} type="button" title={t("stopAllHint")}
          disabled={clis.every(item => item.state === "stopping")} onClick={() => stop()}>{t("stopAllClis")}</button>
      </div>}
    </div>, document.body)}
  </>;
};
