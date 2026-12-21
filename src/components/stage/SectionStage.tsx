import React from "react";
import { useTranslation } from "react-i18next";
import { useNavigationStore } from "../../stores/navigationStore";
import { SECTIONS_CONFIG, type SidebarSection } from "../Sidebar";
import { QUICK_HELP_ANCHORS } from "../settings/quickHelpAnchors";
import { ChladniPlate } from "./ChladniPlate";
import { SECTION_STAGE } from "./sectionFamily";
import "./SectionStage.css";

interface SectionStageProps {
  section: SidebarSection;
}

/** Header of every settings section: its name, purpose and own sound figure. */
export const SectionStage: React.FC<SectionStageProps> = ({ section }) => {
  const { t } = useTranslation();
  const openHelp = useNavigationStore((state) => state.openHelp);
  const { labelKey, descriptionKey } = SECTIONS_CONFIG[section];
  const helpAnchor = QUICK_HELP_ANCHORS[section];

  return (
    <header className="section-stage">
      <ChladniPlate
        mode={SECTION_STAGE[section].mode}
        className="section-stage__plate"
      />
      <div className="section-stage__copy">
        <h1 className="section-stage__title">{t(labelKey)}</h1>
        <p className="section-stage__description">
          {t(descriptionKey)}
          {helpAnchor && (
            <>
              {" "}
              <a
                href={`#${helpAnchor}`}
                onClick={(event) => {
                  event.preventDefault();
                  openHelp(helpAnchor);
                }}
                className="section-stage__link"
              >
                {t("quickHelp.learnMore")}
              </a>
            </>
          )}
        </p>
      </div>
    </header>
  );
};
