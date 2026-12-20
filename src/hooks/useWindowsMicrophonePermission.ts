import { useCallback, useEffect, useState } from "react";
import { listen } from "@tauri-apps/api/event";
import { type } from "@tauri-apps/plugin-os";
import { commands } from "@/bindings";
import { nextMicrophonePermission, type WindowsMicrophonePermissionState } from "@/lib/windowsMicrophonePermission";

export type { WindowsMicrophonePermissionState } from "@/lib/windowsMicrophonePermission";

interface RecordingErrorPayload {
  error_type: string;
  detail: string;
}

const POLL_INTERVAL_MS = 1000;

/**
 * Tracks the Windows microphone privacy permission for the app.
 *
 * The registry-backed status is re-read on mount, when the window regains
 * focus (the user returns from Windows Settings), once a second while the
 * user is expected to be flipping the toggle, and whenever a recording fails
 * with a permission error. On non-Windows platforms the permission is always
 * reported as granted.
 */
export const useWindowsMicrophonePermission = (knownDenied = false) => {
  const isWindows = type() === "windows";
  const [permissionState, setPermissionState] =
    useState<WindowsMicrophonePermissionState>(
      isWindows ? (knownDenied ? "needed" : "checking") : "granted",
    );
  const [openError, setOpenError] = useState<string | null>(null);

  const checkPermission = useCallback(async (): Promise<boolean> => {
    if (!isWindows) {
      return true;
    }

    try {
      const status = await commands.getWindowsMicrophonePermissionStatus();
      const access = status.supported ? status.overall_access : "allowed";

      if (access === "allowed") setOpenError(null);
      setPermissionState((current) => nextMicrophonePermission(current, access));
      return access === "allowed";
    } catch (checkError) {
      console.warn(
        "Failed to check Windows microphone permissions:",
        checkError,
      );
      setPermissionState((current) => nextMicrophonePermission(current, "unknown"));
      return false;
    }
  }, [isWindows]);

  // An Open Settings request can finish after the user has left the wizard.
  useEffect(() => {
    if (!isWindows || permissionState !== "waiting") return;
    const timer = setInterval(() => {
      void checkPermission();
    }, POLL_INTERVAL_MS);
    return () => clearInterval(timer);
  }, [checkPermission, isWindows, permissionState]);

  const openSettings = useCallback(async () => {
    setOpenError(null);

    try {
      const result = await commands.openMicrophonePrivacySettings();
      if (result.status === "error") throw result.error;
      setPermissionState((current) => current === "granted" ? current : "waiting");
    } catch (error) {
      console.error(
        "Failed to open Windows microphone privacy settings:",
        error,
      );
      setOpenError(String(error));
    }
  }, []);

  useEffect(() => {
    if (!isWindows) {
      return;
    }

    void checkPermission();

    const handleFocus = () => {
      void checkPermission();
    };
    window.addEventListener("focus", handleFocus);

    const unlisten = listen<RecordingErrorPayload>(
      "recording-error",
      (event) => {
        if (event.payload.error_type === "microphone_permission_denied") {
          void checkPermission();
        }
      },
    );

    return () => {
      window.removeEventListener("focus", handleFocus);
      unlisten.then((dispose) => dispose());
    };
  }, [checkPermission, isWindows]);

  return {
    permissionState,
    isGranted: permissionState === "granted",
    openError,
    openSettings,
    refresh: checkPermission,
  };
};
