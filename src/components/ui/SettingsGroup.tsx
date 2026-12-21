import React from "react";
import { ChevronDown } from "lucide-react";
import { useCardSpotlight } from "@/hooks/useCardSpotlight";
import { StageTitleContext } from "../stage/StageTitleContext";
import { Collapse } from "./Collapse";

interface SettingsGroupProps {
  id?: string;
  title?: string;
  description?: string;
  collapsible?: boolean;
  collapsed?: boolean;
  collapseLabel?: string;
  expandLabel?: string;
  toggleTestId?: string;
  onCollapsedChange?: (collapsed: boolean) => void;
  help?: React.ReactNode;
  children: React.ReactNode;
}

export const SettingsGroup: React.FC<SettingsGroupProps> = ({
  id,
  title: requestedTitle,
  description,
  collapsible = false,
  collapsed,
  collapseLabel = "Collapse",
  expandLabel = "Expand",
  toggleTestId,
  onCollapsedChange,
  help,
  children,
}) => {
  const contentId = React.useId();
  const stageTitle = React.useContext(StageTitleContext);
  const title =
    requestedTitle === stageTitle && !collapsible ? undefined : requestedTitle;
  const hasHeader = Boolean(title || (stageTitle !== null && description));
  const [uncontrolledCollapsed, setUncontrolledCollapsed] =
    React.useState(false);
  const isCollapsible = Boolean(title && collapsible);
  const isCollapsed = isCollapsible
    ? (collapsed ?? uncontrolledCollapsed)
    : false;
  const collapsedActionLabel = isCollapsed ? expandLabel : collapseLabel;

  const toggleCollapsed = React.useCallback(() => {
    const nextCollapsed = !isCollapsed;
    if (collapsed === undefined) {
      setUncontrolledCollapsed(nextCollapsed);
    }
    onCollapsedChange?.(nextCollapsed);
  }, [collapsed, isCollapsed, onCollapsedChange]);

  const spotlightRef = useCardSpotlight();

  return (
    <div id={id} tabIndex={id ? -1 : undefined} className="outline-none">
      {hasHeader && (
        <div className="px-1 pt-2">
          {isCollapsible ? (
            <button
              type="button"
              data-testid={toggleTestId}
              data-settings-search-reveal-for={id}
              onClick={toggleCollapsed}
              className="flex w-full items-start justify-between gap-3 rounded-lg px-1 py-1 text-left transition-colors hover:bg-white/[0.03] focus:outline-none focus:ring-2 focus:ring-(--accent,#ff4d8d)/35"
              aria-expanded={!isCollapsed}
              aria-controls={contentId}
              title={collapsedActionLabel}
            >
              <span>
                <span className="relay-section-title block text-xs multi:text-xl font-bold multi:font-semibold text-(--ink,#ff4d8d) uppercase tracking-widest multi:font-display multi:leading-tight multi:normal-case multi:tracking-[inherit]">
                  {title}
                </span>
                {description && (
                  <span className="mt-1.5 multi:mt-1 block text-xs multi:text-[13px] leading-relaxed text-(--ink-3,#a0a0a0)">
                    {description}
                  </span>
                )}
              </span>
              <span className="mt-0.5 flex shrink-0 items-center gap-1.5 rounded-md border border-[#ff4d8d]/30 bg-[#ff4d8d]/10 multi:border-transparent multi:bg-transparent px-2 py-1 text-[10px] multi:text-xs font-semibold multi:font-medium uppercase tracking-[0.12em] text-(--accent-soft,#ff8ebb) multi:normal-case multi:tracking-[inherit]">
                <span>{collapsedActionLabel}</span>
                <ChevronDown
                  className={`h-3.5 w-3.5 shrink-0 transition-transform ${
                    isCollapsed ? "-rotate-90" : "rotate-0"
                  }`}
                  aria-hidden="true"
                />
              </span>
              <span className="sr-only">{collapsedActionLabel}</span>
            </button>
          ) : title && (
            <h2 className="relay-section-title text-xs multi:text-xl font-bold multi:font-semibold text-(--ink,#ff4d8d) uppercase tracking-widest multi:font-display multi:leading-tight multi:normal-case multi:tracking-[inherit]">
              {title}
            </h2>
          )}
          {description && !isCollapsible && (
            <p className="text-xs multi:text-[13px] text-(--ink-3,#a0a0a0) mt-1.5 multi:mt-1 leading-relaxed">
              {description}
            </p>
          )}
        </div>
      )}
      <Collapse open={!isCollapsed} id={contentId}>
        <div className={hasHeader ? "pt-4 multi:pt-3" : undefined}>
          <div className="settings-card glass-panel-subtle rounded-xl overflow-visible border border-white/[0.03]">
            <span
              ref={spotlightRef}
              className="settings-card__spotlight"
              aria-hidden="true"
            />
            <div className="divide-y divide-white/[0.05]">
              {help}
              {children}
            </div>
          </div>
        </div>
      </Collapse>
    </div>
  );
};
