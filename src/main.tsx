import React from "react";
import ReactDOM from "react-dom/client";
import { Toaster } from "sonner";
import { platform } from "@tauri-apps/plugin-os";
import App from "./App";
import { ActiveNoticeConnection } from "./components/footer/SessionNoticeChip";
import { RenderCrashBoundary } from "./components/RenderCrashBoundary";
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
    <Toaster
      theme="dark"
      toastOptions={{
        style: {
          background: "var(--raised, rgba(26, 26, 26, 0.98))",
          border: "1px solid var(--line-strong, #333333)",
          color: "var(--ink, #f5f5f5)",
          backdropFilter: "blur(12px)",
        },
      }}
    />
    <ActiveNoticeConnection />
    <RenderCrashBoundary>
      <App />
    </RenderCrashBoundary>
  </React.StrictMode>,
);
