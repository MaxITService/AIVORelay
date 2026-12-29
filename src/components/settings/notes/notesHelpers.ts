import type { NoteRecordingPhase, SavedNoteCopy } from "@/bindings";

export interface SavedNoteGroup {
  noteId: string;
  title: string;
  createdAtMs: number;
  hasInternalCopy: boolean;
  copies: SavedNoteCopy[];
}

export function groupSavedNoteCopies(copies: SavedNoteCopy[]): SavedNoteGroup[] {
  const byNote = new Map<string, SavedNoteCopy[]>();
  for (const copy of copies) {
    const existing = byNote.get(copy.note_id);
    if (existing) {
      existing.push(copy);
    } else {
      byNote.set(copy.note_id, [copy]);
    }
  }

  const groups: SavedNoteGroup[] = [];
  for (const [noteId, items] of byNote.entries()) {
    const sorted = [...items].sort((left, right) => {
      if (left.is_internal !== right.is_internal) {
        return left.is_internal ? -1 : 1;
      }
      return right.id - left.id;
    });
    const internalCopy = sorted.find((item) => item.is_internal);
    const oldest = items[items.length - 1];
    const title = (internalCopy ?? oldest)?.title || "Untitled note";
    groups.push({
      noteId,
      title,
      createdAtMs: oldest?.created_at_ms ?? sorted[0]?.created_at_ms ?? 0,
      hasInternalCopy: Boolean(internalCopy),
      copies: sorted,
    });
  }

  return groups;
}

export function getRecordButtonLabelKey(hasText: boolean): string {
  return hasText ? "notes.actions.recordMore" : "notes.actions.recordNote";
}

export function getStopButtonLabelKey(hasText: boolean): string {
  return hasText ? "notes.actions.stopAndAdd" : "notes.actions.stopAndTranscribe";
}

export function getRecordingHintKey(
  hasText: boolean,
  phase: NoteRecordingPhase,
): string {
  if (phase === "listening") {
    return hasText
      ? "notes.hints.listeningAppend"
      : "notes.hints.listeningEmpty";
  }
  return hasText ? "notes.hints.readyAppend" : "notes.hints.readyEmpty";
}

export function getTranscribingStatusKey(hasText: boolean): string {
  return hasText
    ? "notes.status.transcribingAppend"
    : "notes.status.transcribing";
}

export function formatRecordingDuration(totalSeconds: number): string {
  const clamped = Math.max(0, Math.floor(totalSeconds));
  const minutes = Math.floor(clamped / 60);
  const seconds = clamped % 60;
  return `${minutes}:${seconds.toString().padStart(2, "0")}`;
}

// NotesManager appends trimmed speech on a fresh line. The recording
// hotkey can start before the editor's last debounced change reaches it.
export function mergeRecordedDraft(base: string, local: string, result: string): string | null {
  if (result === base) return local;
  const prefix = (text: string) => !text || text.endsWith("\n") ? text : text + "\n";
  const before = prefix(base);
  if (!result.startsWith(before)) return null;
  return prefix(local) + result.slice(before.length);
}

export async function saveDraftOnLeave(
  recordingBase: string | null,
  local: string,
  waitForReady: () => Promise<string>,
  save: (text: string) => Promise<unknown>,
) {
  const text = recordingBase === null
    ? local
    : mergeRecordedDraft(recordingBase, local, await waitForReady());
  if (text !== null) await save(text);
}

export function canUndoClear(
  clearedDraft: string | null,
  currentDraft: string,
): boolean {
  return clearedDraft !== null && currentDraft.length === 0;
}

export type DeleteCopyMode = "removeLink" | "deleteInternal" | "deleteFile";

export function getDeleteCopyMeta(copy: SavedNoteCopy): {
  mode: DeleteCopyMode;
  targetLabel: string;
} {
  if (copy.unavailable && !copy.is_internal) {
    return {
      mode: "removeLink",
      targetLabel: copy.file_path || copy.file_name || copy.title,
    };
  }
  if (copy.is_internal) {
    return {
      mode: "deleteInternal",
      targetLabel: copy.title,
    };
  }
  return {
    mode: "deleteFile",
    targetLabel: copy.file_path || copy.file_name || copy.title,
  };
}

// Model events and manual refreshes can overlap. Only the newest response
// describes the state the user asked to see.
export function createNotesRefresh<T>(
  load: () => Promise<T>,
  apply: (value: T) => void,
  fail: (error: unknown) => void,
) {
  let latest = 0;
  return async () => {
    const request = ++latest;
    try {
      const value = await load();
      if (request === latest) apply(value);
    } catch (error) {
      if (request === latest) fail(error);
    }
  };
}
