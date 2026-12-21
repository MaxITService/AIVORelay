import React, { useCallback, useEffect, useMemo, useState } from "react";
import { useTranslation } from "react-i18next";
import {
  commands,
  type AvailableAccelerators,
  type ModelInfo,
  type OrtAcceleratorSetting,
  type WhisperAcceleratorSetting,
} from "@/bindings";
import { useSettings } from "@/hooks/useSettings";
import { navigateToSettingsAnchor } from "@/lib/anchorNavigation";
import {
  resolveActiveTranscriptionProfile,
  resolveRemoteSttProfileContext,
} from "@/lib/remoteSttProfileContext";
import { useNavigationStore } from "@/stores/navigationStore";

const WHISPER_ENGINE_TYPES = new Set<ModelInfo["engine_type"]>([
  "TranscribeCpp",
  "Whisper",
]);

const FooterCpuWarning: React.FC = () => {
  const { t } = useTranslation();
  const { settings } = useSettings();
  const [models, setModels] = useState<ModelInfo[]>([]);
  const [availableAccelerators, setAvailableAccelerators] =
    useState<AvailableAccelerators | null>(null);

  const activeProfile = useMemo(
    () => resolveActiveTranscriptionProfile(settings),
    [settings],
  );
  const profileContext = useMemo(
    () => resolveRemoteSttProfileContext(settings, activeProfile),
    [settings, activeProfile],
  );
  const transcriptionProvider = profileContext.provider;
  const selectedModelId =
    profileContext.provider === "local" ? profileContext.effectiveModelId : "";
  const whisperAccelerator =
    (settings?.whisper_accelerator as WhisperAcceleratorSetting | undefined) ??
    "auto";
  const ortAccelerator =
    (settings?.ort_accelerator as OrtAcceleratorSetting | undefined) ?? "auto";

  useEffect(() => {
    let disposed = false;
    const loadModels = async () => {
      try {
        const result = await commands.getAvailableModels();
        if (!disposed && result.status === "ok") {
          setModels(result.data);
        }
      } catch (error) {
        console.error("Failed to load models for footer CPU warning:", error);
      }
    };

    void loadModels();
    return () => {
      disposed = true;
    };
  }, [selectedModelId]);

  useEffect(() => {
    if (transcriptionProvider !== "local" || availableAccelerators !== null) {
      return;
    }
    let disposed = false;
    void commands
      .getAvailableAccelerators()
      .then((available) => {
        if (!disposed) {
          setAvailableAccelerators(available);
        }
      })
      .catch((error) => {
        console.warn(
          "Failed to load available accelerators for footer CPU warning:",
          error,
        );
      });
    return () => {
      disposed = true;
    };
  }, [availableAccelerators, transcriptionProvider]);

  const selectedModel = useMemo(
    () => models.find((model) => model.id === selectedModelId) ?? null,
    [models, selectedModelId],
  );
  const selectedModelIsWhisper = selectedModel
    ? WHISPER_ENGINE_TYPES.has(selectedModel.engine_type)
    : null;

  const whisperExplicitCpu = whisperAccelerator === "cpu";
  const whisperAutoFallbackCpu =
    availableAccelerators !== null &&
    !whisperExplicitCpu &&
    !availableAccelerators.whisper.includes("gpu") &&
    selectedModelIsWhisper !== false;
  const whisperOnCpu = whisperExplicitCpu || whisperAutoFallbackCpu;
  const ortOnCpu = ortAccelerator === "cpu";

  const explicitCpuBackends = useMemo(() => {
    const backends: string[] = [];

    if (whisperExplicitCpu) {
      backends.push(
        t("footer.cpuWarning.whisperBackend", {
          defaultValue: "Whisper backend",
        }),
      );
    }

    if (ortOnCpu) {
      backends.push(
        t("footer.cpuWarning.onnxBackend", {
          defaultValue: "ONNX backend",
        }),
      );
    }

    return backends;
  }, [ortOnCpu, t, whisperExplicitCpu]);

  const selectedModelBackendLabel = useMemo(() => {
    if (!selectedModel) {
      return null;
    }

    return WHISPER_ENGINE_TYPES.has(selectedModel.engine_type)
      ? t("footer.cpuWarning.whisperBackend", {
          defaultValue: "Whisper backend",
        })
      : t("footer.cpuWarning.onnxBackend", {
          defaultValue: "ONNX backend",
        });
  }, [selectedModel, t]);

  const preferOnnxAnchor =
    ortOnCpu && (!whisperOnCpu || selectedModelIsWhisper === false);

  const handleOpenAccelerationSettings = useCallback(() => {
    navigateToSettingsAnchor({
      activateSection: () => useNavigationStore.getState().setSection("advanced"),
      targetId: preferOnnxAnchor
        ? "settings-onnx-acceleration"
        : "settings-whisper-acceleration",
      readyId: "settings-section-advanced",
      fallbackId: preferOnnxAnchor
        ? "settings-whisper-acceleration"
        : "settings-section-advanced",
      block: "center",
    });
  }, [preferOnnxAnchor]);

  if (transcriptionProvider !== "local" || (!whisperOnCpu && !ortOnCpu)) {
    return null;
  }

  const tooltipLines: string[] = [
    t("footer.cpuWarning.title", {
      defaultValue: "Local CPU acceleration warning",
    }),
  ];

  if (explicitCpuBackends.length === 1) {
    tooltipLines.push(
      t("footer.cpuWarning.singleBackend", {
        defaultValue:
          "{{backend}} is set to CPU only. Local transcription may be slower until you switch acceleration in Advanced > Acceleration.",
        backend: explicitCpuBackends[0],
      }),
    );
  } else if (explicitCpuBackends.length > 1) {
    tooltipLines.push(
      t("footer.cpuWarning.multipleBackends", {
        defaultValue:
          "{{backends}} are set to CPU only. Local transcription may be slower until you switch acceleration in Advanced > Acceleration.",
        backends: explicitCpuBackends.join(" + "),
      }),
    );
  }

  if (whisperAutoFallbackCpu) {
    tooltipLines.push(
      t("footer.cpuWarning.whisperAutoFallback", {
        defaultValue:
          "Whisper backend is running on CPU because GPU acceleration is unavailable on this device.",
      }),
    );
  }

  tooltipLines.push(
    selectedModelBackendLabel
      ? t("footer.cpuWarning.selectedModel", {
          defaultValue: "Current local model uses: {{backend}}.",
          backend: selectedModelBackendLabel,
        })
      : t("footer.cpuWarning.noModel", {
          defaultValue: "No local model is currently selected.",
        }),
    t("footer.cpuWarning.clickToOpen", {
      defaultValue: "Click to open Acceleration settings.",
    }),
  );

  const tooltipText = tooltipLines.join("\n");

  return (
    <button
      type="button"
      onClick={handleOpenAccelerationSettings}
      className="cursor-pointer rounded px-1 text-[11px] multi:text-xs font-semibold uppercase tracking-[0.18em] text-red-400 transition-colors hover:text-red-300 focus-visible:outline-none focus-visible:ring-1 focus-visible:ring-red-400/70 multi:normal-case multi:tracking-[inherit]"
      title={tooltipText}
      aria-label={t("footer.cpuWarning.ariaLabel", {
        defaultValue: "CPU acceleration warning. Open Acceleration settings.",
      })}
    >
      {t("footer.cpuWarning.label", { defaultValue: "CPU" })}
    </button>
  );
};

export default FooterCpuWarning;
