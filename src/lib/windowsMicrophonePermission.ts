import type { PermissionAccess } from "./types/windowsPermissions";

export type WindowsMicrophonePermissionState = "checking" | "granted" | "needed" | "waiting";

export function nextMicrophonePermission(
  current: WindowsMicrophonePermissionState,
  access: PermissionAccess,
): WindowsMicrophonePermissionState {
  if (access === "allowed") return "granted";
  if (access === "denied") return current === "waiting" ? "waiting" : "needed";
  // An inconclusive first check must not block startup. A recheck cannot
  // dismiss an existing denial until Windows reports that access is allowed.
  return current === "checking" ? "granted" : current;
}
