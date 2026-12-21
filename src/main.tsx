import React from "react";
import ReactDOM from "react-dom/client";
import { platform } from "@tauri-apps/plugin-os";
import App from "./App";
import { ActiveNoticeConnection } from "./components/footer/SessionNoticeChip";
import { RenderCrashBoundary } from "./components/RenderCrashBoundary";
import { ThemedToaster } from "./components/ThemedToaster";
import { installFrontendErrorLogging } from "./lib/frontendErrorLog";
import { initUiTheme } from "./lib/uiTheme";

// Set platform before render so CSS can scope per-platform (e.g. scrollbar styles)
document.documentElement.dataset.platform = platform();
initUiTheme();

// Initialize i18n
import "./i18n";

installFrontendErrorLogging();

ReactDOM.createRoot(document.getElementById("root") as HTMLElement).render(
  <React.StrictMode>
    <ThemedToaster />
    <ActiveNoticeConnection />
    <RenderCrashBoundary>
      <App />
    </RenderCrashBoundary>
  </React.StrictMode>,
);
