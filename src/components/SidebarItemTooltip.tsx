import React, { useCallback, useEffect, useLayoutEffect, useRef, useState } from "react";
import { createPortal } from "react-dom";
import { usePresence } from "@/hooks/usePresence";
import { TOOLTIP_EXIT_DURATION_MS } from "@/lib/motion";
import "./ui/Tooltip.css";

interface SidebarItemTooltipProps {
  anchorEl: HTMLElement | null;
  title: string;
  description: string;
  open: boolean;
  tooltipId: string;
}

interface SidebarTooltipLayout {
  top: number;
  left: number;
  side: "right" | "left";
  arrowTop: number;
}

const EDGE_PADDING = 10;
const OFFSET = 10;
const ARROW_SIZE = 6;
const ARROW_PADDING = 14;

const clamp = (value: number, min: number, max: number) =>
  Math.min(Math.max(value, min), max);

/**
 * Single shared right-side tooltip portal for sidebar navigation items.
 * Keeps the sidebar item DOM flat so drag-to-reorder and sliding indicator
 * layout measurements remain untouched.
 */
export const SidebarItemTooltip: React.FC<SidebarItemTooltipProps> = ({
  anchorEl,
  title,
  description,
  open,
  tooltipId,
}) => {
  const presence = usePresence(open && Boolean(anchorEl), TOOLTIP_EXIT_DURATION_MS);
  const visible = presence.isMounted && Boolean(anchorEl);
  const tooltipRef = useRef<HTMLDivElement>(null);
  const [layout, setLayout] = useState<SidebarTooltipLayout | null>(null);

  const updateLayout = useCallback(() => {
    if (!visible || !anchorEl || !tooltipRef.current) return;
    const triggerRect = anchorEl.getBoundingClientRect();
    const tooltipRect = tooltipRef.current.getBoundingClientRect();
    const viewportWidth = window.innerWidth;
    const viewportHeight = window.innerHeight;

    const rightSpace = viewportWidth - triggerRect.right - EDGE_PADDING;
    const leftSpace = triggerRect.left - EDGE_PADDING;
    const requiredWidth = tooltipRect.width + OFFSET;
    const side: "right" | "left" =
      rightSpace >= requiredWidth || rightSpace >= leftSpace ? "right" : "left";

    const rawLeft =
      side === "right"
        ? triggerRect.right + OFFSET
        : triggerRect.left - OFFSET - tooltipRect.width;
    const maxLeft = Math.max(EDGE_PADDING, viewportWidth - EDGE_PADDING - tooltipRect.width);
    const left = clamp(rawLeft, EDGE_PADDING, maxLeft);

    const anchorY = triggerRect.top + triggerRect.height / 2;
    const maxTop = Math.max(EDGE_PADDING, viewportHeight - EDGE_PADDING - tooltipRect.height);
    const top = clamp(anchorY - tooltipRect.height / 2, EDGE_PADDING, maxTop);

    const maxArrowTop = Math.max(ARROW_PADDING, tooltipRect.height - ARROW_PADDING);
    const arrowTop = clamp(anchorY - top, ARROW_PADDING, maxArrowTop);

    setLayout({ top, left, side, arrowTop });
  }, [visible, anchorEl]);

  useEffect(() => {
    if (!visible) return;
    window.addEventListener("scroll", updateLayout, true);
    window.addEventListener("resize", updateLayout);
    return () => {
      window.removeEventListener("scroll", updateLayout, true);
      window.removeEventListener("resize", updateLayout);
    };
  }, [visible, updateLayout]);

  useLayoutEffect(() => {
    if (visible) updateLayout();
    else setLayout(null);
  }, [visible, updateLayout, title, description]);

  if (!visible) return null;

  const side = layout?.side ?? "right";
  const arrowTop = layout?.arrowTop ?? 20;
  const transformOrigin =
    side === "right"
      ? `-${ARROW_SIZE}px ${arrowTop}px`
      : `calc(100% + ${ARROW_SIZE}px) ${arrowTop}px`;

  return createPortal(
    <div
      ref={tooltipRef}
      id={tooltipId}
      role="tooltip"
      className="fixed z-[9999] pointer-events-none"
      style={
        layout
          ? { top: layout.top, left: layout.left }
          : { top: 0, left: 0, visibility: "hidden" as const }
      }
    >
      <div
        data-state={presence.state}
        className="aivo-tooltip relative px-3.5 py-2.5 bg-[#323232]/98 multi:bg-(--lifted) backdrop-blur-xl border border-(--line-strong,#4a4a4a) rounded-lg shadow-[0_8px_24px_rgba(0,0,0,0.5)] max-w-[260px] min-w-[200px] whitespace-normal"
        style={{ transformOrigin }}
      >
        <p className="text-xs font-semibold text-(--ink,#f5f5f5) leading-snug">
          {title}
        </p>
        <p className="mt-1 text-xs text-(--ink-2,#d0d0d0) leading-relaxed">
          {description}
        </p>
        <div
          className={`absolute w-0 h-0 border-t-[6px] border-b-[6px] border-t-transparent border-b-transparent ${
            side === "right"
              ? "right-full border-r-[6px] border-r-(--line-strong,#4a4a4a)"
              : "left-full border-l-[6px] border-l-(--line-strong,#4a4a4a)"
          }`}
          style={{
            top: `${arrowTop}px`,
            transform: "translateY(-50%)",
          }}
        />
      </div>
    </div>,
    document.body,
  );
};
