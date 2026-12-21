import { t as uiText } from "i18next";
import React, {
  useCallback,
  useEffect,
  useId,
  useLayoutEffect,
  useRef,
  useState,
} from "react";
import { createPortal } from "react-dom";
import { computeTooltipLayout, TooltipLayout } from "./tooltipPositioning";

interface SettingContainerProps {
  id?: string;
  title: React.ReactNode;
  description: React.ReactNode;
  children: React.ReactNode;
  descriptionMode?: "inline" | "tooltip" | "none";

  grouped?: boolean;
  layout?: "horizontal" | "stacked";
  disabled?: boolean;
  tooltipPosition?: "top" | "bottom";
  compact?: boolean;
  tooltipWide?: boolean;
}

export const SettingContainer: React.FC<SettingContainerProps> = ({
  id,
  title,
  description,
  children,
  descriptionMode = "inline",
  grouped = false,
  layout = "horizontal",
  disabled = false,
  tooltipPosition = "top",
  compact = false,
  tooltipWide = false,
}) => {
  const tooltipId = useId();
  const [showTooltip, setShowTooltip] = useState(false);
  const hideTimerRef = useRef<number | undefined>(undefined);
  const tooltipRef = useRef<HTMLButtonElement>(null);
  const tooltipContentRef = useRef<HTMLDivElement>(null);
  const [tooltipLayout, setTooltipLayout] = useState<TooltipLayout | null>(
    null
  );

  const updateTooltipLayout = useCallback(() => {
    if (!showTooltip || !tooltipRef.current || !tooltipContentRef.current) {
      return;
    }

    const triggerRect = tooltipRef.current.getBoundingClientRect();
    const tooltipRect = tooltipContentRef.current.getBoundingClientRect();

    setTooltipLayout(
      computeTooltipLayout({
        triggerRect,
        tooltipRect,
        preferredPlacement: tooltipPosition,
        viewportWidth: window.innerWidth,
        viewportHeight: window.innerHeight,
      })
    );
  }, [showTooltip, tooltipPosition]);

  // Handle click outside to close tooltip
  useEffect(() => {
    const handleClickOutside = (event: MouseEvent) => {
      // Check if click is on the trigger icon itself
      if (
        tooltipRef.current &&
        tooltipRef.current.contains(event.target as Node)
      ) {
        return;
      }
      if (tooltipWide && tooltipContentRef.current?.contains(event.target as Node)) return;
      window.clearTimeout(hideTimerRef.current);
      setShowTooltip(false);
    };

    if (showTooltip) {
      document.addEventListener("mousedown", handleClickOutside);
      window.addEventListener("scroll", updateTooltipLayout, true);
      window.addEventListener("resize", updateTooltipLayout);

      return () => {
        document.removeEventListener("mousedown", handleClickOutside);
        window.removeEventListener("scroll", updateTooltipLayout, true);
        window.removeEventListener("resize", updateTooltipLayout);
      };
    }
  }, [showTooltip, updateTooltipLayout, tooltipWide]);

  // Update layout when tooltip opens and content is available
  useLayoutEffect(() => {
    if (showTooltip) {
      updateTooltipLayout();
    } else {
      setTooltipLayout(null);
    }
  }, [showTooltip, updateTooltipLayout, description]);

  useEffect(() => () => window.clearTimeout(hideTimerRef.current), []);

  const showTooltipFromHover = () => {
    window.clearTimeout(hideTimerRef.current);
    setShowTooltip(true);
  };

  const showTooltipFromClick = (e: React.MouseEvent<HTMLButtonElement>) => {
    e.stopPropagation();
    showTooltipFromHover();
  };

  // The portal is a React child of the trigger, so React fires this only when
  // the pointer leaves both. A wide tooltip is scrollable and sits a few px
  // away from the icon, so it gets a short grace period to be reached.
  const hideTooltipAfterMouseLeave = () => {
    window.clearTimeout(hideTimerRef.current);
    const hide = () => {
      const active = document.activeElement;
      if (
        active !== tooltipRef.current &&
        !(tooltipWide && tooltipContentRef.current?.contains(active))
      ) {
        setShowTooltip(false);
      }
    };
    if (tooltipWide) {
      hideTimerRef.current = window.setTimeout(hide, 150);
    } else {
      hide();
    }
  };

  const basePadding = compact ? "px-6 multi:px-5 py-2.5" : "px-6 multi:px-5 py-4 multi:py-3.5";
  const containerClasses = grouped
    ? basePadding
    : `${basePadding} rounded-lg bg-[#2b2b2b]/40 multi:bg-(--raised)/50 border border-(--line-faint,#2f2f2f) hover:bg-[#323232]/50 hover:border-[#3c3c3c] transition-all duration-200 multi:hover:bg-(--raised)/50 multi:hover:border-(--line-faint)`;

  const renderTooltipPortal = () => {
    if (!showTooltip) return null;

    const activePlacement = tooltipLayout?.placement ?? tooltipPosition;
    const wrapperStyle: React.CSSProperties = tooltipLayout
      ? {
          top: tooltipLayout.top,
          left: tooltipLayout.left,
        }
      : {
          top: 0,
          left: 0,
          visibility: "hidden",
        };

    return createPortal(
      <div
        id={tooltipId}
        role="tooltip"
        className={`fixed z-[9999] ${tooltipWide ? "pointer-events-auto" : "pointer-events-none"}`}
        style={wrapperStyle}
      >
        <div
          ref={tooltipContentRef}
          // Focusable by mouse so pressing on the text moves focus here, not away.
          tabIndex={tooltipWide ? -1 : undefined}
          className="relative focus:outline-none px-4 py-2.5 bg-[#323232]/98 multi:bg-(--lifted) backdrop-blur-xl border border-(--line-strong,#4a4a4a) rounded-lg shadow-[0_8px_24px_rgba(0,0,0,0.5)] max-w-xs min-w-[200px] whitespace-normal animate-in fade-in-0 zoom-in-95 duration-200"
          style={tooltipWide ? { width: "min(560px, calc(100vw - 32px))", maxWidth: "none", maxHeight: "calc(100vh - 48px)", overflowY: "auto" } : undefined}
        >
          <p className={`text-sm text-(--ink,#e8e8e8) leading-relaxed ${tooltipWide ? "text-left whitespace-pre-line" : "text-center"}`}>
            {description}
          </p>
          {/* Arrow */}
          <div
            className={`absolute w-0 h-0 border-l-[6px] border-r-[6px] border-[6px] border-l-transparent border-r-transparent ${
              activePlacement === "top"
                ? "top-full border-t-(--line-strong,#4a4a4a) border-b-transparent"
                : "bottom-full border-b-(--line-strong,#4a4a4a) border-t-transparent"
            }`}
            style={{
              left: tooltipLayout ? tooltipLayout.arrowLeft : "50%",
              transform: "translateX(-50%)",
            }}
          ></div>
        </div>
      </div>,
      document.body
    );
  };

  const tooltipIcon = (
    <button
      type="button"
      ref={tooltipRef}
      className="relative flex items-center justify-center rounded p-1 text-(--ink-4,#707070) transition-colors duration-200 hover:text-(--accent,#ff4d8d) focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-(--accent,#ff4d8d)/60"
      onMouseEnter={showTooltipFromHover}
      onMouseLeave={hideTooltipAfterMouseLeave}
      onFocus={showTooltipFromHover}
      // Also fires for blur inside the portal (React bubbles it), so this closes
      // the tooltip once focus leaves both the button and a wide tooltip.
      onBlur={(event) => {
        const next = event.relatedTarget as Node | null;
        if (
          tooltipWide &&
          next &&
          (tooltipRef.current?.contains(next) ||
            tooltipContentRef.current?.contains(next))
        ) {
          return;
        }
        window.clearTimeout(hideTimerRef.current);
        setShowTooltip(false);
      }}
      onClick={showTooltipFromClick}
      onKeyDown={(event) => {
        if (event.key === "Escape") {
          event.preventDefault();
          window.clearTimeout(hideTimerRef.current);
          setShowTooltip(false);
        }
      }}
      aria-label={uiText("uiText.More_information_f925f9b")}
      aria-expanded={showTooltip}
      aria-controls={showTooltip ? tooltipId : undefined}
      aria-describedby={showTooltip ? tooltipId : undefined}
    >
      <svg
        className="h-4 w-4 cursor-help select-none"
        fill="none"
        stroke="currentColor"
        viewBox="0 0 24 24"
        aria-hidden="true"
      >
        <path
          strokeLinecap="round"
          strokeLinejoin="round"
          strokeWidth={2}
          d="M13 16h-1v-4h-1m1-4h.01M21 12a9 9 0 11-18 0 9 9 0 0118 0z"
        />
      </svg>
      {renderTooltipPortal()}
    </button>
  );

  if (layout === "stacked") {
    if (descriptionMode === "tooltip") {
      return (
        <div id={id} tabIndex={id ? -1 : undefined} className={containerClasses}>
          <div className="flex items-center gap-2 mb-2">
            <h3
              className={`text-sm font-medium ${disabled ? "opacity-50" : ""}`}
            >
              {title}
            </h3>
            {tooltipIcon}
          </div>
          <div className="w-full">{children}</div>
        </div>
      );
    }

    return (
      <div id={id} tabIndex={id ? -1 : undefined} className={containerClasses}>
        <div className={compact ? "mb-1" : "mb-2"}>
          <h3 className={`text-sm font-medium ${disabled ? "opacity-50" : ""}`}>
            {title}
          </h3>
          {descriptionMode !== "none" && (
            <p className={`text-sm multi:text-[13px] multi:leading-snug multi:text-(--ink-3) ${disabled ? "opacity-50" : ""}`}>
              {description}
            </p>
          )}
        </div>
        <div className="w-full">{children}</div>
      </div>
    );
  }

  // Horizontal layout (default) - responsive: stacks on small screens, side-by-side on md+
  const horizontalContainerClasses = grouped
    ? `flex flex-col ${compact ? "gap-1.5" : "gap-2"} md:flex-row md:items-center md:justify-between ${basePadding}`
    : `flex flex-col ${compact ? "gap-1.5" : "gap-2"} md:flex-row md:items-center md:justify-between ${basePadding} rounded-lg bg-[#2b2b2b]/40 multi:bg-(--raised)/50 border border-(--line-faint,#2f2f2f) hover:bg-[#323232]/50 hover:border-[#3c3c3c] transition-all duration-200 multi:hover:bg-(--raised)/50 multi:hover:border-(--line-faint)`;

  if (descriptionMode === "tooltip") {
    return (
      <div id={id} tabIndex={id ? -1 : undefined} className={horizontalContainerClasses}>
        <div className="flex-1 min-w-0">
          <div className="flex items-center gap-2">
            <h3
              className={`text-sm font-medium ${disabled ? "opacity-50" : ""}`}
            >
              {title}
            </h3>
            {tooltipIcon}
          </div>
        </div>
        <div className="relative">{children}</div>
      </div>
    );
  }

  return (
    <div id={id} tabIndex={id ? -1 : undefined} className={horizontalContainerClasses}>
      <div className="flex-1 min-w-0">
        <h3 className={`text-sm font-medium ${disabled ? "opacity-50" : ""}`}>
          {title}
        </h3>
        {descriptionMode !== "none" && (
          <p className={`text-sm multi:text-[13px] multi:leading-snug multi:text-(--ink-3) ${disabled ? "opacity-50" : ""}`}>
            {description}
          </p>
        )}
      </div>
      <div className="relative">{children}</div>
    </div>
  );
};
