import { expect, test } from "bun:test";
import type { HistoryEntry } from "@/bindings";
import {
  hasLlmPostProcess, historyDisplayText, isPostProcessFailed, isPostProcessInterrupted,
  isPostProcessTruncated,
  matchesHistorySearch, matchesSearch, parsePostProcessReasoning, postProcessStatus,
  rawTranscriptToggle, splitByQuery,
} from "./search";

const entry = (overrides: Partial<HistoryEntry> = {}): HistoryEntry => ({
  id: 1, saved: false, file_name: "recording.wav", timestamp: 100,
  title: "Recording", transcription_text: "raw words", post_processed_text: null,
  post_process_prompt: null, post_process_requested: false, action_type: "transcribe",
  original_selection: null, ai_response: null,
  ...{
    language: null, language_source: null,
    post_process_provider: null, post_process_model: null, post_process_reasoning: null,
    post_process_status: null,
  }, ...overrides,
});

test("search and highlights agree for Unicode case folding and preserve original text", () => {
  for (const [text, query] of [
    ["Встреча в ПЯТНИЦУ", "пятницу"], ["ΟΣ", "ος"], ["Kelvin", "kelvin"],
    ["😀 İstanbul I", "i"], ["ſame", "same"], ["ẞ", "ß"],
  ]) {
    const segments = splitByQuery(text, query);
    expect(matchesSearch(text, query)).toBe(true);
    expect(segments.some((segment) => segment.match)).toBe(true);
    expect(segments.map((segment) => segment.text).join("")).toBe(text);
  }
  expect(splitByQuery("😀 İstanbul I", "i")).toEqual([
    { text: "😀 İstanbul ", match: false }, { text: "I", match: true },
  ]);
});

test("highlights all occurrences including substrings inside words", () => {
  expect(splitByQuery("Milk, milky milk", "milk")).toEqual([
    { text: "Milk", match: true }, { text: ", ", match: false },
    { text: "milk", match: true }, { text: "y ", match: false },
    { text: "milk", match: true },
  ]);
});

test("SQL and regex syntax are searched literally", () => {
  for (const query of ["%", "_", "$5", "(approx.)", "[x]", "a+b", "\\"]) {
    expect(matchesSearch(`before ${query} after`, query)).toBe(true);
    expect(splitByQuery(`before ${query} after`, query)).toEqual([
      { text: "before ", match: false }, { text: query, match: true },
      { text: " after", match: false },
    ]);
  }
  expect(matchesSearch("anything", "%")).toBe(false);
});

test("blank and missing queries do not change the text", () => {
  expect(matchesSearch("anything", "  ")).toBe(true);
  expect(splitByQuery("unchanged", "  ")).toEqual([{ text: "unchanged", match: false }]);
  expect(splitByQuery("unchanged", "missing")).toEqual([{ text: "unchanged", match: false }]);
});

test("dictation search follows the displayed processed text including empty overrides", () => {
  const processed = entry({ post_processed_text: "Polished words" });
  expect(historyDisplayText(processed)).toBe("Polished words");
  expect(matchesHistorySearch(processed, "polished")).toBe(true);
  expect(matchesHistorySearch(processed, "raw")).toBe(false);
  expect(matchesHistorySearch(entry(), "raw")).toBe(true);
  expect(matchesHistorySearch(entry({ post_processed_text: "" }), "raw")).toBe(false);
});

test("the raw transcript toggle tells unchanged processing apart from none", () => {
  expect(rawTranscriptToggle(entry())).toBe("none");
  expect(rawTranscriptToggle(entry({ post_processed_text: "raw words" }))).toBe("unchanged");
  expect(rawTranscriptToggle(entry({ post_processed_text: "Polished words" }))).toBe("available");
  expect(rawTranscriptToggle(entry({ post_processed_text: "" }))).toBe("available");
  expect(rawTranscriptToggle(entry({ action_type: "ai_replace", post_processed_text: "raw words" })))
    .toBe("none");
});

test("AI Replace searches instructions, full selection, and response", () => {
  const ai = entry({ action_type: "ai_replace", transcription_text: "Fix grammar",
    original_selection: `${"prefix ".repeat(30)}Original ending`, ai_response: "AI result",
    post_processed_text: "hidden", post_process_prompt: "secret prompt" });
  for (const query of ["grammar", "original ending", "ai result"]) {
    expect(matchesHistorySearch(ai, query)).toBe(true);
  }
  for (const query of ["hidden", "secret", "recording"]) {
    expect(matchesHistorySearch(ai, query)).toBe(false);
  }
  expect(historyDisplayText(ai)).toBe("AI result");
  expect(matchesHistorySearch(entry({ action_type: "ai_replace", ai_response: null }), "raw")).toBe(true);
});

