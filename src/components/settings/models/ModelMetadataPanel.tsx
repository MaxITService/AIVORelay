import React, { useEffect, useMemo, useState } from "react";
import { useTranslation } from "react-i18next";
import { ChevronDown } from "lucide-react";
import type { ModelInfo, NativeStreamingLatencyPreset } from "@/bindings";
import { commands } from "@/bindings";
import { LANGUAGES } from "@/lib/constants/languages";
import { useSettings } from "../../../hooks/useSettings";
import { ToggleSwitch } from "../../ui/ToggleSwitch";
import { Slider } from "../../ui/Slider";
import { sessionToast as toast } from "../../../lib/sessionToast";
import { isMoonshineStreamingModel } from "../../model-selector/nativeStreamingModel";
import { getModelPromptInfo } from "../TranscriptionSystemPrompt";
import { ProfileScopedSttSettingsNotice } from "./ProfileScopedSttSettingsNotice";
import { ModelCapabilityBadges } from "./ModelCapabilityBadges";
import { WhisperChunkingSettings } from "./WhisperChunkingSettings";
import { MoonshineCommunityLicenseNotice } from "@/components/shared/MoonshineCommunityLicenseNotice";

const NATIVE_STREAMING_LATENCY_PRESETS: NativeStreamingLatencyPreset[] = [
  "fastest",
  "fast",
  "balanced",
  "accurate",
];

function latencyPresetPosition(
  preset: NativeStreamingLatencyPreset,
): number {
  return Math.max(0, NATIVE_STREAMING_LATENCY_PRESETS.indexOf(preset));
}

const FALLBACK_LANGUAGE_LABELS = new Map(
  LANGUAGES.map((language) => [language.value, language.label] as const),
);

FALLBACK_LANGUAGE_LABELS.set("zh", "Chinese (Mandarin)");
FALLBACK_LANGUAGE_LABELS.set("yue", "Cantonese");

type MetadataRow = {
  label: string;
  value: string;
};

type MetadataView = {
  badges: string[];
  rows: MetadataRow[];
  languages: string[];
  languageCount: number;
};

type ModelDetailsCopy = {
  badgeGgml: string;
  badgeOnnx: string;
  badgeMoonshineV2: string;
  badgePackage: string;
  badgeSingleFile: string;
  badgeTranslation: string;
  badgeAsrOnly: string;
  badgeNativeStreaming: string;
  summary: string;
  runtime: string;
  runtimeWhisper: string;
  runtimeTranscribeCpp: string;
  runtimeOnnx: string;
  runtimeMoonshineV2: string;
  format: string;
  formatGgml: string;
  formatGguf: string;
  formatOnnx: string;
  formatMoonshineV2: string;
  formatCustomWhisper: string;
  precision: string;
  downloadContents: string;
  downloadFolder: string;
  downloadFile: string;
  downloadCustom: string;
  translation: string;
  translationYes: string;
  translationNo: string;
  nativeStreaming: string;
  nativeStreamingYes: string;
  nativeStreamingNo: string;
  languages: string;
  languageUnknown: string;
};

function isRussianLocale(locale: string): boolean {
  return locale.toLowerCase().startsWith("ru");
}

