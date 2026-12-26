import React from "react";
import ReactDOM from "react-dom/client";
import { platform } from "@tauri-apps/plugin-os";
import App from "./App";
import { ActiveNoticeConnection } from "./components/footer/SessionNoticeChip";
import { RenderCrashBoundary } from "./components/RenderCrashBoundary";
import { ThemedToaster } from "./components/ThemedToaster";
import { installFrontendErrorLogging } from "./lib/frontendErrorLog";
import { initUiTheme } from "./lib/uiTheme";
import { installWebviewRelease, restoreWebviewSession } from "./lib/webviewRelease";

// Set platform before render so CSS can scope per-platform (e.g. scrollbar styles)
document.documentElement.dataset.platform = platform();
initUiTheme();

// Initialize i18n
import { initialLanguageReady } from "./i18n";

installFrontendErrorLogging();

const root = ReactDOM.createRoot(document.getElementById("root") as HTMLElement);
const render = () => root.render(
  <React.StrictMode>
    <ThemedToaster />
    <ActiveNoticeConnection />
    <RenderCrashBoundary>
      <App />
    </RenderCrashBoundary>
  </React.StrictMode>,
);
if ("__AIVORELAY_RESUME_SECTION__" in window) {
  // Restore before mounting any notice, update or navigation listeners.
  void Promise.all([initialLanguageReady, restoreWebviewSession().catch(console.error)]).then(() => {
    render();
    installWebviewRelease(() => root.unmount());
  });
} else {
  render();
}
