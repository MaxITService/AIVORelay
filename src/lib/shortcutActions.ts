import { normalizeHotkeyString } from "./utils/keyboard";

export function shortcutActions(value: string, defaultValue: string) {
  return {
    canClear: value.trim() !== "",
    canReset: defaultValue.trim() !== "" &&
      normalizeHotkeyString(value) !== normalizeHotkeyString(defaultValue),
  };
}
