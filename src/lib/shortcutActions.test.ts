import { expect, test } from "bun:test";
import { shortcutActions } from "./shortcutActions";

test("shortcut actions depend on both the assignment and the factory default", () => {
  const preset = "ctrl+space";
  expect(shortcutActions("ctrl_right+f8", preset)).toEqual({ canClear: true, canReset: true });
  expect(shortcutActions(preset, preset)).toEqual({ canClear: true, canReset: false });
  expect(shortcutActions("", preset)).toEqual({ canClear: false, canReset: true });
  expect(shortcutActions("ctrl_right+f8", "")).toEqual({ canClear: true, canReset: false });
  expect(shortcutActions("", "")).toEqual({ canClear: false, canReset: false });
});

test("equivalent modifier names and order match, but sided modifiers remain distinct", () => {
  expect(shortcutActions("Shift + Control + Space", "ctrl+shift+space").canReset).toBe(false);
  expect(shortcutActions("ctrl_left+space", "ctrl+space").canReset).toBe(true);
});
