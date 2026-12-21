import React from "react";
import ReactDOM from "react-dom/client";
import { Toaster } from "sonner";
import { platform } from "@tauri-apps/plugin-os";
import App from "./App";
import { useResolvedTheme } from "./lib/appearance";
import "./Appearance.css";
import { ActiveNoticeConnection } from "./components/footer/SessionNoticeChip";
import { RenderCrashBoundary } from "./components/RenderCrashBoundary";
import { installFrontendErrorLogging } from "./lib/frontendErrorLog";

// Set platform before render so CSS can scope per-platform (e.g. scrollbar styles)
document.documentElement.dataset.platform = platform();

// Initialize i18n
import "./i18n";

installFrontendErrorLogging();

function AppToaster() {
  const theme = useResolvedTheme();
  return (
    <Toaster
      theme={theme}
      toastOptions={{
        style: {
          background: "var(--color-background-secondary)",
          border: "1px solid var(--color-border)",
          color: "var(--color-text)",
          backdropFilter: "blur(12px)",
        },
      }}
    />
  );
}

ReactDOM.createRoot(document.getElementById("root") as HTMLElement).render(
  <React.StrictMode>
    <AppToaster />
    <ActiveNoticeConnection />
    <RenderCrashBoundary>
      <App />
    </RenderCrashBoundary>
  </React.StrictMode>,
);
