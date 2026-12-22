import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { create } from "zustand";
import type { CliKind, Mode } from "@/lib/subscriptionCli";

export type Owner = "astra" | "gemini_stt" | "post_process";
type Retention = {
  owner: Owner;
  mode: Mode;
  minutes: number | null;
  deadline_ms: number | null;
};
export type Activity = {
  id: string;
  kind: CliKind | null;
  state: "starting" | "ready" | "busy" | "releasing" | "idle" | "stopping";
  trigger: "app_start" | "settings_change" | "dictation" | "on_demand";
  started_ms: number;
  started_by: Owner | null;
  profile: string | null;
  active_owner: Owner | null;
  policies: Retention[];
  pid: number | null;
  ram_bytes: number | null;
};
type Snapshot = { revision: number; items: Activity[] };

const backend = {
  subscribe: (apply: (snapshot: Snapshot) => void) =>
    listen<Snapshot>("background-activity-changed", event => apply(event.payload)),
  snapshot: () => invoke<Snapshot>("get_background_activity"),
  stop: (id?: string) => id === undefined
    ? invoke<Snapshot>("stop_all_background_clis")
    : invoke<Snapshot>("stop_background_activity", { id }),
};

export function backgroundStore(api = backend) {
  const useSnapshot = create<Snapshot>(() => ({ revision: -1, items: [] }));
  const apply = (next: Snapshot) => {
    if (next.revision > useSnapshot.getState().revision) useSnapshot.setState(next);
  };
  const connect = () => {
    let disposed = false;
    let unsubscribe: (() => void) | undefined;
    const receive = (next: Snapshot) => { if (!disposed) apply(next); };
    void api.subscribe(receive).then(async cleanup => {
      if (disposed) return cleanup();
      unsubscribe = cleanup;
      receive(await api.snapshot());
    }).catch(error => console.warn("Background activity unavailable", error));
    return () => { disposed = true; unsubscribe?.(); };
  };
  return { useSnapshot, connect, stop: async (id?: string) => apply(await api.stop(id)) };
}

export const background = backgroundStore();

export function autoStop(item: Activity, now: number) {
  if (item.state === "stopping") return "afterWork";
  if (!item.kind || item.policies.some(p => p.mode === "always")) return "never";
  const timers = item.policies.filter(p => p.mode === "idle_timeout");
  if (!timers.length) return "afterWork";
  if (timers.some(p => p.deadline_ms === null)) return "afterIdle";
  const seconds = Math.max(0, Math.ceil((Math.max(...timers.map(p => p.deadline_ms!)) - now) / 1000));
  return Math.floor(seconds / 60) + ":" + String(seconds % 60).padStart(2, "0");
}
