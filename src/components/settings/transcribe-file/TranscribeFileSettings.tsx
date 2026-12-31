import { useWebviewBusy } from "@/hooks/useWebviewBusy";
import React, {
  useState,
  useRef,
  useEffect,
  useMemo,
  useCallback,
} from "react";
import { useTranslation } from "react-i18next";
import {
  FileAudio,
  Copy,
  Check,
  Trash2,
  FileText,
  Loader2,
} from "lucide-react";
import { confirm, open } from "@tauri-apps/plugin-dialog";
import { convertFileSrc, invoke } from "@tauri-apps/api/core";
import { getCurrentWebviewWindow } from "@tauri-apps/api/webviewWindow";
import { stat } from "@tauri-apps/plugin-fs";
import {
  commands,
  DeepgramFileTranscriptionOptions,
  ModelInfo,
  SonioxFileTranscriptionOptions,
} from "@/bindings";
import { useSettings } from "@/hooks/useSettings";
import { useWindowState } from "@/hooks/useWindowState";
import { SettingsGroup } from "@/components/ui/SettingsGroup";
import { Alert } from "@/components/ui/Alert";
import { Button } from "@/components/ui/Button";
import { TextFileActions } from "@/components/ui/TextFileActions";
import { AudioPlayer } from "@/components/ui/AudioPlayer";
import { ConfirmationModal } from "@/components/ui/ConfirmationModal";
import { NameSortedDropdown } from "@/components/ui/NameSortedDropdown";
import { InfoTooltip } from "@/components/ui/InfoTooltip";
import { SttModelSelector } from "@/components/settings/SttModelSelector";
import {
  useTranscribeFileStore,
  type FileTranscriptionRequest,
  type SelectedFile,
} from "@/stores/transcribeFileStore";
import { useNavigationStore } from "@/stores/navigationStore";
import { useTranscribeBatchStore } from "@/stores/transcribeBatchStore";
import {
  parseAndNormalizeSonioxLanguageHints,
  SONIOX_LANGUAGE_HINTS_MAX_COUNT,
} from "@/lib/constants/sonioxLanguages";
import {
  GEMINI_LOCALES,
  geminiFileLimitSeconds,
  validateGeminiCompatibility,
  type GeminiTranscriptionMode,
} from "@/lib/gemini/geminiConfig";
import {
  GEMINI_VOCABULARY_FILE_EXTENSIONS,
  parseGeminiVocabulary,
  validateGeminiVocabularyFile,
} from "@/lib/gemini/vocabulary";
import {
  globalSttSelection,
  isLlmSttSelection,
  sttSupports,
  sttSelectionKey,
  type SttModelSelection,
} from "@/lib/sttModelSelection";
import { getGeminiLlmModel } from "@/lib/remoteApiModels";
import { navigateToSettingsAnchor } from "@/lib/anchorNavigation";
import { CommittedNumberInput } from "../text-to-speech/CommittedNumberInput";
import { FileDropZone } from "./FileDropZone";
import { TranscribeFileBatchQueue } from "./TranscribeFileBatchQueue";
import { isSupportedAudioPath, shouldQueueIncomingAudio, supportedExtensions, takeIncomingAudio } from "./incomingAudio";

const DEEPGRAM_MAX_FILE_DURATION_SECONDS = 10 * 60;
const SONIOX_MAX_FILE_DURATION_SECONDS = 300 * 60;
const ASTRA_MAX_FILE_DURATION_SECONDS = 19 * 60 + 30;
const GEMINI_LLM_MAX_FILE_DURATION_SECONDS = 7 * 60;
const GOOGLE_INLINE_REQUEST_LIMIT_BYTES = 20_000_000;
const GOOGLE_INLINE_REQUEST_OPTIONS_RESERVE_BYTES = 64 * 1024;
const PREPARED_AUDIO_BYTES_PER_SECOND = 16_000 * 2;
const PREPARED_WAV_HEADER_BYTES = 44;
const GOOGLE_INLINE_PRACTICAL_MAX_AUDIO_SECONDS = Math.floor(
  ((GOOGLE_INLINE_REQUEST_LIMIT_BYTES -
    GOOGLE_INLINE_REQUEST_OPTIONS_RESERVE_BYTES) *
    3) /
    4 /
    PREPARED_AUDIO_BYTES_PER_SECOND -
    PREPARED_WAV_HEADER_BYTES / PREPARED_AUDIO_BYTES_PER_SECOND,
);

const estimateGoogleInlineRequestBytes = (durationSeconds: number): number => {
  const preparedWavBytes =
    Math.ceil(durationSeconds * PREPARED_AUDIO_BYTES_PER_SECOND) +
    PREPARED_WAV_HEADER_BYTES;
  const base64AudioBytes = 4 * Math.ceil(preparedWavBytes / 3);
  return base64AudioBytes + GOOGLE_INLINE_REQUEST_OPTIONS_RESERVE_BYTES;
};

const formatDecimalMegabytes = (bytes: number): string =>
  (bytes / 1_000_000).toFixed(2);

type SpeakerNameSetProfile = {
  id: string;
  name: string;
  speaker_names: string[];
};

type FileTranscriptionRecordingState = {
  isRecording: boolean;
  recordingUsesLocalModel: boolean;
  fileTranscriptionUsesLocalModel: boolean;
  blocksFileTranscription: boolean;
};

type WorkflowStageHeaderProps = {
  id?: string;
  step: number;
  title: string;
};

const WorkflowStageHeader: React.FC<WorkflowStageHeaderProps> = ({
  id,
  step,
  title,
}) => (
  <div
    id={id}
    tabIndex={id ? -1 : undefined}
    className="flex items-center gap-3 border-t border-white/[0.05] px-4 py-3 first:border-t-0 outline-none"
  >
    <span className="flex h-6 w-6 shrink-0 items-center justify-center rounded-full bg-(--accent,#9b5de5)/20 text-xs font-semibold text-(--accent-soft,#d7b9ff)">
      {step}
    </span>
    <h3 className="text-sm font-semibold text-(--ink,#f5f5f5)">{title}</h3>
  </div>
);

const formatAudioDurationClock = (
  seconds: number | null | undefined,
): string => {
  if (seconds == null || !Number.isFinite(seconds) || seconds < 0) {
    return "";
  }

  const rounded = Math.round(seconds);
  const hours = Math.floor(rounded / 3600);
  const minutes = Math.floor((rounded % 3600) / 60);
  const remainingSeconds = rounded % 60;

  if (hours > 0) {
    return `${hours}:${String(minutes).padStart(2, "0")}:${String(
      remainingSeconds,
    ).padStart(2, "0")}`;
  }

  return `${minutes}:${String(remainingSeconds).padStart(2, "0")}`;
};

const formatAudioDurationWithUnits = (
  seconds: number | null | undefined,
  locale: string,
): string => {
  if (seconds == null || !Number.isFinite(seconds) || seconds < 0) {
    return "";
  }

  const rounded = Math.round(seconds);
  const hours = Math.floor(rounded / 3600);
  const minutes = Math.floor((rounded % 3600) / 60);
  const remainingSeconds = rounded % 60;

  const formatUnit = (value: number, unit: "hour" | "minute" | "second") =>
    new Intl.NumberFormat(locale, {
      style: "unit",
      unit,
      unitDisplay: "short",
    }).format(value);

  if (hours > 0) {
    return [
      formatUnit(hours, "hour"),
      formatUnit(minutes, "minute"),
      formatUnit(remainingSeconds, "second"),
    ].join(" ");
  }

  return [
    formatUnit(minutes, "minute"),
    formatUnit(remainingSeconds, "second"),
  ].join(" ");
};

const formatSecondsWithUnit = (seconds: number, locale: string): string =>
  new Intl.NumberFormat(locale, {
    style: "unit",
    unit: "second",
    unitDisplay: "short",
    minimumFractionDigits: 1,
    maximumFractionDigits: 1,
  }).format(seconds);

const formatChunkTraceTime = (seconds: number): string => {
  const safeSeconds = Math.max(0, seconds);
  const minutes = Math.floor(safeSeconds / 60);
  const remainingSeconds = safeSeconds - minutes * 60;
  return `${String(minutes).padStart(2, "0")}:${remainingSeconds
    .toFixed(2)
    .padStart(5, "0")}`;
};

/** `null` means the browser cannot decode this file, so it gets no preview. */
const loadPreviewMetadata = async (
  audioUrl: string,
): Promise<{ duration: number | null } | null> =>
  new Promise((resolve) => {
    const audio = document.createElement("audio");
    let settled = false;

    const finish = (metadata: { duration: number | null } | null) => {
      if (settled) {
        return;
      }
      settled = true;
      audio.removeAttribute("src");
      audio.load();
      resolve(metadata);
    };

    // A slow load is not a decoding failure: keep the player.
    const timeoutId = window.setTimeout(() => finish({ duration: null }), 5000);
    const cleanupAndFinish = (metadata: { duration: number | null } | null) => {
      window.clearTimeout(timeoutId);
      finish(metadata);
    };

    audio.preload = "metadata";
    audio.onloadedmetadata = () => {
      const duration = Number.isFinite(audio.duration) ? audio.duration : null;
      cleanupAndFinish({ duration: duration && duration > 0 ? duration : null });
    };
    audio.onerror = () => cleanupAndFinish(null);
    audio.src = audioUrl;
  });

const cleanupPreparedPreviewAsset = async (
  selectedFile: Pick<SelectedFile, "previewAssetPath"> | null,
) => {
  if (!selectedFile?.previewAssetPath) {
    return;
  }

  try {
    await invoke("delete_transcribe_file_asset", {
      stagedPath: selectedFile.previewAssetPath,
    });
  } catch (error) {
    console.error("Failed to delete staged preview asset:", error);
  }
};

const buildSelectedFile = async (path: string): Promise<SelectedFile> => {
  const name = path.split(/[/\\]/).pop() ?? "unknown";

  let fileSize = 0;
  try {
    const fileInfo = await stat(path);
    fileSize = fileInfo.size;
  } catch (e) {
    console.error("Failed to get file size:", e);
  }

  let previewAssetPath: string | null = null;
  let audioUrl: string | null = null;
  let durationSeconds: number | null = null;

  try {
    previewAssetPath = await invoke<string>("prepare_transcribe_file_asset", {
      sourcePath: path,
    });
    const assetUrl = convertFileSrc(previewAssetPath, "asset");
    const metadata = await loadPreviewMetadata(assetUrl);
    audioUrl = metadata ? assetUrl : null;
    durationSeconds = metadata?.duration ?? null;
    if (!metadata) {
      await cleanupPreparedPreviewAsset({ previewAssetPath });
      previewAssetPath = null;
    }
  } catch (error) {
    console.error("Failed to prepare audio preview asset:", error);
  }

  return {
    path,
    name,
    size: fileSize,
    audioUrl,
    previewAssetPath,
    durationSeconds,
  };
};

const openCustomWordsSettings = () => {
  navigateToSettingsAnchor({
    activateSection: () =>
      useNavigationStore.getState().setSection("textReplacement"),
    targetId: "custom-words-settings",
    updateHash: false,
  });
};

