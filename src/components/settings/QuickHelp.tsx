import React from "react";
import { useTranslation } from "react-i18next";
import type { SidebarSection } from "../Sidebar";
import { useNavigationStore } from "../../stores/navigationStore";
import { QUICK_HELP_ANCHORS } from "./quickHelpAnchors";

interface QuickHelpProps {
  activeSection: SidebarSection;
}

/** Section hint of the default theme; Multicolor shows it in SectionStage. */
export const QuickHelp: React.FC<QuickHelpProps> = ({ activeSection }) => {
  const { t } = useTranslation();
  const openHelp = useNavigationStore((state) => state.openHelp);
  const anchor = QUICK_HELP_ANCHORS[activeSection];

  if (!anchor) return null;

  return (
    <div className="relay-help flex w-full flex-wrap items-center justify-between gap-x-3 gap-y-1 rounded-lg border border-[#333333] bg-[#1a1a1a]/80 px-3 py-2">
      <p className="min-w-0 flex-1 text-xs leading-relaxed text-[#b8b8b8]">
        {t(`quickHelp.${activeSection}`)}
      </p>
      <a
        href={`#${anchor}`}
        onClick={(event) => {
          event.preventDefault();
          openHelp(anchor);
        }}
        className="shrink-0 rounded-md px-1 text-xs font-medium text-[#ff8ebb] underline decoration-[#ff8ebb]/50 underline-offset-2 transition-colors hover:text-[#ffd1e6] focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-[#ff4d8d]/60"
      >
        {t("quickHelp.learnMore")}
      </a>
    </div>
  );
};
