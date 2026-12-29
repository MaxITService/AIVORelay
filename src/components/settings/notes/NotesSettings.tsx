import { useWebviewBusy, trackPageWork } from "@/hooks/useWebviewBusy";
import React, { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { useTranslation } from "react-i18next";
import { listen } from "@tauri-apps/api/event";
import { open } from "@tauri-apps/plugin-dialog";
import {
  Archive,
  FolderOpen,
  Lock,
  Mic,
  RotateCcw,
  Save,
  Square,
  Trash2,
  X,
} from "lucide-react";
import {
  commands,
  type NoteFormat,
  type NotesStatePayload,
  type NoteSttStatus,
  type SavedNoteCopy,
} from "@/bindings";
import { useSettings } from "@/hooks/useSettings";
import { useWindowsMicrophonePermission } from "@/hooks/useWindowsMicrophonePermission";
import { useNavigationStore } from "@/stores/navigationStore";
import { useIsMulticolor } from "@/lib/uiTheme";
import { Alert } from "../../ui/Alert";
import { Button } from "../../ui/Button";
import { ConfirmationModal } from "../../ui/ConfirmationModal";
import { SettingsGroup } from "../../ui/SettingsGroup";
import { Textarea } from "../../ui/Textarea";
import { HandyShortcut } from "../HandyShortcut";
import { MicrophoneAccessNoticeView } from "../MicrophoneAccessNotice";
import { SavedNotesView } from "./SavedNotesView";
import {
  canUndoClear,
  createNotesRefresh,
  formatRecordingDuration,
  getRecordButtonLabelKey,
  getRecordingHintKey,
  getStopButtonLabelKey,
  getTranscribingStatusKey,
  mergeRecordedDraft,
  saveDraftOnLeave,
} from "./notesHelpers";

const DRAFT_SAVE_DEBOUNCE_MS = 250;

export const NotesSettings: React.FC = () => {
  const isMulticolor = useIsMulticolor();
  const { t } = useTranslation();
  const { settings } = useSettings();
  const setSection = useNavigationStore((state) => state.setSection);
  const micPermission = useWindowsMicrophonePermission();

  const [state, setState] = useState<NotesStatePayload | null>(null);
  const [draft, setDraft] = useState("");
  const [sttStatus, setSttStatus] = useState<NoteSttStatus | null>(null);
  const [copies, setCopies] = useState<SavedNoteCopy[]>([]);
  const [listError, setListError] = useState<string | null>(null);
  const [browsingLibrary, setBrowsingLibrary] = useState(false);
  const [savingNote, setSavingNote] = useState(false);
  const [libraryBusy, setLibraryBusy] = useState(false);
  const [statusMessage, setStatusMessage] = useState<string | null>(null);
  const [errorMessage, setErrorMessage] = useState<string | null>(null);
  const [libraryStatusMessage, setLibraryStatusMessage] = useState<
    string | null
  >(null);
  const [libraryErrorMessage, setLibraryErrorMessage] = useState<string | null>(
    null,
  );
  const [confirmClearOpen, setConfirmClearOpen] = useState(false);
  const [clearedDraft, setClearedDraft] = useState<string | null>(null);
  const [elapsedSeconds, setElapsedSeconds] = useState(0);

  const draftRef = useRef(draft);
  draftRef.current = draft;
  const dirtyDraftRef = useRef(false);
  useWebviewBusy(() => dirtyDraftRef.current || savingNote || libraryBusy);
  const draftSaveRef = useRef(0);
  const recordingBaseRef = useRef<string | null>(null);
  const saveTimerRef = useRef<number | null>(null);

  const flushDraftToBackend = useCallback(async (textToSave?: string) => {
    if (saveTimerRef.current !== null) {
      window.clearTimeout(saveTimerRef.current);
      saveTimerRef.current = null;
    }
    const text = textToSave ?? draftRef.current;
    dirtyDraftRef.current = false;
    const save = ++draftSaveRef.current;
    try {
      const result = await trackPageWork(commands.setNoteDraft(text));
      if (result.status === "ok") return true;
      setErrorMessage(result.error);
    } catch (error) {
      setErrorMessage(String(error));
    }
    // Still unsaved: an incoming state must not replace it.
    if (save === draftSaveRef.current) dirtyDraftRef.current = true;
    return false;
  }, []);

  const refreshCopies = useMemo(() => createNotesRefresh(
    commands.listSavedNoteCopies,
    (result) => {
      if (result.status === "ok") {
        setCopies(result.data);
        setListError(null);
      } else {
        setListError(result.error);
      }
    },
    (error) => setListError(String(error)),
  ), []);

  const refreshSttStatus = useMemo(() => createNotesRefresh(
    commands.getNoteSttStatus,
    setSttStatus,
    (error) => console.error("Failed to load note STT status:", error),
  ), []);

  const applyBackendState = useCallback((payload: NotesStatePayload) => {
    setState(payload);
    const base = recordingBaseRef.current;
    recordingBaseRef.current = payload.recording_phase === "ready" ? null : payload.draft;
    if (dirtyDraftRef.current && recordingBaseRef.current !== null) {
      // The backend rejects draft writes while recording or transcribing.
      if (saveTimerRef.current !== null) {
        window.clearTimeout(saveTimerRef.current);
        saveTimerRef.current = null;
      }
    } else if (dirtyDraftRef.current && base !== null) {
      const merged = mergeRecordedDraft(base, draftRef.current, payload.draft);
      if (merged !== null) {
        draftRef.current = merged;
        setDraft(merged);
        void flushDraftToBackend(merged);
      }
    } else if (!dirtyDraftRef.current) {
      setDraft(payload.draft);
      if (payload.draft.length > 0) {
        setClearedDraft(null);
      }
    }
    if (payload.error_message) {
      setErrorMessage(payload.error_message);
    } else if (payload.recording_phase !== "ready") {
      setErrorMessage(null);
    }
  }, [flushDraftToBackend]);

  useEffect(() => {
    let disposed = false;

    // A recording may finish while Notes is opening. Subscribe first,
    // and never replace a live update with an older initial snapshot.
    let receivedState = false;
    let finishRecording: ((draft: string) => void) | undefined;
    const unlistenState = listen<NotesStatePayload>(
      "notes-state-changed",
      (event) => {
        if (!disposed) {
          receivedState = true;
          applyBackendState(event.payload);
        } else if (event.payload.recording_phase === "ready") {
          finishRecording?.(event.payload.draft);
        }
      },
    );
    void unlistenState.catch(console.error).then(async () => {
      if (disposed || receivedState) return;
      try {
        const initial = await commands.getNotesState();
        if (!disposed && !receivedState) applyBackendState(initial);
      } catch (error) {
        if (!disposed && !receivedState) setErrorMessage(String(error));
      }
    });

    void refreshCopies();

    const unlistenLibrary = listen("notes-library-changed", () => {
      if (!disposed) {
        void refreshCopies();
      }
    });

    return () => {
      disposed = true;
      if (saveTimerRef.current !== null) {
        window.clearTimeout(saveTimerRef.current);
        saveTimerRef.current = null;
      }
      // Keep the existing listener across navigation until the backend
      // accepts writes again. A new subscription could miss the final state.
      const save = dirtyDraftRef.current
        ? saveDraftOnLeave(
            recordingBaseRef.current,
            draftRef.current,
            () => new Promise(resolve => { finishRecording = resolve; }),
            commands.setNoteDraft,
          )
        : Promise.resolve();
      void trackPageWork(save).finally(() => unlistenState.then(stop => stop())).catch(console.error);
      void unlistenLibrary.then((stop) => stop()).catch(() => undefined);
    };
  }, [applyBackendState, refreshCopies]);

  useEffect(() => {
    let disposed = false;
    const refresh = () => {
      if (!disposed) void refreshSttStatus();
    };
    const subscriptions = [
      "model-download-complete",
      "model-deleted",
      "models-updated",
    ].map((event) => listen(event, refresh));
    // Subscribe before reading so completion during page load is covered.
    void Promise.allSettled(subscriptions).then(refresh);
    return () => {
      disposed = true;
      for (const subscription of subscriptions) {
        void subscription.then((stop) => stop()).catch(console.error);
      }
    };
  }, [
    settings?.transcription_provider,
    settings?.selected_model,
    settings?.soniox_model,
    settings?.deepgram_model,
    settings?.remote_stt?.provider_preset,
    settings?.remote_stt?.model_id,
    settings?.active_profile_id,
    refreshSttStatus,
  ]);

  const phase = state?.recording_phase ?? "ready";
  const ready = state !== null && phase === "ready" && !savingNote;
  const hasText = draft.trim().length > 0;
  const storageEncrypted = state?.storage_encrypted ?? false;

  useEffect(() => {
    if (phase !== "listening" || !state?.recording_started_at_ms) {
      setElapsedSeconds(0);
      return;
    }
    const updateElapsed = () => {
      const diffMs = Date.now() - (state.recording_started_at_ms ?? Date.now());
      setElapsedSeconds(Math.max(0, Math.floor(diffMs / 1000)));
    };
    updateElapsed();
    const timer = window.setInterval(updateElapsed, 500);
    return () => window.clearInterval(timer);
  }, [phase, state?.recording_started_at_ms]);

  useEffect(() => {
    if (!ready || draft.length === 0) {
      setConfirmClearOpen(false);
    }
    if (draft.length > 0) {
      setClearedDraft(null);
    }
  }, [ready, draft]);

  const handleDraftChange = (nextText: string) => {
    if (!ready) return;
    setDraft(nextText);
    setStatusMessage(null);
    setErrorMessage(null);
    dirtyDraftRef.current = true;
    if (saveTimerRef.current !== null) {
      window.clearTimeout(saveTimerRef.current);
    }
    saveTimerRef.current = window.setTimeout(() => {
      void flushDraftToBackend(nextText);
    }, DRAFT_SAVE_DEBOUNCE_MS);
  };

  const handleStartRecording = async () => {
    if (!ready) return;
    setStatusMessage(null);
    setErrorMessage(null);
    if (dirtyDraftRef.current) {
      await flushDraftToBackend();
    }
    const result = await commands.startNoteRecordingCommand();
    if (result.status === "error") {
      setErrorMessage(result.error);
      void micPermission.refresh();
    }
  };

  const handleStopRecording = async () => {
    setErrorMessage(null);
    const result = await commands.stopNoteRecordingCommand();
    if (result.status === "error") {
      setErrorMessage(result.error);
    }
  };

  const handleCancelRecording = async () => {
    setErrorMessage(null);
    const result = await commands.cancelNoteRecordingCommand();
    if (result.status === "error") {
      setErrorMessage(result.error);
    }
  };

  const handleConfirmClear = async () => {
    const previous = draft;
    setDraft("");
    setClearedDraft(previous);
    setStatusMessage(null);
    setErrorMessage(null);
    await flushDraftToBackend("");
  };

  const handleUndoClear = async () => {
    if (!clearedDraft || !ready) return;
    const restored = clearedDraft;
    setClearedDraft(null);
    setDraft(restored);
    setStatusMessage(null);
    setErrorMessage(null);
    await flushDraftToBackend(restored);
  };

  const handleSaveNote = async () => {
    if (!ready || !hasText) return;
    setSavingNote(true);
    setStatusMessage(null);
    setErrorMessage(null);
    try {
      const textToSave = draftRef.current;
      if (dirtyDraftRef.current) {
        await flushDraftToBackend(textToSave);
      }
      const result = await commands.saveNote(textToSave);
      if (result.status === "ok") {
        if (draftRef.current === textToSave) {
          setDraft("");
          dirtyDraftRef.current = false;
        }
        setClearedDraft(null);
        setStatusMessage(
          result.data.saved_in_app
            ? t("notes.status.savedInApp")
            : t("notes.status.savedFile", {
                filename: result.data.file_name ?? "",
              }),
        );
        await refreshCopies();
      } else {
        setErrorMessage(
          state?.default_folder
            ? t("notes.errors.saveFailedFile", { error: result.error })
            : t("notes.errors.saveFailedInApp", { error: result.error }),
        );
      }
    } finally {
      setSavingNote(false);
    }
  };

  const handleChooseFolder = async () => {
    if (!ready) return;
    const picked = await open({
      directory: true,
      multiple: false,
      defaultPath: state?.default_folder ?? undefined,
    });
    if (!picked || typeof picked !== "string") return;
    setErrorMessage(null);
    setStatusMessage(null);
    const result = await commands.setNotesDefaultFolder(picked);
    if (result.status === "error") {
      setErrorMessage(t("notes.errors.folderFailed", { error: result.error }));
    }
  };

  const handleUseAppStorage = async () => {
    if (!ready) return;
    setErrorMessage(null);
    setStatusMessage(null);
    const result = await commands.setNotesDefaultFolder(null);
    if (result.status === "error") {
      setErrorMessage(t("notes.errors.folderFailed", { error: result.error }));
    }
  };

  const handleFormatChange = async (format: NoteFormat) => {
    if (!ready) return;
    const result = await commands.setNotesDefaultFormat(format);
    if (result.status === "error") {
      setErrorMessage(result.error);
    }
  };

  if (browsingLibrary) {
    return (
      <div className="max-w-3xl w-full mx-auto space-y-6 pb-8">
        <SavedNotesView
          copies={copies}
          storageEncrypted={storageEncrypted}
          defaultFolder={state?.default_folder ?? null}
          busy={libraryBusy}
          statusMessage={libraryStatusMessage}
          errorMessage={libraryErrorMessage ?? listError}
          onBack={() => {
            setBrowsingLibrary(false);
            setLibraryStatusMessage(null);
            setLibraryErrorMessage(null);
          }}
          onRefresh={refreshCopies}
          onStatus={setLibraryStatusMessage}
          onError={setLibraryErrorMessage}
          onBusyChange={setLibraryBusy}
        />
      </div>
    );
  }

  const micLabel =
    settings?.selected_microphone && settings.selected_microphone !== "default"
      ? settings.selected_microphone
      : t("notes.status.defaultMic");
  const sttModelSuffix = sttStatus?.model_label
    ? ` · ${sttStatus.model_label}`
    : "";

  return (
    <div className="max-w-3xl w-full mx-auto space-y-6 pb-8">
      {!isMulticolor && (
        <div>
          <h1 className="text-xl font-semibold text-[#f5f5f5]">
            {t("notes.title")}
          </h1>
          <p className="text-xs text-[#a0a0a0] mt-1 leading-relaxed">
            {t("notes.description")}
          </p>
        </div>
      )}

      <MicrophoneAccessNoticeView {...micPermission} />

      {state?.draft_load_error && (
        <Alert variant="error">
          {t("notes.errors.draftLoadFailed", {
            error: state.draft_load_error,
          })}
        </Alert>
      )}

      {sttStatus && !sttStatus.ready && sttStatus.issue && (
        <Alert variant="warning">
          <span>
            {t("notes.errors.sttNotReady", { issue: sttStatus.issue })}{" "}
            <button
              type="button"
              onClick={() => setSection("models")}
              className="underline font-medium text-(--accent-soft,#ff8ebb) hover:text-(--accent,#ff4d8d) cursor-pointer"
            >
              {t("notes.status.openModels")}
            </button>
          </span>
        </Alert>
      )}

      <SettingsGroup id="notes-editor" title={t("notes.editorTitle")}>
        <div className="p-4 space-y-4">
          {/* Recording controls */}
          <div className="space-y-3">
            {phase === "listening" && (
              <div className="flex flex-wrap items-center gap-3">
                <span className="inline-flex items-center gap-2 px-3 py-1 rounded-full bg-(--accent,#ff4d8d)/15 border border-(--accent,#ff4d8d)/40 text-xs font-semibold text-(--accent-soft,#ff8ebb)">
                  <span className="w-2 h-2 rounded-full bg-(--accent-fill,#ff4d8d) animate-pulse" />
                  {t("notes.status.listening", {
                    duration: formatRecordingDuration(elapsedSeconds),
                  })}
                </span>
                <Button
                  type="button"
                  variant="primary"
                  onClick={() => void handleStopRecording()}
                  className="inline-flex items-center gap-2"
                >
                  <Square className="w-4 h-4" />
                  {t(getStopButtonLabelKey(hasText))}
                </Button>
                <Button
                  type="button"
                  variant="secondary"
                  onClick={() => void handleCancelRecording()}
                  className="inline-flex items-center gap-2"
                >
                  <X className="w-4 h-4" />
                  {t("notes.actions.cancelRecording")}
                </Button>
              </div>
            )}

            {phase === "stopping" && (
              <div className="flex items-center justify-between gap-3 rounded-lg bg-white/[0.03] border border-white/10 px-3 py-2.5">
                <span className="text-sm text-(--ink,#e5e5e5)">
                  {t("notes.status.stopping")}
                </span>
                <Button
                  type="button"
                  variant="ghost"
                  size="sm"
                  onClick={() => void handleCancelRecording()}
                >
                  {t("notes.actions.cancel")}
                </Button>
              </div>
            )}

            {phase === "transcribing" && (
              <div className="flex items-center justify-between gap-3 rounded-lg bg-(--accent,#9b5de5)/10 border border-(--accent,#9b5de5)/30 px-3 py-2.5">
                <span className="text-sm text-(--ink,#e5e5e5)">
                  {t(getTranscribingStatusKey(hasText))}
                </span>
                <Button
                  type="button"
                  variant="ghost"
                  size="sm"
                  onClick={() => void handleCancelRecording()}
                >
                  {t("notes.actions.cancel")}
                </Button>
              </div>
            )}

            {phase === "ready" && (
              <div className="flex flex-wrap items-center gap-3">
                <Button
                  type="button"
                  variant="primary"
                  disabled={!ready || (sttStatus !== null && !sttStatus.ready)}
                  onClick={() => void handleStartRecording()}
                  className="inline-flex items-center gap-2"
                >
                  <Mic className="w-4 h-4" />
                  {t(getRecordButtonLabelKey(hasText))}
                </Button>
              </div>
            )}

            <p className="text-xs text-(--ink-3,#a0a0a0) leading-relaxed">
              {t(getRecordingHintKey(hasText, phase))}
            </p>

            <div className="flex flex-wrap items-center gap-x-4 gap-y-1 text-xs text-(--ink-4,#888888)">
              <span>
                {t("notes.status.usingStt", {
                  provider: sttStatus?.provider_label ?? "STT",
                  model: sttModelSuffix,
                })}{" "}
                <button
                  type="button"
                  onClick={() => setSection("models")}
                  className="underline text-(--ink-3,#b8b8b8) hover:text-(--accent-soft,#ff8ebb) cursor-pointer"
                >
                  {t("notes.status.openModels")}
                </button>
              </span>
              <span>
                {t("notes.status.usingMic", { mic: micLabel })}{" "}
                <button
                  type="button"
                  onClick={() => setSection("general")}
                  className="underline text-(--ink-3,#b8b8b8) hover:text-(--accent-soft,#ff8ebb) cursor-pointer"
                >
                  {t("notes.status.openSpeech")}
                </button>
              </span>
            </div>
          </div>

          {errorMessage && <Alert variant="error">{errorMessage}</Alert>}
          {statusMessage && <Alert variant="success">{statusMessage}</Alert>}

          {/* Draft editor */}
          <div className="space-y-2">
            <label
              htmlFor="notes-draft-textarea"
              className="block text-xs font-medium text-(--ink-3,#b8b8b8)"
            >
              {t("notes.draftLabel")}
            </label>
            <Textarea
              id="notes-draft-textarea"
              value={draft}
              onChange={(event) => handleDraftChange(event.target.value)}
              onBlur={() => {
                if (dirtyDraftRef.current && recordingBaseRef.current === null) {
                  void flushDraftToBackend();
                }
              }}
              readOnly={!ready}
              placeholder={t("notes.draftPlaceholder")}
              rows={8}
              className="w-full min-h-[180px]"
            />

            <div className="flex flex-wrap items-center justify-between gap-2">
              <p className="text-[11px] text-(--ink-4,#888888)">
                {t("notes.hints.noExternalPaste")}
              </p>

              {canUndoClear(clearedDraft, draft) ? (
                <div className="flex items-center gap-2">
                  <span className="text-xs text-(--ink-3,#b8b8b8)">
                    {t("notes.status.textCleared")}
                  </span>
                  <Button
                    type="button"
                    variant="secondary"
                    size="sm"
                    disabled={!ready}
                    onClick={() => void handleUndoClear()}
                    className="inline-flex items-center gap-1.5"
                  >
                    <RotateCcw className="w-3.5 h-3.5" />
                    {t("notes.actions.undo")}
                  </Button>
                </div>
              ) : draft.length > 0 ? (
                <Button
                  type="button"
                  variant="ghost"
                  size="sm"
                  disabled={!ready}
                  onClick={() => setConfirmClearOpen(true)}
                  className="inline-flex items-center gap-1.5 text-red-400 hover:text-red-300"
                >
                  <Trash2 className="w-3.5 h-3.5" />
                  {t("notes.actions.clearText")}
                </Button>
              ) : null}
            </div>
          </div>

          {/* Save & Saved notes buttons */}
          <div className="flex flex-wrap items-center gap-3 pt-1">
            <Button
              type="button"
              variant="primary"
              disabled={!ready || !hasText}
              onClick={() => void handleSaveNote()}
              className="inline-flex items-center gap-2"
            >
              <Save className="w-4 h-4" />
              {savingNote
                ? t("notes.actions.saving")
                : t("notes.actions.saveNote")}
            </Button>
            <Button
              type="button"
              variant="secondary"
              disabled={!ready}
              onClick={() => {
                setBrowsingLibrary(true);
                void refreshCopies();
              }}
              className="inline-flex items-center gap-2"
            >
              <Archive className="w-4 h-4" />
              {copies.length > 0
                ? t("notes.actions.savedNotesCount", { count: copies.length })
                : t("notes.actions.savedNotes")}
            </Button>
          </div>
        </div>
      </SettingsGroup>

      {/* Storage destination & encryption disclosures */}
      <SettingsGroup id="notes-storage" title={t("notes.storage.title")}>
        <div className="p-4 space-y-4">
          {state?.default_folder ? (
            <div className="space-y-3">
              <div className="rounded-lg bg-white/[0.03] border border-white/10 px-3 py-2 text-xs font-mono text-(--ink,#e5e5e5) break-all">
                {state.default_folder}
              </div>

              <div className="flex flex-wrap items-center gap-2">
                <Button
                  type="button"
                  variant="secondary"
                  size="sm"
                  disabled={!ready}
                  onClick={() => void handleChooseFolder()}
                  className="inline-flex items-center gap-1.5"
                >
                  <FolderOpen className="w-3.5 h-3.5" />
                  {t("notes.actions.changeFolder")}
                </Button>
                <Button
                  type="button"
                  variant="ghost"
                  size="sm"
                  disabled={!ready}
                  onClick={() => void handleUseAppStorage()}
                >
                  {t("notes.actions.useAppStorage")}
                </Button>
              </div>

              <div className="space-y-1.5">
                <span className="block text-xs font-medium text-(--ink-3,#b8b8b8)">
                  {t("notes.storage.formatLabel")}
                </span>
                <div className="inline-flex rounded-lg border border-white/10 bg-(--well,#121212)/80 p-1 gap-1">
                  {(["md", "txt"] as const).map((fmt) => (
                    <button
                      key={fmt}
                      type="button"
                      disabled={!ready}
                      onClick={() => void handleFormatChange(fmt)}
                      className={`px-3 py-1.5 rounded-md text-xs font-medium transition-colors cursor-pointer disabled:opacity-50 ${
                        (state.default_format ?? "md") === fmt
                          ? "bg-(--accent-fill,#9b5de5) text-white multi:text-(--on-fill)"
                          : "text-(--ink-3,#b8b8b8) hover:text-white"
                      }`}
                    >
                      {fmt === "md"
                        ? t("notes.storage.formatMd")
                        : t("notes.storage.formatTxt")}
                    </button>
                  ))}
                </div>
              </div>

              <Alert variant="warning">
                {t("notes.storage.externalUnencryptedWarning")}
              </Alert>

              {!storageEncrypted && (
                <Alert variant="warning">
                  {t("notes.storage.inAppUnencryptedWarning")}
                </Alert>
              )}
            </div>
          ) : (
            <div className="space-y-3">
              <div className="flex items-center gap-2 text-sm font-medium text-(--ink,#f5f5f5)">
                {storageEncrypted && <Lock className="w-4 h-4 text-(--accent-soft,#ff6ea3)" />}
                <span>{t("notes.storage.inApp")}</span>
              </div>

              {storageEncrypted ? (
                <p className="text-xs text-(--ink-3,#a0a0a0) leading-relaxed">
                  {t("notes.storage.inAppEncryptedWindows")}
                </p>
              ) : (
                <Alert variant="warning">
                  {t("notes.storage.inAppUnencryptedWarning")}
                </Alert>
              )}

              <div>
                <Button
                  type="button"
                  variant="secondary"
                  size="sm"
                  disabled={!ready}
                  onClick={() => void handleChooseFolder()}
                  className="inline-flex items-center gap-1.5"
                >
                  <FolderOpen className="w-3.5 h-3.5" />
                  {t("notes.actions.chooseFolder")}
                </Button>
              </div>
            </div>
          )}
        </div>
      </SettingsGroup>

      {/* Dedicated global shortcut & tray guidance */}
      <SettingsGroup
        id="notes-shortcut"
        title={t("notes.shortcut.title")}
        description={t("notes.shortcut.description")}
      >
        <HandyShortcut
          shortcutId="record_note"
          grouped={true}
          descriptionMode="inline"
        />
        <div className="px-4 py-3 text-xs text-(--ink-3,#a0a0a0)">
          {t("notes.shortcut.trayHint")}
        </div>
      </SettingsGroup>

      <ConfirmationModal
        isOpen={confirmClearOpen}
        onClose={() => setConfirmClearOpen(false)}
        onConfirm={() => void handleConfirmClear()}
        variant="danger"
        title={t("notes.clearModal.title")}
        message={t("notes.clearModal.message")}
        confirmText={t("notes.clearModal.confirm")}
        cancelText={t("notes.clearModal.cancel")}
      />
    </div>
  );
};
