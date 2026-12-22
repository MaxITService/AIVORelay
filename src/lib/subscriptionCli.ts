import { useEffect } from "react";
import { invoke } from "@tauri-apps/api/core";
import type { AppSettings } from "@/bindings";
import { create } from "zustand";

export type CliKind = "codex" | "claude" | "antigravity";
export type Surface = "post_processing" | "astra" | "gemini_stt";
export type Mode = "on_press" | "idle_timeout" | "always";
export type Fallback = { provider_id: string; model: string };
export type CliOptions = {
  path: string | null;
  profile: string | null;
  process_mode: Mode;
  idle_timeout_minutes: number;
  api_fallback: Fallback | null;
};
type CliSettings = AppSettings & {
  beta_cli_post_processing_enabled?: boolean;
  post_process_cli?: Record<CliKind, CliOptions>;
};
export type Report = {
  kind: CliKind;
  status: "not_found" | "found_not_runnable" | "found_not_signed_in" | "version_too_old" | "ready";
  path: string | null;
  profile: string | null;
  source: "manual" | "path" | "npm" | "pnpm" | "bun" | "vendor" | "vs_code" | null;
  version: string | null;
  reason: string | null;
};

export const cliSettings = (s?: AppSettings | null) => s as CliSettings | null | undefined;
export const cliKind = (id: string): CliKind | undefined => {
  if (id === "cli_codex") return "codex";
  if (id === "cli_claude") return "claude";
  if (id === "cli_antigravity") return "antigravity";
};
export const projectedCli = (id: string, rows?: { id: string }[]) =>
  !!cliKind(id) && !!rows?.some(row => row.id === id);

export function useProviderModels(id: string, rows: { id: string }[] | undefined,
  options: Record<string, string[]>, fetchModels: (id: string) => Promise<string[]>) {
  const available = projectedCli(id, rows);
  const models = options[id];
  useEffect(() => {
    // For projected CLI providers this command only reads the local Rust catalog.
    if (available && !models) void fetchModels(id);
  }, [available, id, models, fetchModels]);
  return id.startsWith("cli_") && !available ? [] : models || [];
}

export const apiRows = (rows: { id: string; label: string; base_url: string }[]) =>
  rows.filter(row => ["openai", "zai", "openrouter", "anthropic", "groq", "cerebras", "custom"].includes(row.id)
    && /^https?:\/\//i.test(row.base_url));
export const validFallback = (choice: Fallback | null, rows: { id: string }[]) =>
  !choice || (rows.some(row => row.id === choice.provider_id && !row.id.startsWith("cli_"))
    && !!choice.model.trim() && !choice.model.trim().startsWith("-")
    && !/\p{Cc}/u.test(choice.model) && new TextEncoder().encode(choice.model.trim()).length <= 256);

export const requiresOptIn = () => invoke<boolean>("cli_requires_opt_in");
export const saveOptions = (kind: CliKind, options: CliOptions) =>
  invoke<void>("set_post_process_cli_options", { kind, options });
export const saveAstraPath = (path: string | null, profile: string | null) =>
  invoke<void>("set_astra_codex_path", { path, profile });
export const saveAntigravitySttPath = (path: string | null) =>
  invoke<void>("set_antigravity_stt_path", { path });
export const discoverCli = (kind: CliKind, surface: Surface) =>
  invoke<[string[], string[]]>("discover_subscription_cli", { kind, surface });
export const checkCli = (kind: CliKind, surface: Surface, force: boolean) =>
  invoke<Report>("check_subscription_cli", { kind, surface, force });

export const useCliReports = create<Record<string, Report | undefined>>(() => ({}));
export const reportKey = (kind: CliKind, surface: Surface, path: string | null, profile: string | null) =>
  JSON.stringify([kind, surface, path, profile]);
export function probeSequence() {
  let seq = 0;
  return () => {
    const current = ++seq;
    return () => current === seq;
  };
}

export const installHints = (windows: boolean) => ({
  codex: { docs: "https://developers.openai.com/codex/cli/", login: "codex login",
    install: "npm install -g @openai/codex@latest" },
  claude: { docs: "https://code.claude.com/docs/en/overview", login: "claude auth login --claudeai",
    install: windows ? "irm https://claude.ai/install.ps1 | iex" : "curl -fsSL https://claude.ai/install.sh | bash" },
  antigravity: { docs: "https://antigravity.google/docs/getting-started/?app=antigravity&tab=cli", login: "agy login",
    install: windows ? "irm https://antigravity.google/cli/install.ps1 | iex" : "curl -fsSL https://antigravity.google/cli/install.sh | bash" },
});
