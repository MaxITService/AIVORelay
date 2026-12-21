import { useEffect, useState } from "react";
import { ChevronLeft, ChevronRight, Minus, Plus } from "lucide-react";
import { getCurrentWebview } from "@tauri-apps/api/webview";
import { useTranslation } from "react-i18next";
import { useNavigationStore } from "../stores/navigationStore";

const key = "aivo.workspace.zoom";
const min = 70;
const max = 160;

function readZoom() {
  try {
    const saved = Number(localStorage.getItem(key));
    if (saved >= min && saved <= max && saved % 10 === 0) return saved;
  } catch { /* Storage may be disabled. */ }
  return 100;
}

export function WorkspaceBar({ title }: { title?: string }) {
  const { t } = useTranslation();
  const { goBack, goForward, sectionHistory, sectionHistoryIndex } = useNavigationStore();
  const [zoom, setZoom] = useState(readZoom);

  useEffect(() => {
    let current = true;
    void getCurrentWebview().setZoom(zoom / 100).then(() => {
      if (!current) return;
      try { localStorage.setItem(key, String(zoom)); } catch { /* Session only */ }
    }).catch((error) => {
      if (current) {
        console.error("Could not change webview zoom", error);
        setZoom(100);
      }
    });
    return () => { current = false; };
  }, [zoom]);

  useEffect(() => {
    function adjust(step: number) {
      setZoom(value => step ? Math.min(max, Math.max(min, value + step)) : 100);
    }
    function onKey(event: KeyboardEvent) {
      if (!(event.ctrlKey || event.metaKey) || event.altKey || event.defaultPrevented) return;
      const step = ["+", "="].includes(event.key) ? 10 : event.key === "-" ? -10 : event.key === "0" ? 0 : null;
      if (step === null || document.querySelector('.shortcut-settings-anchor [role="status"]')) return;
      event.preventDefault();
      adjust(step);
    }
    let delta = 0;
    let last = 0;
    function onWheel(event: WheelEvent) {
      if (!(event.ctrlKey || event.metaKey) || event.defaultPrevented) return;
      event.preventDefault();
      if (event.timeStamp - last > 200) delta = 0;
      last = event.timeStamp;
      delta += event.deltaY * (event.deltaMode ? 30 : 1);
      if (Math.abs(delta) >= 40) {
        adjust(delta < 0 ? 10 : -10);
        delta = 0;
      }
    }
    window.addEventListener("keydown", onKey);
    window.addEventListener("wheel", onWheel, { passive: false });
    return () => {
      window.removeEventListener("keydown", onKey);
      window.removeEventListener("wheel", onWheel);
    };
  }, []);

  return (
    <header className="workspace-bar">
      {title && <div className="workspace-history">
        <button type="button" title={t("workspace.back", "Back")} disabled={sectionHistoryIndex <= 0} onClick={goBack}><ChevronLeft /></button>
        <button type="button" title={t("workspace.forward", "Forward")} disabled={sectionHistoryIndex >= sectionHistory.length - 1} onClick={goForward}><ChevronRight /></button>
      </div>}
      {title && <h1 title={title}>{title}</h1>}
      <div className="workspace-zoom">
        <button type="button" title={t("workspace.out", "Zoom out (Ctrl −)")} disabled={zoom <= min} onClick={() => setZoom(zoom - 10)}><Minus /></button>
        <button type="button" title={t("workspace.reset", "Reset zoom (Ctrl 0)")} onClick={() => setZoom(100)}>{zoom}%</button>
        <button type="button" title={t("workspace.in", "Zoom in (Ctrl +)")} disabled={zoom >= max} onClick={() => setZoom(zoom + 10)}><Plus /></button>
      </div>
    </header>
  );
}
