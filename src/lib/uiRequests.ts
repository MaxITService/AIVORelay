import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";

/**
 * Register synchronously so StrictMode cleanup can stop the first effect
 * before its async listen finishes. A normal event carries its payload. In
 * on-demand mode the pending signal and initial fetch share one Rust queue.
 */
export function listenUiRequest<T>(
  event: string,
  handler: (payload: T) => void,
): () => void {
  let stopped = false;
  const live = listen<T>(event, ({ payload }) => {
    if (!stopped) handler(payload);
  });
  const collect = async () => {
    if (stopped) return;
    try {
      const pending = await invoke<string | null>("take_pending_ui_request", { event });
      if (pending !== null && !stopped) handler(JSON.parse(pending) as T);
    } catch (error) {
      console.error(`Failed to collect the '${event}' request:`, error);
    }
  };
  const pending = "__AIVORELAY_RESUME_SECTION__" in window
    ? listen(`pending-${event}`, collect)
    : null;
  void pending?.then(collect).catch(console.error);

  return () => {
    stopped = true;
    void live.then((stop) => stop()).catch(console.error);
    void pending?.then((stop) => stop()).catch(console.error);
  };
}