function getModelDetailsCopy(locale: string): ModelDetailsCopy {
  if (isRussianLocale(locale)) {
    return {
      badgeGgml: "GGML",
      badgeOnnx: "ONNX",
      badgeMoonshineV2: "Moonshine V2",
      badgePackage: "Пакет",
      badgeSingleFile: "Один файл",
      badgeTranslation: "Перевод в английский",
      badgeAsrOnly: "Только ASR",
      badgeNativeStreaming: "⚡ Нативный стриминг",
      summary: "Технические детали и поддерживаемые языки",
      runtime: "Рантайм",
      runtimeWhisper: "whisper.cpp / GGML",
      runtimeTranscribeCpp: "transcribe.cpp / GGUF",
      runtimeOnnx: "ONNX Runtime",
      runtimeMoonshineV2: "Moonshine V2 / ONNX Runtime",
      format: "Формат",
      formatGgml: "GGML model file",
      formatGguf: "GGUF model file",
      formatOnnx: "ONNX package",
      formatMoonshineV2: "Moonshine V2 ONNX package",
      formatCustomWhisper: "Custom Whisper GGML .bin",
      precision: "Точность / квантование",
      downloadContents: "Что скачивается",
      downloadFolder: "Распакованная папка модели",
      downloadFile: "Один скачиваемый файл",
      downloadCustom: "Локальный файл пользователя",
      translation: "Перевод",
      translationYes: "Поддерживается в английский",
      translationNo: "Не поддерживается",
      nativeStreaming: "⚡ Нативный стриминг",
      nativeStreamingYes: "Поддерживается",
      nativeStreamingNo: "Не поддерживается",
      languages: "Поддерживаемые языки",
      languageUnknown: "Не указано",
    };
  }

  return {
    badgeGgml: "GGML",
    badgeOnnx: "ONNX",
    badgeMoonshineV2: "Moonshine V2",
    badgePackage: "Package",
    badgeSingleFile: "Single file",
    badgeTranslation: "Translates to English",
    badgeAsrOnly: "ASR only",
    badgeNativeStreaming: "⚡ Native streaming",
    summary: "Technical details & supported languages",
    runtime: "Runtime",
    runtimeWhisper: "whisper.cpp / GGML",
    runtimeTranscribeCpp: "transcribe.cpp / GGUF",
    runtimeOnnx: "ONNX Runtime",
    runtimeMoonshineV2: "Moonshine V2 / ONNX Runtime",
    format: "Format",
    formatGgml: "GGML model file",
    formatGguf: "GGUF model file",
    formatOnnx: "ONNX package",
    formatMoonshineV2: "Moonshine V2 ONNX package",
    formatCustomWhisper: "Custom Whisper GGML .bin",
    precision: "Precision / quantization",
    downloadContents: "Download contents",
    downloadFolder: "Extracted model folder",
    downloadFile: "Single downloaded file",
    downloadCustom: "User-provided local file",
    translation: "Translation",
    translationYes: "Supported to English",
    translationNo: "Not supported",
    nativeStreaming: "⚡ Native streaming",
    nativeStreamingYes: "Supported",
    nativeStreamingNo: "Not supported",
    languages: "Supported languages",
    languageUnknown: "Not declared",
  };
}

function formatLanguageCount(count: number, locale: string): string {
  return isRussianLocale(locale) ? `${count} языков` : `${count} languages`;
}

function formatTotalCount(count: number, locale: string): string {
  return isRussianLocale(locale) ? `${count} всего` : `${count} total`;
}

export function inferPrecision(model: ModelInfo): string | null {
  const hint = `${model.id} ${model.filename}`.toLowerCase();

  if (hint.includes("int8")) return "INT8";
  if (hint.includes("q4_1")) return "Q4_1";
  if (hint.includes("q4_k_m")) return "Q4_K_M";
  if (hint.includes("q5_0")) return "Q5_0";
  if (hint.includes("q5_k_m")) return "Q5_K_M";
  if (hint.includes("q5_k")) return "Q5_K";
  if (hint.includes("q6_k")) return "Q6_K";
  if (hint.includes("q8_0")) return "Q8_0";
  if (hint.includes("bf16")) return "BF16";
  if (hint.includes("f16")) return "F16";
  if (hint.includes("f32")) return "F32";

  return null;
}

function getRuntimeLabel(model: ModelInfo, copy: ModelDetailsCopy): string {
  switch (model.engine_type) {
    case "TranscribeCpp":
      return copy.runtimeTranscribeCpp;
    case "Whisper":
      return copy.runtimeWhisper;
    case "MoonshineStreaming":
      return copy.runtimeMoonshineV2;
    default:
      return copy.runtimeOnnx;
  }
}

function getFormatLabel(model: ModelInfo, copy: ModelDetailsCopy): string {
  if (model.is_custom) {
    return copy.formatCustomWhisper;
  }

  if (model.engine_type === "Whisper") {
    return copy.formatGgml;
  }

  if (model.engine_type === "TranscribeCpp") {
    return copy.formatGguf;
  }

  if (model.engine_type === "MoonshineStreaming") {
    return copy.formatMoonshineV2;
  }

  return copy.formatOnnx;
}

function getDownloadContentsLabel(
  model: ModelInfo,
  copy: ModelDetailsCopy,
): string {
  if (model.is_custom) {
    return copy.downloadCustom;
  }

  if (model.is_directory) {
    return copy.downloadFolder;
  }

  return copy.downloadFile;
}

function normalizeLanguageCode(
  code: string,
  supportedLanguages: string[],
): string {
  if (
    supportedLanguages.includes("zh") &&
    (code === "zh-Hans" || code === "zh-Hant")
  ) {
    return "zh";
  }

  return code;
}

