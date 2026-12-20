import { expect, spyOn, test } from "bun:test";
import { createInstance } from "i18next";
import { sessionToast } from "@/lib/sessionToast";
import en from "@/i18n/locales/en/translation.json";
import ru from "@/i18n/locales/ru/translation.json";
import zh from "@/i18n/locales/zh/translation.json";
import { shortcutMessage, showShortcutSetErrorToast } from "./shortcutEngineErrorToast";

test("shared shortcut errors produce one localized notification per rejected capture", async () => {
  const toast = spyOn(sessionToast, "error").mockReturnValue("test");
  try {
    for (const [lng, translation] of Object.entries({ en, ru, zh })) {
      const i18n = createInstance();
      await i18n.init({ lng, resources: { [lng]: { translation } } });
      for (const code of ["conflict", "disable", "busy"] as const) {
        const error = new Error(`shared_shortcut_${code}`);
        const message = translation.sharedShortcut[code];
        expect(shortcutMessage(error, i18n.t)).toBe(message);
        toast.mockClear();
        showShortcutSetErrorToast(error, "handy_keys", i18n.t);
        expect(toast).toHaveBeenCalledTimes(1);
        expect(toast.mock.calls[0][0]).toContain(message);
      }
    }
  } finally {
    toast.mockRestore();
  }
});
