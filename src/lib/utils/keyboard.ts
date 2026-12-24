/**
 * Keyboard utility functions for handling keyboard events
 */

export type OSType = "macos" | "windows" | "linux" | "unknown";

/** Some IME confirmation events report keyCode 229 after composition ends. */
export const isComposingKeyEvent = (
  event: Pick<KeyboardEvent, "isComposing" | "keyCode">,
): boolean => event.isComposing || event.keyCode === 229;

const COMPOUND_KEY_DISPLAY: Record<string, string> = {
  capslock: "Caps Lock",
  numlock: "Num Lock",
  pageup: "Page Up",
  pagedown: "Page Down",
  printscreen: "Print Screen",
  scrolllock: "Scroll Lock",
  playpause: "Play/Pause",
  mediaplaypause: "Play/Pause",
  stop: "Media Stop",
  mediastop: "Media Stop",
  prevtrack: "Previous Track",
  mediatrackprevious: "Previous Track",
  mediatrackprev: "Previous Track",
  nexttrack: "Next Track",
  mediatracknext: "Next Track",
};

const MEDIA_KEY_NAMES = new Set([
  "playpause",
  "mediaplaypause",
  "stop",
  "mediastop",
  "prevtrack",
  "mediatrackprevious",
  "mediatrackprev",
  "nexttrack",
  "mediatracknext",
]);

/** Returns true when a single normalized key token is a transport media key. */
export const isMediaKeyToken = (token: string): boolean => {
  const compact = token
    .trim()
    .toLowerCase()
    .replace(/[\s_-]+/g, "");
  return MEDIA_KEY_NAMES.has(compact);
};

/** Returns true when a shortcut combination uses a transport media key. */
export const isMediaKeyShortcut = (combination: string): boolean =>
  combination
    .split("+")
    .some((part) => isMediaKeyToken(part));

/**
 * Extract a consistent key name from a KeyboardEvent
 * This function provides cross-platform keyboard event handling
 * and returns key names appropriate for the target operating system
 */
