import React, { useEffect, useReducer, useRef } from "react";
import { useTranslation } from "react-i18next";
import { invoke } from "@tauri-apps/api/core";
import { Loader2 } from "lucide-react";

import { useSettings } from "../../../hooks/useSettings";
import { cliKind, cliSettings } from "@/lib/subscriptionCli";
import { findKeyInUse, findSharedKeyProvider } from "@/stores/sharedApiKeysStore";
import { Button } from "../../ui/Button";
import { ExperimentalTag } from "../../ui/ExperimentalTag";
import { useSharedApiKeys } from "../SharedApiKeys";
import {
  IDLE,
  connectionTestReducer,
  visibleConnectionTest,
  type ConnectionTestResult,
} from "./connectionTestState";

interface TestConnectionRowProps {
  providerId: string;
  baseUrl: string;
  model: string;
  allowInsecureHttp: boolean;
  /** True while the Base URL, API key or model is being saved. */
  isSaving: boolean;
  isSavingApiKey: boolean;
}

export const TestConnectionRow: React.FC<TestConnectionRowProps> = ({
  providerId,
  baseUrl,
  model,
  allowInsecureHttp,
  isSaving,
  isSavingApiKey,
}) => {
  const { t } = useTranslation();
  const { settings } = useSettings();
  const { providers, version } = useSharedApiKeys();
  const [state, dispatch] = useReducer(connectionTestReducer, IDLE);
  const requestRef = useRef(0);
  const kind = cliKind(providerId);

  // Everything the result depends on. The keys themselves never reach the UI,
  // so their changes are seen through the saving flag and the saved-keys list.
  const context = JSON.stringify([
    providerId,
    baseUrl,
    model,
    allowInsecureHttp,
    isSavingApiKey,
    version,
    findKeyInUse(findSharedKeyProvider(providers, providerId), "post_processing")
      ?.number ?? null,
    kind ? cliSettings(settings)?.post_process_cli?.[kind] : null,
  ]);

  useEffect(() => {
    dispatch({ type: "reset" });
  }, [context]);

  const view = visibleConnectionTest(state, context);
  const testing = view.phase === "testing";

  const runTest = async () => {
    const request = ++requestRef.current;
    dispatch({ type: "start", context, request });
    try {
      const result = await invoke<ConnectionTestResult>(
        "test_post_process_connection",
        { providerId, model, baseUrl },
      );
      dispatch({ type: "finish", request, result });
    } catch (error) {
      dispatch({ type: "fail", request, error: String(error) });
    }
  };

  return (
    <div
      id="post_processing-llm-test-connection"
      tabIndex={-1}
      className="flex flex-wrap items-center gap-3 px-6 py-3 outline-none"
    >
      <Button
        variant="secondary"
        size="sm"
        onClick={() => void runTest()}
        disabled={testing || isSaving || isSavingApiKey}
        className="inline-flex shrink-0 items-center gap-1.5"
      >
        {testing && (
          <Loader2 className="h-3.5 w-3.5 animate-spin" aria-hidden="true" />
        )}
        {testing
          ? t("settings.postProcessing.api.connectionTest.testing")
          : t("settings.postProcessing.api.connectionTest.test")}
      </Button>
      <ExperimentalTag />
      <div role="status" className="min-w-0 flex-1 text-xs">
        {view.phase === "success" && (
          <span className="inline-block rounded-full border border-green-500/40 bg-green-500/10 px-2 py-0.5 text-green-400">
            {t(
              kind
                ? "settings.postProcessing.api.connectionTest.cliReady"
                : "settings.postProcessing.api.connectionTest.success",
              { ms: view.latencyMs },
            )}
          </span>
        )}
        {view.phase === "error" && (
          <span className="break-words text-red-400">
            {t("settings.postProcessing.api.connectionTest.failed", {
              error: view.error,
              interpolation: { escapeValue: false },
            })}
          </span>
        )}
      </div>
    </div>
  );
};
