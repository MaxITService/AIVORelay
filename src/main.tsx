import React from "react";
import ReactDOM from "react-dom/client";
import { Toaster } from "sonner";
import { platform } from "@tauri-apps/plugin-os";
import App from "./App";
import { ActiveNoticeConnection } from "./components/footer/SessionNoticeChip";
import { RenderCrashBoundary } from "./components/RenderCrashBoundary";
import { installFrontendErrorLogging } from "./lib/frontendErrorLog";

// Set platform before render so CSS can scope per-platform (e.g. scrollbar styles)
document.documentElement.dataset.platform = platform();

// Initialize i18n
import "./i18n";

installFrontendErrorLogging();

ReactDOM.createRoot(document.getElementById("root") as HTMLElement).render(
  <React.StrictMode>
    <Toaster
      theme="dark"
      toastOptions={{
        style: {
          background: "var(--color-raised)",
          border: "1px solid var(--color-line-strong)",
          color: "var(--color-ink)",
        },
      }}
    />
    <ActiveNoticeConnection />
    <RenderCrashBoundary>
      <App />
    </RenderCrashBoundary>
  </React.StrictMode>,
);