export const getKeyName = (
  e: KeyboardEvent,
  osType: OSType = "unknown",
): string => {
  // Handle special cases first. Some injected Windows media-key events
  // (e.g. Bluetooth headset Play/Pause with scanCode == 0) report an empty or
  // "Unidentified" code while still populating e.key / e.keyCode.
  if (e.code && e.code !== "Unidentified") {
    const code = e.code;

    // Handle function keys (F1-F24)
    if (code.match(/^F\d+$/)) {
      return code.toLowerCase(); // F1, F2, ..., F14, F15, etc.
    }

    // Handle regular letter keys (KeyA -> a)
    if (code.match(/^Key[A-Z]$/)) {
      return code.replace("Key", "").toLowerCase();
    }

    // Handle digit keys (Digit0 -> 0)
    if (code.match(/^Digit\d$/)) {
      return code.replace("Digit", "");
    }

    // Handle numpad digit keys (Numpad0 -> numpad 0)
    if (code.match(/^Numpad\d$/)) {
      return code.replace("Numpad", "numpad ").toLowerCase();
    }

    // Handle modifier keys - OS-specific naming
    const getModifierName = (baseModifier: string): string => {
      switch (baseModifier) {
        case "shift":
          return "shift";
        case "ctrl":
          return "ctrl";
        case "alt":
          return osType === "macos" ? "option" : "alt";
        case "meta":
          // Windows key on Windows/Linux, Command key on Mac
          if (osType === "macos") return "command";
          if (osType === "windows") return "win";
          return "super";
        default:
          return baseModifier;
      }
    };

    const modifierMap: Record<string, string> = {
      ShiftLeft: getModifierName("shift"),
      ShiftRight: getModifierName("shift"),
      ControlLeft: getModifierName("ctrl"),
      ControlRight: getModifierName("ctrl"),
      AltLeft: getModifierName("alt"),
      AltRight: getModifierName("alt"),
      MetaLeft: getModifierName("meta"),
      MetaRight: getModifierName("meta"),
      OSLeft: getModifierName("meta"),
      OSRight: getModifierName("meta"),
      CapsLock: "capslock",
      Tab: "tab",
      Enter: "enter",
      Space: "space",
      Backspace: "backspace",
      Delete: "delete",
      Escape: "esc",
      ArrowUp: "up",
      ArrowDown: "down",
      ArrowLeft: "left",
      ArrowRight: "right",
      Home: "home",
      End: "end",
      PageUp: "pageup",
      PageDown: "pagedown",
      Insert: "insert",
      PrintScreen: "printscreen",
      ScrollLock: "scrolllock",
      Pause: "pause",
      ContextMenu: "menu",
      NumpadMultiply: "numpad *",
      NumpadAdd: "numadd",
      NumpadSubtract: "numpad -",
      NumpadDecimal: "numpad .",
      NumpadDivide: "numpad /",
      NumLock: "numlock",
      MediaPlayPause: "mediaplaypause",
      MediaStop: "mediastop",
      MediaTrackPrevious: "mediatrackprevious",
      MediaTrackNext: "mediatracknext",
    };

    if (modifierMap[code]) {
      return modifierMap[code];
    }

    // Handle punctuation and special characters
    const punctuationMap: Record<string, string> = {
      Semicolon: ";",
      Equal: "=",
      Comma: ",",
      Minus: "-",
      Period: ".",
      Slash: "/",
      Backquote: "`",
      BracketLeft: "[",
      Backslash: "\\",
      BracketRight: "]",
      Quote: "'",
    };

    if (punctuationMap[code]) {
      return punctuationMap[code];
    }

    return code.toLowerCase();
  }

  // Fallback to e.key if e.code is not available
  if (e.key && e.key !== "Unidentified") {
    const key = e.key;

    // Handle special key names with OS-specific formatting
    const keyMap: Record<string, string> = {
      Control: osType === "macos" ? "ctrl" : "ctrl",
      Alt: osType === "macos" ? "option" : "alt",
      Shift: "shift",
      Meta:
        osType === "macos" ? "command" : osType === "windows" ? "win" : "super",
      OS:
        osType === "macos" ? "command" : osType === "windows" ? "win" : "super",
      CapsLock: "capslock",
      ArrowUp: "up",
      ArrowDown: "down",
      ArrowLeft: "left",
      ArrowRight: "right",
      Escape: "esc",
      " ": "space",
      MediaPlayPause: "mediaplaypause",
      MediaStop: "mediastop",
      MediaTrackPrevious: "mediatrackprevious",
      MediaTrackNext: "mediatracknext",
    };

    if (keyMap[key]) {
      return keyMap[key];
    }

    return key.toLowerCase();
  }

  // Fallback for Windows VK_MEDIA_* keyCodes when code/key are Unidentified.
  const mediaKeyCodeMap: Record<number, string> = {
    176: "mediatracknext",
    177: "mediatrackprevious",
    178: "mediastop",
    179: "mediaplaypause",
  };
  const legacyKeyCode = e.keyCode || e.which || 0;
  if (mediaKeyCodeMap[legacyKeyCode]) {
    return mediaKeyCodeMap[legacyKeyCode];
  }

  // Last resort fallback
  return `unknown-${legacyKeyCode}`;
};

/**
 * Capitalize a key name for display (e.g. "space" -> "Space", "f1" -> "F1")
 */
const capitalizeKey = (key: string): string => {
  if (key === "fn") return "fn";
  if (/^f\d+$/.test(key)) return key.toUpperCase();
  if (key.length === 1) return key.toUpperCase();
  if (COMPOUND_KEY_DISPLAY[key]) return COMPOUND_KEY_DISPLAY[key];
  return key.replace(/\b\w/g, (c) => c.toUpperCase());
};

/**
 * Format a single key part for display.
 * Handles _left/_right suffixes, OS-aware modifier names, and capitalization.
 * e.g. "shift_left" -> "Left Shift", "super" -> "Win" (on Windows)
 */