test("detects LLM post-processing metadata and parses effective reasoning values", () => {
  expect(hasLlmPostProcess(entry())).toBe(false);
  expect(hasLlmPostProcess(entry({ post_processed_text: "replaced" }))).toBe(false);
  expect(hasLlmPostProcess(entry({ post_process_prompt: "Fix grammar" }))).toBe(true);
  expect(hasLlmPostProcess(entry({ post_process_provider: "OpenRouter" }))).toBe(true);
  expect(hasLlmPostProcess(entry({ action_type: "ai_replace", post_process_provider: "OpenAI" }))).toBe(false);

  expect(parsePostProcessReasoning(null)).toBeNull();
  expect(parsePostProcessReasoning("  ")).toBeNull();
  expect(parsePostProcessReasoning("minimal")).toEqual({ kind: "level", level: "minimal" });
  expect(parsePostProcessReasoning("budget:2048")).toEqual({ kind: "budget", tokens: 2048 });
  expect(parsePostProcessReasoning("custom-mode")).toEqual({ kind: "raw", value: "custom-mode" });
});

test("detects failed post-processing without flagging failed transcriptions or AI Replace", () => {
  expect(isPostProcessFailed(entry())).toBe(false);
  expect(isPostProcessFailed(entry({ post_process_requested: true }))).toBe(true);
  expect(isPostProcessFailed(entry({
    post_process_requested: true,
    post_process_provider: "OpenRouter",
    post_process_model: "gpt-4o",
    post_process_prompt: "Fix grammar",
  }))).toBe(true);
  expect(isPostProcessFailed(entry({ post_process_requested: true, post_processed_text: "Polished" }))).toBe(false);
  expect(isPostProcessFailed(entry({ post_process_requested: true, post_processed_text: "" }))).toBe(false);
  expect(isPostProcessFailed(entry({ post_process_requested: true, transcription_text: "   " }))).toBe(false);
  expect(isPostProcessFailed(entry({ action_type: "ai_replace", post_process_requested: true }))).toBe(false);
});

test("explicit post-processing status wins over inference and separates failed, interrupted and truncated", () => {
  const failedWithReplacements = entry({
    post_process_requested: true,
    post_process_status: "failed",
    post_processed_text: "replaced",
    post_process_provider: "OpenRouter",
    post_process_prompt: "Fix grammar",
  });
  expect(postProcessStatus(failedWithReplacements)).toBe("failed");
  expect(isPostProcessFailed(failedWithReplacements)).toBe(true);
  expect(hasLlmPostProcess(failedWithReplacements)).toBe(false);

  const interrupted = entry({
    post_process_requested: true,
    post_process_status: "interrupted",
    post_processed_text: "Partial answ",
    post_process_provider: "OpenRouter",
  });
  expect(postProcessStatus(interrupted)).toBe("interrupted");
  expect(isPostProcessInterrupted(interrupted)).toBe(true);
  expect(isPostProcessFailed(interrupted)).toBe(false);
  expect(hasLlmPostProcess(interrupted)).toBe(true);
  expect(historyDisplayText(interrupted)).toBe("Partial answ");

  // Cut off by the output token limit: still the processed result, only labeled.
  const truncated = entry({
    post_process_requested: true,
    post_process_status: "truncated",
    post_processed_text: "Long answer that stops",
    post_process_provider: "OpenRouter",
  });
  expect(postProcessStatus(truncated)).toBe("truncated");
  expect(isPostProcessTruncated(truncated)).toBe(true);
  expect(isPostProcessInterrupted(truncated)).toBe(false);
  expect(isPostProcessFailed(truncated)).toBe(false);
  expect(hasLlmPostProcess(truncated)).toBe(true);
  expect(historyDisplayText(truncated)).toBe("Long answer that stops");
  expect(matchesHistorySearch(truncated, "stops")).toBe(true);
  expect(isPostProcessTruncated(interrupted)).toBe(false);

  expect(postProcessStatus(entry({ post_process_requested: true }))).toBe("failed");
  expect(isPostProcessInterrupted(entry({ post_process_requested: true }))).toBe(false);
  expect(postProcessStatus(entry({ action_type: "ai_replace", post_process_status: "failed" }))).toBeNull();
});

test("cancelled recording entries have empty display text and no post-processing metadata", () => {
  const cancelled = entry({
    action_type: "cancelled_recording",
    transcription_text: "",
    file_name: "aivorelay-cancelled-100-0.wav",
  });
  expect(historyDisplayText(cancelled)).toBe("");
  expect(rawTranscriptToggle(cancelled)).toBe("none");
  expect(hasLlmPostProcess(cancelled)).toBe(false);
  expect(postProcessStatus(cancelled)).toBeNull();
  expect(matchesHistorySearch(cancelled, "")).toBe(true);
  expect(matchesHistorySearch(cancelled, "hello")).toBe(false);
});
