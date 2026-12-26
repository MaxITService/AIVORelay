import { describe, expect, it } from "bun:test";
import { SETTINGS_SEARCH_ENTRIES } from "./settingsSearchCatalog";
import {
  findNormalizedMatchRange,
  getSettingsSearchScore,
  matchesEverySearchWord,
  normalizeSearchText,
  WORD_MATCH_SCORE,
} from "./settingsSearchText";

describe("settings search text normalization", () => {
  it("treats common separators as spaces", () => {
    expect(normalizeSearchText("speech-only_mode/path")).toBe(
      "speech only mode path",
    );
    expect(normalizeSearchText("speech — only")).toBe("speech only");
  });

  it("keeps matching highlights aligned with the original text", () => {
    expect(
      findNormalizedMatchRange("Speech-only mode", "speech only"),
    ).toEqual([0, 11]);
    expect(findNormalizedMatchRange("Low___memory", "low memory")).toEqual([
      0, 12,
    ]);
  });
});

describe("settings search by separate words", () => {
  const texts = ["Push To Talk", "Горячие клавиши", "auto-stop (silence)"].map(
    normalizeSearchText,
  );
  const matches = (query: string) =>
    matchesEverySearchWord(texts, normalizeSearchText(query));

  it("needs every word, in any order and across fields", () => {
    expect(matches("silence push")).toBe(true);
    expect(matches("  клавиши   ГОРЯЧИЕ ")).toBe(true);
    expect(matches("клав talk")).toBe(true);
    expect(matches("silence volume")).toBe(false);
  });

  it("matches words from their beginning and one-letter words only as a whole", () => {
    expect(matches("ilence push")).toBe(false);
    expect(matches("push t")).toBe(false);
    expect(matchesEverySearchWord(["press a key"], "key a")).toBe(true);
  });

  it("leaves single-word queries to the whole-query match", () => {
    expect(matches("push")).toBe(false);
    expect(matches("push &")).toBe(false);
    expect(matches("")).toBe(false);
  });

  it("scores separate words below every whole-query match", () => {
    const score = (label: string, group: string, keyword: string) =>
      getSettingsSearchScore([label], [group], [keyword], "low memory");

    expect(score("low memory mode", "", "")).toBe(0);
    expect(score("the low memory mode", "", "")).toBe(1);
    expect(score("mode", "low memory", "")).toBe(2);
    expect(score("mode", "", "low memory")).toBe(3);
    expect(score("memory", "low", "")).toBe(WORD_MATCH_SCORE);
    expect(WORD_MATCH_SCORE).toBeGreaterThan(3);
    expect(score("memory", "", "")).toBe(Number.POSITIVE_INFINITY);
  });

  const search = (query: string): string[] =>
    SETTINGS_SEARCH_ENTRIES.filter((entry) =>
      Number.isFinite(
        getSettingsSearchScore(
          [normalizeSearchText(entry.fallbackLabel)],
          [
            normalizeSearchText(
              "groupFallbackLabel" in entry ? entry.groupFallbackLabel : "",
            ),
          ],
          entry.keywords.map(normalizeSearchText),
          normalizeSearchText(query),
        ),
      ),
    ).map((entry) => entry.id);

  it("finds real settings when the words are not adjacent", () => {
    expect(search("silence auto stop")).toContain("recording-silence-auto-stop");
    expect(search("webview unload")).toContain("unload-webview-on-close");
    expect(search("overlay low memory")).toContain("low-memory-overlay-enabled");
    expect(search("video mp4")).toContain("file-transcription-input");
    expect(search("память оверлей")).toContain("low-memory-overlay-enabled");
  });

  it("does not flood the list for queries made of common words", () => {
    for (const query of ["to on", "the on", "show the", "in st", "key api"]) {
      expect(search(query).length).toBeLessThan(30);
    }
  });
});
