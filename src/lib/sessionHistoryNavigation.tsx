import React from "react";
import { useTranslation } from "react-i18next";
import { useNavigationStore } from "@/stores/navigationStore";
import { useSessionToastStore } from "@/stores/sessionToastStore";
import { navigateToSettingsAnchor } from "./anchorNavigation";

const historyId = "settings-session-toast-history";

export function openSessionToastHistory() {
  useSessionToastStore.setState({ showErrors: true, showWarnings: true });
  navigateToSettingsAnchor({
    activateSection: () => useNavigationStore.getState().setSection("debug"),
    targetId: historyId,
    expandId: historyId,
  });
}

function HistoryLink() {
  const { t } = useTranslation();
  return (
    <button
      type="button"
      className="mt-1 block cursor-pointer underline focus-visible:outline"
      onClick={openSessionToastHistory}
    >
      {t("notices.history")}
    </button>
  );
}

export function withSessionHistoryLink(description: React.ReactNode) {
  if (typeof document === "undefined" || !document.querySelector("[data-settings-viewport]")) {
    return description;
  }
  return <>{description}<HistoryLink /></>;
}
