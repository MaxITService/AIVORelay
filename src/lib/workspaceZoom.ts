import { useEffect } from "react";
import { create } from "zustand";
import { getCurrentWebview } from "@tauri-apps/api/webview";
import { safeLocalStorage } from "./safeStorage";

/** Zoom of the settings window, in percent. Only the Workspace theme uses it. */
const STORAGE_KEY = "aivorelay-workspace-zoom";
export const MIN_ZOOM = 70;
export const MAX_ZOOM = 160;
export const ZOOM_STEP = 10;

const clamp = (zoom: number) => Math.min(MAX_ZOOM, Math.max(MIN_ZOOM, zoom));

const readZoom = () => {
  const saved = Number(safeLocalStorage.getItem(STORAGE_KEY));
  return saved === clamp(saved) && saved % ZOOM_STEP === 0 ? saved : 100;
};

interface WorkspaceZoomState {
  zoom: number;
  setZoom: (zoom: number) => void;
}

export const useWorkspaceZoomStore = create<WorkspaceZoomState>()((set) => ({
  zoom: readZoom(),
  setZoom: (value) => {
    const zoom = clamp(value);
    safeLocalStorage.setItem(STORAGE_KEY, String(zoom));
    set({ zoom });
  },
}));

const changeBy = (step: number) => {
  const { zoom, setZoom } = useWorkspaceZoomStore.getState();
  setZoom(zoom + step);
};

const zoomFromKeyboard = (event: KeyboardEvent) => {
  if (!(event.ctrlKey || event.metaKey) || event.altKey || event.defaultPrevented) return;
  if (!["+", "=", "-", "0"].includes(event.key)) return;
  // The user is recording a shortcut, and it may be this very combination.
  if (document.querySelector('.shortcut-settings-anchor [role="status"]')) return;

  event.preventDefault();
  if (event.key === "0") useWorkspaceZoomStore.getState().setZoom(100);
  else changeBy(event.key === "-" ? -ZOOM_STEP : ZOOM_STEP);
};

/** Applies the saved zoom and its shortcuts while `active`; 100% otherwise. */
export const useWorkspaceZoom = (active: boolean) => {
  const zoom = useWorkspaceZoomStore((state) => state.zoom);

  useEffect(() => {
    // The window opens at 100%, so the other themes never call the webview.
    if (!active) return;
    return () => {
      void getCurrentWebview().setZoom(1).catch(() => undefined);
    };
  }, [active]);

  useEffect(() => {
    if (!active) return;
    getCurrentWebview()
      .setZoom(zoom / 100)
      .catch((error) => console.error("Could not change the window zoom:", error));
  }, [active, zoom]);

  useEffect(() => {
    if (!active) return;

    let delta = 0;
    let last = 0;
    // A touchpad pinch sends many small steps; a wheel notch sends one large one.
    const onWheel = (event: WheelEvent) => {
      if (!(event.ctrlKey || event.metaKey) || event.defaultPrevented) return;
      event.preventDefault();
      if (event.timeStamp - last > 200) delta = 0;
      last = event.timeStamp;
      delta += event.deltaY * (event.deltaMode ? 30 : 1);
      if (Math.abs(delta) < 40) return;
      changeBy(delta < 0 ? ZOOM_STEP : -ZOOM_STEP);
      delta = 0;
    };

    window.addEventListener("keydown", zoomFromKeyboard);
    window.addEventListener("wheel", onWheel, { passive: false });
    return () => {
      window.removeEventListener("keydown", zoomFromKeyboard);
      window.removeEventListener("wheel", onWheel);
    };
  }, [active]);
};
