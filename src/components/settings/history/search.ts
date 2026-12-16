import type { HistoryEntry, PostProcessHistoryStatus } from "@/bindings";

export interface TextSegment {
  text: string;
  match: boolean;
}

// Like Rust's Unicode regex, use simple case folding for both search and highlights.
export const matchesSearch = (text: string, query: string): boolean =>
  new RegExp(escapeRegExp(query.trim()), "iu").test(text);

const escapeRegExp = (value: string) =>
  value.replace(/[.*+?^${}()|[\]\\]/g, "\\$&");

export const historyDisplayText = (entry: HistoryEntry): string =>
  entry.action_type === "ai_replace"
    ? (entry.ai_response ?? entry.transcription_text)
    : (entry.post_processed_text ?? entry.transcription_text);

/** "unchanged": processing ran but kept the raw text, so there is nothing to switch to. */
export type RawTranscriptToggle = "none" | "unchanged" | "available";

export const rawTranscriptToggle = (entry: HistoryEntry): RawTranscriptToggle =>
  entry.action_type === "ai_replace" || entry.post_processed_text == null
    ? "none"
    : entry.post_processed_text === entry.transcription_text
      ? "unchanged"
      : "available";

/**
 * Explicit failure state; rows saved before it existed fall back to inference
 * (requested, but no processed text). "interrupted" keeps a partial LLM answer;
 * "truncated" is a full answer cut off by the output token limit.
 */
export const postProcessStatus = (
  entry: HistoryEntry,
): PostProcessHistoryStatus | null => {
  if (entry.action_type === "ai_replace") return null;
  if (entry.post_process_status) return entry.post_process_status;
  return entry.post_process_requested &&
    entry.post_processed_text == null &&
    entry.transcription_text.trim().length > 0
    ? "failed"
    : null;
};

export const isPostProcessFailed = (entry: HistoryEntry): boolean =>
  postProcessStatus(entry) === "failed";

export const isPostProcessInterrupted = (entry: HistoryEntry): boolean =>
  postProcessStatus(entry) === "interrupted";

export const isPostProcessTruncated = (entry: HistoryEntry): boolean =>
  postProcessStatus(entry) === "truncated";

/** True when LLM output is the processed text; a failed attempt only keeps its details. */
export const hasLlmPostProcess = (entry: HistoryEntry): boolean =>
  entry.action_type !== "ai_replace" &&
  !isPostProcessFailed(entry) &&
  Boolean(
    entry.post_process_provider ||
      entry.post_process_model ||
      entry.post_process_reasoning ||
      entry.post_process_prompt,
  );

export type PostProcessReasoningLevel =
  | "none"
  | "disabled"
  | "enabled"
  | "default"
  | "minimal"
  | "low"
  | "medium"
  | "high"
  | "xhigh"
  | "max";

export type ParsedPostProcessReasoning =
  | { kind: "budget"; tokens: number }
  | { kind: "level"; level: PostProcessReasoningLevel }
  | { kind: "raw"; value: string };

const KNOWN_REASONING_LEVELS: ReadonlySet<string> = new Set<PostProcessReasoningLevel>([
  "none",
  "disabled",
  "enabled",
  "default",
  "minimal",
  "low",
  "medium",
  "high",
  "xhigh",
  "max",
]);

export const parsePostProcessReasoning = (
  value: string | null | undefined,
): ParsedPostProcessReasoning | null => {
  const trimmed = value?.trim();
  if (!trimmed) return null;
  const lower = trimmed.toLowerCase();
  if (lower.startsWith("budget:")) {
    const tokens = Number.parseInt(lower.slice("budget:".length), 10);
    if (Number.isFinite(tokens) && tokens > 0) {
      return { kind: "budget", tokens };
    }
  }
  if (KNOWN_REASONING_LEVELS.has(lower)) {
    return { kind: "level", level: lower as PostProcessReasoningLevel };
  }
  return { kind: "raw", value: trimmed };
};

export const matchesHistorySearch = (entry: HistoryEntry, query: string): boolean =>
  entry.action_type === "ai_replace"
    ? [
        entry.transcription_text,
        entry.original_selection ?? "",
        entry.ai_response ?? "",
      ].some((text) => matchesSearch(text, query))
    : matchesSearch(historyDisplayText(entry), query);

/**
 * Splits `text` into plain and matching segments so search hits can be
 * highlighted. Uses a Unicode case-insensitive regex rather than lowercasing,
 * because lowercasing can change string length and shift match offsets.
 */
export const splitByQuery = (text: string, query: string): TextSegment[] => {
  const needle = query.trim();
  if (!needle) return [{ text, match: false }];

  const segments: TextSegment[] = [];
  let lastIndex = 0;
  for (const match of text.matchAll(new RegExp(escapeRegExp(needle), "giu"))) {
    const start = match.index;
    if (start > lastIndex) {
      segments.push({ text: text.slice(lastIndex, start), match: false });
    }
    segments.push({ text: match[0], match: true });
    lastIndex = start + match[0].length;
  }
  if (lastIndex < text.length) {
    segments.push({ text: text.slice(lastIndex), match: false });
  }
  return segments;
};