export const TranscribeFileSettings: React.FC = () => {
  const { t, i18n } = useTranslation();
  const { settings, refreshSettings, updateSetting } = useSettings();

  const {
    selectedFile,
    outputMode,
    outputFormat,
    customWordsEnabledOverride,
    transcriptionResult,
    transcriptionRunId,
    savedFilePath,
    saveError,
    transcriptionPhase,
    transcriptionRequest,
    isTranscriptionCommandPending,
    isCancellationCommandPending,
    cancelRequestedAt,
    infoMessage: transcriptionInfoMessage,
    infoMessageKey,
    chunkingTrace,
    fileRetryRequest,
    error,
    speakerArtifactPath,
    speakerProvider,
    speakerCards,
    isReapplyingSpeakerNames,
    setSelectedFile,
    setOutputMode,
    setOutputFormat,
    setCustomWordsEnabledOverride,
    setTranscriptionResult,
    setError,
    startTranscription,
    cancelTranscription,
    clearSpeakerSession: clearSpeakerSessionStore,
    updateSpeakerCardName,
    applySpeakerCardNames,
    setIsReapplyingSpeakerNames,
    activateModelUiConfig,
    activeModelKey,
  } = useTranscribeFileStore();
  const batchRunning = useTranscribeBatchStore((state) => state.running);
  const [batchNotice, setBatchNotice] = useState<string | null>(null);
  const isTranscribing = transcriptionPhase === "transcribing";
  const isCancellingTranscription = transcriptionPhase === "cancelling";
  const infoMessage =
    transcriptionPhase === "cancelled" && infoMessageKey
      ? t(infoMessageKey)
      : transcriptionInfoMessage;
  const [isRecording, setIsRecording] = useState(false);
  const [copied, setCopied] = useState(false);
  const [savingToHistory, setSavingToHistory] = useWindowState("transcribe-file-history-saving", false);
  const [historySaveError, setHistorySaveError] = useWindowState<{ path: string; text: string; runId: number; message: string } | null>("transcribe-file-history-error", null);
  const [historySavedResult, setHistorySavedResult] = useWindowState<{ path: string; text: string; runId: number } | null>("transcribe-file-history-saved", null);
  const [isDragOver, setIsDragOver] = useState(false);
  const [pendingFileReceives, setPendingFileReceives] = useState(0);
  const [isPreparingFile, setIsPreparingFile] = useState(false);
  const [availableModels, setAvailableModels] = useState<ModelInfo[]>([]);
  const [sonioxLanguageHintsInput, setSonioxLanguageHintsInput] = useState("");
  const [sonioxEnableSpeakerDiarization, setSonioxEnableSpeakerDiarization] =
    useState(true);
  const [
    sonioxEnableLanguageIdentification,
    setSonioxEnableLanguageIdentification,
  ] = useState(true);
  const [deepgramFileDiarize, setDeepgramFileDiarize] = useState(false);
  const [deepgramFileMultichannel, setDeepgramFileMultichannel] =
    useState(false);
  const [selectedSpeakerNameProfileId, setSelectedSpeakerNameProfileId] =
    useState<string | null>(null);
  const [speakerNameProfileDraftName, setSpeakerNameProfileDraftName] =
    useState("");
  const [isSavingSpeakerNameProfile, setIsSavingSpeakerNameProfile] =
    useState(false);
  const [showDurationLimitWarningDialog, setShowDurationLimitWarningDialog] =
    useState(false);
  const [cancelElapsedSeconds, setCancelElapsedSeconds] = useState(0);
  const [
    recordingBlocksFileTranscription,
    setRecordingBlocksFileTranscription,
  ] = useState(false);
  const [geminiVocabularyDraft, setGeminiVocabularyDraft] = useState("");
  const parsedSonioxLanguageHintsInput = useMemo(
    () => parseAndNormalizeSonioxLanguageHints(sonioxLanguageHintsInput),
    [sonioxLanguageHintsInput],
  );
  const sonioxLanguageHintsOverLimit =
    parsedSonioxLanguageHintsInput.normalized.length >
    SONIOX_LANGUAGE_HINTS_MAX_COUNT;

  const selectedFileRef = useRef<SelectedFile | null>(selectedFile);
  const fileSelectionGenerationRef = useRef(0);
  // Synchronous twin of isPreparingFile for clicks that land before a render.
  const isPreparingFileRef = useRef(false);
  const speakerReapplyGenerationRef = useRef(0);
  const fileSelection = ((settings as any)?.file_transcription_model_selection ??
    globalSttSelection(settings)) as SttModelSelection;
  const fileSelectionKey = sttSelectionKey(fileSelection);
  const fileModelConfig = (settings as any)?.file_transcription_model_configs?.[
    fileSelectionKey
  ];
  const fileProfileSnapshot = fileModelConfig?.profile_snapshot;
  const transcriptionProvider = fileSelection.provider;
  const sonioxModel =
    transcriptionProvider === "remote_soniox"
      ? (fileSelection.model_id ?? "")
      : ((settings as any)?.soniox_model ?? "stt-rt-v6");
  const isSonioxProvider = transcriptionProvider === "remote_soniox";
  const isDeepgramProvider = transcriptionProvider === "remote_deepgram";
  const remoteModelId =
    transcriptionProvider === "remote_openai_compatible"
      ? (fileSelection.model_id ?? "")
      : "";
  const remotePreset =
    transcriptionProvider === "remote_openai_compatible"
      ? (fileSelection.provider_preset ?? "")
      : "";
  const isReson8File =
    transcriptionProvider === "remote_openai_compatible" &&
    remotePreset === "reson8";
  const isElevenLabsFile =
    transcriptionProvider === "remote_openai_compatible" &&
    remotePreset === "elevenlabs";
  // Audio LLMs (Astra, Gemini): plain text only, with a per-model file limit.
  const geminiLlmFile = getGeminiLlmModel(remotePreset, remoteModelId);
  const isLlmSttFile = isLlmSttSelection(fileSelection);
  const llmSttModelName = geminiLlmFile?.name ?? "GPT-6.3 Astra";
  const llmSttMaxFileSeconds = geminiLlmFile
    ? GEMINI_LLM_MAX_FILE_DURATION_SECONDS
    : ASTRA_MAX_FILE_DURATION_SECONDS;
  const llmSttSubtitlesUnsupportedMessage = t(
    "transcribeFile.astra.subtitlesUnsupported",
    "{{model}} returns plain text without timestamps, so SRT/VTT is unavailable. Select Text output.",
    { model: llmSttModelName },
  );
  const reson8SubtitleUnsupportedError =
    isReson8File && (outputFormat === "srt" || outputFormat === "vtt")
      ? t(
          "transcribeFile.reson8.subtitlesUnsupported",
          "Reson8 Rumble-2 does not support SRT/VTT subtitle timestamps in this integration. Select Text output.",
        )
      : isLlmSttFile && (outputFormat === "srt" || outputFormat === "vtt")
        ? llmSttSubtitlesUnsupportedMessage
        : null;
  const isGeminiLiveFileUnsupported =
    transcriptionProvider === "remote_openai_compatible" &&
    [
      "google/gemini-3.5-transcribe-live",
      "gemini-3.5-transcribe-live",
    ].includes(remoteModelId);
  const isGeminiFile =
    transcriptionProvider === "remote_openai_compatible" &&
    ["google/gemini-3.5-transcribe", "gemini-3.5-transcribe"].includes(remoteModelId);
  const isGoogleDirectGeminiFile =
    isGeminiFile &&
    remotePreset === "google" &&
    remoteModelId === "gemini-3.5-transcribe";
  const geminiFileMode = String((settings as any)?.gemini_file_mode ?? "smart") as GeminiTranscriptionMode;
  const geminiFileDiarization = Boolean((settings as any)?.gemini_file_diarization ?? false);
  const fileGeminiLanguage = String(
    fileProfileSnapshot?.gemini_language_code_override ??
      (settings as any)?.gemini_language_code ??
      "auto",
  );
  const fileGeminiVocabulary = (
    fileProfileSnapshot?.gemini_custom_vocabulary_override ??
    (settings as any)?.gemini_custom_vocabulary ??
    []
  ) as string[];
  const persistedGeminiVocabularyDraft = fileGeminiVocabulary.join("\n");
  const parsedGeminiVocabulary = useMemo(
    () => parseGeminiVocabulary(geminiVocabularyDraft),
    [geminiVocabularyDraft],
  );
  const geminiNeedsWordTimestamps = outputFormat === "srt" || outputFormat === "vtt";
  const geminiCompatibilityError = isGeminiFile
    ? validateGeminiCompatibility({
        mode: geminiFileMode,
        wordTimestamps: geminiNeedsWordTimestamps,
        diarization: geminiFileDiarization,
        route: remotePreset,
        hasCustomVocabulary:
          parsedGeminiVocabulary.normalizedTerms.length > 0 ||
          (!parsedGeminiVocabulary.safeToPersist &&
            fileGeminiVocabulary.length > 0),
      })
    : null;
  const geminiDurationLimitSeconds = geminiFileLimitSeconds(
    geminiNeedsWordTimestamps,
    geminiFileDiarization,
  );
  const showLocalChunkingOptions = sttSupports(
    fileSelection,
    "chunking",
    "file",
  );
  const selectedModelSupportsDiarization = sttSupports(
    fileSelection,
    "diarization",
    "file",
  );
  const showRemoteProviderHint = transcriptionProvider !== "local";
  const fileChunkingMode = String(
    (settings as any)?.file_transcription_chunking_mode ?? "auto",
  ) as "auto" | "off" | "custom";
  const fileChunkingMaxMinutesRaw = Number(
    (settings as any)?.file_transcription_chunking_max_minutes ?? 0.5,
  );
  const fileChunkingMaxMinutes = Number.isFinite(fileChunkingMaxMinutesRaw)
    ? Math.min(10, Math.max(0.25, fileChunkingMaxMinutesRaw))
    : 0.5;
  const showSonioxFileOptions = isSonioxProvider;
  const showDeepgramFileOptions = isDeepgramProvider;
  const canReapplySpeakerNames =
    !!transcriptionResult &&
    !!speakerArtifactPath &&
    speakerCards.length > 0 &&
    !savedFilePath;
  const speakerProviderLabel =
    String(speakerProvider) === "deepgram"
      ? "Deepgram"
      : String(speakerProvider) === "soniox"
        ? "Soniox"
        : String(speakerProvider) === "gemini"
          ? "Gemini"
        : null;
  const settingsSonioxLanguageHints = (settings as any)
    ?.file_soniox_language_hints as string[] | undefined;
  const globalSonioxLanguageHints = useMemo(
    () =>
      settingsSonioxLanguageHints ??
      ((settings as any)?.soniox_language_hints as string[] | undefined) ??
      ["en"],
    [settings, settingsSonioxLanguageHints],
  );
  const globalSonioxEnableLanguageIdentification = Boolean(
    (settings as any)?.file_soniox_enable_language_identification ??
      (settings as any)?.soniox_enable_language_identification ??
      true,
  );
  const fileSonioxEnableSpeakerDiarization = Boolean(
    (settings as any)?.file_soniox_enable_speaker_diarization ??
      (settings as any)?.soniox_enable_speaker_diarization ??
      true,
  );
  const savedDeepgramFileDiarize = Boolean(
    (settings as any)?.file_deepgram_diarize ??
      (settings as any)?.deepgram_diarize ??
      false,
  );
  const globalDeepgramFileMultichannel = Boolean(
    (settings as any)?.file_deepgram_multichannel ?? false,
  );

  useEffect(() => {
    selectedFileRef.current = selectedFile;
  }, [selectedFile]);

  useEffect(() => {
    activateModelUiConfig(fileSelectionKey);
  }, [activateModelUiConfig, fileSelectionKey]);

  useEffect(() => {
    setGeminiVocabularyDraft(persistedGeminiVocabularyDraft);
  }, [fileSelectionKey, persistedGeminiVocabularyDraft]);

  const invalidateSpeakerNameReapply = useCallback(() => {
    speakerReapplyGenerationRef.current += 1;
    setIsReapplyingSpeakerNames(false);
  }, [setIsReapplyingSpeakerNames]);

  const clearSpeakerSession = useCallback(() => {
    invalidateSpeakerNameReapply();
    clearSpeakerSessionStore();
  }, [clearSpeakerSessionStore, invalidateSpeakerNameReapply]);

  const updatePreparingFile = useCallback((preparing: boolean) => {
    isPreparingFileRef.current = preparing;
    setIsPreparingFile(preparing);
  }, []);

  const replaceSelectedFile = useCallback(
    async (
      nextFile: SelectedFile | null,
      selectionGeneration: number,
    ): Promise<boolean> => {
      await cancelTranscription();

      if (selectionGeneration !== fileSelectionGenerationRef.current) {
        await cleanupPreparedPreviewAsset(nextFile);
        return false;
      }

      const previousFile = selectedFileRef.current;
      invalidateSpeakerNameReapply();
      selectedFileRef.current = nextFile;
      setSelectedFile(nextFile);

      if (previousFile?.previewAssetPath !== nextFile?.previewAssetPath) {
        void cleanupPreparedPreviewAsset(previousFile);
      }
      return true;
    },
    [
      cancelTranscription,
      invalidateSpeakerNameReapply,
      setSelectedFile,
    ],
  );

  const prepareAndReplaceSelectedFile = useCallback(
    async (path: string): Promise<boolean> => {
      const selectionGeneration = ++fileSelectionGenerationRef.current;
      updatePreparingFile(true);
      try {
        const nextFile = await buildSelectedFile(path);

        if (selectionGeneration !== fileSelectionGenerationRef.current) {
          await cleanupPreparedPreviewAsset(nextFile);
          return false;
        }

        return await replaceSelectedFile(nextFile, selectionGeneration);
      } finally {
        // A newer selection or a clear owns the flag from then on.
        if (selectionGeneration === fileSelectionGenerationRef.current) {
          updatePreparingFile(false);
        }
      }
    },
    [replaceSelectedFile, updatePreparingFile],
  );

  // Same as prepareAndReplaceSelectedFile, but lets the drop zone show that
  // a file is on its way while it is being prepared.
  const receiveSelectedFile = useCallback(
    async (path: string): Promise<boolean> => {
      setPendingFileReceives((count) => count + 1);
      try {
        return await prepareAndReplaceSelectedFile(path);
      } finally {
        setPendingFileReceives((count) => count - 1);
      }
    },
    [prepareAndReplaceSelectedFile],
  );

  const clearSelectedFileState = useCallback(async () => {
    const selectionGeneration = ++fileSelectionGenerationRef.current;
    updatePreparingFile(false);
    const didReplace = await replaceSelectedFile(null, selectionGeneration);
    if (!didReplace) {
      return;
    }
    setShowDurationLimitWarningDialog(false);
    clearSpeakerSession();
  }, [
    clearSpeakerSession,
    replaceSelectedFile,
    updatePreparingFile,
  ]);

  const updateFileChunkingMode = useCallback(
    async (mode: "auto" | "off" | "custom") => {
      await updateSetting(
        "file_transcription_chunking_mode" as any,
        mode as any,
      );
    },
    [updateSetting],
  );

  const updateFileChunkingMaxMinutes = useCallback(
    async (minutes: number) => {
      if (!Number.isFinite(minutes)) {
        return;
      }
      await updateSetting(
        "file_transcription_chunking_max_minutes" as any,
        Math.min(10, Math.max(0.25, minutes)) as any,
      );
    },
    [updateSetting],
  );

  const changeFileModelSelection = useCallback(
    async (selection: SttModelSelection) => {
      await invoke("change_file_transcription_model_selection", { selection });
      await refreshSettings();
    },
    [refreshSettings],
  );

  const changeFileSonioxDiarization = useCallback(
    async (enabled: boolean) => {
      setSonioxEnableSpeakerDiarization(enabled);
      try {
        await invoke("change_file_soniox_speaker_diarization_setting", {
          enabled,
        });
        await refreshSettings();
      } catch (error) {
        setError(String(error));
        await refreshSettings();
      }
    },
    [refreshSettings, setError],
  );

  const changeFileDeepgramDiarization = useCallback(
    async (enabled: boolean) => {
      setDeepgramFileDiarize(enabled);
      try {
        await invoke("change_file_deepgram_diarization_setting", { enabled });
        await refreshSettings();
      } catch (error) {
        setError(String(error));
        await refreshSettings();
      }
    },
    [refreshSettings, setError],
  );

  const changeFileGeminiLanguage = useCallback(
    async (languageCode: string) => {
      try {
        await invoke("change_file_gemini_language_setting", { languageCode });
        await refreshSettings();
      } catch (error) {
        setError(String(error));
      }
    },
    [refreshSettings, setError],
  );

  const persistFileGeminiVocabulary = useCallback(
    async (draft: string) => {
      const result = parseGeminiVocabulary(draft);
      if (!result.safeToPersist) return;
      try {
        await invoke("change_file_gemini_vocabulary_setting", {
          terms: result.normalizedTerms,
        });
        setGeminiVocabularyDraft(result.normalizedTerms.join("\n"));
        await refreshSettings();
      } catch (error) {
        setError(String(error));
      }
    },
    [refreshSettings, setError],
  );

  const persistFileSonioxLanguageHints = useCallback(async () => {
    const parsed = parsedSonioxLanguageHintsInput;
    if (
      parsed.rejected.length > 0 ||
      parsed.normalized.length > SONIOX_LANGUAGE_HINTS_MAX_COUNT
    ) {
      return;
    }
    try {
      await invoke("change_file_soniox_language_hints_setting", {
        languageHints: parsed.normalized,
      });
      await refreshSettings();
    } catch (error) {
      setError(String(error));
    }
  }, [parsedSonioxLanguageHintsInput, refreshSettings, setError]);

  const changeFileSonioxLanguageIdentification = useCallback(
    async (enabled: boolean) => {
      setSonioxEnableLanguageIdentification(enabled);
      try {
        await invoke("change_file_soniox_language_identification_setting", {
          enabled,
        });
        await refreshSettings();
      } catch (error) {
        setError(String(error));
        await refreshSettings();
      }
    },
    [refreshSettings, setError],
  );

  const changeFileDeepgramMultichannel = useCallback(
    async (enabled: boolean) => {
      setDeepgramFileMultichannel(enabled);
      try {
        await invoke("change_file_deepgram_multichannel_setting", { enabled });
        await refreshSettings();
      } catch (error) {
        setError(String(error));
        await refreshSettings();
      }
    },
    [refreshSettings, setError],
  );

  useEffect(() => {
    return () => {
      fileSelectionGenerationRef.current += 1;
      invalidateSpeakerNameReapply();
      // The selected file survives navigation in the store. Its preview asset
      // is released by replaceSelectedFile when that selection is replaced.
    };
  }, [invalidateSpeakerNameReapply]);

  useEffect(() => {
    setSonioxLanguageHintsInput(globalSonioxLanguageHints.join(", "));
    setSonioxEnableSpeakerDiarization(fileSonioxEnableSpeakerDiarization);
    setSonioxEnableLanguageIdentification(
      globalSonioxEnableLanguageIdentification,
    );
  }, [
    globalSonioxEnableLanguageIdentification,
    fileSonioxEnableSpeakerDiarization,
    globalSonioxLanguageHints,
  ]);

  useEffect(() => {
    setDeepgramFileDiarize(savedDeepgramFileDiarize);
    setDeepgramFileMultichannel(globalDeepgramFileMultichannel);
  }, [savedDeepgramFileDiarize, globalDeepgramFileMultichannel]);

  useEffect(() => {
    if (cancelRequestedAt == null || transcriptionPhase !== "cancelling") {
      setCancelElapsedSeconds(0);
      return;
    }

    const updateElapsed = () => {
      setCancelElapsedSeconds(
        Math.max(0, Math.floor((Date.now() - cancelRequestedAt) / 1000)),
      );
    };

    updateElapsed();
    const interval = window.setInterval(updateElapsed, 1000);
    return () => window.clearInterval(interval);
  }, [cancelRequestedAt, transcriptionPhase]);

  // Check active recording state and whether it actually blocks file transcription.
  useEffect(() => {
    const checkRecording = async () => {
      try {
        const state = await invoke<FileTranscriptionRecordingState>(
          "get_file_transcription_recording_state",
          { modelOverride: null },
        );
        setIsRecording(Boolean(state.isRecording));
        setRecordingBlocksFileTranscription(
          Boolean(state.blocksFileTranscription),
        );
      } catch (e) {
        try {
          const isRec = await commands.isRecording();
          setIsRecording(isRec);
          setRecordingBlocksFileTranscription(
            isRec && transcriptionProvider === "local",
          );
        } catch {
          // Ignore errors
        }
      }
    };

    checkRecording();
    const interval = setInterval(checkRecording, 500);
    return () => clearInterval(interval);
  }, [fileSelectionKey, transcriptionProvider]);

  // Fetch available models on mount
  useEffect(() => {
    commands.getAvailableModels().then((result) => {
      if (result.status === "ok") {
        setAvailableModels(result.data);
      }
    });
  }, []);

  const fileSettingsInitializedRef = useRef(false);
  const [fileSettingsReady, setFileSettingsReady] = useState(false);
  useEffect(() => {
    if (!settings || fileSettingsInitializedRef.current) return;
    fileSettingsInitializedRef.current = true;
    void invoke("initialize_file_transcription_model_settings")
      .then(() => refreshSettings())
      .then(() => setFileSettingsReady(true))
      .catch((initializationError) => setError(String(initializationError)));
  }, [refreshSettings, setError, settings]);
  const savedSpeakerNameProfiles = useMemo<SpeakerNameSetProfile[]>(
    () =>
      (settings?.diarization_speaker_name_profiles ?? []).map((profile) => ({
        id: String(profile.id ?? ""),
        name: String(profile.name ?? ""),
        speaker_names: Array.isArray(profile.speaker_names)
          ? profile.speaker_names.map((speakerName) =>
              String(speakerName ?? ""),
            )
          : [],
      })),
    [settings],
  );
  const selectedSpeakerNameProfile = useMemo(
    () =>
      savedSpeakerNameProfiles.find(
        (profile) => profile.id === selectedSpeakerNameProfileId,
      ) ?? null,
    [savedSpeakerNameProfiles, selectedSpeakerNameProfileId],
  );
  useWebviewBusy(pendingFileReceives > 0 || isSavingSpeakerNameProfile ||
    (!!speakerNameProfileDraftName && speakerNameProfileDraftName !== selectedSpeakerNameProfile?.name));
  const speakerNameProfileOptions = useMemo(
    () =>
      savedSpeakerNameProfiles.map((profile) => ({
        value: profile.id,
        label: profile.name,
      })),
    [savedSpeakerNameProfiles],
  );
  const currentSpeakerNamesForProfile = useMemo(
    () => speakerCards.map((card) => card.name.trim()),
    [speakerCards],
  );
  const canPersistSpeakerNameProfile =
    speakerCards.length > 0 &&
    speakerNameProfileDraftName.trim().length > 0 &&
    currentSpeakerNamesForProfile.some((speakerName) => speakerName.length > 0);
  const canApplySpeakerNameProfile =
    !!selectedSpeakerNameProfile && speakerCards.length > 0;
  const canUpdateSpeakerNameProfile =
    !!selectedSpeakerNameProfile && canPersistSpeakerNameProfile;
  const selectedFileDurationSeconds = selectedFile?.durationSeconds ?? null;
  const selectedFileExceedsDeepgramLimit =
    showDeepgramFileOptions &&
    selectedFileDurationSeconds != null &&
    selectedFileDurationSeconds > DEEPGRAM_MAX_FILE_DURATION_SECONDS;
  const selectedFileExceedsSonioxLimit =
    showSonioxFileOptions &&
    selectedFileDurationSeconds != null &&
    selectedFileDurationSeconds > SONIOX_MAX_FILE_DURATION_SECONDS;
  const selectedFileExceedsGeminiLimit =
    isGeminiFile &&
    !isGoogleDirectGeminiFile &&
    selectedFileDurationSeconds != null &&
    selectedFileDurationSeconds > geminiDurationLimitSeconds;
  const selectedFileExceedsLlmSttLimit =
    isLlmSttFile &&
    selectedFileDurationSeconds != null &&
    selectedFileDurationSeconds > llmSttMaxFileSeconds;
  const selectedGoogleInlineRequestBytes =
    isGoogleDirectGeminiFile && selectedFileDurationSeconds != null
      ? estimateGoogleInlineRequestBytes(selectedFileDurationSeconds)
      : null;
  const selectedFileExceedsGoogleInlineLimit =
    selectedGoogleInlineRequestBytes != null &&
    selectedGoogleInlineRequestBytes >=
      GOOGLE_INLINE_REQUEST_LIMIT_BYTES;
  const googleInlineLimitExceededMessage = t(
    "transcribeFile.gemini.googleInlineLimitExceeded",
    "The prepared JSON request is estimated at {{estimatedSize}} MB, but Google Direct requires the complete inline request to remain under {{limitSize}} MB. The file will not be sent.",
    {
      estimatedSize:
        selectedGoogleInlineRequestBytes == null
          ? "—"
          : formatDecimalMegabytes(selectedGoogleInlineRequestBytes),
      limitSize: formatDecimalMegabytes(GOOGLE_INLINE_REQUEST_LIMIT_BYTES),
    },
  );
  const selectedFileHasUnknownRemoteDuration =
    (showDeepgramFileOptions || showSonioxFileOptions || isGeminiFile) &&
    selectedFileDurationSeconds == null;
  const selectedFileDurationWarning = selectedFileHasUnknownRemoteDuration
    ? t("transcribeFile.durationUnknownWarning")
    : selectedFileExceedsLlmSttLimit
      ? t("transcribeFile.astra.durationLimitExceeded", "This file is {{duration}} long. The {{model}} limit is {{limit}}. The file will not be sent.", {
          model: llmSttModelName,
          duration: formatAudioDurationWithUnits(selectedFileDurationSeconds, i18n.language),
          limit: formatAudioDurationWithUnits(llmSttMaxFileSeconds, i18n.language),
        })
    : selectedFileExceedsGeminiLimit
      ? t("transcribeFile.gemini.durationLimitExceeded", "The selected audio is {{duration}}, exceeding the {{limit}} Gemini limit for {{reason}}. The file will not be sent.", {
          duration: formatAudioDurationWithUnits(selectedFileDurationSeconds, i18n.language),
          limit: formatAudioDurationWithUnits(geminiDurationLimitSeconds, i18n.language),
          reason: geminiNeedsWordTimestamps && geminiFileDiarization
            ? t("transcribeFile.gemini.limitReasons.timestampsAndDiarization", "word timestamps and speaker diarization")
            : geminiNeedsWordTimestamps
              ? t("transcribeFile.gemini.limitReasons.timestamps", "word timestamps required by SRT/VTT")
              : geminiFileDiarization
                ? t("transcribeFile.gemini.limitReasons.diarization", "speaker diarization")
                : t("transcribeFile.gemini.limitReasons.standard", "standard transcription"),
        })
      : selectedFileExceedsDeepgramLimit
      ? t("transcribeFile.deepgram.durationLimitExceeded", {
          duration: formatAudioDurationWithUnits(selectedFileDurationSeconds, i18n.language),
          limit: formatAudioDurationWithUnits(
            DEEPGRAM_MAX_FILE_DURATION_SECONDS,
            i18n.language,
          ),
        })
      : selectedFileExceedsSonioxLimit
        ? t("transcribeFile.soniox.durationLimitExceeded", {
            duration: formatAudioDurationWithUnits(selectedFileDurationSeconds, i18n.language),
            limit: formatAudioDurationWithUnits(
              SONIOX_MAX_FILE_DURATION_SECONDS,
              i18n.language,
            ),
          })
        : null;
  const durationLimitWarningProvider = selectedFileExceedsDeepgramLimit
    ? "Deepgram"
    : selectedFileExceedsGeminiLimit
      ? "Gemini"
      : selectedFileExceedsSonioxLimit
      ? "Soniox"
      : showDeepgramFileOptions
        ? "Deepgram"
      : showSonioxFileOptions
      ? "Soniox"
      : isGeminiFile
        ? "Gemini"
      : null;
  const canTranscribe =
    !batchRunning &&
    !isPreparingFile &&
    !isTranscribing &&
    !isTranscriptionCommandPending &&
    !isCancellationCommandPending &&
    !recordingBlocksFileTranscription &&
    !isGeminiLiveFileUnsupported &&
    !reson8SubtitleUnsupportedError &&
    !selectedFileExceedsGeminiLimit &&
    !selectedFileExceedsLlmSttLimit &&
    !selectedFileExceedsGoogleInlineLimit &&
    !geminiCompatibilityError &&
    !(isGeminiFile && !parsedGeminiVocabulary.safeToPersist);
  const isFinalizingCancelledTranscription =
    transcriptionPhase === "cancelling";
  const activeFileTranscriptionModelId = fileSelection.model_id;
  const activeFileTranscriptionModel = availableModels.find(
    (model) => model.id === activeFileTranscriptionModelId,
  );
  const cancelWaitModelLabel =
    transcriptionRequest?.modelLabel ||
    activeFileTranscriptionModel?.name ||
    activeFileTranscriptionModelId ||
    t("transcribeFile.localModelLabel", "Local model");
  const cancelWaitCopy = t(
    "transcribeFile.cancelWait.localModel",
    "{{model}} is finishing the current chunk before the backend can fully stop.",
    { model: cancelWaitModelLabel },
  );

  useEffect(() => {
    if (!selectedSpeakerNameProfileId) {
      return;
    }

    if (
      !savedSpeakerNameProfiles.some(
        (profile) => profile.id === selectedSpeakerNameProfileId,
      )
    ) {
      setSelectedSpeakerNameProfileId(null);
      setSpeakerNameProfileDraftName("");
    }
  }, [savedSpeakerNameProfiles, selectedSpeakerNameProfileId]);

  useEffect(() => {
    if (selectedSpeakerNameProfile) {
      setSpeakerNameProfileDraftName(selectedSpeakerNameProfile.name);
    }
  }, [selectedSpeakerNameProfile]);

  const buildSpeakerNameProfileNames = () => {
    const normalized = speakerCards.map((card) => card.name.trim());
    let lastNonEmptyIndex = normalized.length - 1;

    while (lastNonEmptyIndex >= 0 && !normalized[lastNonEmptyIndex]) {
      lastNonEmptyIndex -= 1;
    }

    return normalized.slice(0, lastNonEmptyIndex + 1);
  };

  const persistSpeakerNameProfiles = async (
    nextProfiles: SpeakerNameSetProfile[],
  ) => {
    const result = await commands.changeDiarizationSpeakerNameProfilesSetting(
      nextProfiles.map((profile) => ({
        id: profile.id,
        name: profile.name.trim(),
        speaker_names: profile.speaker_names,
      })),
    );
    if (result.status === "error") {
      throw new Error(result.error);
    }
    await refreshSettings();
  };

  const handleApplySpeakerNameProfile = () => {
    if (!selectedSpeakerNameProfile) {
      return;
    }

    applySpeakerCardNames(selectedSpeakerNameProfile.speaker_names);
  };

  const handleSaveSpeakerNameProfile = async () => {
    if (!canPersistSpeakerNameProfile) {
      return;
    }

    setIsSavingSpeakerNameProfile(true);
    setError(null);

    try {
      const nextProfile: SpeakerNameSetProfile = {
        id: `speaker_names_${Date.now()}_${Math.random()
          .toString(36)
          .slice(2, 8)}`,
        name: speakerNameProfileDraftName.trim(),
        speaker_names: buildSpeakerNameProfileNames(),
      };

      await persistSpeakerNameProfiles([
        ...savedSpeakerNameProfiles,
        nextProfile,
      ]);
      setSelectedSpeakerNameProfileId(nextProfile.id);
      setSpeakerNameProfileDraftName(nextProfile.name);
    } catch (error) {
      setError(String(error));
    } finally {
      setIsSavingSpeakerNameProfile(false);
    }
  };

  const handleUpdateSpeakerNameProfile = async () => {
    if (!selectedSpeakerNameProfile || !canPersistSpeakerNameProfile) {
      return;
    }

    setIsSavingSpeakerNameProfile(true);
    setError(null);

    try {
      const updatedProfile: SpeakerNameSetProfile = {
        ...selectedSpeakerNameProfile,
        name: speakerNameProfileDraftName.trim(),
        speaker_names: buildSpeakerNameProfileNames(),
      };

      await persistSpeakerNameProfiles(
        savedSpeakerNameProfiles.map((profile) =>
          profile.id === updatedProfile.id ? updatedProfile : profile,
        ),
      );
      setSpeakerNameProfileDraftName(updatedProfile.name);
    } catch (error) {
      setError(String(error));
    } finally {
      setIsSavingSpeakerNameProfile(false);
    }
  };

  const handleDeleteSpeakerNameProfile = async () => {
    if (!selectedSpeakerNameProfile) {
      return;
    }

    const confirmed = await confirm(
      t("transcribeFile.speakerNames.profileDeleteConfirm", {
        name: selectedSpeakerNameProfile.name,
      }),
    );
    if (!confirmed) {
      return;
    }

    setIsSavingSpeakerNameProfile(true);
    setError(null);

    try {
      await persistSpeakerNameProfiles(
        savedSpeakerNameProfiles.filter(
          (profile) => profile.id !== selectedSpeakerNameProfile.id,
        ),
      );
      setSelectedSpeakerNameProfileId(null);
      setSpeakerNameProfileDraftName("");
    } catch (error) {
      setError(String(error));
    } finally {
      setIsSavingSpeakerNameProfile(false);
    }
  };

  // Handle file selection via Tauri dialog
  const handleSelectFile = async () => {
    try {
      const result = await open({
        multiple: false,
        filters: [
          {
            name: t("transcribeFile.batch.audioFiles"),
            extensions: supportedExtensions,
          },
        ],
      });

      if (result) {
        const path = result as string;
        const didReplace = await receiveSelectedFile(path);
        if (!didReplace) {
          return;
        }
        setShowDurationLimitWarningDialog(false);
        clearSpeakerSession();
      }
    } catch (err) {
      console.error("Failed to open file dialog:", err);
      setError(String(err));
    }
  };

  // Transcribe the selected file
  const handleTranscribe = async () => {
    if (!selectedFile || !canTranscribe || isPreparingFileRef.current) return;
    if (isGeminiLiveFileUnsupported) return;
    if (reson8SubtitleUnsupportedError) {
      setError(reson8SubtitleUnsupportedError);
      return;
    }
    if (selectedFileExceedsGoogleInlineLimit) {
      setError(googleInlineLimitExceededMessage);
      return;
    }
    if (selectedFileDurationWarning) {
      setError(null);
      setShowDurationLimitWarningDialog(true);
      return;
    }
    await runTranscription();
  };

  const buildFileTranscriptionRequestFor = useCallback((filePath: string): FileTranscriptionRequest | null => {
    let sonioxOptionsOverride: SonioxFileTranscriptionOptions | null = null;
    if (showSonioxFileOptions) {
      const parsedHints = parsedSonioxLanguageHintsInput;
      if (parsedHints.normalized.length > SONIOX_LANGUAGE_HINTS_MAX_COUNT) {
        setError(
          t("transcribeFile.soniox.tooManyHints", {
            count: parsedHints.normalized.length,
            limit: SONIOX_LANGUAGE_HINTS_MAX_COUNT,
          }),
        );
        return null;
      }
      if (parsedHints.rejected.length > 0) {
        setError(
          t("transcribeFile.soniox.invalidHints", {
            hints: parsedHints.rejected.join(", "),
          }),
        );
        return null;
      }

      sonioxOptionsOverride = {
        languageHints:
          parsedHints.normalized.length > 0 ? parsedHints.normalized : null,
        enableSpeakerDiarization: sonioxEnableSpeakerDiarization,
        enableLanguageIdentification: sonioxEnableLanguageIdentification,
      };
    }

    let deepgramOptionsOverride: DeepgramFileTranscriptionOptions | null = null;
    if (showDeepgramFileOptions) {
      deepgramOptionsOverride = {
        diarize: deepgramFileDiarize,
        multichannel: deepgramFileMultichannel,
      };
    }

    return {
      filePath,
      profileId: null,
      saveToFile: outputMode === "file",
      outputFormat,
      modelOverride: null,
      modelLabel: activeFileTranscriptionModel?.name || activeFileTranscriptionModelId || null,
      customWordsEnabledOverride,
      sonioxOptionsOverride,
      deepgramOptionsOverride,
      retryableRemoteApi:
        transcriptionProvider === "remote_openai_compatible",
    };
  }, [
    showSonioxFileOptions, parsedSonioxLanguageHintsInput, sonioxEnableSpeakerDiarization,
    sonioxEnableLanguageIdentification, showDeepgramFileOptions, deepgramFileDiarize,
    deepgramFileMultichannel, outputMode, outputFormat, activeFileTranscriptionModel?.name,
    activeFileTranscriptionModelId, customWordsEnabledOverride, transcriptionProvider, setError, t,
  ]);

  const buildFileTranscriptionRequest = () =>
    selectedFile ? buildFileTranscriptionRequestFor(selectedFile.path) : null;

  const batchDisabledReason = isGeminiLiveFileUnsupported
    ? t("transcribeFile.liveModelUnsupported")
    : reson8SubtitleUnsupportedError ??
      geminiCompatibilityError ??
      (isGeminiFile && !parsedGeminiVocabulary.safeToPersist
        ? (parsedGeminiVocabulary.errors[0]?.message ?? null)
        : null);
  const addBatchFiles = useCallback((paths: string[]) => {
    if (batchDisabledReason) {
      setError(batchDisabledReason);
      return;
    }
    const supported = paths.filter(isSupportedAudioPath);
    const requests: FileTranscriptionRequest[] = [];
    for (const path of supported) {
      const request = buildFileTranscriptionRequestFor(path);
      if (!request) return;
      requests.push(request);
    }
    const added = useTranscribeBatchStore.getState().addFiles(requests);
    const skipped = paths.length - supported.length;
    setBatchNotice([
      added > 0
        ? t("transcribeFile.batch.added", { count: added })
        : t("transcribeFile.batch.nothingNew"),
      ...(skipped > 0 ? [t("transcribeFile.batch.unsupportedSkipped", { count: skipped })] : []),
    ].join(" "));
  }, [batchDisabledReason, buildFileTranscriptionRequestFor, setError, t]);

  useEffect(() => {
    if (!settings || !fileSettingsReady || activeModelKey !== fileSelectionKey) return;
    const paths = takeIncomingAudio();
    if (!paths.length) return;
    const fileState = useTranscribeFileStore.getState();
    if (shouldQueueIncomingAudio(paths.length, Boolean(fileState.selectedFile), fileState.transcriptionPhase, useTranscribeBatchStore.getState().running)) {
      addBatchFiles(paths);
      return;
    }
    void receiveSelectedFile(paths[0]).then((didReplace) => {
      if (didReplace) {
        setShowDurationLimitWarningDialog(false);
        clearSpeakerSession();
      }
    }).catch((error) => setError(String(error)));
  }, [settings, fileSettingsReady, activeModelKey, fileSelectionKey, addBatchFiles, receiveSelectedFile, clearSpeakerSession, setError]);

  // Listen for Tauri file drop events
  useEffect(() => {
    const appWindow = getCurrentWebviewWindow();

    const unlistenDrop = appWindow.onDragDropEvent(async (event) => {
      if (event.payload.type === "over") {
        setIsDragOver(true);
      } else if (event.payload.type === "leave") {
        setIsDragOver(false);
      } else if (event.payload.type === "drop") {
        setIsDragOver(false);
        const paths = event.payload.paths;
        if (paths && paths.length > 0) {
          if (paths.length > 1 || useTranscribeBatchStore.getState().running) {
            addBatchFiles(paths);
            return;
          }
          const filePath = paths[0];
          const extension = filePath.split(".").pop()?.toLowerCase() ?? "";

          if (!isSupportedAudioPath(filePath)) {
            setError(
              t("transcribeFile.unsupportedFormat", {
                format: extension,
                supported: supportedExtensions.join(", "),
              }),
            );
            return;
          }

          const didReplace = await receiveSelectedFile(filePath);
          if (!didReplace) {
            return;
          }
          setShowDurationLimitWarningDialog(false);
          clearSpeakerSession();
        }
      }
    });

    return () => {
      unlistenDrop.then((fn) => fn());
    };
  }, [
    addBatchFiles,
    clearSpeakerSession,
    receiveSelectedFile,
    setError,
    t,
  ]);

  const runTranscription = async (
    request = buildFileTranscriptionRequest(),
  ) => {
    if (isGeminiLiveFileUnsupported) {
      return;
    }
    if (selectedFileExceedsGoogleInlineLimit) {
      setError(googleInlineLimitExceededMessage);
      return;
    }
    if (!request || !canTranscribe || isPreparingFileRef.current) {
      return;
    }
    invalidateSpeakerNameReapply();
    await startTranscription(request);
  };

  const handleCancelTranscription = async () => {
    if (!isTranscribing || isCancellingTranscription) {
      return;
    }

    invalidateSpeakerNameReapply();
    await cancelTranscription();
  };

  const handleReapplySpeakerNames = async () => {
    if (!speakerArtifactPath || speakerCards.length === 0) {
      setError(
        t(
          "transcribeFile.speakerNames.missingSession",
          "The temporary speaker session is no longer available. Run transcription again.",
        ),
      );
      return;
    }

    if (savedFilePath) {
      setError(
        t(
          "transcribeFile.speakerNames.savedDisabled",
          "Speaker names can only be re-applied before saving to a .txt file.",
        ),
      );
      return;
    }

    setIsReapplyingSpeakerNames(true);
    setError(null);
    const reapplyGeneration = ++speakerReapplyGenerationRef.current;

    try {
      const result = await commands.reapplyTranscriptionSpeakerNames(
        speakerArtifactPath,
        speakerCards.map((card) => ({
          speaker_id: card.speakerId,
          name: card.name,
        })),
      );

      if (reapplyGeneration !== speakerReapplyGenerationRef.current) {
        return;
      }

      if (result.status === "ok") {
        setTranscriptionResult(result.data);
      } else {
        setError(result.error);
      }
    } catch (err) {
      if (reapplyGeneration === speakerReapplyGenerationRef.current) {
        setError(String(err));
      }
    } finally {
      if (reapplyGeneration === speakerReapplyGenerationRef.current) {
        setIsReapplyingSpeakerNames(false);
      }
    }
  };

  // Copy result to clipboard
  const handleCopy = async () => {
    if (!transcriptionResult) return;

    try {
      await navigator.clipboard.writeText(transcriptionResult);
      setCopied(true);
      setTimeout(() => setCopied(false), 2000);
    } catch (err) {
      console.error("Failed to copy:", err);
    }
  };

  const handleSaveToHistory = async () => {
    if (!selectedFile || !transcriptionResult || savingToHistory) return;
    const snapshot = { path: selectedFile.path, text: transcriptionResult, runId: transcriptionRunId };
    setSavingToHistory(true);
    setHistorySaveError(null);
    try {
      await invoke("save_file_transcription_to_history", {
        filePath: snapshot.path,
        text: snapshot.text,
      });
      setHistorySavedResult(snapshot);
    } catch (error) {
      setHistorySaveError({ ...snapshot, message: String(error) });
    } finally {
      setSavingToHistory(false);
    }
  };

  // Clear selection and results
  const handleClear = () => {
    void clearSelectedFileState();
  };

  // Format file size
  const formatFileSize = (bytes: number): string => {
    if (bytes === 0) return "";
    if (bytes < 1024) return `${bytes} B`;
    if (bytes < 1024 * 1024) return `${(bytes / 1024).toFixed(1)} KB`;
    return `${(bytes / (1024 * 1024)).toFixed(1)} MB`;
  };

  const transcriptionActionBar = selectedFile ? (
    <div className="sticky top-3 z-40 mx-3 rounded-xl border border-(--accent,#9b5de5)/35 bg-(--well,#111111)/95 px-4 py-3 shadow-[0_12px_32px_rgba(0,0,0,0.45)] backdrop-blur-md">
      <div className="flex flex-wrap gap-3">
        <Button
          variant="primary"
          onClick={handleTranscribe}
          disabled={!canTranscribe}
          className="flex items-center gap-2"
          title={
            recordingBlocksFileTranscription
              ? t("transcribeFile.recordingLocalConflict")
              : selectedFileExceedsGoogleInlineLimit
                ? googleInlineLimitExceededMessage
                : selectedFileDurationWarning
                  ? selectedFileDurationWarning
                  : undefined
          }
        >
          {isFinalizingCancelledTranscription ? (
            t(
              "transcribeFile.finalizingCancellation",
              "Finishing cancellation...",
            )
          ) : isTranscribing ? (
            <>
              <Loader2 className="w-4 h-4 animate-spin" />
              {t("transcribeFile.transcribing")}
            </>
          ) : (
            t("transcribeFile.transcribe")
          )}
        </Button>
        {isTranscribing && (
          <Button
            variant="danger"
            onClick={handleCancelTranscription}
            disabled={isCancellingTranscription}
          >
            {isCancellingTranscription
              ? t("transcribeFile.cancelling")
              : t("common.cancel")}
          </Button>
        )}
        <Button
          variant="secondary"
          onClick={handleClear}
          disabled={isTranscribing}
        >
          {t("transcribeFile.clear")}
        </Button>
      </div>
      {recordingBlocksFileTranscription && (
        <p className="mt-2 text-xs text-amber-400">
          {t("transcribeFile.recordingLocalConflict")}
        </p>
      )}
      {isGeminiLiveFileUnsupported && (
        <p className="mt-2 text-xs text-amber-400">
          {t("transcribeFile.liveModelUnsupported")}
        </p>
      )}
      {isFinalizingCancelledTranscription && (
        <div className="mt-3 rounded-lg border border-amber-400/30 bg-amber-400/10 p-3 text-xs text-amber-200">
          <p className="font-medium text-amber-100">
            {t(
              "transcribeFile.cancelWait.requested",
              "Cancellation requested.",
            )}
          </p>
          <p className="mt-1">{cancelWaitCopy}</p>
          <p className="mt-1">
            {t(
              "transcribeFile.cancelWait.elapsed",
              "Elapsed: {{seconds}}s",
              {
                seconds: cancelElapsedSeconds,
              },
            )}
          </p>
        </div>
      )}
    </div>
  ) : null;

  return (
    <div className="max-w-3xl w-full mx-auto space-y-6 pb-12">
      {/* Help Section */}
      <SettingsGroup
        title={t("transcribeFile.title")}
        description={t("transcribeFile.description")}
      >
        <details className="group border-b border-white/[0.05] px-4 py-3">
          <summary className="cursor-pointer select-none text-sm font-medium text-(--accent-soft,#d7b9ff)">
            {t("transcribeFile.cliHelp.title")}
          </summary>
          <div className="mt-3 space-y-2 text-xs leading-relaxed text-(--ink-3,#a0a0a0)">
            <p>
              {t("transcribeFile.cliHelp.settingsSource")}
            </p>
            <code className="block overflow-x-auto rounded-lg bg-black/30 p-3 text-(--ink,#e8e8e8)">
              {"AivoRelay.exe --convert-file .\\meeting.mp3 --output .\\meeting.md"}
            </code>
            <p>
              {t("transcribeFile.cliHelp.progress")} {t("transcribeFile.cliHelp.jsonBefore")}{" "}
              <span className="font-mono">{"--json"}</span>{" "}
              {t("transcribeFile.cliHelp.jsonAfter")}
            </p>
          </div>
        </details>
        <WorkflowStageHeader
          id="settings-file-transcription-input"
          step={1}
          title={t("transcribeFile.stages.file", "File")}
        />
        {/* Drop Zone / File Selection */}
        <div className="px-4 pb-4">
          <FileDropZone
            hasFile={Boolean(selectedFile)}
            isDragOver={isDragOver}
            isReceiving={pendingFileReceives > 0}
            onSelect={() => void handleSelectFile()}
            title={t("transcribeFile.dropZone.title")}
            subtitle={t("transcribeFile.dropZone.subtitle")}
            formats={t("transcribeFile.dropZone.formats")}
          >
            {selectedFile && (
              <>
              {/* File Info Card */}
              <div className="flex items-center gap-3 p-3 bg-(--panel,#1a1a1a) rounded-lg border border-(--line,#333333)">
                <div className="p-2 bg-(--accent,#9b5de5)/20 rounded-lg">
                  <FileAudio className="w-5 h-5 text-(--accent,#9b5de5)" />
                </div>
                <div className="flex-1 min-w-0">
                  <p className="text-sm font-medium text-(--ink,#f5f5f5) truncate">
                    {selectedFile.name}
                  </p>
                  {selectedFile.size > 0 && (
                    <p className="text-xs text-(--ink-4,#808080)">
                      {formatFileSize(selectedFile.size)}
                      {selectedFileDurationSeconds != null
                        ? ` • ${formatAudioDurationClock(selectedFileDurationSeconds)}`
                        : ""}
                    </p>
                  )}
                </div>
                <Button
                  variant="ghost"
                  size="sm"
                  onClick={handleClear}
                  title={t("transcribeFile.clear")}
                >
                  <Trash2 className="w-4 h-4" />
                </Button>
              </div>

              {/* Audio Preview */}
              {selectedFile.audioUrl && (
                <AudioPlayer src={selectedFile.audioUrl} className="w-full" />
              )}
              </>
            )}
          </FileDropZone>
        </div>

        {transcriptionActionBar}

        <WorkflowStageHeader
          id="transcribe-file-model-settings"
          step={2}
          title={t(
            "transcribeFile.stages.modelAndSettings",
            "Model & settings",
          )}
        />
        <div className="space-y-4 px-4 pb-4">
          {!selectedFile && (
            <div className="rounded-lg border border-red-500/40 bg-red-500/10 px-3 py-2 text-sm text-red-300">
              {t(
                "transcribeFile.selectFileBeforeTranscribing",
                "Select a file before starting transcription. You can configure the model and options now.",
              )}
            </div>
          )}
          <SttModelSelector
            workflow="file"
            selection={fileSelection}
            localModels={availableModels}
            onChange={changeFileModelSelection}
            disabled={batchRunning || isTranscribing || isFinalizingCancelledTranscription}
          />
        </div>

        {/* Output Mode Selection */}
        <div className="px-4 py-3 border-t border-white/[0.05]">
            <div className="flex items-center gap-4">
              <label className="flex items-center gap-2 cursor-pointer">
                <input
                  type="radio"
                  name="outputMode"
                  value="textarea"
                  checked={outputMode === "textarea"}
                  onChange={() => setOutputMode("textarea")}
                  className="accent-(--accent,#9b5de5)"
                />
                <span className="text-sm text-(--ink,#f5f5f5)">
                  {t("transcribeFile.outputMode.textarea")}
                </span>
              </label>
              <label className="flex items-center gap-2 cursor-pointer">
                <input
                  type="radio"
                  name="outputMode"
                  value="file"
                  checked={outputMode === "file"}
                  onChange={() => setOutputMode("file")}
                  className="accent-(--accent,#9b5de5)"
                />
                <span className="text-sm text-(--ink,#f5f5f5)">
                  {t("transcribeFile.outputMode.file")}
                </span>
              </label>
            </div>
            {/* Output Format Selection */}
            <div className="flex items-center gap-3 mt-3">
              <span id="settings-file-output-format" tabIndex={-1} className="text-sm text-(--ink-4,#808080)">
                {t("transcribeFile.outputFormat.label")}
              </span>
              <div className="flex gap-2">
                {(["text", "srt", "vtt"] as const).map((fmt) => {
                  const unsupportedForReson8 =
                    (isReson8File || isLlmSttFile) &&
                    (fmt === "srt" || fmt === "vtt");
                  return (
                    <button
                      key={fmt}
                      onClick={() => {
                        setOutputFormat(fmt);
                      }}
                      disabled={unsupportedForReson8}
                      title={
                        unsupportedForReson8
                          ? isLlmSttFile
                            ? llmSttSubtitlesUnsupportedMessage
                            : t(
                                "transcribeFile.reson8.subtitlesUnsupported",
                                "Reson8 Rumble-2 does not support SRT/VTT subtitle timestamps in this integration. Select Text output.",
                              )
                          : undefined
                      }
                      className={`px-3 py-1 text-xs font-medium rounded transition-all ${
                        unsupportedForReson8
                          ? "bg-(--well,#141414) text-(--ink-4,#555555) border border-(--line-faint,#262626) cursor-not-allowed"
                          : outputFormat === fmt
                            ? "bg-(--accent-fill,#9b5de5) text-white multi:text-(--on-fill)"
                            : "bg-(--panel,#1a1a1a) text-(--ink-3,#b8b8b8) hover:bg-(--raised,#222222) border border-(--line,#333333)"
                      }`}
                    >
                      {fmt.toUpperCase()}
                    </button>
                  );
                })}
              </div>
            </div>
            {reson8SubtitleUnsupportedError && (
              <p className="mt-2 text-xs text-amber-400">
                {reson8SubtitleUnsupportedError}
              </p>
            )}
            <p className="mt-2 text-xs text-(--ink-4,#606060)">
              {showLocalChunkingOptions
                ? t(
                    "transcribeFile.outputFormat.localHint",
                    "Local models support accurate timestamps for SRT/VTT, and Smart Chunking is available for longer files.",
                  )
                : isGeminiFile
                  ? t(
                      "transcribeFile.gemini.outputFormatHint",
                      "Gemini Text output does not request timestamps. SRT/VTT automatically requests word timestamps and requires Verbatim mode.",
                    )
                : isLlmSttFile
                  ? llmSttSubtitlesUnsupportedMessage
                : isReson8File
                  ? t(
                      "transcribeFile.reson8.subtitlesUnsupported",
                      "Reson8 Rumble-2 does not support SRT/VTT subtitle timestamps in this integration. Select Text output.",
                    )
                : isElevenLabsFile
                  ? t(
                      "transcribeFile.elevenlabs.outputFormatHint",
                      "ElevenLabs File Transcription uses the scribe_v3 HTTP companion and supports accurate word-level timestamps for SRT and VTT subtitles.",
                    )
                : showRemoteProviderHint
                  ? t(
                      "transcribeFile.outputFormat.remoteHint",
                      "Cloud providers use a separate upload flow. Smart chunking is not applied there yet, so the chunking controls are hidden here.",
                    )
                  : t(
                      "transcribeFile.outputFormat.hint",
                      "Accurate timestamps (SRT/VTT) require a local model. Remote STT returns text-only output in this version.",
                    )}
            </p>
            {isLlmSttFile && (
              <Alert variant="warning" contained className="mt-3">
                {t(
                  "transcribeFile.astra.durationLimitWarning",
                  "{{model}} accepts recordings up to {{minutes}} minutes and files are not split into chunks. Longer files are rejected.",
                  {
                    model: llmSttModelName,
                    minutes: (llmSttMaxFileSeconds / 60).toLocaleString(i18n.language),
                  },
                )}
                {selectedFileExceedsLlmSttLimit && selectedFileDurationWarning
                  ? ` ${selectedFileDurationWarning}`
                  : ""}
              </Alert>
            )}
            {isGeminiFile && (
              <div className="mt-4 space-y-3 rounded-lg border border-purple-500/25 bg-purple-500/5 p-3">
                <div>
                  <p className="text-sm font-medium text-(--ink,#f5f5f5)">
                    {t("transcribeFile.gemini.mode.title", "Gemini file transcription mode")}
                  </p>
                  <div className="mt-2 flex gap-2">
                    {(["smart", "verbatim"] as const).map(mode => (
                      <button
                        key={mode}
                        type="button"
                        onClick={() => void updateSetting("gemini_file_mode" as any, mode as any)}
                        disabled={mode === "smart" && geminiFileDiarization}
                        className={`rounded px-3 py-1.5 text-xs font-medium ${
                          geminiFileMode === mode
                            ? "bg-purple-500 multi:bg-(--accent-fill) text-white multi:text-(--on-fill)"
                            : "border border-(--line,#3c3c3c) bg-(--panel,#1a1a1a) text-(--ink-3,#b8b8b8)"
                        } disabled:cursor-not-allowed disabled:opacity-40`}
                      >
                        {mode === "smart"
                          ? t("settings.gemini.mode.smart", "Smart")
                          : t("settings.gemini.mode.verbatim", "Verbatim")}
                      </button>
                    ))}
                  </div>
                  <p className="mt-2 text-xs text-(--ink-4,#808080)">
                    {geminiFileMode === "smart"
                      ? t("transcribeFile.gemini.mode.smartHelp", "Smart removes fillers and disfluencies and applies readable formatting. It cannot be combined with timestamps or diarization.")
                      : t("transcribeFile.gemini.mode.verbatimHelp", "Verbatim preserves fillers, repetitions, and false starts. It is required for timestamps and speaker diarization.")}
                  </p>
                </div>
                <div className="space-y-2">
                  <p className="text-sm font-medium text-(--ink,#f5f5f5)">
                    {t("settings.gemini.language.title", "Gemini language")}
                  </p>
                  <NameSortedDropdown
                    sortKey="file-gemini-languages"
                    fixedDirection="asc"
                    pinnedValues={["auto", "os_input"]}
                    selectedValue={fileGeminiLanguage}
                    options={[
                      {
                        value: "auto",
                        label: t(
                          "settings.gemini.language.auto",
                          "Auto Detect",
                        ),
                      },
                      {
                        value: "os_input",
                        label: t(
                          "settings.gemini.language.osInput",
                          "Follow OS Input Language",
                        ),
                      },
                      ...GEMINI_LOCALES.map(([label, value]) => ({
                        value,
                        label: `${label} (${value})`,
                      })),
                    ]}
                    onSelect={(value) =>
                      value && void changeFileGeminiLanguage(value)
                    }
                  />
                  <p className="text-xs text-(--ink-4,#808080)">
                    {t(
                      "transcribeFile.gemini.languageIndependent",
                      "Saved independently for this file model.",
                    )}
                  </p>
                </div>
                <div className="space-y-2">
                  <p className="text-sm font-medium text-(--ink,#f5f5f5)">
                    {t(
                      "settings.gemini.vocabulary.title",
                      "Gemini Custom Vocabulary",
                    )}
                  </p>
                  <textarea
                    value={geminiVocabularyDraft}
                    onChange={(event) =>
                      setGeminiVocabularyDraft(event.target.value)
                    }
                    onBlur={() =>
                      void persistFileGeminiVocabulary(geminiVocabularyDraft)
                    }
                    rows={5}
                    className="w-full rounded border border-(--line,#333333) bg-(--well,#101010) px-3 py-2 text-sm text-(--ink,#f5f5f5) focus:border-purple-500 focus:outline-none"
                    placeholder={"Gemini\nKubernetes\nBigQuery"}
                  />
                  <div className="flex items-start justify-between gap-3">
                    <p
                      className={`text-xs ${
                        parsedGeminiVocabulary.errors.length > 0
                          ? "text-red-400"
                          : "text-(--ink-4,#808080)"
                      }`}
                    >
                      {parsedGeminiVocabulary.errors[0]?.message ??
                        t(
                          "transcribeFile.gemini.vocabularyIndependent",
                          "{{count}}/1000 terms · saved independently for this file model.",
                          {
                            count:
                              parsedGeminiVocabulary.normalizedTerms.length,
                          },
                        )}
                    </p>
                    <TextFileActions
                      value={geminiVocabularyDraft}
                      defaultFileName="gemini-vocabulary.txt"
                      extensions={GEMINI_VOCABULARY_FILE_EXTENSIONS}
                      validate={validateGeminiVocabularyFile}
                      onOpen={async (text) => {
                        setGeminiVocabularyDraft(text);
                        await persistFileGeminiVocabulary(text);
                      }}
                    />
                  </div>
                </div>
                {selectedModelSupportsDiarization && (
                <label
                  id="transcribe-file-diarization"
                  tabIndex={-1}
                  className={`flex items-start gap-3 outline-none ${geminiFileMode !== "verbatim" ? "opacity-50" : ""}`}
                >
                  <input
                    type="checkbox"
                    checked={geminiFileDiarization}
                    onChange={event => void updateSetting("gemini_file_diarization" as any, event.target.checked as any)}
                    disabled={
                      !geminiFileDiarization && geminiFileMode !== "verbatim"
                    }
                    className="mt-0.5 accent-(--accent,#9b5de5)"
                  />
                  <span>
                    <span className="block text-sm text-(--ink,#f5f5f5)">
                      {t("transcribeFile.gemini.diarization.title", "Speaker diarization")}
                    </span>
                    <span className="block text-xs text-(--ink-4,#808080)">
                      {geminiFileMode !== "verbatim"
                          ? t("transcribeFile.gemini.diarization.requiresVerbatim", "Select Verbatim to enable speaker diarization.")
                          : t("transcribeFile.gemini.diarization.help", "Supports up to eight speakers. Attribution for three or more speakers is experimental.")}
                    </span>
                  </span>
                </label>
                )}
                {geminiNeedsWordTimestamps && (
                  <p className="text-xs text-amber-300">
                    {t("transcribeFile.gemini.timestampsAutomatic", "SRT/VTT automatically requests word timestamps and therefore requires Verbatim mode.")}
                  </p>
                )}
                {isGoogleDirectGeminiFile ? (
                  <div className="space-y-1">
                    <p className="text-xs text-(--ink-4,#808080)">
                      {t(
                        "transcribeFile.gemini.googleInlineLimit",
                        "Google Direct limits the complete inline JSON request to under {{limitSize}} MB. After WAV preparation and base64 encoding, the practical audio limit is about {{duration}} regardless of the original compressed file size.",
                        {
                          limitSize: formatDecimalMegabytes(
                            GOOGLE_INLINE_REQUEST_LIMIT_BYTES,
                          ),
                          duration: formatAudioDurationClock(
                            GOOGLE_INLINE_PRACTICAL_MAX_AUDIO_SECONDS,
                          ),
                        },
                      )}
                    </p>
                    {selectedGoogleInlineRequestBytes != null && (
                      <p
                        className={`text-xs ${
                          selectedFileExceedsGoogleInlineLimit
                            ? "text-red-400"
                            : "text-(--ink-3,#b8b8b8)"
                        }`}
                      >
                        {t(
                          "transcribeFile.gemini.googleInlineEstimate",
                          "Estimated prepared JSON: {{estimatedSize}} MB of {{limitSize}} MB.",
                          {
                            estimatedSize: formatDecimalMegabytes(
                              selectedGoogleInlineRequestBytes,
                            ),
                            limitSize: formatDecimalMegabytes(
                              GOOGLE_INLINE_REQUEST_LIMIT_BYTES,
                            ),
                          },
                        )}
                      </p>
                    )}
                  </div>
                ) : (
                  <p className="text-xs text-(--ink-4,#808080)">
                    {t("transcribeFile.gemini.durationLimit", "Current Gemini file limit: {{minutes}} minutes{{reason}}.", {
                      minutes: geminiDurationLimitSeconds / 60,
                      reason: geminiNeedsWordTimestamps || geminiFileDiarization
                        ? t("transcribeFile.gemini.durationLimitEnabledReason")
                        : "",
                    })}
                  </p>
                )}
                {selectedFileExceedsGoogleInlineLimit && (
                  <p className="text-xs text-red-400">
                    {googleInlineLimitExceededMessage}
                  </p>
                )}
                {geminiCompatibilityError && (
                  <p className="text-xs text-red-400">{geminiCompatibilityError}</p>
                )}
              </div>
            )}
            {showSonioxFileOptions &&
              sonioxModel.trim() !== "stt-async-v6" &&
              !infoMessage && (
                <div className="mt-3 rounded-lg border border-(--accent,#9b5de5)/40 bg-(--accent,#9b5de5)/10 p-3">
                  <p className="text-xs text-(--accent-soft,#d7b9ff)">
                    {t("transcribeFile.soniox.autoSwitchNotice", {
                      targetModel: "stt-async-v6",
                      selectedModel:
                        sonioxModel.trim() || t("transcribeFile.emptyValue"),
                    })}
                  </p>
                </div>
              )}
            {isElevenLabsFile && !infoMessage && (
              <div className="mt-3 rounded-lg border border-cyan-400/35 bg-cyan-400/10 p-3">
                <p className="text-xs font-medium text-cyan-200">
                  {t(
                    "transcribeFile.elevenlabs.companionNoticeTitle",
                    "ElevenLabs File Transcription · scribe_v3 HTTP Companion",
                  )}
                </p>
                <p className="mt-1 text-xs text-cyan-100/90">
                  {t(
                    "transcribeFile.elevenlabs.companionNotice",
                    "File transcription with ElevenLabs automatically uses the scribe_v3 prerecorded HTTP companion endpoint (POST /v1/speech-to-text) even when scribe_v3_live is selected. Supports Text, SRT, and VTT subtitles with word-level timestamps, resolves the active profile/global language hint, and applies Custom Words locally after transcription when Apply Custom Words is enabled.",
                  )}
                </p>
              </div>
            )}

            {/* Custom Words Toggle */}
            <div className="mt-4 space-y-2">
              <div className="flex items-center gap-1.5">
                <label className="flex items-center gap-2 cursor-pointer select-none">
                  <input
                    type="checkbox"
                    checked={customWordsEnabledOverride}
                    onChange={(e) =>
                      setCustomWordsEnabledOverride(e.target.checked)
                    }
                    className="accent-(--accent,#9b5de5) w-4 h-4 rounded border-(--line,#333333) bg-(--panel,#1a1a1a)"
                  />
                  <span className="text-sm text-(--ink,#f5f5f5)">
                    {t("transcribeFile.customWords.label", "Apply Custom Words")}
                  </span>
                </label>
                <InfoTooltip
                  content={t(
                    "transcribeFile.customWords.tooltip",
                    "Custom Words correct close transcription matches to the names, brands, technical terms, and other vocabulary in your saved list.",
                  )}
                />
              </div>
              <div className="space-y-1 pl-6">
                <p className="text-xs text-(--ink-4,#606060)">
                  {t(
                    "transcribeFile.customWords.hint",
                    "Applies your Custom Words list to this file transcription only.",
                  )}
                </p>
                <div>
                  <button
                    type="button"
                    onClick={openCustomWordsSettings}
                    className="text-xs text-(--accent,#ff4d8d) underline underline-offset-2 hover:opacity-75 transition-opacity"
                  >
                    {t(
                      "transcribeFile.customWords.openSettings",
                      "Edit Custom Words in Text Replacement",
                    )}
                  </button>
                </div>
              </div>
            </div>

            {showLocalChunkingOptions && (
              <div className="mt-4 space-y-3 rounded-lg border border-(--line,#333333) bg-(--well,#151515) p-3">
                <div className="space-y-1">
                  <p className="text-sm text-(--ink,#f5f5f5)">
                    {t("transcribeFile.chunking.title")}
                  </p>
                  <p className="text-xs text-(--ink-4,#808080)">
                    {t("transcribeFile.chunking.hint")}
                  </p>
                  <p className="text-xs text-(--ink-4,#606060)">
                    {t("transcribeFile.chunking.providerHint")}
                  </p>
                </div>
                <div className="space-y-2">
                  <label className="text-xs text-(--ink-4,#808080)">
                    {t("transcribeFile.chunking.modeLabel")}
                  </label>
                  <div className="flex flex-wrap gap-2">
                    {(["auto", "off", "custom"] as const).map((mode) => (
                      <button
                        key={mode}
                        onClick={() => void updateFileChunkingMode(mode)}
                        className={`px-3 py-1 text-xs font-medium rounded transition-all ${
                          fileChunkingMode === mode
                            ? "bg-(--accent-fill,#9b5de5) text-white multi:text-(--on-fill)"
                            : "bg-(--panel,#1a1a1a) text-(--ink-3,#b8b8b8) hover:bg-(--raised,#222222) border border-(--line,#333333)"
                        }`}
                      >
                        {t(`transcribeFile.chunking.mode.${mode}`)}
                      </button>
                    ))}
                  </div>
                </div>
                {fileChunkingMode !== "off" && (
                  <div className="space-y-2">
                    <label className="text-xs text-(--ink-4,#808080)">
                      {t("transcribeFile.chunking.maxMinutesLabel")}
                    </label>
                    <CommittedNumberInput
                      min={0.25}
                      max={10}
                      step={0.25}
                      value={fileChunkingMaxMinutes}
                      onCommit={updateFileChunkingMaxMinutes}
                      className="w-full rounded border border-(--line,#333333) bg-(--well,#0f0f0f) px-3 py-2 text-sm text-(--ink,#f5f5f5) focus:border-(--accent,#9b5de5) focus:outline-none"
                    />
                    <p className="text-xs text-(--ink-4,#606060)">
                      {t("transcribeFile.chunking.maxMinutesHint")}
                    </p>
                  </div>
                )}
              </div>
            )}

            {showSonioxFileOptions && (
              <div className="mt-4 space-y-3 rounded-lg border border-(--line,#333333) bg-(--well,#151515) p-3">
                <p className="text-sm text-(--ink,#f5f5f5)">
                  {t("transcribeFile.soniox.title")}
                </p>
                <p className="text-xs text-(--ink-4,#808080)">
                  {t("transcribeFile.soniox.usesGlobalDefaults")}
                </p>
                <Alert variant="warning" contained>
                  {t("transcribeFile.soniox.durationLimitWarning")}
                  {selectedFileExceedsSonioxLimit
                    ? ` ${t("transcribeFile.soniox.durationLimitExceeded", {
                        duration: formatAudioDurationWithUnits(
                          selectedFileDurationSeconds,
                          i18n.language,
                        ),
                        limit: formatAudioDurationWithUnits(
                          SONIOX_MAX_FILE_DURATION_SECONDS,
                          i18n.language,
                        ),
                      })}`
                    : ""}
                </Alert>
                <div className="space-y-2">
                  <label className="flex justify-between text-xs text-(--ink-4,#808080)">
                    {t("transcribeFile.soniox.languageHintsLabel")}
                    <span
                      className={
                        sonioxLanguageHintsOverLimit ? "text-red-400" : ""
                      }
                    >
                      {parsedSonioxLanguageHintsInput.normalized.length}/
                      {SONIOX_LANGUAGE_HINTS_MAX_COUNT}
                    </span>
                  </label>
                  <input
                    type="text"
                    value={sonioxLanguageHintsInput}
                    onChange={(event) =>
                      setSonioxLanguageHintsInput(event.target.value)
                    }
                    onBlur={() => void persistFileSonioxLanguageHints()}
                    className="w-full rounded border border-(--line,#333333) bg-(--well,#0f0f0f) px-3 py-2 text-sm text-(--ink,#f5f5f5) focus:border-(--accent,#9b5de5) focus:outline-none"
                    placeholder={t(
                      "transcribeFile.soniox.languageHintsPlaceholder",
                    )}
                    aria-invalid={sonioxLanguageHintsOverLimit}
                  />
                </div>
                <label
                  id="transcribe-file-diarization"
                  tabIndex={-1}
                  className="flex items-center gap-2 cursor-pointer select-none outline-none"
                >
                  <input
                    type="checkbox"
                    checked={sonioxEnableSpeakerDiarization}
                    onChange={(e) =>
                      void changeFileSonioxDiarization(e.target.checked)
                    }
                    className="accent-(--accent,#9b5de5) w-4 h-4 rounded border-(--line,#333333) bg-(--panel,#1a1a1a)"
                  />
                  <span className="text-sm text-(--ink,#f5f5f5)">
                    {t("transcribeFile.soniox.speakerDiarizationLabel")}
                  </span>
                </label>
                <label className="flex items-center gap-2 cursor-pointer select-none">
                  <input
                    type="checkbox"
                    checked={sonioxEnableLanguageIdentification}
                    onChange={(e) =>
                      void changeFileSonioxLanguageIdentification(
                        e.target.checked,
                      )
                    }
                    className="accent-(--accent,#9b5de5) w-4 h-4 rounded border-(--line,#333333) bg-(--panel,#1a1a1a)"
                  />
                  <span className="text-sm text-(--ink,#f5f5f5)">
                    {t("transcribeFile.soniox.languageIdentificationLabel")}
                  </span>
                </label>
              </div>
            )}

            {showDeepgramFileOptions && (
              <div className="mt-4 space-y-3 rounded-lg border border-(--line,#333333) bg-(--well,#151515) p-3">
                <p className="text-sm text-(--ink,#f5f5f5)">
                  {t("transcribeFile.deepgram.title")}
                </p>
                <p className="text-xs text-(--ink-4,#808080)">
                  {t("transcribeFile.deepgram.usesGlobalDefaults")}
                </p>
                <p className="text-xs text-(--ink-4,#606060)">
                  {t("transcribeFile.deepgram.modeHint")}
                </p>
                <Alert variant="warning" contained>
                  {t("transcribeFile.deepgram.durationLimitWarning")}
                  {selectedFileExceedsDeepgramLimit
                    ? ` ${t("transcribeFile.deepgram.durationLimitExceeded", {
                        duration: formatAudioDurationWithUnits(
                          selectedFileDurationSeconds,
                          i18n.language,
                        ),
                        limit: formatAudioDurationWithUnits(
                          DEEPGRAM_MAX_FILE_DURATION_SECONDS,
                          i18n.language,
                        ),
                      })}`
                    : ""}
                </Alert>
                <label
                  id="transcribe-file-diarization"
                  tabIndex={-1}
                  className="flex items-center gap-2 cursor-pointer select-none outline-none"
                >
                  <input
                    type="checkbox"
                    checked={deepgramFileDiarize}
                    onChange={(e) =>
                      void changeFileDeepgramDiarization(e.target.checked)
                    }
                    className="accent-(--accent,#9b5de5) w-4 h-4 rounded border-(--line,#333333) bg-(--panel,#1a1a1a)"
                  />
                  <span className="text-sm text-(--ink,#f5f5f5)">
                    {t("transcribeFile.deepgram.speakerDiarizationLabel")}
                  </span>
                </label>
                <label className="flex items-center gap-2 cursor-pointer select-none">
                  <input
                    type="checkbox"
                    checked={deepgramFileMultichannel}
                    onChange={(e) =>
                      void changeFileDeepgramMultichannel(e.target.checked)
                    }
                    className="accent-(--accent,#9b5de5) w-4 h-4 rounded border-(--line,#333333) bg-(--panel,#1a1a1a)"
                  />
                  <span className="text-sm text-(--ink,#f5f5f5)">
                    {t("transcribeFile.deepgram.multichannelLabel")}
                  </span>
                </label>
              </div>
            )}

          </div>
        <WorkflowStageHeader
          id="settings-file-transcription-result"
          step={3}
          title={t("transcribeFile.stages.result", "Result")}
        />

        {!transcriptionResult && !error && !saveError && (
          <div className="flex flex-wrap items-center justify-between gap-3 px-4 pb-4">
            <p className="text-sm text-(--ink-4,#707070)">
              {t(
                selectedFile
                  ? "transcribeFile.stages.resultReady"
                  : "transcribeFile.stages.resultEmpty",
                selectedFile
                  ? "Your file is ready. Review the settings, then start transcription."
                  : "Select an audio or video file to create a transcript.",
              )}
            </p>
            {!selectedFile && (
              <Button
                variant="secondary"
                size="sm"
                onClick={handleSelectFile}
              >
                {t("transcribeFile.selectFile", "Select file")}
              </Button>
            )}
          </div>
        )}

        {/* Error Display */}
        {error && (
          <div className="px-4 pb-4">
            <div
              role="alert"
              className="p-3 bg-red-500/10 border border-red-500/30 rounded-lg"
            >
              <p className="text-sm text-red-400">{error}</p>
              {fileRetryRequest && (
                <Button
                  variant="secondary"
                  size="sm"
                  onClick={() => void runTranscription(fileRetryRequest)}
                  disabled={!canTranscribe}
                  className="mt-3"
                >
                  {t("common.retry", "Retry")}
                </Button>
              )}
            </div>
          </div>
        )}

        {saveError && (
          <div className="px-4 pb-4">
            <div
              role="alert"
              className="p-3 bg-red-500/10 border border-red-500/30 rounded-lg"
            >
              <p className="text-sm text-red-400">
                {t("transcribeFile.saveFailed", "Transcription finished, but the file could not be saved. Copy the text to keep it.")}
              </p>
              <p className="mt-1 break-words text-xs text-red-400">{saveError}</p>
            </div>
          </div>
        )}

        {/* Results */}
        {transcriptionResult && (
          <div className="px-4 pb-4">
            <div className="space-y-2">
              {speakerCards.length > 0 && (
                <div className="mb-3 rounded-lg border border-(--line,#333333) bg-(--well,#151515) p-3">
                  <div className="flex flex-col gap-2 sm:flex-row sm:items-center sm:justify-between">
                    <div>
                      <p className="text-sm font-medium text-(--ink,#f5f5f5)">
                        {t(
                          "transcribeFile.speakerNames.title",
                          "Speaker Names",
                        )}
                        {speakerProviderLabel ? (
                          <span className="ml-2 text-xs font-normal text-(--ink-4,#808080)">
                            {speakerProviderLabel}
                          </span>
                        ) : null}
                      </p>
                      <p className="text-xs text-(--ink-4,#808080)">
                        {t(
                          "transcribeFile.speakerNames.hint",
                          "Re-apply rebuilds the transcript from the temporary diarization session instead of editing the visible text.",
                        )}
                      </p>
                    </div>
                    <Button
                      variant="secondary"
                      size="sm"
                      onClick={handleReapplySpeakerNames}
                      disabled={
                        !canReapplySpeakerNames || isReapplyingSpeakerNames
                      }
                    >
                      {isReapplyingSpeakerNames ? (
                        <>
                          <Loader2 className="mr-2 h-3 w-3 animate-spin" />
                          {t(
                            "transcribeFile.speakerNames.reapplying",
                            "Re-applying...",
                          )}
                        </>
                      ) : (
                        t("transcribeFile.speakerNames.reapply", "Re-apply")
                      )}
                    </Button>
                  </div>
                  <div className="mt-3 rounded-lg border border-(--line,#333333) bg-(--well,#101010) p-3">
                    <div className="space-y-3">
                      <div>
                        <p className="text-xs uppercase tracking-wide text-(--ink-4,#808080) multi:normal-case multi:tracking-[inherit]">
                          {t("transcribeFile.speakerNames.profilesTitle")}
                        </p>
                        <p className="mt-1 text-xs text-(--ink-4,#606060)">
                          {t("transcribeFile.speakerNames.profilesHint")}
                        </p>
                      </div>
                      <div className="grid gap-3 lg:grid-cols-[minmax(0,1.1fr)_minmax(0,1fr)]">
                        <div className="space-y-2">
                          <label className="text-xs text-(--ink-4,#808080)">
                            {t("transcribeFile.speakerNames.savedProfiles")}
                          </label>
                          <NameSortedDropdown
                            sortKey="file-speaker-name-profiles"
                            className="w-full"
                            selectedValue={selectedSpeakerNameProfileId}
                            options={speakerNameProfileOptions}
                            onSelect={setSelectedSpeakerNameProfileId}
                            placeholder={t(
                              "transcribeFile.speakerNames.profilePlaceholder",
                            )}
                            disabled={
                              speakerNameProfileOptions.length === 0 ||
                              isSavingSpeakerNameProfile
                            }
                          />
                        </div>
                        <div className="space-y-2">
                          <label className="text-xs text-(--ink-4,#808080)">
                            {t("transcribeFile.speakerNames.profileNameLabel")}
                          </label>
                          <input
                            type="text"
                            value={speakerNameProfileDraftName}
                            onChange={(event) =>
                              setSpeakerNameProfileDraftName(event.target.value)
                            }
                            className="w-full rounded border border-(--line,#333333) bg-(--well,#0f0f0f) px-3 py-2 text-sm text-(--ink,#f5f5f5) focus:border-(--accent,#9b5de5) focus:outline-none"
                            placeholder={t(
                              "transcribeFile.speakerNames.profileNamePlaceholder",
                            )}
                            disabled={isSavingSpeakerNameProfile}
                          />
                        </div>
                      </div>
                      <div className="flex flex-wrap gap-2">
                        <Button
                          variant="secondary"
                          size="sm"
                          onClick={handleApplySpeakerNameProfile}
                          disabled={
                            !canApplySpeakerNameProfile ||
                            isSavingSpeakerNameProfile
                          }
                        >
                          {t("transcribeFile.speakerNames.applyProfile")}
                        </Button>
                        <Button
                          variant="secondary"
                          size="sm"
                          onClick={handleSaveSpeakerNameProfile}
                          disabled={
                            !canPersistSpeakerNameProfile ||
                            isSavingSpeakerNameProfile
                          }
                        >
                          {t("transcribeFile.speakerNames.saveProfile")}
                        </Button>
                        <Button
                          variant="secondary"
                          size="sm"
                          onClick={handleUpdateSpeakerNameProfile}
                          disabled={
                            !canUpdateSpeakerNameProfile ||
                            isSavingSpeakerNameProfile
                          }
                        >
                          {t("transcribeFile.speakerNames.updateProfile")}
                        </Button>
                        <Button
                          variant="danger"
                          size="sm"
                          onClick={handleDeleteSpeakerNameProfile}
                          disabled={
                            !selectedSpeakerNameProfile ||
                            isSavingSpeakerNameProfile
                          }
                        >
                          {t("transcribeFile.speakerNames.deleteProfile")}
                        </Button>
                      </div>
                    </div>
                  </div>
                  <div className="mt-3 grid gap-3 sm:grid-cols-2">
                    {speakerCards.map((card) => (
                      <div
                        key={card.speakerId}
                        className="rounded-lg border border-(--line,#333333) bg-(--well,#101010) p-3"
                      >
                        <p className="text-xs uppercase tracking-wide text-(--ink-4,#808080) multi:normal-case multi:tracking-[inherit]">
                          {t("transcribeFile.speakerNames.cardLabel", {
                            id: card.speakerId,
                            defaultValue: "Detected speaker {{id}}",
                          })}
                        </p>
                        <input
                          type="text"
                          value={card.name}
                          onChange={(event) =>
                            updateSpeakerCardName(
                              card.speakerId,
                              event.target.value,
                            )
                          }
                          className="mt-2 w-full rounded border border-(--line,#333333) bg-(--well,#0f0f0f) px-3 py-2 text-sm text-(--ink,#f5f5f5) focus:border-(--accent,#9b5de5) focus:outline-none"
                          placeholder={card.defaultName}
                        />
                      </div>
                    ))}
                  </div>
                  {!canReapplySpeakerNames && savedFilePath && (
                    <p className="mt-3 text-xs text-(--ink-3,#b8b8b8)">
                      {t(
                        "transcribeFile.speakerNames.savedDisabled",
                        "Speaker names can only be re-applied before saving to a .txt file.",
                      )}
                    </p>
                  )}
                </div>
              )}
              <div className="flex items-center justify-between">
                <p className="text-xs font-medium text-(--ink-4,#808080) uppercase tracking-wide multi:normal-case multi:tracking-[inherit]">
                  {t("transcribeFile.result")}
                </p>
                <Button
                  variant="ghost"
                  size="sm"
                  onClick={handleCopy}
                  className="flex items-center gap-1"
                >
                  {copied ? (
                    <>
                      <Check className="w-3 h-3" />
                      {t("transcribeFile.copied")}
                    </>
                  ) : (
                    <>
                      <Copy className="w-3 h-3" />
                      {t("transcribeFile.copy")}
                    </>
                  )}
                </Button>
              </div>
              <textarea
                readOnly
                value={transcriptionResult}
                className="w-full h-40 p-3 bg-(--well,#0f0f0f) border border-(--line,#333333) rounded-lg text-sm text-(--ink,#f5f5f5) resize-none focus:outline-none focus:border-(--accent,#9b5de5)"
              />
              <div className="flex flex-wrap items-center gap-2">
                <Button
                  variant="secondary"
                  size="sm"
                  onClick={() => void handleSaveToHistory()}
                  disabled={savingToHistory || !selectedFile || (historySavedResult?.path === selectedFile.path && historySavedResult.text === transcriptionResult && historySavedResult.runId === transcriptionRunId)}
                >
                  {savingToHistory
                    ? t("transcribeFile.history.saving", "Saving to History…")
                    : t("transcribeFile.history.save", "Save to History")}
                </Button>
                {historySavedResult && selectedFile && historySavedResult.path === selectedFile.path && historySavedResult.text === transcriptionResult && historySavedResult.runId === transcriptionRunId && (
                  <button type="button" className="text-xs text-green-400 underline" onClick={() => useNavigationStore.getState().setSection("history")}>
                    {t("transcribeFile.history.open", "Saved. Open History")}
                  </button>
                )}
                {historySaveError && historySaveError.path === selectedFile?.path && historySaveError.text === transcriptionResult && historySaveError.runId === transcriptionRunId && <p role="alert" className="text-xs text-red-400">{historySaveError.message}</p>}
              </div>
              <p className="text-xs text-(--ink-4,#808080)">{t("transcribeFile.history.hint", "History keeps a separate mono audio copy and follows your History retention settings.")}</p>
              {savedFilePath && (
                <div className="flex items-center gap-2 p-2 bg-green-500/10 border border-green-500/30 rounded-lg">
                  <FileText className="w-4 h-4 text-green-400" />
                  <p className="text-xs text-green-400">
                    {t("transcribeFile.savedTo")}: {savedFilePath}
                  </p>
                </div>
              )}
            </div>
          </div>
        )}
        {(infoMessage || chunkingTrace.length > 0) && (
          <div className="px-4 py-3 border-t border-white/[0.05] space-y-3">
            {infoMessage && (
              <div className="p-3 bg-(--accent,#9b5de5)/10 border border-(--accent,#9b5de5)/30 rounded-lg">
                <p className="text-sm whitespace-pre-line text-(--accent-soft,#d7b9ff)">
                  {infoMessage}
                </p>
              </div>
            )}
            {chunkingTrace.length > 0 && (
              <div className="rounded-lg border border-(--line,#333333) bg-(--well,#151515) p-3">
                <div className="mb-3">
                  <p className="text-sm text-(--ink,#f5f5f5)">
                    {t("transcribeFile.chunkingConsole.title")}
                  </p>
                  <p className="text-xs text-(--ink-4,#808080)">
                    {t("transcribeFile.chunkingConsole.hint")}
                  </p>
                </div>
                <div className="max-h-56 overflow-y-auto rounded-lg border border-(--line-faint,#222222) bg-(--well,#0b0b0b) px-3 py-2 font-mono text-xs text-(--ink-2,#d7d7d7)">
                  <div className="space-y-1">
                    {chunkingTrace.map((entry) => (
                      <div
                        key={`${entry.chunkIndex}-${entry.startSecs}-${entry.reason}`}
                        className="flex flex-wrap items-center gap-x-3 gap-y-1"
                      >
                        <span className="text-(--accent,#9b5de5)">
                          #{entry.chunkIndex}
                        </span>
                        <span>
                          {formatChunkTraceTime(entry.startSecs)} {"->"}{" "}
                          {formatChunkTraceTime(entry.endSecs)}
                        </span>
                        <span className="text-(--ink-4,#8a8a8a)">
                          ({formatSecondsWithUnit(entry.durationSecs, i18n.language)})
                        </span>
                        <span className="text-[#9ad1ff]">
                          {t(
                            `transcribeFile.chunkingConsole.reason.${entry.reason}`,
                          )}
                        </span>
                      </div>
                    ))}
                  </div>
                </div>
              </div>
            )}
          </div>
        )}
      </SettingsGroup>
      <TranscribeFileBatchQueue
        onAddFiles={addBatchFiles}
        supportedExtensions={supportedExtensions}
        disabledReason={batchDisabledReason}
        notice={batchNotice}
      />
      <ConfirmationModal
        isOpen={showDurationLimitWarningDialog}
        onClose={() => setShowDurationLimitWarningDialog(false)}
        onConfirm={() => {
          void runTranscription();
        }}
        title={t("transcribeFile.durationLimitDialog.title", {
          provider: durationLimitWarningProvider ?? t("transcribeFile.title"),
        })}
        message={t("transcribeFile.durationLimitDialog.message", {
          provider: durationLimitWarningProvider ?? t("transcribeFile.title"),
          limitWarning: selectedFileDurationWarning ?? "",
        })}
        confirmText={t("transcribeFile.durationLimitDialog.confirm")}
        cancelText={t("transcribeFile.durationLimitDialog.cancel")}
        variant="warning"
      />
    </div>
  );
};

export default TranscribeFileSettings;
