import { useCallback, useEffect, useState } from "react";
import type { AppSettings } from "@/bindings";
import { useSettingsStore } from "../stores/settingsStore";

export type StringSettingKey = {
  [K in keyof AppSettings]-?: NonNullable<AppSettings[K]> extends string ? K : never;
}[keyof AppSettings];

export const usePersistedSettingText = <K extends StringSettingKey>(settingKey: K) => {
  const persistedSetting = useSettingsStore((state) => state.settings?.[settingKey]);
  const updateSetting = useSettingsStore((state) => state.updateSetting);
  const persistedValue = (persistedSetting as string | undefined) ?? "";
  const [draft, setDraft] = useState(persistedValue);

  useEffect(() => {
    setDraft(persistedValue);
  }, [persistedValue]);

  const persistValue = useCallback(
    (value: string) => {
      setDraft(value);
      if (value !== persistedValue) {
        void updateSetting(settingKey, value as AppSettings[K]);
      }
    },
    [persistedValue, settingKey, updateSetting],
  );

  const persistDraft = useCallback(() => {
    if (draft !== persistedValue) {
      void updateSetting(settingKey, draft as AppSettings[K]);
    }
  }, [draft, persistedValue, settingKey, updateSetting]);

  const resetToDefault = useCallback(() => {
    const defaultValue = useSettingsStore.getState().defaultSettings?.[settingKey];
    if (typeof defaultValue === "string") {
      persistValue(defaultValue);
    }
  }, [persistValue, settingKey]);

  return { draft, setDraft, persistDraft, persistValue, resetToDefault };
};
