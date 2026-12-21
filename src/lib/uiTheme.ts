import { create } from "zustand";
import { safeLocalStorage } from "./safeStorage";

/**
 * "classic" is the default look; "multicolor" colours every section by family;
 * "workspace" adds a page header, zoom and its own light and dark appearance.
 */
export const UI_THEMES = ["classic", "multicolor", "workspace"] as const;
export type UiTheme = (typeof UI_THEMES)[number];

/** Used by the Workspace theme only; the other themes are always dark. */
export const APPEARANCES = ["light", "dark", "system"] as const;
export type Appearance = (typeof APPEARANCES)[number];

const STORAGE_KEY = "aivorelay-ui-theme";
const APPEARANCE_KEY = "aivorelay-ui-appearance";

// Optional calls: unit tests import this without a browser window.
const systemLight = globalThis.matchMedia?.("(prefers-color-scheme: light)");

const readTheme = (): UiTheme => {
  const saved = safeLocalStorage.getItem(STORAGE_KEY);
  return UI_THEMES.find((theme) => theme === saved) ?? "classic";
};

const readAppearance = (): Appearance => {
  const saved = safeLocalStorage.getItem(APPEARANCE_KEY);
  return APPEARANCES.find((value) => value === saved) ?? "dark";
};

interface UiThemeState {
  theme: UiTheme;
  appearance: Appearance;
  systemIsLight: boolean;
  setTheme: (theme: UiTheme) => void;
  setAppearance: (appearance: Appearance) => void;
}

const resolveAppearance = (
  state: Pick<UiThemeState, "theme" | "appearance" | "systemIsLight">,
): "light" | "dark" => {
  if (state.theme !== "workspace") return "dark";
  if (state.appearance !== "system") return state.appearance;
  return state.systemIsLight ? "light" : "dark";
};

const applyTheme = (state: UiThemeState) => {
  const { dataset } = document.documentElement;
  dataset.theme = state.theme;
  if (state.theme === "workspace") {
    dataset.appearance = resolveAppearance(state);
  } else {
    delete dataset.appearance;
  }
};

export const useUiThemeStore = create<UiThemeState>()((set, get) => ({
  theme: readTheme(),
  appearance: readAppearance(),
  systemIsLight: systemLight?.matches ?? false,
  setTheme: (theme) => {
    safeLocalStorage.setItem(STORAGE_KEY, theme);
    set({ theme });
    applyTheme(get());
  },
  setAppearance: (appearance) => {
    safeLocalStorage.setItem(APPEARANCE_KEY, appearance);
    set({ appearance });
    applyTheme(get());
  },
}));

/** Call before the first render, so the window never flashes the other theme. */
export const initUiTheme = () => {
  applyTheme(useUiThemeStore.getState());
  systemLight?.addEventListener("change", (event) => {
    useUiThemeStore.setState({ systemIsLight: event.matches });
    applyTheme(useUiThemeStore.getState());
  });
};

export const useIsMulticolor = () =>
  useUiThemeStore((state) => state.theme === "multicolor");

export const useIsWorkspace = () =>
  useUiThemeStore((state) => state.theme === "workspace");

export const useResolvedAppearance = () => useUiThemeStore(resolveAppearance);
