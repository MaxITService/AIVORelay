import { useEffect, useState } from "react";
import { listen } from "@tauri-apps/api/event";
import { commands, type ModelInfo } from "@/bindings";
import {
  cancelModelDeletionBeforeSelection,
  getModelDeletionState,
  requestModelDeletion,
  subscribeModelDeletionState,
} from "@/lib/modelDeletion";
import i18n from "@/i18n";
import { sessionToast as toast } from "@/lib/sessionToast";
import {
  beginModelDownloadActivationIntent,
  cancelModelDownloadActivationIntent,
  invalidateModelDownloadActivationIntent,
} from "@/lib/modelDownloadActivation";

interface DownloadProgress {
  model_id: string;
  downloaded: number;
  total: number;
  percentage: number;
}

interface ModelDownloadFailedEvent {
  model_id: string;
  error: string;
}

export const useModels = () => {
  const [models, setModels] = useState<ModelInfo[]>([]);
  const [currentModel, setCurrentModel] = useState<string>("");
  const [downloadingModels, setDownloadingModels] = useState<Set<string>>(
    new Set(),
  );
  const [extractingModels, setExtractingModels] = useState<Set<string>>(
    new Set(),
  );
  const [downloadProgress, setDownloadProgress] = useState<
    Map<string, DownloadProgress>
  >(new Map());
  const [loading, setLoading] = useState(true);
  const [error, setError] = useState<string | null>(null);
  const [hasAnyModels, setHasAnyModels] = useState(false);
  const [isFirstRun, setIsFirstRun] = useState(false);

  const loadModels = async () => {
    try {
      const result = await commands.getAvailableModels();
      if (result.status === "ok") {
        setModels(result.data);
        setDownloadingModels(new Set(
          result.data.filter((model) => model.is_downloading).map((model) => model.id),
        ));
        setError(null);
      } else {
        setError(i18n.t("modelSelector.errors.loadModels", { error: result.error }));
      }
    } catch (err) {
      setError(i18n.t("modelSelector.errors.loadModels", { error: err }));
    } finally {
      setLoading(false);
    }
  };

  const loadCurrentModel = async () => {
    try {
      const result = await commands.getCurrentModel();
      if (result.status === "ok") {
        setCurrentModel(result.data);
      }
    } catch (err) {
      console.error("Failed to load current model:", err);
    }
  };

  const checkFirstRun = async () => {
    try {
      const result = await commands.hasAnyModelsAvailable();
      if (result.status === "ok") {
        const hasModels = result.data;
        setHasAnyModels(hasModels);
        setIsFirstRun(!hasModels);
        return !hasModels;
      }
      return false;
    } catch (err) {
      console.error("Failed to check model availability:", err);
      return false;
    }
  };

  const selectModel = async (modelId: string) => {
    try {
      await cancelModelDeletionBeforeSelection(modelId);
    } catch (err) {
      setError(String(err));
      toast.error(i18n.t("modelSelector.deletion.cancelFailed"), { description: String(err) });
      return false;
    }
    try {
      invalidateModelDownloadActivationIntent();
      setError(null);
      const result = await commands.setActiveModel(modelId);
      if (result.status === "ok") {
        setCurrentModel(modelId);
        setIsFirstRun(false);
        setHasAnyModels(true);
        return true;
      } else {
        setError(i18n.t("onboarding.errors.selectModel", { error: result.error }));
        return false;
      }
    } catch (err) {
      setError(i18n.t("onboarding.errors.selectModel", { error: err }));
      return false;
    }
  };

  const downloadModel = async (modelId: string) => {
    try {
      setError(null);
      setDownloadingModels((prev) => new Set(prev).add(modelId));
      await beginModelDownloadActivationIntent(modelId);
      const result = await commands.downloadModel(modelId);
      if (result.status === "ok") {
        // The command result is authoritative. Tauri events are useful for
        // live progress, but an event emitted before listen() resolves is not
        // replayed, so always reconcile terminal state here as well.
        setDownloadingModels((prev) => {
          const next = new Set(prev);
          next.delete(modelId);
          return next;
        });
        setExtractingModels((prev) => {
          const next = new Set(prev);
          next.delete(modelId);
          return next;
        });
        setDownloadProgress((prev) => {
          const next = new Map(prev);
          next.delete(modelId);
          return next;
        });
        await loadModels();
        return true;
      } else {
        cancelModelDownloadActivationIntent(modelId);
        setError(i18n.t("onboarding.errors.downloadModel", { error: result.error }));
        setDownloadingModels((prev) => {
          const next = new Set(prev);
          next.delete(modelId);
          return next;
        });
        return false;
      }
    } catch (err) {
      cancelModelDownloadActivationIntent(modelId);
      setError(i18n.t("onboarding.errors.downloadModel", { error: err }));
      setDownloadingModels((prev) => {
        const next = new Set(prev);
        next.delete(modelId);
        return next;
      });
      return false;
    } finally {
      setExtractingModels((prev) => {
        const next = new Set(prev);
        next.delete(modelId);
        return next;
      });
      setDownloadProgress((prev) => {
        const next = new Map(prev);
        next.delete(modelId);
        return next;
      });
    }
  };

  const deleteModel = async (modelId: string) => {
    try {
      setError(null);
      await requestModelDeletion(modelId);
      return true;
    } catch (err) {
      setError(i18n.t("modelSelector.errors.deleteModel", { error: err }));
      toast.error(i18n.t("modelSelector.deletion.failed"), { description: String(err) });
      return false;
    }
  };

  const cancelDownload = async (modelId: string) => {
    try {
      setError(null);
      const result = await commands.cancelDownload(modelId);
      if (result.status === "ok") {
        // Cancellation is a request; the worker retains ownership until it exits.
        await loadModels();
        return true;
      }
      setError(i18n.t("modelSelector.errors.cancelDownload", { error: result.error }));
      return false;
    } catch (err) {
      setError(i18n.t("modelSelector.errors.cancelDownload", { error: err }));
      return false;
    }
  };

  const getModelInfo = (modelId: string): ModelInfo | undefined => {
    return models.find((model) => model.id === modelId);
  };

  const isModelDownloading = (modelId: string): boolean => {
    return downloadingModels.has(modelId);
  };

  const isModelExtracting = (modelId: string): boolean => {
    return extractingModels.has(modelId);
  };

  const getDownloadProgress = (
    modelId: string,
  ): DownloadProgress | undefined => {
    return downloadProgress.get(modelId);
  };

  useEffect(() => {
    loadModels();
    loadCurrentModel();
    checkFirstRun();
    let deletionRevision = getModelDeletionState().revision;
    const deletionUnsubscribe = subscribeModelDeletionState(() => {
      const deletionState = getModelDeletionState();
      if (deletionState.revision <= deletionRevision) return;
      deletionRevision = deletionState.revision;
      if (deletionState.change?.status !== "failed") return;
      setError(deletionState.change.error);
      void loadModels();
      void loadCurrentModel();
    });

    // Listen for download progress
    const progressUnlisten = listen<DownloadProgress>(
      "model-download-progress",
      (event) => {
        setDownloadProgress(
          (prev) => new Map(prev).set(event.payload.model_id, event.payload),
        );
      },
    );

    // Listen for download completion
    const completeUnlisten = listen<string>(
      "model-download-complete",
      (event) => {
        const modelId = event.payload;
        setDownloadingModels((prev) => {
          const next = new Set(prev);
          next.delete(modelId);
          return next;
        });
        setDownloadProgress((prev) => {
          const next = new Map(prev);
          next.delete(modelId);
          return next;
        });
        // Refresh models list to update download status
        loadModels();
      },
    );

    // Listen for cancellation so UIs using this hook stay in sync
    const cancelUnlisten = listen<string>(
      "model-download-cancelled",
      (event) => {
        const modelId = event.payload;
        cancelModelDownloadActivationIntent(modelId);
        setExtractingModels((prev) => {
          const next = new Set(prev);
          next.delete(modelId);
          return next;
        });
        setDownloadingModels((prev) => {
          const next = new Set(prev);
          next.delete(modelId);
          return next;
        });
        setDownloadProgress((prev) => {
          const next = new Map(prev);
          next.delete(modelId);
          return next;
        });
        loadModels();
      },
    );

    // Listen for extraction events
    const extractionStartedUnlisten = listen<string>(
      "model-extraction-started",
      (event) => {
        const modelId = event.payload;
        setExtractingModels((prev) => new Set(prev).add(modelId));
      },
    );

    const extractionCompletedUnlisten = listen<string>(
      "model-extraction-completed",
      (event) => {
        const modelId = event.payload;
        setExtractingModels((prev) => {
          const next = new Set(prev);
          next.delete(modelId);
          return next;
        });
        // Refresh models list to update download status
        loadModels();
      },
    );

    const extractionFailedUnlisten = listen<{
      model_id: string;
      error: string;
    }>("model-extraction-failed", (event) => {
      const modelId = event.payload.model_id;
      setExtractingModels((prev) => {
        const next = new Set(prev);
        next.delete(modelId);
        return next;
      });
      setError(i18n.t("modelSelector.errors.extractModel", { error: event.payload.error }));
    });

    const downloadFailedUnlisten = listen<ModelDownloadFailedEvent>(
      "model-download-failed",
      (event) => {
        const { model_id, error } = event.payload;
        cancelModelDownloadActivationIntent(model_id);
        setDownloadingModels((prev) => {
          const next = new Set(prev);
          next.delete(model_id);
          return next;
        });
        setExtractingModels((prev) => {
          const next = new Set(prev);
          next.delete(model_id);
          return next;
        });
        setDownloadProgress((prev) => {
          const next = new Map(prev);
          next.delete(model_id);
          return next;
        });
        setError(error);
        loadModels();
      },
    );

    const modelDeletedUnlisten = listen<string>("model-deleted", async () => {
      await loadModels();
      await loadCurrentModel();
    });
    const modelsUpdatedUnlisten = listen("models-updated", () => {
      void loadModels();
      void loadCurrentModel();
    });

    return () => {
      deletionUnsubscribe();
      progressUnlisten.then((fn) => fn());
      completeUnlisten.then((fn) => fn());
      cancelUnlisten.then((fn) => fn());
      extractionStartedUnlisten.then((fn) => fn());
      extractionCompletedUnlisten.then((fn) => fn());
      extractionFailedUnlisten.then((fn) => fn());
      downloadFailedUnlisten.then((fn) => fn());
      modelDeletedUnlisten.then((fn) => fn());
      modelsUpdatedUnlisten.then((fn) => fn());
    };
  }, []);

  return {
    models,
    currentModel,
    loading,
    error,
    downloadingModels,
    extractingModels,
    downloadProgress,
    hasAnyModels,
    isFirstRun,
    loadModels,
    loadCurrentModel,
    checkFirstRun,
    selectModel,
    downloadModel,
    cancelDownload,
    deleteModel,
    getModelInfo,
    isModelDownloading,
    isModelExtracting,
    getDownloadProgress,
  };
};
