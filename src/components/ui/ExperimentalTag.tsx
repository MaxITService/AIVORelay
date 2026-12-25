import React from "react";
import { openUrl } from "@tauri-apps/plugin-opener";
import { useTranslation } from "react-i18next";
import { Tooltip } from "./Tooltip";

const ISSUES_URL = "https://github.com/MaxITService/AIVORelay/issues";

/** Small grey "(experimental)" mark; hover asks for bug reports, click opens them. */
export const ExperimentalTag: React.FC = () => {
  const { t } = useTranslation();

  // The tag may sit inside a clickable area, which must not react to it.
  const handleClick = (event: React.MouseEvent) => {
    event.preventDefault();
    event.stopPropagation();
    openUrl(ISSUES_URL).catch((error) =>
      console.error("Failed to open the AivoRelay issues page:", error),
    );
  };

  return (
    <Tooltip content={t("common.experimentalHint")}>
      <button
        type="button"
        onClick={handleClick}
        onKeyDown={(event) => {
          if (event.key === "Enter" || event.key === " ") event.stopPropagation();
        }}
        className="cursor-pointer whitespace-nowrap rounded text-xs font-normal text-(--ink-3,#a0a0a0) hover:underline focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-(--accent,#ff4d8d)/60"
      >
        {t("common.experimental")}
      </button>
    </Tooltip>
  );
};
