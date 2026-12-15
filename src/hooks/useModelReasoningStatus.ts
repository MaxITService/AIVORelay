import { useCallback, useEffect, useRef, useState } from "react";
import { listen } from "@tauri-apps/api/event";
import { commands, type ModelReasoningStatus } from "../bindings";

export const REASONING_POLICY_EVENT = "reasoning-policy-changed";

/// Reads the status now and again after each `reasoning-policy-changed` event.
/// Only the newest read may update the state; answers that arrive after
/// `dispose` or after a newer read are dropped.
export function subscribeModelReasoningStatus(options: {
  read: () => Promise<ModelReasoningStatus | null>;
  subscribe: (name: string, handler: () => void) => Promise<() => void>;
  setStatus: (status: ModelReasoningStatus | null) => void;
}) {
  let disposed = false;
  let revision = 0;
  let unlisten: (() => void) | undefined;

  const refresh = async () => {
    const current = ++revision;
    let status: ModelReasoningStatus | null = null;
    try {
      status = await options.read();
    } catch {
      status = null;
    }
    if (!disposed && current === revision) options.setStatus(status);
  };

  void refresh();
  options
    .subscribe(REASONING_POLICY_EVENT, () => void refresh())
    .then((stop) => {
      if (disposed) stop();
      else unlisten = stop;
    })
    .catch(() => {});

  return () => {
    disposed = true;
    unlisten?.();
  };
}

export interface ModelReasoningState {
  status: ModelReasoningStatus | null;
  /** Forgets the remembered mode for the current model. */
  reset: () => Promise<void>;
}

export function useModelReasoningStatus(
  providerId: string | null | undefined,
  model: string | null | undefined,
): ModelReasoningState {
  const [status, setStatus] = useState<ModelReasoningStatus | null>(null);
  const provider = providerId?.trim() ?? "";
  const modelId = model?.trim() ?? "";
  const target = useRef({ provider, modelId });
  target.current = { provider, modelId };

  useEffect(() => {
    setStatus(null);
    if (!provider || !modelId) return;
    return subscribeModelReasoningStatus({
      read: async () => {
        const result = await commands.getModelReasoningStatus(provider, modelId);
        return result.status === "ok" ? result.data : null;
      },
      subscribe: (name, handler) => listen(name, handler),
      setStatus,
    });
  }, [provider, modelId]);

  const reset = useCallback(async () => {
    const { provider: p, modelId: m } = target.current;
    if (!p || !m) return;
    await commands.resetLearnedReasoningMode(p, m);
  }, []);

  return { status, reset };
}
