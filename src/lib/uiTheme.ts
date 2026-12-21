import { create } from "zustand";
import { safeLocalStorage } from "./safeStorage";

/** "classic" is the default look; "multicolor" colours every section by family. */
export const UI_THEMES = ["classic", "multicolor"] as const;
export type UiTheme = (typeof UI_THEMES)[number];

const STORAGE_KEY = "aivorelay-ui-theme";

const readTheme = (): UiTheme => {
  const saved = safeLocalStorage.getItem(STORAGE_KEY);
  return UI_THEMES.find((theme) => theme === saved) ?? "classic";
};

const applyTheme = (theme: UiTheme) => {
  document.documentElement.dataset.theme = theme;
};

interface UiThemeState {
  theme: UiTheme;
  setTheme: (theme: UiTheme) => void;
}

export const useUiThemeStore = create<UiThemeState>()((set) => ({
  theme: readTheme(),
  setTheme: (theme) => {
    safeLocalStorage.setItem(STORAGE_KEY, theme);
    applyTheme(theme);
    set({ theme });
  },
}));

/** Call before the first render, so the window never flashes the other theme. */
export const initUiTheme = () => applyTheme(useUiThemeStore.getState().theme);

export const useIsMulticolor = () =>
  useUiThemeStore((state) => state.theme === "multicolor");
