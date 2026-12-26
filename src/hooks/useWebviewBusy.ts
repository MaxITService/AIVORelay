import { useLayoutEffect } from "react";

// Component-local drafts and operations disappear with their owner. Keep only
// the condition here, never a copy of the input (which may be an API key).
const checks = new Set<() => boolean>();

export function useWebviewBusy(busy: boolean | (() => boolean)) {
  useLayoutEffect(() => {
    if (!busy || !("__AIVORELAY_RESUME_SECTION__" in window)) return;
    const check = () => typeof busy === "function" ? busy() : busy;
    checks.add(check);
    return () => { checks.delete(check); };
  }, [busy]);
}

// A queue or an async continuation can outlive its settings section.
export function trackPageWork<T>(work: Promise<T>): Promise<T> {
  if (typeof window === "undefined" || !("__AIVORELAY_RESUME_SECTION__" in window)) return work;
  const check = () => true;
  checks.add(check);
  return work.finally(() => checks.delete(check));
}

export const hasPageWork = () => Array.from(checks).some(check => check());