const formatKeyPart = (part: string, osType: OSType): string => {
  const trimmed = part.trim().toLowerCase();
  if (!trimmed) return "";

  // Extract _left/_right suffix and base name
  let baseName = trimmed;
  let side: "left" | "right" | null = null;
  if (trimmed.endsWith("_left")) {
    baseName = trimmed.slice(0, -5);
    side = "left";
  } else if (trimmed.endsWith("_right")) {
    baseName = trimmed.slice(0, -6);
    side = "right";
  }

  // OS-aware modifier mapping
  const modifierMap: Record<string, Record<string, string>> = {
    super: { macos: "Cmd", windows: "Win", linux: "Super", unknown: "Super" },
    meta: { macos: "Cmd", windows: "Win", linux: "Super", unknown: "Super" },
    command: { macos: "Cmd", windows: "Win", linux: "Super", unknown: "Super" },
    win: { macos: "Cmd", windows: "Win", linux: "Super", unknown: "Super" },
    alt: { macos: "Opt", windows: "Alt", linux: "Alt", unknown: "Alt" },
    option: { macos: "Opt", windows: "Alt", linux: "Alt", unknown: "Alt" },
    ctrl: { macos: "Ctrl", windows: "Ctrl", linux: "Ctrl", unknown: "Ctrl" },
    control: { macos: "Ctrl", windows: "Ctrl", linux: "Ctrl", unknown: "Ctrl" },
    shift: { macos: "Shift", windows: "Shift", linux: "Shift", unknown: "Shift" },
  };

  if (baseName === "numadd") {
    return "Numpad +";
  }

  const mapped = modifierMap[baseName]?.[osType];
  const displayName = mapped ?? capitalizeKey(baseName);

  if (side === "left") return `Left ${displayName}`;
  if (side === "right") return `Right ${displayName}`;
  return displayName;
};

/**
 * Get display-friendly key combination string for the current OS.
 * Formats raw hotkey strings like "option_left+shift+space" into
 * human-readable form like "Left Opt + Shift + Space" (on macOS)
 * or "Left Alt + Shift + Space" (on Windows).
 */
export const formatKeyCombination = (
  combination: string,
  osType: OSType,
): string => {
  if (!combination) return "";
  const normalized = combination.replace(/numpad\s*\+/gi, "numadd");
  return normalized.split("+").map((part) => formatKeyPart(part, osType)).join(" + ");
};

/**
 * Normalize modifier keys to handle left/right variants
 */
export const normalizeKey = (key: string): string => {
  // Handle left/right variants of modifier keys
  if (key.startsWith("left ") || key.startsWith("right ")) {
    const parts = key.split(" ");
    if (parts.length === 2) {
      // Return just the modifier name without left/right prefix
      return parts[1];
    }
  }
  return key;
};

const CAPTURE_MODIFIER_ORDER = ["ctrl", "shift", "alt", "win"] as const;

export const canonicalizeHotkeyToken = (token: string): string => {
  const trimmed = token.trim().toLowerCase();
  if (!trimmed) return "";

  switch (trimmed) {
    case "control":
      return "ctrl";
    case "option":
      return "alt";
    case "command":
    case "meta":
    case "super":
      return "win";
    case "playpause":
      return "mediaplaypause";
    case "stop":
      return "mediastop";
    case "prevtrack":
    case "mediatrackprev":
      return "mediatrackprevious";
    case "nexttrack":
      return "mediatracknext";
    default:
      return trimmed;
  }
};

/** Canonicalize, deduplicate, and order a browser-captured hotkey string. */
export const normalizeHotkeyString = (value: string): string => {
  if (!value || typeof value !== "string") return "";

  const seen = new Set<string>();
  const modifiersPresent = new Set<string>();
  const nonModifiers: string[] = [];

  for (const rawPart of value.split("+")) {
    const part = canonicalizeHotkeyToken(rawPart);
    if (!part || seen.has(part)) continue;

    seen.add(part);
    if (
      CAPTURE_MODIFIER_ORDER.includes(
        part as (typeof CAPTURE_MODIFIER_ORDER)[number],
      )
    ) {
      modifiersPresent.add(part);
    } else {
      nonModifiers.push(part);
    }
  }

  const orderedModifiers = CAPTURE_MODIFIER_ORDER.filter((modifier) =>
    modifiersPresent.has(modifier),
  );
  return [...orderedModifiers, ...nonModifiers].join("+");
};

const MODIFIER_KEY_NAMES = new Set([
  "alt",
  "cmd",
  "command",
  "control",
  "ctrl",
  "fn",
  "meta",
  "option",
  "opt",
  "shift",
  "super",
  "win",
  "windows",
]);

/**
 * Check whether a shortcut contains modifiers only.
 * Supports both browser names ("ctrl+alt") and HandyKeys side-specific names
 * ("ctrl_left+alt_left").
 */
export const isModifierOnlyShortcut = (combination: string): boolean => {
  const keys = combination
    .split("+")
    .map((key) =>
      key
        .trim()
        .toLowerCase()
        .replace(/^(left|right)[ _-]?/, "")
        .replace(/[ _-]?(left|right)$/, ""),
    )
    .filter(Boolean);

  return keys.length > 0 && keys.every((key) => MODIFIER_KEY_NAMES.has(key));
};
