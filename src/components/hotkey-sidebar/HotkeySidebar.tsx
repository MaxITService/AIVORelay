import React, { useState, useRef, useCallback, useMemo } from "react";
import { useTranslation } from "react-i18next";
import { ChevronLeft, ChevronRight, Pin, PinOff, Keyboard } from "lucide-react";
import { type as getOsType } from "@tauri-apps/plugin-os";
import { useSettings } from "@/hooks/useSettings";
import { HotkeyGroup } from "./HotkeyGroup";
import type { ShortcutBinding, TranscriptionProfile } from "@/bindings";
import { buildHotkeyGuideCategories } from "@/lib/hotkeyGuide";
import {
  getShortcutAnchorId,
  getShortcutSettingsSection,
} from "@/lib/shortcutAnchors";
import { navigateToSettingsAnchor } from "@/lib/anchorNavigation";
import { useNavigationStore } from "@/stores/navigationStore";

const DEFAULT_WIDTH = 350;
const MIN_WIDTH = 250;
const MAX_WIDTH = 600;

export const HotkeySidebar: React.FC = () => {
  const { t } = useTranslation();
  const { settings, updateSetting } = useSettings();
  const { setSection } = useNavigationStore();
  const [isOpen, setIsOpen] = useState(false);
  const [isDragging, setIsDragging] = useState(false);
  const [isResizing, setIsResizing] = useState(false);
  const [width, setWidth] = useState(DEFAULT_WIDTH);
  const dragStartX = useRef<number>(0);
  const resizeStartX = useRef<number>(0);
  const resizeStartWidth = useRef<number>(DEFAULT_WIDTH);
  const sidebarRef = useRef<HTMLDivElement>(null);
  // Set when a drag actually toggled the sidebar, so the synthetic click
  // fired after mouseup does not immediately revert the drag result.
  const suppressNextClick = useRef(false);

  const isPinned = settings?.sidebar_pinned ?? false;
  const savedWidth = (settings as any)?.sidebar_width ?? DEFAULT_WIDTH;
  const bindings = (settings?.bindings ?? {}) as Record<
    string,
    ShortcutBinding
  >;
  const profiles = (settings as any)?.transcription_profiles ?? [];
  const osKind = getOsType();

  // Sync isOpen with isPinned when it changes (pinned = auto-open)
  React.useEffect(() => {
    if (isPinned) {
      setIsOpen(true);
    }
  }, [isPinned]);

  // Sync width with saved setting on load
  const initialWidthLoaded = useRef(false);
  React.useEffect(() => {
    if (!initialWidthLoaded.current && savedWidth) {
      initialWidthLoaded.current = true;
      setWidth(savedWidth);
    }
  }, [savedWidth]);

  const categories = useMemo(
    () => buildHotkeyGuideCategories(bindings, profiles, settings, osKind),
    [bindings, profiles, settings, osKind],
  );

  const hasAnyHotkeys = categories.length > 0;

  const handleTogglePin = useCallback(() => {
    updateSetting("sidebar_pinned", !isPinned);
  }, [isPinned, updateSetting]);

  // Handle click toggles, regardless of pin state — except the synthetic
  // click fired right after a drag, which would revert the drag result.
  const handleToggleOpen = useCallback(() => {
    if (suppressNextClick.current) {
      suppressNextClick.current = false;
      return;
    }
    setIsOpen((prev) => !prev);
  }, []);

  const handleHotkeyClick = useCallback(
    (shortcutId: string) => {
      const anchorId = getShortcutAnchorId(shortcutId);
      navigateToSettingsAnchor({
        activateSection: () =>
          setSection(getShortcutSettingsSection(shortcutId)),
        targetId: anchorId,
        block: "center",
      });
    },
    [setSection],
  );

  // Drag handling for the edge handle (works regardless of pin state)
  const handleMouseDown = useCallback((e: React.MouseEvent) => {
    suppressNextClick.current = false;
    setIsDragging(true);
    dragStartX.current = e.clientX;
    e.preventDefault();
  }, []);

  const handleMouseMove = useCallback(
    (e: MouseEvent) => {
      if (!isDragging) return;
      const deltaX = dragStartX.current - e.clientX;
      // If dragged more than 50px to the left, open the sidebar
      if (deltaX > 50 && !isOpen) {
        setIsOpen(true);
        setIsDragging(false);
        suppressNextClick.current = true;
      }
      // If dragged more than 50px to the right, close the sidebar
      if (deltaX < -50 && isOpen) {
        setIsOpen(false);
        setIsDragging(false);
        suppressNextClick.current = true;
      }
    },
    [isDragging, isOpen],
  );

  const handleMouseUp = useCallback(() => {
    setIsDragging(false);
  }, []);

  // Resize handling
  const handleResizeStart = useCallback(
    (e: React.MouseEvent) => {
      setIsResizing(true);
      resizeStartX.current = e.clientX;
      resizeStartWidth.current = width;
      e.preventDefault();
      e.stopPropagation();
    },
    [width],
  );

  const handleResizeMove = useCallback(
    (e: MouseEvent) => {
      if (!isResizing) return;
      const deltaX = resizeStartX.current - e.clientX;
      const newWidth = Math.min(
        MAX_WIDTH,
        Math.max(MIN_WIDTH, resizeStartWidth.current + deltaX),
      );
      setWidth(newWidth);
    },
    [isResizing],
  );

  const handleResizeEnd = useCallback(() => {
    if (isResizing) {
      setIsResizing(false);
      updateSetting("sidebar_width", width);
    }
  }, [isResizing, width, updateSetting]);

  // Attach global mouse listeners for drag
  React.useEffect(() => {
    if (isDragging) {
      window.addEventListener("mousemove", handleMouseMove);
      window.addEventListener("mouseup", handleMouseUp);
      return () => {
        window.removeEventListener("mousemove", handleMouseMove);
        window.removeEventListener("mouseup", handleMouseUp);
      };
    }
  }, [isDragging, handleMouseMove, handleMouseUp]);

  // Attach global mouse listeners for resize
  React.useEffect(() => {
    if (isResizing) {
      window.addEventListener("mousemove", handleResizeMove);
      window.addEventListener("mouseup", handleResizeEnd);
      return () => {
        window.removeEventListener("mousemove", handleResizeMove);
        window.removeEventListener("mouseup", handleResizeEnd);
      };
    }
  }, [isResizing, handleResizeMove, handleResizeEnd]);

  // Sidebar shows when open (isOpen syncs with isPinned automatically)
  const shouldShow = isOpen;

  // Don't render anything if no hotkeys are assigned
  if (!hasAnyHotkeys) {
    return null;
  }

  return (
    <>
      {/* Edge Handle - Samsung Edge style tab */}
      <button
        type="button"
        className="fixed top-1/2 -translate-y-1/2 z-50 cursor-pointer select-none transition-all duration-300 ease-out"
        style={{ right: shouldShow ? width : 0 }}
        onMouseDown={handleMouseDown}
        onClick={handleToggleOpen}
        aria-controls="hotkey-sidebar-panel"
        aria-expanded={shouldShow}
        aria-label={
          shouldShow
            ? t("hotkeySidebar.closeSidebar")
            : t("hotkeySidebar.openSidebar")
        }
        title={
          shouldShow
            ? t("hotkeySidebar.closeSidebar")
            : t("hotkeySidebar.openSidebar")
        }
      >
        <div
          className={`relative flex items-center justify-center w-6 h-20 rounded-l-lg bg-gradient-to-b multi:bg-(--raised) from-[#2a2a2a] to-[#1a1a1a] border border-r-0 border-(--line,#3a3a3a) shadow-lg transition-all duration-200 hover:w-8 hover:bg-gradient-to-b multi:hover:bg-(--lifted) hover:from-[#353535] hover:to-[#252525] multi:bg-none multi:hover:bg-none multi:shadow-none ${
            isDragging ? "w-8 bg-gradient-to-b multi:bg-(--lifted) from-[#404040] to-[#303030] multi:bg-none" : ""
          }`}
        >
          {shouldShow ? (
            <ChevronRight className="w-4 h-4 text-(--ink-4,#808080)" />
          ) : (
            <ChevronLeft className="w-4 h-4 text-(--ink-4,#808080)" />
          )}
        </div>
      </button>

      {/* Sidebar Panel */}
      <div
        id="hotkey-sidebar-panel"
        ref={sidebarRef}
        role="complementary"
        aria-label={t("hotkeySidebar.title")}
        aria-hidden={!shouldShow}
        className={`fixed top-0 right-0 h-full z-40 transition-transform duration-300 ease-out ${
          shouldShow ? "translate-x-0" : "translate-x-full"
        }`}
        style={{ width }}
      >
        {/* Resize Handle */}
        <div
          className="absolute left-0 top-0 w-1 h-full cursor-ew-resize hover:bg-(--accent,#ff6b9d)/30 transition-colors z-10"
          onMouseDown={handleResizeStart}
        />
        <div className="h-full bg-gradient-to-bl multi:bg-(--ground) from-[#1a1a1a] via-[#151515] to-[#121212] border-l border-(--line,#2a2a2a) flex flex-col shadow-2xl multi:bg-none">
          {/* Header */}
          <div className="flex items-center justify-between px-4 py-4 border-b border-(--line-faint,#2a2a2a)">
            <div className="flex items-center gap-2">
              <Keyboard className="w-5 h-5 text-(--accent,#ff6b9d)" />
              <h2 className="text-base font-semibold text-(--ink,#f0f0f0)">
                {t("hotkeySidebar.title")}
              </h2>
            </div>
            <button
              type="button"
              onClick={handleTogglePin}
              aria-label={
                isPinned
                  ? t("hotkeySidebar.unpinSidebar")
                  : t("hotkeySidebar.pinSidebar")
              }
              className={`p-2 rounded-lg transition-colors ${
                isPinned
                  ? "bg-(--accent,#ff6b9d)/20 text-(--accent,#ff6b9d)"
                  : "text-(--ink-4,#707070) hover:text-(--ink-3,#a0a0a0) hover:bg-(--raised,#252525)"
              }`}
              title={
                isPinned
                  ? t("hotkeySidebar.unpinSidebar")
                  : t("hotkeySidebar.pinSidebar")
              }
            >
              {isPinned ? (
                <Pin className="w-4 h-4" />
              ) : (
                <PinOff className="w-4 h-4" />
              )}
            </button>
          </div>

          {/* Content */}
          <div className="flex-1 overflow-y-auto px-4 py-4">
            {categories.map((category) => (
              <HotkeyGroup
                key={category.id}
                title={t(category.titleKey)}
                hotkeys={category.hotkeys}
                onHotkeyClick={handleHotkeyClick}
              />
            ))}
          </div>

          {/* Footer hint */}
          <div className="px-4 py-3 border-t border-(--line-faint,#2a2a2a) text-center">
            <span className="text-xs text-(--ink-5,#505050)">
              {t("hotkeySidebar.configureHint")}
            </span>
          </div>
        </div>
      </div>
    </>
  );
};
