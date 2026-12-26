import { describe, expect, test } from "bun:test";
import { queuedAudioIsAtRisk } from "./ttsRestartRisk";

const job = (patch = {}) => ({
  outputPath: "C:\\out\\Book.mp3",
  status: "paused",
  partialAvailable: true,
  ...patch,
});

describe("queuedAudioIsAtRisk", () => {
  test("warns for a waiting file that already has audio", () => {
    expect(queuedAudioIsAtRisk([job()], ["c:/out/book.mp3"])).toBe(true);
  });

  test("stays quiet when no waiting file would lose audio", () => {
    const waiting = ["C:\\out\\Book.mp3"];
    expect(queuedAudioIsAtRisk([], waiting)).toBe(false);
    expect(queuedAudioIsAtRisk([job()], [])).toBe(false);
    expect(queuedAudioIsAtRisk([job()], ["C:\\out\\Other.mp3"])).toBe(false);
    expect(queuedAudioIsAtRisk([job({ partialAvailable: false })], waiting)).toBe(false);
    expect(queuedAudioIsAtRisk([job({ status: "running" })], waiting)).toBe(false);
  });
});