export function getLocalizedLanguageLabel(code: string, locale: string): string {
  if (code === "zh") {
    if (locale.startsWith("de")) return "Chinesisch (Mandarin)";
    return locale.startsWith("ru")
      ? "Китайский (мандарин)"
      : "Chinese (Mandarin)";
  }

  try {
    const displayNames = new Intl.DisplayNames([locale], { type: "language" });
    const localized = displayNames.of(code);

    if (localized) {
      return localized.charAt(0).toUpperCase() + localized.slice(1);
    }
  } catch {
    // Fall through to static labels below when Intl.DisplayNames is unavailable.
  }

  return FALLBACK_LANGUAGE_LABELS.get(code) ?? code;
}

function getLocalizedLanguages(model: ModelInfo, locale: string): string[] {
  const seen = new Set<string>();
  const labels: string[] = [];

  for (const rawCode of model.supported_languages) {
    const code = normalizeLanguageCode(rawCode, model.supported_languages);
    if (seen.has(code)) {
      continue;
    }

    seen.add(code);
    labels.push(getLocalizedLanguageLabel(code, locale));
  }

  return labels;
}

function buildMetadataView(model: ModelInfo, locale: string): MetadataView {
  const copy = getModelDetailsCopy(locale);
  const precision = inferPrecision(model);
  const languages = getLocalizedLanguages(model, locale);
  const badges = [
    model.engine_type === "Whisper"
      ? copy.badgeGgml
      : model.engine_type === "TranscribeCpp"
        ? "GGUF"
        : model.engine_type === "MoonshineStreaming"
          ? copy.badgeMoonshineV2
          : copy.badgeOnnx,
    ...(precision ? [precision] : []),
    model.is_directory ? copy.badgePackage : copy.badgeSingleFile,
    model.supports_translation ? copy.badgeTranslation : copy.badgeAsrOnly,
    ...(model.supports_streaming ? [copy.badgeNativeStreaming] : []),
  ];

  if (languages.length > 0) {
    badges.push(formatLanguageCount(languages.length, locale));
  }

  const rows: MetadataRow[] = [
    {
      label: copy.runtime,
      value: getRuntimeLabel(model, copy),
    },
    {
      label: copy.format,
      value: getFormatLabel(model, copy),
    },
    {
      label: copy.downloadContents,
      value: getDownloadContentsLabel(model, copy),
    },
    {
      label: copy.translation,
      value: model.supports_translation
        ? copy.translationYes
        : copy.translationNo,
    },
    {
      label: copy.nativeStreaming,
      value: model.supports_streaming
        ? copy.nativeStreamingYes
        : copy.nativeStreamingNo,
    },
  ];

  if (precision) {
    rows.splice(2, 0, {
      label: copy.precision,
      value: precision,
    });
  }

  if (languages.length > 0) {
    rows.push({
      label: copy.languages,
      value: formatTotalCount(languages.length, locale),
    });
  } else {
    rows.push({
      label: copy.languages,
      value: copy.languageUnknown,
    });
  }

  return {
    badges,
    rows,
    languages,
    languageCount: languages.length,
  };
}

