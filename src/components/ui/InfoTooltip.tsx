import { t as uiText } from "i18next";
import React, {
  useCallback,
  useEffect,
  useLayoutEffect,
  useRef,
  useState,
} from "react";
import { createPortal } from "react-dom";
import { usePresence } from "@/hooks/usePresence";
import { useTooltipOpen } from "@/hooks/useTooltipOpen";
import { TOOLTIP_EXIT_DURATION_MS } from "@/lib/motion";
import {
  computeTooltipLayout,
  getTooltipArrowOrigin,
  TooltipLayout,
} from "./tooltipPositioning";
import "./Tooltip.css";

interface InfoTooltipProps {
  content: React.ReactNode;
  position?: "top" | "bottom";
  wide?: boolean;
}

/**
 * Standalone info tooltip icon (i) that displays a styled tooltip on hover/click.
 * Extracted from SettingContainer for use in custom layouts.
 */
export const InfoTooltip: React.FC<InfoTooltipProps> = ({
  content,
  position = "top",
  wide = false,
}) => {
  const { open, show, showNow, hide } = useTooltipOpen();
  const presence = usePresence(open, TOOLTIP_EXIT_DURATION_MS);
  const showTooltip = presence.isMounted;
  const tooltipRef = useRef<HTMLDivElement>(null);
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
        preferredPlacement: position,
        viewportWidth: window.innerWidth,
        viewportHeight: window.innerHeight,
      })
    );
  }, [showTooltip, position]);

  // Handle click outside to close tooltip
  useEffect(() => {
    const handleClickOutside = (event: MouseEvent) => {
      if (
        tooltipRef.current &&
        tooltipRef.current.contains(event.target as Node)
      ) {
        return;
      }
      hide();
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
  }, [showTooltip, updateTooltipLayout, hide]);

  // Update layout when tooltip opens and content is available
  useLayoutEffect(() => {
    if (showTooltip) {
      updateTooltipLayout();
    } else {
      setTooltipLayout(null);
    }
  }, [showTooltip, updateTooltipLayout, content]);

  const renderTooltipPortal = () => {
    if (!showTooltip) return null;

    const activePlacement = tooltipLayout?.placement ?? position;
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

    // Measure the outer wrapper: the inner box is scaled while it animates.
    return createPortal(
      <div
        ref={tooltipContentRef}
        className="fixed z-[9999] pointer-events-none"
        style={wrapperStyle}
      >
        <div
          data-state={presence.state}
          className={`aivo-tooltip relative px-4 py-2.5 bg-[#323232]/98 multi:bg-(--lifted) backdrop-blur-xl border border-(--line-strong,#4a4a4a) rounded-lg shadow-[0_8px_24px_rgba(0,0,0,0.5)] whitespace-normal ${
            wide ? "max-w-xl min-w-[320px]" : "max-w-xs min-w-[200px]"
          }`}
          style={{
            transformOrigin: getTooltipArrowOrigin(
              activePlacement,
              tooltipLayout?.arrowLeft
            ),
          }}
        >
          <p className="text-sm text-(--ink,#e8e8e8) text-center leading-relaxed">
            {content}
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

  return (
    <div
      ref={tooltipRef}
      className="relative flex items-center justify-center p-1"
      onMouseEnter={show}
      onMouseLeave={hide}
      onClick={showNow}
    >
      <svg
        className="w-4 h-4 text-(--ink-4,#707070) cursor-help hover:text-(--accent,#ff4d8d) transition-colors duration-200 select-none"
        fill="none"
        stroke="currentColor"
        viewBox="0 0 24 24"
        aria-label={uiText("uiText.More_information_f925f9b")}
      >
        <path
          strokeLinecap="round"
          strokeLinejoin="round"
          strokeWidth={2}
          d="M13 16h-1v-4h-1m1-4h.01M21 12a9 9 0 11-18 0 9 9 0 0118 0z"
        />
      </svg>
      {renderTooltipPortal()}
    </div>
  );
};
