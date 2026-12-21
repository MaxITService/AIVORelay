import { useSyncExternalStore } from "react";

export type Appearance = "light" | "dark" | "system";
const key = "aivorelay.interface.appearance";
const system = window.matchMedia("(prefers-color-scheme: dark)");
const listeners = new Set<() => void>();

function readPreference(): Appearance {
  try {
    const saved = localStorage.getItem(key);
    if (saved === "system" || saved === "light") return saved;
  } catch { /* Storage is optional. */ }
  return "dark";
}

let preference = readPreference();
const resolved = () => preference === "system" ? (system.matches ? "dark" : "light") : preference;

function apply() {
  const root = document.documentElement;
  root.dataset.theme = resolved();
  root.style.colorScheme = resolved();
  listeners.forEach(listener => listener());
}

function subscribe(listener: () => void) {
  listeners.add(listener);
  return () => { listeners.delete(listener); };
}

export function setAppearance(next: Appearance) {
  preference = next;
  try { localStorage.setItem(key, next); } catch { /* Keep this session's selection. */ }
  apply();
}

export const useAppearance = () => useSyncExternalStore(subscribe, () => preference);
export const useResolvedTheme = () => useSyncExternalStore(subscribe, resolved);

function onSystemChange() {
  if (preference === "system") apply();
}

function onStorage(event: StorageEvent) {
  if (event.key !== key) return;
  preference = readPreference();
  apply();
}

apply();
system.addEventListener("change", onSystemChange);
window.addEventListener("storage", onStorage);
if (import.meta.hot) {
  import.meta.hot.dispose(() => {
    system.removeEventListener("change", onSystemChange);
    window.removeEventListener("storage", onStorage);
  });
}
