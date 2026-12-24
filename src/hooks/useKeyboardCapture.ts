import { useEffect, useRef, useState } from "react";
import { type OSType } from "@/lib/utils/keyboard";
import {
  createKeyboardCaptureSession,
  MEDIA_KEY_CAPTURE_AUTO_FINALIZE_MS,
} from "@/lib/utils/keyboardCaptureSession";

export { MEDIA_KEY_CAPTURE_AUTO_FINALIZE_MS };

interface UseKeyboardCaptureOptions {
  isCapturing: boolean;
  osType: OSType;
  onCaptured: (hotkey: string) => void | Promise<void>;
  onCancel: () => void | Promise<void>;
}

/**
 * Shared browser-side keyboard capture for settings that collect a key or
 * combination from DOM KeyboardEvents. Persistence and backend registration
 * remain the caller's responsibility.
 */
export const useKeyboardCapture = ({
  isCapturing,
  osType,
  onCaptured,
  onCancel,
}: UseKeyboardCaptureOptions) => {
  const containerRef = useRef<HTMLDivElement>(null);
  const completingRef = useRef(false);
  const onCapturedRef = useRef(onCaptured);
  const onCancelRef = useRef(onCancel);
  const [displayKeys, setDisplayKeys] = useState("");

  useEffect(() => {
    onCapturedRef.current = onCaptured;
  }, [onCaptured]);

  useEffect(() => {
    onCancelRef.current = onCancel;
  }, [onCancel]);

  useEffect(() => {
    if (!isCapturing) {
      completingRef.current = false;
      setDisplayKeys("");
      return;
    }

    const completeCapture = (callback: () => void | Promise<void>) => {
      if (completingRef.current) return;
      completingRef.current = true;
      void Promise.resolve()
        .then(callback)
        .catch((error) => {
          console.error("Keyboard capture callback failed:", error);
        })
        .finally(() => {
          completingRef.current = false;
          setDisplayKeys("");
        });
    };

    const session = createKeyboardCaptureSession({
      osType,
      onDisplayChange: setDisplayKeys,
      onCaptured: (hotkey) => completeCapture(() => onCapturedRef.current(hotkey)),
      onCancel: () => completeCapture(() => onCancelRef.current()),
    });

    const handleKeyDown = (event: KeyboardEvent) => {
      event.preventDefault();
      event.stopPropagation();
      if (completingRef.current) return;
      session.handleKeyDown(event);
    };

    const handleKeyUp = (event: KeyboardEvent) => {
      event.preventDefault();
      event.stopPropagation();
      if (completingRef.current) return;
      session.handleKeyUp(event);
    };

    const handlePointerOutside = (event: MouseEvent) => {
      if (
        containerRef.current &&
        !containerRef.current.contains(event.target as Node)
      ) {
        session.cancel();
      }
    };

    const handleBlur = () => {
      session.cancel();
    };

    window.addEventListener("keydown", handleKeyDown, true);
    window.addEventListener("keyup", handleKeyUp, true);
    document.addEventListener("mousedown", handlePointerOutside);
    window.addEventListener("blur", handleBlur);

    return () => {
      session.dispose();
      window.removeEventListener("keydown", handleKeyDown, true);
      window.removeEventListener("keyup", handleKeyUp, true);
      document.removeEventListener("mousedown", handlePointerOutside);
      window.removeEventListener("blur", handleBlur);
    };
  }, [isCapturing, osType]);

  return { containerRef, displayKeys };
};