export const ModelMetadataPanel: React.FC<{
  model: ModelInfo;
  showProfileScopedSettings: boolean;
}> = ({ model, showProfileScopedSettings }) => {
  const { i18n, t } = useTranslation();
  const { getSetting, refreshSettings } = useSettings();
  const [isUpdatingLiveOutput, setIsUpdatingLiveOutput] = useState(false);
  const latencyPresets =
    getSetting("native_streaming_latency_presets") ?? {};
  const savedLatencyPreset = latencyPresets[model.id] ?? "accurate";
  const [latencyPosition, setLatencyPosition] = useState(() =>
    latencyPresetPosition(savedLatencyPreset),
  );
  const [isUpdatingLatency, setIsUpdatingLatency] = useState(false);
  const copy = useMemo(
    () => getModelDetailsCopy(i18n.language),
    [i18n.language],
  );

  const metadata = useMemo(
    () => buildMetadataView(model, i18n.language),
    [i18n.language, model],
  );
  const supportsNativeLiveOutput =
    model.engine_type === "TranscribeCpp" &&
    model.supports_streaming &&
    !isMoonshineStreamingModel(model);
  const supportsConfigurableLatency = Boolean(
    model.is_downloaded &&
      supportsNativeLiveOutput &&
      model.native_streaming_latency_kind,
  );
  const liveOutputModels = getSetting("native_streaming_live_output_models") ?? [];
  const liveOutputEnabled = liveOutputModels.includes(model.id);
  const livePreviewEnabled = Boolean(
    getSetting("soniox_live_preview_enabled") ||
      getSetting("preview_output_only_enabled"),
  );
  const nativeStreamingCurrentlyOff =
    supportsNativeLiveOutput && !livePreviewEnabled && !liveOutputEnabled;
  const supportsProfilePrompt = getModelPromptInfo(
    model.id,
    model.engine_type,
  ).supportsPrompt;
  const profileScopedFeatures =
    supportsProfilePrompt || model.supports_translation
      ? ([
          "language",
          ...(model.supports_translation ? ["translateToEnglish" as const] : []),
          ...(supportsProfilePrompt ? ["systemPrompt" as const] : []),
        ] as const)
      : [];

  useEffect(() => {
    setLatencyPosition(latencyPresetPosition(savedLatencyPreset));
  }, [model.id, savedLatencyPreset]);

  const handleLiveOutputChange = async (enabled: boolean) => {
    setIsUpdatingLiveOutput(true);
    try {
      const result = await commands.changeNativeStreamingLiveOutputModelSetting(
        model.id,
        enabled,
      );
      if (result.status === "error") {
        throw new Error(result.error);
      }
      await refreshSettings();
      if (result.status === "ok" && result.data) {
        toast.info(t("modelSelector.nativeLiveOutput.previewDisabledTitle"), {
          description: t(
            "modelSelector.nativeLiveOutput.previewDisabledDescription",
            { model: model.name || model.id },
          ),
        });
      }
    } catch (error) {
      toast.error(String(error));
    } finally {
      setIsUpdatingLiveOutput(false);
    }
  };

  const handleLatencyChangeComplete = async (position: number) => {
    const preset =
      NATIVE_STREAMING_LATENCY_PRESETS[Math.round(position)] ?? "accurate";
    if (preset === savedLatencyPreset) {
      return;
    }

    setIsUpdatingLatency(true);
    try {
      const result =
        await commands.changeNativeStreamingLatencyPresetSetting(
          model.id,
          preset,
        );
      if (result.status === "error") {
        throw new Error(result.error);
      }
      await refreshSettings();
    } catch (error) {
      setLatencyPosition(latencyPresetPosition(savedLatencyPreset));
      toast.error(String(error));
    } finally {
      setIsUpdatingLatency(false);
    }
  };

  const latencyLabel = (position: number): string => {
    const preset =
      NATIVE_STREAMING_LATENCY_PRESETS[Math.round(position)] ?? "accurate";
    const labels: Record<NativeStreamingLatencyPreset, string> = {
      fastest: t("modelSelector.nativeStreamingLatency.fastest", "Fastest"),
      fast: t("modelSelector.nativeStreamingLatency.fast", "Fast"),
      balanced: t(
        "modelSelector.nativeStreamingLatency.balanced",
        "Balanced",
      ),
      accurate: t(
        "modelSelector.nativeStreamingLatency.accurate",
        "Accurate",
      ),
    };
    return labels[preset];
  };

  return (
    <div className="mt-3 space-y-3">
      <MoonshineCommunityLicenseNotice model={model} />
      <div className="flex flex-wrap gap-2">
        {metadata.badges.map((badge) => (
          <span
            key={badge}
            className="rounded-full border border-(--line,#3d3d3d) bg-(--panel,#1b1b1b) px-2.5 py-1 text-[11px] text-(--ink-2,#cfcfcf)"
          >
            {badge}
          </span>
        ))}
      </div>

      <ModelCapabilityBadges selection={{
        provider: "local", provider_preset: "", model_id: model.id,
      }} />
      {showProfileScopedSettings && (
        <ProfileScopedSttSettingsNotice
          features={[...profileScopedFeatures]}
        />
      )}

      {showProfileScopedSettings && model.engine_type === "Whisper" && (
        <WhisperChunkingSettings />
      )}

      {supportsNativeLiveOutput && (
        <div className="rounded-lg border border-yellow-400/25 bg-yellow-400/[0.06] px-3 py-2.5">
          <div className="flex items-start justify-between gap-3">
            <div className="min-w-0">
              <div className="flex flex-wrap items-center gap-1.5 text-xs font-semibold text-yellow-100">
                <span aria-hidden="true">⚡</span>
                <span>{t("modelSelector.nativeLiveOutput.title")}</span>
                <span className="rounded-full border border-yellow-300/25 bg-yellow-300/10 px-1.5 py-0.5 text-[9px] font-bold uppercase tracking-wide text-yellow-200 multi:normal-case multi:tracking-[inherit]">
                  {t("modelSelector.nativeLiveOutput.finalOnly")}
                </span>
              </div>
              <p className="mt-1 text-[11px] leading-snug text-(--ink-3,#a0a0a0)">
                {t("modelSelector.nativeLiveOutput.description")}
              </p>
              {nativeStreamingCurrentlyOff && (
                <p className="mt-1.5 text-[11px] font-medium leading-snug text-amber-300">
                  {t(
                    "modelSelector.nativeStreamingCurrentlyOff",
                    "Streaming available · Currently off (either enable Live Preview or Live final output)",
                  )}
                </p>
              )}
            </div>
            <div className="shrink-0 pt-0.5">
              <ToggleSwitch
                checked={liveOutputEnabled}
                onChange={(enabled) => void handleLiveOutputChange(enabled)}
                disabled={isUpdatingLiveOutput}
              />
            </div>
          </div>
        </div>
      )}

      {supportsConfigurableLatency && (
        <div className="overflow-hidden rounded-lg border border-(--line,#3d3d3d) bg-(--well,#141414)">
          <Slider
            label={t(
              "modelSelector.nativeStreamingLatency.title",
              "Streaming latency",
            )}
            description={t(
              "modelSelector.nativeStreamingLatency.description",
              "Choose how quickly this model responds. Faster modes can reduce accuracy and may fall behind on slower CPUs.",
            )}
            descriptionMode="tooltip"
            grouped
            min={0}
            max={3}
            step={1}
            value={latencyPosition}
            onChange={setLatencyPosition}
            onChangeComplete={(position) =>
              void handleLatencyChangeComplete(position)
            }
            disabled={isUpdatingLatency}
            formatValue={latencyLabel}
          />
          <div className="-mt-2 px-6 pb-4 text-[11px] leading-snug text-(--ink-4,#8f8f8f)">
            {t(
              "modelSelector.nativeStreamingLatency.appliesNextRecording",
              "Applies from the next recording.",
            )}
            {model.native_streaming_latency_kind === "parakeet_buffered" &&
              latencyPosition <= 1 && (
                <span className="ml-1 text-amber-300">
                  {t(
                    "modelSelector.nativeStreamingLatency.cpuWarning",
                    "This mode can lag on CPU.",
                  )}
                </span>
              )}
          </div>
        </div>
      )}

      <details className="group rounded-lg border border-(--line,#3d3d3d) bg-(--well,#141414) overflow-hidden">
        <summary className="flex cursor-pointer list-none items-center justify-between gap-3 px-3 py-2.5 text-xs text-(--ink-2,#d6d6d6) hover:bg-white/5 [&::-webkit-details-marker]:hidden">
          <span>{copy.summary}</span>
          <span className="flex items-center gap-2 text-(--ink-4,#8a8a8a)">
            <span>
              {metadata.languageCount > 0
                ? formatLanguageCount(metadata.languageCount, i18n.language)
                : copy.languageUnknown}
            </span>
            <ChevronDown className="h-4 w-4 transition-transform group-open:rotate-180" />
          </span>
        </summary>

        <div className="space-y-3 border-t border-(--line,#3d3d3d) px-3 py-3">
          <div className="grid gap-2 sm:grid-cols-2">
            {metadata.rows.map((row) => (
              <div
                key={row.label}
                className="rounded-md border border-(--line-faint,#2b2b2b) bg-black/20 p-2.5"
              >
                <p className="text-[11px] multi:text-xs uppercase tracking-wide text-(--ink-4,#7f7f7f) multi:normal-case multi:tracking-[inherit]">
                  {row.label}
                </p>
                <p className="mt-1 text-xs text-(--ink,#f0f0f0)">{row.value}</p>
              </div>
            ))}
          </div>

          {metadata.languages.length > 0 && (
            <div className="space-y-2">
              <p className="text-[11px] multi:text-xs uppercase tracking-wide text-(--ink-4,#7f7f7f) multi:normal-case multi:tracking-[inherit]">
                {copy.languages}
              </p>
              <div className="flex flex-wrap gap-2">
                {metadata.languages.map((language) => (
                  <span
                    key={language}
                    className="rounded-full border border-(--line-faint,#2f2f2f) bg-(--panel,#1b1b1b) px-2.5 py-1 text-[11px] text-(--ink-2,#d8d8d8)"
                  >
                    {language}
                  </span>
                ))}
              </div>
            </div>
          )}
        </div>
      </details>
    </div>
  );
};
