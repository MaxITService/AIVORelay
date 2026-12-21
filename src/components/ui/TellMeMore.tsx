import React, { useState } from "react";
import { ChevronDown, ChevronUp, Info } from "lucide-react";
import { useTranslation } from "react-i18next";
import { Collapse } from "./Collapse";

interface TellMeMoreProps {
  title?: string;
  children: React.ReactNode;
  collapsible?: boolean;
  defaultOpen?: boolean;
}

export const TellMeMore: React.FC<TellMeMoreProps> = ({
  title,
  children,
  collapsible = true,
  defaultOpen = false,
}) => {
  const [isOpen, setIsOpen] = useState(defaultOpen || !collapsible);
  const { t } = useTranslation();

  if (!collapsible) {
    return (
      <div className="mb-6 rounded-lg border border-mid-gray/30 bg-mid-gray/5 overflow-hidden">
        <div className="flex w-full items-center gap-2 p-3 text-sm font-medium multi:text-(--accent) border-b border-mid-gray/20">
          <Info className="h-4 w-4" />
          <span>{title || t("common.tellMeMore", "Tell me more: How to use")}</span>
        </div>
        <div className="px-4 pb-4 pt-3 text-sm text-text/90 leading-relaxed">
          {children}
        </div>
      </div>
    );
  }

  return (
    <div className="mb-6 rounded-lg border border-mid-gray/30 bg-mid-gray/5 overflow-hidden transition-all duration-300">
      <button
        onClick={() => setIsOpen(!isOpen)}
        className="flex w-full items-center justify-between p-3 text-sm font-medium text-text hover:bg-mid-gray/10 transition-colors cursor-pointer"
      >
        <div className="flex items-center gap-2 multi:text-(--accent)">
          <Info className="h-4 w-4" />
          <span>{title || t("common.tellMeMore", "Tell me more: How to use")}</span>
        </div>
        {isOpen ? (
          <ChevronUp className="h-4 w-4 text-text/60" />
        ) : (
          <ChevronDown className="h-4 w-4 text-text/60" />
        )}
      </button>
      
      <Collapse open={isOpen}>
        <div className="px-4 pb-4 pt-1 text-sm text-text/90 leading-relaxed border-t border-mid-gray/20">
          {children}
        </div>
      </Collapse>
    </div>
  );
};
