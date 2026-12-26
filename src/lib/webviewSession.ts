// The backend retains one opaque snapshot for this process only.
export const webviewSession = {
  startupComplete: false,
  updateAvailable: null as boolean | null,
  shownShortcutRepairs: [] as number[],
};
