import {
  formatKeyCombination,
  getKeyName,
  isMediaKeyToken,
  normalizeHotkeyString,
  normalizeKey,
  type OSType,
} from "./keyboard";

/**
 * Delay before auto-finalizing a browser-captured media key when no keyup
 * arrives (e.g. Windows Bluetooth headset Play/Pause sends keydown only).
 */
export const MEDIA_KEY_CAPTURE_AUTO_FINALIZE_MS = 250;

export interface KeyboardCaptureSessionOptions {
  osType: OSType;
  onDisplayChange: (displayKeys: string) => void;
  onCaptured: (hotkey: string) => void;
  onCancel: () => void;
  autoFinalizeMs?: number;
  scheduleTimeout?: (fn: () => void, ms: number) => ReturnType<typeof setTimeout>;
  cancelTimeout?: (handle: ReturnType<typeof setTimeout>) => void;
}

export interface KeyboardCaptureSession {
  handleKeyDown: (event: Pick<KeyboardEvent, "code" | "key" | "keyCode" | "which" | "repeat">) => void;
  handleKeyUp: (event: Pick<KeyboardEvent, "code" | "key" | "keyCode" | "which">) => void;
  cancel: () => void;
  dispose: () => void;
}

/**
 * Pure browser-side keyboard capture state machine shared by `useKeyboardCapture`
 * and unit tests. Handles normal down+up combinations as well as down-only
 * transport media keys that never emit a matching `keyup`.
 */
export const createKeyboardCaptureSession = ({
  osType,
  onDisplayChange,
  onCaptured,
  onCancel,
  autoFinalizeMs = MEDIA_KEY_CAPTURE_AUTO_FINALIZE_MS,
  scheduleTimeout = (fn, ms) => setTimeout(fn, ms),
  cancelTimeout = (handle) => clearTimeout(handle),
}: KeyboardCaptureSessionOptions): KeyboardCaptureSession => {
  let pressedKeys: string[] = [];
  let recordedKeys: string[] = [];
  let finished = false;
  let mediaFinalizeTimer: ReturnType<typeof setTimeout> | null = null;

  const clearMediaTimer = () => {
    if (mediaFinalizeTimer !== null) {
      cancelTimeout(mediaFinalizeTimer);
      mediaFinalizeTimer = null;
    }
  };

  const reset = () => {
    clearMediaTimer();
    pressedKeys = [];
    recordedKeys = [];
    onDisplayChange("");
  };

  const finalize = () => {
    if (finished || recordedKeys.length === 0) return;
    finished = true;
    const normalized = normalizeHotkeyString(recordedKeys.join("+"));
    reset();
    if (normalized) {
      onCaptured(normalized);
    } else {
      onCancel();
    }
  };

  const cancel = () => {
    if (finished) return;
    finished = true;
    reset();
    onCancel();
  };

  const handleKeyDown = (
    event: Pick<KeyboardEvent, "code" | "key" | "keyCode" | "which" | "repeat">,
  ) => {
    if (event.repeat || finished) return;

    if (event.key === "Escape") {
      cancel();
      return;
    }

    const key = normalizeKey(getKeyName(event as KeyboardEvent, osType));
    if (!pressedKeys.includes(key)) {
      pressedKeys = [...pressedKeys, key];
    }
    if (!recordedKeys.includes(key)) {
      recordedKeys = [...recordedKeys, key];
    }
    onDisplayChange(formatKeyCombination(recordedKeys.join("+"), osType));

    if (isMediaKeyToken(key)) {
      clearMediaTimer();
      mediaFinalizeTimer = scheduleTimeout(() => {
        mediaFinalizeTimer = null;
        finalize();
      }, autoFinalizeMs);
    }
  };

  const handleKeyUp = (
    event: Pick<KeyboardEvent, "code" | "key" | "keyCode" | "which">,
  ) => {
    if (finished) return;

    const key = normalizeKey(getKeyName(event as KeyboardEvent, osType));
    pressedKeys = pressedKeys.filter((pressedKey) => pressedKey !== key);
    if (!pressedKeys.some(isMediaKeyToken)) clearMediaTimer();

    if (pressedKeys.length === 0 && recordedKeys.length > 0) {
      finalize();
    }
  };

  const dispose = () => {
    finished = true;
    clearMediaTimer();
    pressedKeys = [];
    recordedKeys = [];
  };

  return { handleKeyDown, handleKeyUp, cancel, dispose };
};
