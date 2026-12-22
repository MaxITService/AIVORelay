import React from "react";
import { useTranslation } from "react-i18next";

/** A translated sentence with a form field where the text has {{input}}. */
export const SentenceField: React.FC<{ textKey: string; children: React.ReactNode }> = ({ textKey, children }) => {
  const { t } = useTranslation();
  const [before, after] = t(textKey, { input: "|" }).split("|");
  return (
    <span className="flex flex-wrap items-center gap-x-2 gap-y-1">
      <span>{before}</span>
      {children}
      <span>{after}</span>
    </span>
  );
};
