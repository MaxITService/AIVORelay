import { describe, expect, it } from "bun:test";
import type { SavedNoteCopy } from "@/bindings";
import {
  canUndoClear,
  createNotesRefresh,
  formatRecordingDuration,
  getDeleteCopyMeta,
  getRecordButtonLabelKey,
  getRecordingHintKey,
  getStopButtonLabelKey,
  getTranscribingStatusKey,
  groupSavedNoteCopies,
  mergeRecordedDraft,
  saveDraftOnLeave,
} from "./notesHelpers";

const makeCopy = (overrides: Partial<SavedNoteCopy>): SavedNoteCopy => ({
  id: 1,
  note_id: "note-1",
  created_at_ms: 1700000000000,
  title: "Sample note",
  format: "md",
  is_internal: true,
  folder_path: null,
  file_name: null,
  file_path: null,
  unavailable: false,
  unreadable_error: null,
  ...overrides,
});

describe("notesHelpers", () => {
  it("switches recording, stop, transcribing, and hint keys based on draft presence", () => {
    expect(getRecordButtonLabelKey(false)).toBe("notes.actions.recordNote");
    expect(getRecordButtonLabelKey(true)).toBe("notes.actions.recordMore");
    expect(getStopButtonLabelKey(false)).toBe("notes.actions.stopAndTranscribe");
    expect(getStopButtonLabelKey(true)).toBe("notes.actions.stopAndAdd");
    expect(getTranscribingStatusKey(false)).toBe("notes.status.transcribing");
    expect(getTranscribingStatusKey(true)).toBe("notes.status.transcribingAppend");
    expect(getRecordingHintKey(false, "ready")).toBe("notes.hints.readyEmpty");
    expect(getRecordingHintKey(true, "ready")).toBe("notes.hints.readyAppend");
    expect(getRecordingHintKey(false, "listening")).toBe("notes.hints.listeningEmpty");
    expect(getRecordingHintKey(true, "listening")).toBe("notes.hints.listeningAppend");
  });

  it("keeps local edits made just before the recording hotkey and appends only the new speech", () => {
    expect(mergeRecordedDraft("old", "new", "old\nspeech")).toBe("new\nspeech");
    expect(mergeRecordedDraft("", "first\n", "speech")).toBe("first\nspeech");
    expect(mergeRecordedDraft("old\n", "", "old\nspeech")).toBe("speech");
    expect(mergeRecordedDraft("old", "edited", "old")).toBe("edited");
    expect(mergeRecordedDraft("old", "edited", "unrelated")).toBeNull();
  });

  it("waits for recording to finish or cancel when leaving Notes with unsaved edits", async () => {
    for (const result of ["old\nspeech", "old"]) {
      const saved: string[] = [];
      let finish!: (draft: string) => void;
      const saving = saveDraftOnLeave("old", "typed",
        () => new Promise(resolve => { finish = resolve; }),
        async text => { saved.push(text); });
      expect(saved).toEqual([]);
      finish(result);
      await saving;
      expect(saved).toEqual([result === "old" ? "typed" : "typed\nspeech"]);
    }
  });

  it("formats elapsed recording durations cleanly", () => {
    expect(formatRecordingDuration(-5)).toBe("0:00");
    expect(formatRecordingDuration(0)).toBe("0:00");
    expect(formatRecordingDuration(7)).toBe("0:07");
    expect(formatRecordingDuration(65)).toBe("1:05");
  });

  it("allows undo after clear only while the draft remains empty", () => {
    expect(canUndoClear(null, "")).toBe(false);
    expect(canUndoClear("old draft", "")).toBe(true);
    expect(canUndoClear("old draft", "new typed text")).toBe(false);
  });

  it("groups saved copies by note_id with internal copies first", () => {
    const copies: SavedNoteCopy[] = [
      makeCopy({
        id: 3,
        note_id: "n1",
        is_internal: false,
        title: "note-2026-01-01-120000.txt",
        format: "txt",
        folder_path: "C:\\Notes",
        file_name: "note-2026-01-01-120000.txt",
        file_path: "C:\\Notes\\note-2026-01-01-120000.txt",
        created_at_ms: 1700000020000,
      }),
      makeCopy({
        id: 2,
        note_id: "n2",
        is_internal: false,
        title: "note-2026-01-01-110000.md",
        folder_path: "C:\\Notes",
        file_name: "note-2026-01-01-110000.md",
        file_path: "C:\\Notes\\note-2026-01-01-110000.md",
        created_at_ms: 1700000010000,
      }),
      makeCopy({
        id: 1,
        note_id: "n1",
        is_internal: true,
        title: "My first note",
        created_at_ms: 1700000000000,
      }),
    ];

    const groups = groupSavedNoteCopies(copies);
    expect(groups).toHaveLength(2);
    expect(groups[0].noteId).toBe("n1");
    expect(groups[0].title).toBe("My first note");
    expect(groups[0].hasInternalCopy).toBe(true);
    expect(groups[0].copies.map((c) => c.id)).toEqual([1, 3]);

    expect(groups[1].noteId).toBe("n2");
    expect(groups[1].hasInternalCopy).toBe(false);
    expect(groups[1].copies.map((c) => c.id)).toEqual([2]);
  });

  it("classifies delete targets separately for in-app copy, disk file, and missing link", () => {
    expect(getDeleteCopyMeta(makeCopy({ is_internal: true, title: "Secret" }))).toEqual({
      mode: "deleteInternal",
      targetLabel: "Secret",
    });

    expect(
      getDeleteCopyMeta(
        makeCopy({
          is_internal: false,
          unavailable: false,
          file_name: "note.md",
          file_path: "C:\\Notes\\note.md",
        }),
      ),
    ).toEqual({
      mode: "deleteFile",
      targetLabel: "C:\\Notes\\note.md",
    });

    expect(
      getDeleteCopyMeta(
        makeCopy({
          is_internal: false,
          unavailable: true,
          file_name: "missing.md",
          file_path: "C:\\Notes\\missing.md",
        }),
      ),
    ).toEqual({
      mode: "removeLink",
      targetLabel: "C:\\Notes\\missing.md",
    });
  });
});

describe("Notes refresh ordering", () => {
  it("keeps a completed download ready when the initial check finishes late", async () => {
    let finish!: (ready: boolean) => void;
    const initial = new Promise<boolean>((resolve) => { finish = resolve; });
    const applied: boolean[] = [];
    let first = true;
    const refresh = createNotesRefresh(
      () => first ? initial : Promise.resolve(true),
      (ready) => applied.push(ready),
      (error) => { throw error; },
    );
    const pending = refresh();
    first = false;
    await refresh();
    finish(false);
    await pending;
    expect(applied).toEqual([true]);
  });

  it("ignores an older list failure after a successful retry", async () => {
    let reject!: (error: Error) => void;
    const initial = new Promise<string[]>((_, fail) => { reject = fail; });
    let first = true;
    const applied: string[] = [];
    const refresh = createNotesRefresh(
      () => first ? initial : Promise.resolve(["saved"]),
      (rows) => applied.push(...rows),
      (error) => applied.push(String(error)),
    );
    const pending = refresh();
    first = false;
    await refresh();
    reject(new Error("unavailable"));
    await pending;
    expect(applied).toEqual(["saved"]);
  });
});
