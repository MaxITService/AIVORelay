import { expect, test } from "bun:test";
import { readFileSync } from "node:fs";
import {
  shouldShowCancelControl,
  type ExtendedOverlayState,
} from "./plus_overlay_states";

test("the fallback notice always exposes the working cancel control", () => {
  expect(shouldShowCancelControl("astra_fallback", false)).toBe(true);
  expect(shouldShowCancelControl("astra_fallback", true)).toBe(true);
});

test("other overlay cancel controls still respect their setting", () => {
  const states: ExtendedOverlayState[] = [
    "recording",
    "sending",
    "transcribing",
    "thinking",
    "finalizing",
  ];
  for (const state of states) {
    expect(shouldShowCancelControl(state, false)).toBe(false);
    expect(shouldShowCancelControl(state, true)).toBe(true);
  }
  expect(shouldShowCancelControl("error", true)).toBe(false);
});

test("the fallback notice has English, Russian, and Chinese translations", () => {
  const translations = Object.fromEntries(
    (["en", "ru", "zh"] as const).map((locale) => {
      const path = new URL(`../i18n/locales/${locale}/translation.json`, import.meta.url);
      const data = JSON.parse(readFileSync(path, "utf8")) as {
        overlay?: { astraFallback?: unknown };
      };
      return [locale, data.overlay?.astraFallback];
    }),
  );

  expect(translations.en).toBe(
    "Transcription is continuing through a backup route. If it takes too long, press Cancel.",
  );
  expect(translations.ru).toBe(
    "Распознавание продолжается через резервный маршрут. Если ожидание затянулось, нажмите «Отмена».",
  );
  expect(translations.zh).toBe(
    "正在通过备用线路继续识别。如果等待时间过长，请按“取消”。",
  );
});
