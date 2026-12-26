import { useWebviewBusy } from "@/hooks/useWebviewBusy";
import React, { useEffect, useMemo, useReducer, useRef, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { useTranslation } from "react-i18next";
import { Copy, Check, FileCode2, FileText, ChevronDown } from "lucide-react";
import { confirm, save } from "@tauri-apps/plugin-dialog";
import { type as getOsType } from "@tauri-apps/plugin-os";
import { commands } from "@/bindings";
import { Button } from "../../ui/Button";
import { Collapse } from "../../ui/Collapse";
import { Dropdown } from "../../ui/Dropdown";
import { NameSortedDropdown } from "../../ui/NameSortedDropdown";
import { SettingContainer } from "../../ui/SettingContainer";
import { SettingsGroup } from "../../ui/SettingsGroup";
import { useSettings } from "../../../hooks/useSettings";
import { SttModelSelector } from "../SttModelSelector";
import {
  legacyLiveSttSelection,
  isGeminiLiveSelection,
  isElevenLabsLiveSelection,
  isReson8Selection,
  sttModelCapabilities,
  sttSupports,
  type SttModelSelection,
} from "../../../lib/sttModelSelection";
import { MicrophoneSelector } from "../MicrophoneSelector";
import { OutputDeviceSelector } from "../OutputDeviceSelector";
import type { GeminiLiveCompletionVariant } from "../../../overlay/plus_overlay_states";

type LiveSoundSegment = {
  speaker_id?: number | null;
  speakerId?: number | null;
  speaker_label?: string | null;
  speakerLabel?: string | null;
  text?: string;
  is_interim?: boolean;
  isInterim?: boolean;
  timestamp_ms?: number;
  timestampMs?: number;
};

type LiveSoundState = {
  active?: boolean;
  recording?: boolean;
  processing_llm?: boolean;
  processingLlm?: boolean;
  error_message?: string | null;
  errorMessage?: string | null;
  final_text?: string;
  finalText?: string;
  interim_text?: string;
  interimText?: string;
  segments?: LiveSoundSegment[];
  auto_stop_remaining_seconds?: number | null;
  autoStopRemainingSeconds?: number | null;
};

type SpeakerNameSetProfile = {
  id: string;
  name: string;
  speaker_names: string[];
};

type LiveSessionAction = "start" | "stop" | "clear" | "process";
type LiveSessionCommand =
  | "live_sound_transcription_start"
  | "live_sound_transcription_stop"
  | "live_sound_transcription_clear"
  | "live_sound_transcription_process";

type RetryableLiveSessionAction = {
  action: LiveSessionAction;
  command: LiveSessionCommand;
};

type LiveErrorState = {
  message: string | null;
  retryableAction: RetryableLiveSessionAction | null;
};

type LiveErrorUpdate = string | null | LiveErrorState;

const replaceLiveError = (
  _current: LiveErrorState,
  update: LiveErrorUpdate,
): LiveErrorState =>
  typeof update === "string" || update === null
    ? { message: update, retryableAction: null }
    : update;

const getRecording = (state: LiveSoundState) => Boolean(state.recording);

const getProcessing = (state: LiveSoundState) =>
  Boolean(state.processing_llm ?? state.processingLlm);

const getErrorMessage = (state: LiveSoundState) =>
  state.error_message ?? state.errorMessage ?? null;

const getFinalText = (state: LiveSoundState) =>
  String(state.final_text ?? state.finalText ?? "");

const getInterimText = (state: LiveSoundState) =>
  String(state.interim_text ?? state.interimText ?? "");

const getSegments = (state: LiveSoundState) =>
  Array.isArray(state.segments) ? state.segments : [];

const getAutoStopRemainingSeconds = (state: LiveSoundState) => {
  const value =
    state.auto_stop_remaining_seconds ?? state.autoStopRemainingSeconds ?? null;
  return typeof value === "number" && Number.isFinite(value) ? value : null;
};

const getSegmentSpeakerLabel = (segment: LiveSoundSegment) =>
  segment.speaker_label ?? segment.speakerLabel ?? null;

const getSegmentText = (segment: LiveSoundSegment) => String(segment.text ?? "");

const isInterimSegment = (segment: LiveSoundSegment) =>
  Boolean(segment.is_interim ?? segment.isInterim);

const getSegmentTimestampMs = (segment: LiveSoundSegment) =>
  segment.timestamp_ms ?? segment.timestampMs ?? null;

const formatTranscriptTimestamp = (timestampMs: number | null) => {
  if (timestampMs === null) return null;
  const totalSeconds = Math.max(0, Math.floor(timestampMs / 1_000));
  const hours = Math.floor(totalSeconds / 3_600);
  const minutes = Math.floor((totalSeconds % 3_600) / 60);
  const seconds = totalSeconds % 60;
  return [hours, minutes, seconds]
    .map((value) => String(value).padStart(2, "0"))
    .join(":");
};

interface NumericOverrideInputProps {
  value: number;
  min: number;
  max: number;
  step: number;
  onCommit: (value: number) => Promise<void>;
}

const NumericOverrideInput: React.FC<NumericOverrideInputProps> = ({
  value,
  min,
  max,
  step,
  onCommit,
}) => {
  const persistedDraft = String(value);
  const [draft, setDraft] = useState(persistedDraft);
  const editingRef = useRef(false);

  useEffect(() => {
    if (!editingRef.current) {
      setDraft(persistedDraft);
    }
  }, [persistedDraft]);

  const commit = async () => {
    editingRef.current = false;
    const trimmed = draft.trim();
    const nextValue = Number(trimmed);
    if (
      trimmed.length === 0 ||
      !Number.isInteger(nextValue) ||
      nextValue < min ||
      nextValue > max
    ) {
      setDraft(persistedDraft);
      return;
    }

    setDraft(String(nextValue));
    if (nextValue === value) {
      return;
    }

    try {
      await onCommit(nextValue);
    } catch {
      if (!editingRef.current) {
        setDraft(persistedDraft);
      }
    }
  };

  return (
    <input
      type="number"
      min={min}
      max={max}
      step={step}
      value={draft}
      onFocus={() => {
        editingRef.current = true;
      }}
      onChange={(event) => setDraft(event.target.value)}
      onBlur={() => void commit()}
      onKeyDown={(event) => {
        if (event.key === "Enter") {
          event.preventDefault();
          event.currentTarget.blur();
        }
      }}
      className="w-24 rounded border border-(--line,#333) bg-(--panel,#1a1a1a) px-2 py-1 text-[13px] text-(--ink,#e0e0e0)"
    />
  );
};

export const LiveSoundTranscriptionSettings: React.FC = () => {
  const { t } = useTranslation();
  const whatIsThisContentId = React.useId();
  const { settings, refreshSettings } = useSettings();
  const supportsSystemAudio = getOsType() === "windows";
  const [finalText, setFinalText] = useState("");
  const [interimText, setInterimText] = useState("");
  const [isRecording, setIsRecording] = useState(false);
  const [isProcessing, setIsProcessing] = useState(false);
  const [segments, setSegments] = useState<LiveSoundSegment[]>([]);
  const [{ message: errorMessage, retryableAction }, setErrorMessage] =
    useReducer(replaceLiveError, {
      message: null,
      retryableAction: null,
    });
  const [actionBusy, setActionBusy] = useState<null | "start" | "stop" | "clear" | "process">(null);
  const [sourceBusy, setSourceBusy] = useState(false);
  const [copied, setCopied] = useState(false);
  const [isSaving, setIsSaving] = useState(false);
  const [speakerNames, setSpeakerNames] = useState<Map<number, string>>(new Map());
  const [speakerFilter, setSpeakerFilter] = useState("all");
  const [editingSpeakerId, setEditingSpeakerId] = useState<number | null>(null);
  const [editValue, setEditValue] = useState("");
  const [selectedSpeakerNameProfileId, setSelectedSpeakerNameProfileId] = useState<string | null>(null);
  const [speakerNameProfileDraftName, setSpeakerNameProfileDraftName] = useState("");
  const [isSavingSpeakerNameProfile, setIsSavingSpeakerNameProfile] = useState(false);
  useWebviewBusy(actionBusy !== null || isSaving || isSavingSpeakerNameProfile || editingSpeakerId !== null || speakerNames.size > 0);
  const [autoStopInput, setAutoStopInput] = useState<string>("");
  const [autoStopRemainingSeconds, setAutoStopRemainingSeconds] = useState<number | null>(null);
  const [showWhatIsThis, setShowWhatIsThis] = useState(false);
  const [sessionSettingsCollapsed, setSessionSettingsCollapsed] = useState(true);
  const [geminiCompletionVariant, setGeminiCompletionVariant] =
    useState<GeminiLiveCompletionVariant | null>(null);
  const [liveSelectionReady, setLiveSelectionReady] = useState(false);

  const liveSelection = useMemo(() => {
    const storedSelection = settings?.live_sound_model_selection;
    return storedSelection &&
      sttModelCapabilities(storedSelection).workflows.includes("live")
      ? storedSelection
      : legacyLiveSttSelection(settings);
  }, [settings]);
  const liveSettingsInitializedRef = useRef(false);
  useEffect(() => {
    if (!settings || liveSettingsInitializedRef.current) return;
    liveSettingsInitializedRef.current = true;
    void invoke("initialize_live_sound_model_settings")
      .then(() => refreshSettings())
      .catch((initializationError) =>
        setErrorMessage(String(initializationError)),
      );
  }, [refreshSettings, settings]);
  const provider = liveSelection?.provider ?? null;
  const remoteIsGeminiLive = liveSelection
    ? isGeminiLiveSelection(liveSelection)
    : false;
  const remoteIsReson8Live = liveSelection
    ? isReson8Selection(liveSelection)
    : false;
  const remoteIsElevenLabsLive = liveSelection
    ? isElevenLabsLiveSelection(liveSelection)
    : false;
  const remoteLiveReady =
    remoteIsGeminiLive || remoteIsReson8Live || remoteIsElevenLabsLive;
  const liveGeminiMode = String(
    settings?.live_sound_gemini_mode ??
      settings?.gemini_live_mode ??
      "smart",
  );
  useEffect(() => {
    let active = true;
    setLiveSelectionReady(false);
    if (!liveSelection) {
      if (settings) {
        setSessionSettingsCollapsed(false);
      }
      return () => {
        active = false;
      };
    }

    void invoke<Array<{ ready: boolean }>>("stt_model_selections_readiness", {
      selections: [liveSelection],
    })
      .then((items) => {
        if (!active) return;
        const ready = items[0]?.ready === true;
        setLiveSelectionReady(ready);
        if (!ready) setSessionSettingsCollapsed(false);
      })
      .catch(() => {
        if (!active) return;
        setLiveSelectionReady(false);
        setSessionSettingsCollapsed(false);
      });

    return () => {
      active = false;
    };
  }, [liveSelection, settings]);
  const handleModelSelectionChange = async (selection: SttModelSelection) => {
    setSourceBusy(true);
    setLiveSelectionReady(false);
    setErrorMessage(null);
    try {
      await invoke("change_live_sound_model_selection", { selection });
      await refreshSettings();
    } catch (error) {
      setErrorMessage(
        error instanceof Error
          ? error.message
          : typeof error === "string"
            ? error
            : t("settings.liveSoundTranscription.session.actionFailed"),
      );
    } finally {
      setSourceBusy(false);
    }
  };

  const persistNumericOverride = async (command: string, value: number) => {
    setErrorMessage(null);
    try {
      await invoke(command, { value });
      await refreshSettings();
    } catch (error) {
      setErrorMessage(
        error instanceof Error
          ? error.message
          : typeof error === "string"
            ? error
            : t("settings.liveSoundTranscription.session.actionFailed"),
      );
      throw error;
    }
  };

  const providerLiveModeEnabled =
    provider === "remote_soniox"
      ? Boolean((settings as any)?.soniox_live_enabled ?? true)
      : provider === "remote_deepgram"
        ? Boolean((settings as any)?.deepgram_live_enabled ?? true)
        : provider === "remote_openai_compatible"
          ? remoteLiveReady
          : false;
  const liveModeEnabled = providerLiveModeEnabled;
  const autoStopMinutes = Number((settings as any)?.live_sound_auto_stop_minutes ?? 60);

  const liveSoundCaptureSource = supportsSystemAudio ? String(
    (settings as any)?.live_sound_capture_source ?? "system_output",
  ) : "microphone";
  const micEnabled = liveSoundCaptureSource === "microphone" || liveSoundCaptureSource === "both";
  const outputEnabled = liveSoundCaptureSource === "system_output" || liveSoundCaptureSource === "both";

  const liveProviderReady =
    Boolean(liveSelection) &&
    (provider === "remote_soniox" ||
      provider === "remote_deepgram" ||
      (provider === "remote_openai_compatible" && remoteLiveReady));
  const providerSupportsDiarization = liveSelection
    ? sttSupports(liveSelection, "diarization", "live")
    : false;
  const diarizationEnabled = Boolean(
    (settings as any)?.live_sound_enable_speaker_diarization ?? true,
  );
  const discoveredSpeakers = useMemo(() => {
    const seen = new Map<number, string>();
    for (const seg of segments) {
      const id = seg.speaker_id ?? seg.speakerId ?? null;
      if (id != null && !seen.has(id)) {
        seen.set(id, getSegmentSpeakerLabel(seg) ?? `Speaker ${id}`);
      }
    }
    return [...seen.entries()].map(([id, defaultName]) => ({ speakerId: id, defaultName }));
  }, [segments]);
  const speakerFilterOptions = useMemo(
    () => [
      {
        value: "all",
        label: t("settings.liveSoundTranscription.transcript.allSpeakers"),
      },
      ...discoveredSpeakers.map(({ speakerId, defaultName }) => ({
        value: String(speakerId),
        label: speakerNames.get(speakerId)?.trim() || defaultName,
      })),
    ],
    [discoveredSpeakers, speakerNames, t],
  );

  const savedSpeakerNameProfiles = useMemo<SpeakerNameSetProfile[]>(
    () =>
      ((settings as any)?.diarization_speaker_name_profiles ?? []).map((p: any) => ({
        id: String(p.id ?? ""),
        name: String(p.name ?? ""),
        speaker_names: Array.isArray(p.speaker_names)
          ? p.speaker_names.map((n: any) => String(n ?? ""))
          : [],
      })),
    [settings],
  );

  const selectedSpeakerNameProfile = useMemo(
    () => savedSpeakerNameProfiles.find((p) => p.id === selectedSpeakerNameProfileId) ?? null,
    [savedSpeakerNameProfiles, selectedSpeakerNameProfileId],
  );

  const speakerNameProfileOptions = useMemo(
    () => savedSpeakerNameProfiles.map((p) => ({ value: p.id, label: p.name })),
    [savedSpeakerNameProfiles],
  );

  const canPersistSpeakerNameProfile =
    discoveredSpeakers.length > 0 &&
    speakerNameProfileDraftName.trim().length > 0 &&
    discoveredSpeakers.some(({ speakerId }) => (speakerNames.get(speakerId) ?? "").trim().length > 0);

  const canApplySpeakerNameProfile = !!selectedSpeakerNameProfile && discoveredSpeakers.length > 0;
  const canUpdateSpeakerNameProfile = !!selectedSpeakerNameProfile && canPersistSpeakerNameProfile;

  const finalizedSegments = segments.filter(
    (segment) => !isInterimSegment(segment) && getSegmentText(segment).trim().length > 0,
  );
  const interimSegments = segments.filter(
    (segment) => isInterimSegment(segment) && getSegmentText(segment).trim().length > 0,
  );
  const selectedSpeakerId =
    speakerFilter === "all" ? null : Number(speakerFilter);
  const matchesSpeakerFilter = (segment: LiveSoundSegment) =>
    selectedSpeakerId === null ||
    (segment.speaker_id ?? segment.speakerId ?? null) === selectedSpeakerId;
  const visibleFinalizedSegments = finalizedSegments.filter(matchesSpeakerFilter);
  const visibleInterimSegments = interimSegments.filter(matchesSpeakerFilter);
  const hasVisibleSpeakerSegments =
    visibleFinalizedSegments.length > 0 || visibleInterimSegments.length > 0;

  useEffect(() => {
    if (
      speakerFilter !== "all" &&
      !discoveredSpeakers.some(
        ({ speakerId }) => String(speakerId) === speakerFilter,
      )
    ) {
      setSpeakerFilter("all");
    }
  }, [discoveredSpeakers, speakerFilter]);

  useEffect(() => {
    let active = true;
    const unlistenPromises: Array<Promise<() => void>> = [];

    const refreshState = async () => {
      try {
        const state = await invoke<LiveSoundState>("get_live_sound_transcription_state");
        if (!active) {
          return null;
        }
        setIsRecording(getRecording(state));
        setIsProcessing(getProcessing(state));
        setFinalText(getFinalText(state));
        setInterimText(getInterimText(state));
        setSegments(getSegments(state));
        setErrorMessage(getErrorMessage(state));
        setAutoStopRemainingSeconds(getAutoStopRemainingSeconds(state));
        return state;
      } catch {
        // Ignore polling failures.
        return null;
      }
    };

    const setup = async () => {
      unlistenPromises.push(
        listen<LiveSoundState>("live-sound-transcription-state", (event) => {
          if (!active) {
            return;
          }
          setIsRecording(getRecording(event.payload));
          setIsProcessing(getProcessing(event.payload));
          setFinalText(getFinalText(event.payload));
          setInterimText(getInterimText(event.payload));
          setSegments(getSegments(event.payload));
          setErrorMessage(getErrorMessage(event.payload));
          setAutoStopRemainingSeconds(getAutoStopRemainingSeconds(event.payload));
        }),
      );
      unlistenPromises.push(
        listen<{
          bindingId?: string;
          completionVariant?: GeminiLiveCompletionVariant;
        }>("gemini-live-time-limit-completed", event => {
          if (!active || event.payload.bindingId !== "live_sound_transcription") return;
          setGeminiCompletionVariant(
            event.payload.completionVariant === "partial" ? "partial" : "complete",
          );
          setIsRecording(false);
        }),
      );
      unlistenPromises.push(
        listen<LiveSoundState>("live_sound_transcription_state", (event) => {
          if (!active) {
            return;
          }
          setIsRecording(getRecording(event.payload));
          setIsProcessing(getProcessing(event.payload));
          setFinalText(getFinalText(event.payload));
          setInterimText(getInterimText(event.payload));
          setSegments(getSegments(event.payload));
          setErrorMessage(getErrorMessage(event.payload));
          setAutoStopRemainingSeconds(getAutoStopRemainingSeconds(event.payload));
        }),
      );
    };

    void (async () => {
      await setup();
      await refreshState();
    })();

    return () => {
      active = false;
      for (const unlistenPromise of unlistenPromises) {
        void unlistenPromise.then((unlisten) => unlisten());
      }
    };
  }, []);

  // Sync input field when settings load (only when not recording)
  useEffect(() => {
    if (!isRecording) {
      setAutoStopInput(autoStopMinutes === 0 ? "" : String(autoStopMinutes));
    }
  }, [autoStopMinutes, isRecording]);

  useEffect(() => {
    if (selectedSpeakerNameProfile) {
      setSpeakerNameProfileDraftName(selectedSpeakerNameProfile.name);
    }
  }, [selectedSpeakerNameProfile]);

  useEffect(() => {
    if (
      selectedSpeakerNameProfileId &&
      !savedSpeakerNameProfiles.some((p) => p.id === selectedSpeakerNameProfileId)
    ) {
      setSelectedSpeakerNameProfileId(null);
      setSpeakerNameProfileDraftName("");
    }
  }, [savedSpeakerNameProfiles, selectedSpeakerNameProfileId]);

  const runAction = async (
    action: LiveSessionAction,
    command: LiveSessionCommand,
  ) => {
    setActionBusy(action);
    setErrorMessage(null);
    if (action === "clear") {
      setSpeakerNames(new Map());
      setSelectedSpeakerNameProfileId(null);
      setSpeakerNameProfileDraftName("");
    }
    try {
      await invoke(command);
    } catch (error) {
      const message =
        error instanceof Error
          ? error.message
          : typeof error === "string"
            ? error
            : t("settings.liveSoundTranscription.session.actionFailed");
      setErrorMessage({
        message,
        retryableAction: { action, command },
      });
    } finally {
      setActionBusy(null);
    }
  };

  const handleCaptureSourceSelect = async (source: string) => {
    setSourceBusy(true);
    setErrorMessage(null);
    try {
      await invoke("change_live_sound_capture_source_setting", { source });
      await refreshSettings();
    } catch (error) {
      setErrorMessage(
        error instanceof Error
          ? error.message
          : typeof error === "string"
            ? error
            : t("settings.liveSoundTranscription.session.actionFailed"),
      );
    } finally {
      setSourceBusy(false);
    }
  };

  const handleSourceToggle = async (toggledMic: boolean, toggledOutput: boolean) => {
    // Prevent both being disabled — at least one must stay on.
    if (!toggledMic && !toggledOutput) return;
    const source = toggledMic && toggledOutput ? "both" : toggledMic ? "microphone" : "system_output";
    await handleCaptureSourceSelect(source);
  };

  const handleDiarizationToggle = async () => {
    setSourceBusy(true);
    setErrorMessage(null);
    try {
      await invoke("change_live_sound_speaker_diarization_setting", {
        enabled: !diarizationEnabled,
      });
      await refreshSettings();
    } catch (error) {
      setErrorMessage(
        error instanceof Error
          ? error.message
          : typeof error === "string"
            ? error
            : t("settings.liveSoundTranscription.session.actionFailed"),
      );
    } finally {
      setSourceBusy(false);
    }
  };

  const buildSpeakerNameProfileNames = () =>
    discoveredSpeakers.map(({ speakerId }) => speakerNames.get(speakerId)?.trim() ?? "");

  const persistSpeakerNameProfiles = async (nextProfiles: SpeakerNameSetProfile[]) => {
    const result = await commands.changeDiarizationSpeakerNameProfilesSetting(
      nextProfiles.map((p) => ({ id: p.id, name: p.name.trim(), speaker_names: p.speaker_names })),
    );
    if (result.status === "error") throw new Error(result.error);
    await refreshSettings();
  };

  const handleApplySpeakerNameProfile = () => {
    if (!selectedSpeakerNameProfile) return;
    setSpeakerNames((prev) => {
      const next = new Map(prev);
      discoveredSpeakers.forEach(({ speakerId }, index) => {
        const name = selectedSpeakerNameProfile.speaker_names[index]?.trim();
        if (name) next.set(speakerId, name);
        else next.delete(speakerId);
      });
      return next;
    });
  };

  const handleSaveSpeakerNameProfile = async () => {
    if (!canPersistSpeakerNameProfile) return;
    setIsSavingSpeakerNameProfile(true);
    setErrorMessage(null);
    try {
      const nextProfile: SpeakerNameSetProfile = {
        id: `speaker_names_${Date.now()}_${Math.random().toString(36).slice(2, 8)}`,
        name: speakerNameProfileDraftName.trim(),
        speaker_names: buildSpeakerNameProfileNames(),
      };
      await persistSpeakerNameProfiles([...savedSpeakerNameProfiles, nextProfile]);
      setSelectedSpeakerNameProfileId(nextProfile.id);
    } catch (error) {
      setErrorMessage(error instanceof Error ? error.message : String(error));
    } finally {
      setIsSavingSpeakerNameProfile(false);
    }
  };

  const handleUpdateSpeakerNameProfile = async () => {
    if (!selectedSpeakerNameProfile || !canPersistSpeakerNameProfile) return;
    setIsSavingSpeakerNameProfile(true);
    setErrorMessage(null);
    try {
      const updated: SpeakerNameSetProfile = {
        ...selectedSpeakerNameProfile,
        name: speakerNameProfileDraftName.trim(),
        speaker_names: buildSpeakerNameProfileNames(),
      };
      await persistSpeakerNameProfiles(
        savedSpeakerNameProfiles.map((p) => (p.id === updated.id ? updated : p)),
      );
    } catch (error) {
      setErrorMessage(error instanceof Error ? error.message : String(error));
    } finally {
      setIsSavingSpeakerNameProfile(false);
    }
  };

  const handleDeleteSpeakerNameProfile = async () => {
    if (!selectedSpeakerNameProfile) return;
    const confirmed = await confirm(
      t("transcribeFile.speakerNames.profileDeleteConfirm", { name: selectedSpeakerNameProfile.name }),
    );
    if (!confirmed) return;
    setIsSavingSpeakerNameProfile(true);
    setErrorMessage(null);
    try {
      await persistSpeakerNameProfiles(
        savedSpeakerNameProfiles.filter((p) => p.id !== selectedSpeakerNameProfile.id),
      );
      setSelectedSpeakerNameProfileId(null);
      setSpeakerNameProfileDraftName("");
    } catch (error) {
      setErrorMessage(error instanceof Error ? error.message : String(error));
    } finally {
      setIsSavingSpeakerNameProfile(false);
    }
  };

  const hasTranscript = finalText.trim().length > 0 || segments.some((s) => !isInterimSegment(s) && (s.text ?? "").trim().length > 0);
  const autoStopMinutesLeft =
    autoStopRemainingSeconds === null
      ? null
      : autoStopRemainingSeconds <= 0
        ? 0
        : Math.ceil(autoStopRemainingSeconds / 60);

  const getDisplayName = (segment: LiveSoundSegment): string | null => {
    const id = segment.speaker_id ?? segment.speakerId;
    if (id != null && speakerNames.has(id)) return speakerNames.get(id)!;
    return getSegmentSpeakerLabel(segment);
  };

  const handleSpeakerClick = (speakerId: number, currentDisplay: string) => {
    setEditingSpeakerId(speakerId);
    setEditValue(speakerNames.get(speakerId) ?? currentDisplay);
  };

  const commitSpeakerName = (speakerId: number) => {
    const trimmed = editValue.trim();
    setSpeakerNames((prev) => {
      const next = new Map(prev);
      if (trimmed) next.set(speakerId, trimmed);
      else next.delete(speakerId);
      return next;
    });
    setEditingSpeakerId(null);
    setEditValue("");
  };

  const buildPlainText = () => {
    const finalSegs = segments.filter((s) => !isInterimSegment(s) && (s.text ?? "").trim().length > 0);
    if (finalSegs.length === 0) return finalText.trim();
    const lines: string[] = [];
    let lastLabel: string | null = null;
    for (const seg of finalSegs) {
      const label = getDisplayName(seg);
      const text = getSegmentText(seg).trim();
      if (label && label !== lastLabel) {
        if (lines.length > 0) lines.push("");
        lines.push(`${label}:`);
        lastLabel = label;
      }
      lines.push(text);
    }
    return lines.join("\n");
  };

  const buildExportText = (format: "txt" | "md") => {
    const finalSegs = segments.filter(
      (segment) =>
        !isInterimSegment(segment) && getSegmentText(segment).trim().length > 0,
    );
    if (finalSegs.length === 0) return finalText.trim();

    const blocks = finalSegs.map((segment) => {
      const timestamp = formatTranscriptTimestamp(
        getSegmentTimestampMs(segment),
      );
      const displayName = getDisplayName(segment)?.replace(/[\r\n]+/g, " ");
      const heading = [timestamp ? `[${timestamp}]` : null, displayName]
        .filter(Boolean)
        .join(" ");
      const text = getSegmentText(segment).trim();
      return format === "md"
        ? `${heading ? `## ${heading}\n\n` : ""}${text}`
        : `${heading ? `${heading}\n` : ""}${text}`;
    });
    return format === "md"
      ? `# ${t("settings.liveSoundTranscription.transcript.exportTitle")}\n\n${blocks.join("\n\n")}`
      : blocks.join("\n\n");
  };

  const handleCopy = async () => {
    try {
      await navigator.clipboard.writeText(buildPlainText());
      setCopied(true);
      setTimeout(() => setCopied(false), 2000);
    } catch {
      // ignore
    }
  };

  const handleSaveFile = async (format: "txt" | "md") => {
    const isMarkdown = format === "md";
    const path = await save({
      filters: [
        {
          name: isMarkdown ? "Markdown" : "Text",
          extensions: [format],
        },
      ],
      defaultPath: `live-transcript-${new Date()
        .toISOString()
        .slice(0, 19)
        .replace(/[T:]/g, "-")}.${format}`,
    });
    if (!path) return;
    setIsSaving(true);
    try {
      await invoke("save_live_sound_transcript", {
        path,
        content: buildExportText(format),
      });
    } catch (error) {
      setErrorMessage(
        error instanceof Error
          ? error.message
          : typeof error === "string"
            ? error
            : t("settings.liveSoundTranscription.session.actionFailed"),
      );
    } finally {
      setIsSaving(false);
    }
  };

  return (
    <div className="max-w-3xl w-full mx-auto space-y-8 pb-12">
      <div className="rounded-lg border border-(--line-faint,#2a2a2a) bg-(--well,#111111)">
        <button
          type="button"
          onClick={() => setShowWhatIsThis((v) => !v)}
          aria-expanded={showWhatIsThis}
          aria-controls={whatIsThisContentId}
          className="w-full flex items-center justify-between px-4 py-3 text-left focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-inset focus-visible:ring-(--accent,#ff4d8d)/60"
        >
          <span className="text-[13px] text-(--ink-4,#8a8a8a) hover:text-(--ink-2,#c0c0c0) transition-colors">
            {t("settings.liveSoundTranscription.whatIsThis.toggle")}
          </span>
          <ChevronDown
            size={14}
            className={`text-(--ink-4,#666) transition-transform duration-200 ${showWhatIsThis ? "rotate-180" : ""}`}
          />
        </button>
        <Collapse open={showWhatIsThis}>
          <div id={whatIsThisContentId} className="px-4 pb-4">
            <p className="text-[13px] text-(--ink-3,#9a9a9a) leading-relaxed whitespace-pre-line">
              {t("settings.liveSoundTranscription.whatIsThis.content")}
            </p>
          </div>
        </Collapse>
      </div>
      <SettingsGroup
        id="settings-live-session"
        title={t("settings.liveSoundTranscription.title")}
        description={t(supportsSystemAudio ? "settings.liveSoundTranscription.description" : "settings.liveSoundTranscription.audio.microphoneOnly")}
      >
        <SettingContainer
          title={t("settings.liveSoundTranscription.session.title")}
          description={t("settings.liveSoundTranscription.session.description")}
          grouped={true}
          layout="stacked"
        >
          <div className="space-y-4">
            {!liveSelection ? (
              <div className="rounded-lg border border-amber-500/25 bg-amber-500/10 px-4 py-3 text-sm text-amber-100">
                {t("settings.liveSoundTranscription.session.selectModel")}
              </div>
            ) : !liveProviderReady ? (
              <div className="rounded-lg border border-amber-500/25 bg-amber-500/10 px-4 py-3 text-sm text-amber-100">
                {t("settings.liveSoundTranscription.session.remoteOnly")}
              </div>
            ) : null}

            {geminiCompletionVariant && (
              <div className="rounded-lg border border-sky-400/30 bg-sky-400/10 px-4 py-3 text-sm text-sky-100">
                <p className="font-semibold">
                  {t("overlay.geminiLiveCompletion.title", "Gemini Live session completed")}
                </p>
                <p className="mt-1">
                  {t(
                    geminiCompletionVariant === "partial"
                      ? "overlay.geminiLiveCompletion.partial"
                      : "overlay.geminiLiveCompletion.complete",
                    geminiCompletionVariant === "partial"
                      ? "The model's time limit was reached. A partial transcript was recovered and saved. Review the last words before continuing."
                      : "The model's time limit was reached. Your transcript was finalized and saved. Start a new session to continue.",
                  )}
                </p>
                <Button variant="secondary" className="mt-3" onClick={() => setGeminiCompletionVariant(null)}>
                  {t("common.dismiss", "Dismiss")}
                </Button>
              </div>
            )}

            {errorMessage && (
              <div
                role="alert"
                className="flex flex-wrap items-center justify-between gap-3 rounded-lg border border-[#6b2c2c] bg-[#351616]/80 px-4 py-3 text-sm text-[#ffd4d4]"
              >
                <span>{errorMessage}</span>
                {retryableAction && (
                  <Button
                    type="button"
                    variant="secondary"
                    size="sm"
                    disabled={actionBusy !== null}
                    onClick={() =>
                      void runAction(
                        retryableAction.action,
                        retryableAction.command,
                      )
                    }
                  >
                    {t("common.retry", "Retry")}
                  </Button>
                )}
              </div>
            )}

          </div>
        </SettingContainer>
      </SettingsGroup>

      <div className="sticky top-3 z-40 space-y-2 rounded-xl border border-(--accent,#9b5de5)/35 bg-(--well,#111111)/95 p-3 shadow-[0_12px_32px_rgba(0,0,0,0.45)] backdrop-blur-md">
        <div className="flex flex-wrap gap-2">
          <Button
            variant="primary"
            disabled={
              !liveProviderReady ||
              !liveSelectionReady ||
              !liveModeEnabled ||
              isRecording ||
              isProcessing ||
              sourceBusy ||
              actionBusy !== null
            }
            onClick={() =>
              void runAction("start", "live_sound_transcription_start")
            }
          >
            {actionBusy === "start"
              ? t("settings.liveSoundTranscription.session.starting")
              : t("settings.liveSoundTranscription.session.start")}
          </Button>
          <Button
            variant="danger"
            disabled={!isRecording || sourceBusy || actionBusy !== null}
            onClick={() =>
              void runAction("stop", "live_sound_transcription_stop")
            }
          >
            {actionBusy === "stop"
              ? t("settings.liveSoundTranscription.session.stopping")
              : t("settings.liveSoundTranscription.session.stop")}
          </Button>
          <Button
            variant="secondary"
            disabled={
              sourceBusy ||
              actionBusy !== null ||
              isProcessing ||
              (finalText.trim().length === 0 && interimText.trim().length === 0)
            }
            onClick={() =>
              void runAction("clear", "live_sound_transcription_clear")
            }
          >
            {actionBusy === "clear"
              ? t("settings.liveSoundTranscription.session.clearing")
              : t("settings.liveSoundTranscription.session.clear")}
          </Button>
          <Button
            variant="secondary"
            disabled={
              sourceBusy ||
              actionBusy !== null ||
              isProcessing ||
              isRecording ||
              finalText.trim().length === 0
            }
            onClick={() =>
              void runAction("process", "live_sound_transcription_process")
            }
          >
            {actionBusy === "process" || isProcessing
              ? t("settings.liveSoundTranscription.session.processing")
              : t("settings.liveSoundTranscription.session.process")}
          </Button>
        </div>

        <p className="text-sm text-(--ink-3,#9a9a9a)">
          {isRecording
            ? t("settings.liveSoundTranscription.session.recordingHint")
            : t("settings.liveSoundTranscription.session.idleHint")}
        </p>
      </div>

      <SettingsGroup
        id="live-monitor-session-settings"
        title={t("settings.liveSoundTranscription.session.settingsTitle")}
        description={t("settings.liveSoundTranscription.session.settingsDescription")}
        collapsible
        collapsed={sessionSettingsCollapsed}
        onCollapsedChange={setSessionSettingsCollapsed}
        collapseLabel={t("settings.liveSoundTranscription.session.hideSettings")}
        expandLabel={t("settings.liveSoundTranscription.session.showSettings")}
      >
        <SettingContainer
          title={t("settings.liveSoundTranscription.session.settingsTitle")}
          description={t("settings.liveSoundTranscription.session.settingsDescription")}
          grouped={true}
          layout="stacked"
        >
          <div className="space-y-4">
            <div className="grid gap-3 md:grid-cols-2">
              <div className="rounded-lg border border-(--line,#333333) bg-(--well,#121212)/70 px-4 py-3 md:col-span-2">
                <SttModelSelector
                  workflow="live"
                  selection={liveSelection}
                  onChange={handleModelSelectionChange}
                  disabled={
                    sourceBusy ||
                    isRecording ||
                    actionBusy !== null
                  }
                />
              </div>
              <div className="rounded-lg border border-(--line,#333333) bg-(--well,#121212)/70 px-4 py-3">
                <p className="text-[11px] multi:text-xs uppercase tracking-[0.18em] text-(--ink-4,#8a8a8a) multi:normal-case multi:tracking-[inherit]">
                  {t("settings.liveSoundTranscription.session.liveModeLabel")}
                </p>
                <p className="mt-1 text-sm font-medium text-(--ink,#f5f5f5)">
                  {liveModeEnabled
                    ? t("settings.liveSoundTranscription.session.enabled")
                    : t("settings.liveSoundTranscription.session.disabled")}
                </p>
              </div>
              {providerSupportsDiarization && (
                <div className="rounded-lg border border-(--line,#333333) bg-(--well,#121212)/70 px-4 py-3">
                  <p className="text-[11px] multi:text-xs uppercase tracking-[0.18em] text-(--ink-4,#8a8a8a) multi:normal-case multi:tracking-[inherit]">
                    {t("settings.liveSoundTranscription.session.diarizationLabel")}
                  </p>
                  <p className="mt-1 text-sm font-medium text-(--ink,#f5f5f5)">
                    {diarizationEnabled
                      ? t("settings.liveSoundTranscription.session.enabled")
                      : t("settings.liveSoundTranscription.session.disabled")}
                  </p>
                </div>
              )}
            </div>

            {providerSupportsDiarization && !diarizationEnabled && (
              <div className="rounded-lg border border-amber-500/25 bg-amber-500/10 px-4 py-3 text-sm text-amber-100">
                {t("settings.liveSoundTranscription.session.diarizationDisabledHint")}
              </div>
            )}

            {remoteIsGeminiLive && (
              <div className="space-y-3 rounded-lg border border-amber-400/30 bg-amber-400/10 px-4 py-3">
                <p className="text-sm text-amber-100">
                  {t(
                    "settings.gemini.liveLimitWarning",
                    "Gemini Live supports sessions up to 10 minutes. AivoRelay automatically finalizes at 9:50 to preserve the transcript.",
                  )}
                </p>
                <div className="flex items-center justify-between gap-3">
                  <div>
                    <p className="text-sm font-medium text-(--ink,#f5f5f5)">
                      {t("settings.gemini.liveMode.title", "Live transcription mode")}
                    </p>
                    <p className="text-xs text-(--ink-3,#9a9a9a)">
                      {liveGeminiMode === "smart"
                        ? t("settings.gemini.liveMode.smartHelp", "Smart removes disfluencies and applies readable formatting.")
                        : t("settings.gemini.liveMode.verbatimHelp", "Verbatim preserves fillers, repetitions, and false starts.")}
                    </p>
                  </div>
                  <Dropdown
                    selectedValue={liveGeminiMode}
                    options={[
                      { value: "smart", label: t("settings.gemini.mode.smart", "Smart") },
                      { value: "verbatim", label: t("settings.gemini.mode.verbatim", "Verbatim") },
                    ]}
                    onSelect={async value => {
                      if (!value) return;
                      await invoke("change_live_sound_gemini_mode", {
                        mode: value,
                      });
                      await refreshSettings();
                    }}
                    disabled={isRecording || sourceBusy || actionBusy !== null}
                  />
                </div>
              </div>
            )}

            {remoteIsReson8Live && (
              <div className="rounded-lg border border-emerald-400/25 bg-emerald-400/5 px-4 py-3 text-sm text-emerald-100">
                {t(
                  "modelSelector.remoteApiRows.reson8.description",
                  "Live dictation and Live Monitor stream interim previews and finalized speech chunks over WebSocket. Also supports prerecorded file transcription.",
                )}
              </div>
            )}

            {remoteIsElevenLabsLive && (
              <div className="rounded-lg border border-cyan-400/25 bg-cyan-400/5 px-4 py-3 text-sm text-cyan-100">
                {t(
                  "settings.liveSoundTranscription.elevenlabs.liveNotice",
                  "ElevenLabs Scribe v3 Live streams both interim previews and finalized speech segments over WebSocket, supports live Speaker Diarization with automatic speaker merge consolidation, and uses the active profile/global language hint and Custom Words (keyterm_library).",
                )}
              </div>
            )}

            {providerSupportsDiarization && (
              <div
                id="live-monitor-diarization"
                tabIndex={-1}
                className="flex flex-wrap items-center gap-3 rounded-lg border border-(--line,#333333) bg-(--well,#121212)/50 px-4 py-3 outline-none"
              >
                <div className="min-w-0 flex-1">
                  <p className="text-sm font-medium text-(--ink,#f5f5f5)">
                    {t("settings.liveSoundTranscription.session.diarizationToggleTitle")}
                  </p>
                  <p className="text-xs text-(--ink-3,#9a9a9a)">
                    {t("settings.liveSoundTranscription.session.diarizationToggleDescription")}
                  </p>
                </div>
                <Button
                  variant={diarizationEnabled ? "secondary" : "primary"}
                  disabled={sourceBusy || actionBusy !== null || isRecording}
                  onClick={() => void handleDiarizationToggle()}
                >
                  {diarizationEnabled
                    ? t("settings.liveSoundTranscription.session.diarizationTurnOff")
                    : t("settings.liveSoundTranscription.session.diarizationTurnOn")}
                </Button>
              </div>
            )}

            <div className="flex items-center gap-2">
              <span className="text-sm text-(--ink-3,#9a9a9a)">
                {t("settings.liveSoundTranscription.session.autoStop")}
              </span>
              <input
                type="number"
                min={0}
                max={480}
                className={[
                  "w-16 rounded border bg-(--well,#0f0f0f) px-2 py-1 text-center text-sm focus:outline-none",
                  isRecording
                    ? "border-(--line-faint,#2a2a2a) text-(--ink-4,#555) cursor-not-allowed"
                    : "border-(--line,#333333) text-(--ink,#f5f5f5) focus:border-(--accent,#9b5de5)",
                ].join(" ")}
                value={isRecording ? (autoStopMinutesLeft ?? autoStopMinutes) : autoStopInput}
                disabled={isRecording}
                onChange={(e) => setAutoStopInput(e.target.value)}
                onBlur={async () => {
                  const parsed = parseInt(autoStopInput, 10);
                  const value = Number.isNaN(parsed) || parsed < 0 ? 0 : Math.min(parsed, 480);
                  setAutoStopInput(value === 0 ? "" : String(value));
                  const result = await commands.setLiveSoundAutoStopMinutes(value);
                  if (result.status === "error") setErrorMessage(result.error);
                  else await refreshSettings();
                }}
              />
              <span className="text-sm text-(--ink-3,#9a9a9a)">
                {isRecording && autoStopMinutesLeft !== null
                  ? t("settings.liveSoundTranscription.session.autoStopLeft")
                  : t("settings.liveSoundTranscription.session.autoStopMinutes")}
              </span>
            </div>

          </div>
        </SettingContainer>
      </SettingsGroup>

      <SettingsGroup
        id="settings-live-transcript"
        title={t("settings.liveSoundTranscription.transcript.title")}
        description={t("settings.liveSoundTranscription.transcript.description")}
      >
        <SettingContainer
          title={t("settings.liveSoundTranscription.transcript.previewTitle")}
          description={t("settings.liveSoundTranscription.transcript.previewDescription")}
          grouped={true}
          layout="stacked"
        >
          <div className="space-y-3">
            {discoveredSpeakers.length > 0 && (
              <div className="flex flex-wrap items-center justify-between gap-2">
                <span className="text-xs text-(--ink-4,#8a8a8a)">
                  {t("settings.liveSoundTranscription.transcript.filterSpeaker")}
                </span>
                <NameSortedDropdown
                  sortKey="live-speaker-filter"
                  fixedDirection="asc"
                  pinnedValues={["all"]}
                  className="w-full sm:w-56"
                  selectedValue={speakerFilter}
                  options={speakerFilterOptions}
                  onSelect={setSpeakerFilter}
                  ariaLabel={t(
                    "settings.liveSoundTranscription.transcript.filterSpeaker",
                  )}
                  dropUp={false}
                />
              </div>
            )}
            {segments.length === 0 ? (
              <div className="rounded-lg border border-dashed border-(--line,#333333) bg-(--well,#111111)/60 px-4 py-6 text-sm text-(--ink-4,#8a8a8a)">
                {t("settings.liveSoundTranscription.transcript.empty")}
              </div>
            ) : !hasVisibleSpeakerSegments ? (
              <div className="rounded-lg border border-dashed border-(--line,#333333) bg-(--well,#111111)/60 px-4 py-6 text-sm text-(--ink-4,#8a8a8a)">
                {t("settings.liveSoundTranscription.transcript.noSpeakerResults")}
              </div>
            ) : (
              <div className="space-y-3">
                {visibleFinalizedSegments.map((segment, index) => {
                  const speakerId = segment.speaker_id ?? segment.speakerId ?? null;
                  const displayName = getDisplayName(segment);
                  const isEditing = speakerId != null && editingSpeakerId === speakerId;
                  return (
                    <div
                      key={`final-${index}`}
                      className="rounded-lg border border-(--line,#333333) bg-(--well,#121212)/70 px-4 py-3"
                    >
                      {displayName && (
                        isEditing ? (
                          <input
                            autoFocus
                            className="text-[11px] multi:text-xs uppercase tracking-[0.18em] text-(--ink-2,#c0c0c0) bg-transparent border-b border-(--line-strong,#555) outline-none w-full mb-0 multi:normal-case multi:tracking-[inherit]"
                            value={editValue}
                            placeholder={t("settings.liveSoundTranscription.transcript.speakerNamePlaceholder")}
                            onChange={(e) => setEditValue(e.target.value)}
                            onBlur={() => speakerId != null && commitSpeakerName(speakerId)}
                            onKeyDown={(e) => {
                              if (e.key === "Enter" && speakerId != null) commitSpeakerName(speakerId);
                              if (e.key === "Escape") { setEditingSpeakerId(null); setEditValue(""); }
                            }}
                          />
                        ) : (
                          <button
                            className="text-[11px] multi:text-xs uppercase tracking-[0.18em] text-(--ink-4,#8a8a8a) hover:text-(--ink-3,#bbbbbb) text-left transition-colors multi:normal-case multi:tracking-[inherit]"
                            title={t("settings.liveSoundTranscription.transcript.speakerNameHint")}
                            onClick={() => speakerId != null && handleSpeakerClick(speakerId, displayName)}
                          >
                            {displayName}
                          </button>
                        )
                      )}
                      <p className="mt-1 whitespace-pre-wrap text-sm text-(--ink,#f5f5f5)">
                        {getSegmentText(segment)}
                      </p>
                    </div>
                  );
                })}
                {visibleInterimSegments.map((segment, index) => (
                  <div
                    key={`interim-${index}`}
                    className="rounded-lg border border-dashed border-(--line,#3a3a3a) bg-(--well,#111111)/60 px-4 py-3"
                  >
                    <p className="text-[11px] multi:text-xs uppercase tracking-[0.18em] text-(--ink-4,#8a8a8a) multi:normal-case multi:tracking-[inherit]">
                      {getSegmentSpeakerLabel(segment) ??
                        t("settings.liveSoundTranscription.transcript.interimLabel")}
                    </p>
                    <p className="mt-1 whitespace-pre-wrap text-sm text-(--ink-2,#d0d0d0)">
                      {getSegmentText(segment)}
                    </p>
                  </div>
                ))}
              </div>
            )}
            {interimText.trim().length > 0 && (
              <p className="text-xs text-(--ink-3,#9a9a9a)">
                {t("settings.liveSoundTranscription.transcript.interimActive")}
              </p>
            )}
            {hasTranscript && (
              <div className="flex flex-wrap gap-2 pt-1">
                <Button
                  variant="ghost"
                  size="sm"
                  onClick={() => void handleCopy()}
                  className="flex items-center gap-1"
                >
                  {copied ? (
                    <>
                      <Check className="w-3 h-3" />
                      {t("settings.liveSoundTranscription.transcript.copied")}
                    </>
                  ) : (
                    <>
                      <Copy className="w-3 h-3" />
                      {t("settings.liveSoundTranscription.transcript.copy")}
                    </>
                  )}
                </Button>
                <Button
                  variant="ghost"
                  size="sm"
                  disabled={isSaving}
                  onClick={() => void handleSaveFile("txt")}
                  className="flex items-center gap-1"
                >
                  <FileText className="w-3 h-3" />
                  {isSaving
                    ? t("settings.liveSoundTranscription.transcript.saving")
                    : t("settings.liveSoundTranscription.transcript.saveTxt")}
                </Button>
                <Button
                  variant="ghost"
                  size="sm"
                  disabled={isSaving}
                  onClick={() => void handleSaveFile("md")}
                  className="flex items-center gap-1"
                >
                  <FileCode2 className="w-3 h-3" />
                  {isSaving
                    ? t("settings.liveSoundTranscription.transcript.saving")
                    : t(
                        "settings.liveSoundTranscription.transcript.saveMarkdown",
                      )}
                </Button>
                <Button
                  variant="ghost"
                  size="sm"
                  disabled={actionBusy !== null}
                  onClick={() => void runAction("clear", "live_sound_transcription_clear")}
                  className="flex items-center gap-1"
                >
                  {actionBusy === "clear"
                    ? t("settings.liveSoundTranscription.session.clearing")
                    : t("settings.liveSoundTranscription.session.clear")}
                </Button>
              </div>
            )}
          </div>
        </SettingContainer>
      </SettingsGroup>

      {providerSupportsDiarization &&
        (provider === "remote_soniox" || provider === "remote_deepgram") && (
        <SettingsGroup
          id="settings-live-endpoint-settings"
          title={t("settings.liveSoundTranscription.sessionOverrides.title")}
          description={t("settings.liveSoundTranscription.sessionOverrides.description")}
        >
        <SettingContainer
          title={t("settings.liveSoundTranscription.sessionOverrides.endpointDetectionLabel")}
          description={t("settings.liveSoundTranscription.sessionOverrides.endpointDetectionHint")}
          grouped={true}
          layout="stacked"
        >
          {(() => {
            const currentValue = provider === "remote_soniox"
                ? Boolean(
                  (settings as any)?.live_sound_soniox_endpoint_detection ??
                    (settings as any)?.soniox_enable_endpoint_detection ??
                    true,
                )
              : Boolean(
                  (settings as any)?.live_sound_deepgram_endpointing_enabled ??
                    (settings as any)?.deepgram_endpointing_enabled ??
                    true,
                );
            const command = provider === "remote_soniox"
              ? "set_live_sound_soniox_endpoint_detection"
              : "set_live_sound_deepgram_endpointing_enabled";
            return (
              <Button
                variant={currentValue ? "secondary" : "ghost"}
                size="sm"
                onClick={async () => {
                  await invoke(command, { value: !currentValue });
                  await refreshSettings();
                }}
              >
                {currentValue
                  ? t("settings.liveSoundTranscription.sessionOverrides.on")
                  : t("settings.liveSoundTranscription.sessionOverrides.off")}
              </Button>
            );
          })()}
        </SettingContainer>

        {provider === "remote_soniox" && (
          <SettingContainer
            title={t("settings.liveSoundTranscription.sessionOverrides.maxEndpointDelayLabel")}
            description={t("settings.liveSoundTranscription.sessionOverrides.maxEndpointDelayHint")}
            grouped={true}
            layout="stacked"
          >
            {(() => {
              const currentValue = Number(
                (settings as any)?.live_sound_soniox_max_endpoint_delay_ms ??
                  (settings as any)?.soniox_max_endpoint_delay_ms ??
                  2000,
              );
              return (
                <NumericOverrideInput
                  value={currentValue}
                  min={500}
                  max={3000}
                  step={100}
                  onCommit={(value) =>
                    persistNumericOverride(
                      "set_live_sound_soniox_max_endpoint_delay_ms",
                      value,
                    )
                  }
                />
              );
            })()}
          </SettingContainer>
        )}

        {provider === "remote_deepgram" && (
          <SettingContainer
            title={t("settings.liveSoundTranscription.sessionOverrides.endpointingMsLabel")}
            description={t("settings.liveSoundTranscription.sessionOverrides.endpointingMsHint")}
            grouped={true}
            layout="stacked"
          >
            {(() => {
              const currentValue = Number(
                (settings as any)?.live_sound_deepgram_endpointing_ms ??
                  (settings as any)?.deepgram_endpointing_ms ??
                  10,
              );
              return (
                <NumericOverrideInput
                  value={currentValue}
                  min={10}
                  max={5000}
                  step={10}
                  onCommit={(value) =>
                    persistNumericOverride(
                      "set_live_sound_deepgram_endpointing_ms",
                      value,
                    )
                  }
                />
              );
            })()}
          </SettingContainer>
        )}
        </SettingsGroup>
      )}

      {providerSupportsDiarization && (
        <SettingsGroup
          id="settings-live-speaker-names"
        title={t("settings.liveSoundTranscription.speakerNames.title")}
        description={t("settings.liveSoundTranscription.speakerNames.hint")}
      >
        <SettingContainer
          title={t("settings.liveSoundTranscription.speakerNames.cardsTitle")}
          description=""
          grouped={true}
          layout="stacked"
        >
          {discoveredSpeakers.length === 0 ? (
            <p className="text-sm text-(--ink-4,#8a8a8a)">
              {t("settings.liveSoundTranscription.speakerNames.noSpeakers")}
            </p>
          ) : (
            <div className="space-y-2">
              {discoveredSpeakers.map(({ speakerId, defaultName }) => (
                <div key={speakerId} className="flex items-center gap-3">
                  <span className="w-28 shrink-0 text-xs text-(--ink-4,#8a8a8a) truncate">
                    {defaultName}
                  </span>
                  <input
                    type="text"
                    className="min-w-0 flex-1 rounded border border-(--line,#333333) bg-(--well,#0f0f0f) px-3 py-1.5 text-sm text-(--ink,#f5f5f5) focus:border-(--accent,#9b5de5) focus:outline-none"
                    placeholder={t("settings.liveSoundTranscription.speakerNames.inputPlaceholder")}
                    value={speakerNames.get(speakerId) ?? ""}
                    onChange={(e) => {
                      const val = e.target.value;
                      setSpeakerNames((prev) => {
                        const next = new Map(prev);
                        if (val) next.set(speakerId, val);
                        else next.delete(speakerId);
                        return next;
                      });
                    }}
                  />
                </div>
              ))}
            </div>
          )}
        </SettingContainer>

        <SettingContainer
          title={t("transcribeFile.speakerNames.profilesTitle")}
          description={t("transcribeFile.speakerNames.profilesHint")}
          grouped={true}
          layout="stacked"
        >
          <div className="grid gap-3 lg:grid-cols-[minmax(0,1.1fr)_minmax(0,1fr)]">
            <div className="space-y-2">
              <label className="text-xs text-(--ink-4,#808080)">
                {t("transcribeFile.speakerNames.savedProfiles")}
              </label>
              <NameSortedDropdown
                sortKey="live-speaker-name-profiles"
                className="w-full"
                selectedValue={selectedSpeakerNameProfileId}
                options={speakerNameProfileOptions}
                onSelect={setSelectedSpeakerNameProfileId}
                placeholder={t("transcribeFile.speakerNames.profilePlaceholder")}
                disabled={speakerNameProfileOptions.length === 0 || isSavingSpeakerNameProfile}
              />
            </div>
            <div className="space-y-2">
              <label className="text-xs text-(--ink-4,#808080)">
                {t("transcribeFile.speakerNames.profileNameLabel")}
              </label>
              <input
                type="text"
                value={speakerNameProfileDraftName}
                onChange={(e) => setSpeakerNameProfileDraftName(e.target.value)}
                className="w-full rounded border border-(--line,#333333) bg-(--well,#0f0f0f) px-3 py-2 text-sm text-(--ink,#f5f5f5) focus:border-(--accent,#9b5de5) focus:outline-none"
                placeholder={t("transcribeFile.speakerNames.profileNamePlaceholder")}
                disabled={isSavingSpeakerNameProfile}
              />
            </div>
          </div>
          <div className="mt-3 flex flex-wrap gap-2">
            <Button
              variant="secondary"
              size="sm"
              disabled={!canApplySpeakerNameProfile || isSavingSpeakerNameProfile}
              onClick={handleApplySpeakerNameProfile}
            >
              {t("transcribeFile.speakerNames.applyProfile")}
            </Button>
            <Button
              variant="secondary"
              size="sm"
              disabled={!canPersistSpeakerNameProfile || isSavingSpeakerNameProfile}
              onClick={() => void handleSaveSpeakerNameProfile()}
            >
              {t("transcribeFile.speakerNames.saveProfile")}
            </Button>
            <Button
              variant="secondary"
              size="sm"
              disabled={!canUpdateSpeakerNameProfile || isSavingSpeakerNameProfile}
              onClick={() => void handleUpdateSpeakerNameProfile()}
            >
              {t("transcribeFile.speakerNames.updateProfile")}
            </Button>
            <Button
              variant="danger"
              size="sm"
              disabled={!selectedSpeakerNameProfile || isSavingSpeakerNameProfile}
              onClick={() => void handleDeleteSpeakerNameProfile()}
            >
              {t("transcribeFile.speakerNames.deleteProfile")}
            </Button>
          </div>
        </SettingContainer>
        </SettingsGroup>
      )}

      <SettingsGroup title={t("settings.sound.title")}>
        {!supportsSystemAudio && (
          <p className="px-4 py-3 text-sm text-(--ink-3,#9a9a9a)">
            {t("settings.liveSoundTranscription.audio.microphoneOnly", "Live Monitor uses the microphone on this platform. System audio capture is currently available on Windows.")}
          </p>
        )}
        <div className={micEnabled ? "rounded-xl ring-2 ring-emerald-500/40" : undefined}>
          {micEnabled && (
            <div className="px-4 pt-3 pb-0">
              <span className="inline-flex items-center gap-1.5 rounded-full bg-emerald-500/15 px-2.5 py-1 text-xs font-semibold text-emerald-400">
                <span className="h-1.5 w-1.5 rounded-full bg-emerald-400" />
                {t("settings.liveSoundTranscription.audio.listening")}
              </span>
            </div>
          )}
          <MicrophoneSelector
            settingKey="live_sound_microphone"
            descriptionMode="tooltip"
            grouped={true}
            disabled={sourceBusy || isRecording || actionBusy !== null}
            titleOverride={t("settings.liveSoundTranscription.audio.microphoneTitle")}
          />
          <SettingContainer
            id="settings-live-microphone-source"
            title={t("settings.liveSoundTranscription.audio.microphoneToggle")}
            description={t("settings.liveSoundTranscription.audio.microphoneToggleDescription")}
            grouped={true}
          >
            <Button
              variant={micEnabled ? "secondary" : "primary"}
              disabled={sourceBusy || isRecording || actionBusy !== null || (micEnabled && !outputEnabled)}
              onClick={() => void handleSourceToggle(!micEnabled, outputEnabled)}
            >
              {micEnabled && !outputEnabled
                ? t("settings.liveSoundTranscription.audio.onlySource")
                : micEnabled
                  ? t("settings.liveSoundTranscription.audio.sourceDisable")
                  : t("settings.liveSoundTranscription.audio.sourceEnable")}
            </Button>
          </SettingContainer>
        </div>
        {supportsSystemAudio && <div className={outputEnabled ? "rounded-xl ring-2 ring-emerald-500/40" : undefined}>
          {outputEnabled && (
            <div className="px-4 pt-3 pb-0">
              <span className="inline-flex items-center gap-1.5 rounded-full bg-emerald-500/15 px-2.5 py-1 text-xs font-semibold text-emerald-400">
                <span className="h-1.5 w-1.5 rounded-full bg-emerald-400" />
                {t("settings.liveSoundTranscription.audio.listening")}
              </span>
            </div>
          )}
          <OutputDeviceSelector
            descriptionMode="tooltip"
            grouped={true}
            disabled={sourceBusy || isRecording || actionBusy !== null}
            titleOverride={t("settings.liveSoundTranscription.audio.outputTitle")}
          />
          <SettingContainer
            id="settings-live-output-source"
            title={t("settings.liveSoundTranscription.audio.outputToggle")}
            description={t("settings.liveSoundTranscription.audio.outputToggleDescription")}
            grouped={true}
          >
            <Button
              variant={outputEnabled ? "secondary" : "primary"}
              disabled={sourceBusy || isRecording || actionBusy !== null || (outputEnabled && !micEnabled)}
              onClick={() => void handleSourceToggle(micEnabled, !outputEnabled)}
            >
              {outputEnabled && !micEnabled
                ? t("settings.liveSoundTranscription.audio.onlySource")
                : outputEnabled
                  ? t("settings.liveSoundTranscription.audio.sourceDisable")
                  : t("settings.liveSoundTranscription.audio.sourceEnable")}
            </Button>
          </SettingContainer>
        </div>}
      </SettingsGroup>
    </div>
  );
};
