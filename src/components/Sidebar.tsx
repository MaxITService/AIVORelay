import React, {
  useState,
  useRef,
  useLayoutEffect,
  useCallback,
  useMemo,
  useEffect,
  useId,
} from "react";
import { useTranslation } from "react-i18next";
import { Cog, FlaskConical, Gauge, Globe, History, Info, Sparkles, Wand2, Terminal, FileAudio, FileVolume2, Replace, Mic, Palette, Cpu, Radio, StickyNote, TextSelect, CircleHelp, Send } from "lucide-react";
import { type } from "@tauri-apps/plugin-os";
import HandyTextLogo from "./icons/HandyTextLogo";
import SpeechProcessingIcon from "./icons/SpeechProcessingIcon";
import { useSettings } from "../hooks/useSettings";
import { useIsMulticolor, useIsWorkspace } from "../lib/uiTheme";
import { RelayBrand } from "./workspace/RelayBrand";
import { useDragReorder } from "../hooks/useDragReorder";
import { useTooltipOpen } from "../hooks/useTooltipOpen";
import { SidebarItemTooltip } from "./SidebarItemTooltip";
import { navigateToSettingsSearchTarget } from "../lib/anchorNavigation";
import { SettingsSearch } from "./settings/SettingsSearch";
import { SETTINGS_SEARCH_ENTRIES } from "./settings/settingsSearchCatalog";
import {
  isNotesAvailable,
  notesAvailability,
} from "../lib/notesAvailability";
import {
  GeneralSettings,
  AdvancedSettings,
  HistorySettings,
  DebugSettings,
  AboutSettings,
  PostProcessingSettings,
  ModelsSettings,
  BrowserConnectorSettings,
  AiReplaceSelectionSettings,
  VoiceCommandSettings,
  TranscribeFileSettings,
  TextReplacementSettings,
  SendSelectedTextSettings,
  AudioProcessingSettings,
  UserInterfaceSettings,
  LiveSoundTranscriptionSettings,
  NotesSettings,
  TextToSpeechSettings,
  TtsFileOperationsSettings,
  HelpSettings,
  BenchmarkSettings,
} from "./settings";
import "./SidebarIconMotion.css";
import "./SidebarDrag.css";

export type SidebarSection = keyof typeof SECTIONS_CONFIG;

interface IconProps {
  width?: number | string;
  height?: number | string;
  size?: number | string;
  className?: string;
  [key: string]: any;
}

interface SectionConfig {
  labelKey: string;
  descriptionKey: string;
  icon: React.ComponentType<IconProps>;
  component: React.ComponentType;
  enabled: (settings: any) => boolean;
}

const isWindows = type() === "windows";

export const SECTIONS_CONFIG = {
  general: {
    labelKey: "sidebar.general",
    descriptionKey: "quickHelp.general",
    icon: Mic,
    component: GeneralSettings,
    enabled: () => true,
  },
  notes: {
    labelKey: "sidebar.notes",
    descriptionKey: "quickHelp.notes",
    icon: StickyNote,
    component: NotesSettings,
    enabled: (settings) => settings?.beta_notes_enabled === true,
  },
  models: {
    labelKey: "sidebar.models",
    descriptionKey: "quickHelp.models",
    icon: Cpu,
    component: ModelsSettings,
    enabled: () => true,
  },
  advanced: {
    labelKey: "sidebar.advanced",
    descriptionKey: "quickHelp.advanced",
    icon: Cog,
    component: AdvancedSettings,
    enabled: () => true,
  },
  postprocessing: {
    labelKey: "sidebar.postProcessing",
    descriptionKey: "quickHelp.postprocessing",
    icon: Sparkles,
    component: PostProcessingSettings,
    enabled: (_) => true,
  },
  aiReplace: {
    labelKey: "sidebar.aiReplace",
    descriptionKey: "quickHelp.aiReplace",
    icon: Wand2,
    component: AiReplaceSelectionSettings,
    enabled: () => isWindows,
  },
  sendSelectedText: {
    labelKey: "sidebar.sendSelectedText",
    descriptionKey: "quickHelp.sendSelectedText",
    icon: Send,
    component: SendSelectedTextSettings,
    enabled: () => isWindows,
  },
  voiceCommands: {
    labelKey: "sidebar.voiceCommands",
    descriptionKey: "quickHelp.voiceCommands",
    icon: Terminal,
    component: VoiceCommandSettings,
    enabled: (settings) => isWindows && (settings?.beta_voice_commands_enabled ?? false),
  },
  browserConnector: {
    labelKey: "sidebar.browserConnector",
    descriptionKey: "quickHelp.browserConnector",
    icon: Globe,
    component: BrowserConnectorSettings,
    enabled: () => true,
  },
  textReplacement: {
    labelKey: "sidebar.textReplacement",
    descriptionKey: "quickHelp.textReplacement",
    icon: Replace,
    component: TextReplacementSettings,
    enabled: () => true,
  },
  userInterface: {
    labelKey: "sidebar.userInterface",
    descriptionKey: "quickHelp.userInterface",
    icon: Palette,
    component: UserInterfaceSettings,
    enabled: () => true,
  },
  history: {
    labelKey: "sidebar.history",
    descriptionKey: "quickHelp.history",
    icon: History,
    component: HistorySettings,
    enabled: (_) => true,
  },
  benchmark: {
    labelKey: "sidebar.benchmark",
    descriptionKey: "quickHelp.benchmark",
    icon: Gauge,
    component: BenchmarkSettings,
    enabled: () => true,
  },
  audioProcessing: {
    labelKey: "sidebar.audioProcessing",
    descriptionKey: "quickHelp.audioProcessing",
    icon: SpeechProcessingIcon,
    component: AudioProcessingSettings,
    enabled: () => true,
  },
  debug: {
    labelKey: "sidebar.debug",
    descriptionKey: "quickHelp.debug",
    icon: FlaskConical,
    component: DebugSettings,
    enabled: (_) => true,
  },
  liveSoundTranscription: {
    labelKey: "sidebar.liveSoundTranscription",
    descriptionKey: "quickHelp.liveSoundTranscription",
    icon: Radio,
    component: LiveSoundTranscriptionSettings,
    enabled: () => true,
  },
  transcribeFile: {
    labelKey: "sidebar.transcribeFile",
    descriptionKey: "quickHelp.transcribeFile",
    icon: FileVolume2,
    component: TranscribeFileSettings,
    enabled: () => true,
  },
  textToSpeech: {
    labelKey: "sidebar.textToSpeech",
    descriptionKey: "quickHelp.textToSpeech",
    icon: TextSelect,
    component: TextToSpeechSettings,
    enabled: () => true,
  },
  ttsFiles: {
    labelKey: "sidebar.ttsFiles",
    descriptionKey: "quickHelp.ttsFiles",
    icon: FileAudio,
    component: TtsFileOperationsSettings,
    enabled: () => true,
  },
  help: {
    labelKey: "sidebar.help",
    descriptionKey: "quickHelp.help",
    icon: CircleHelp,
    component: HelpSettings,
    enabled: () => true,
  },
  about: {
    labelKey: "sidebar.about",
    descriptionKey: "quickHelp.about",
    icon: Info,
    component: AboutSettings,
    enabled: () => true,
  },
} as const satisfies Record<string, SectionConfig>;

// Extra SVG parts that some hover motions need (hidden until they play)
const ICON_MOTION_EXTRAS: Partial<Record<SidebarSection, React.ReactNode>> = {
  debug: (
    <g key="motion-extras" fill="currentColor" stroke="none">
      <circle className="sidebar-icon-bubble" cx="9.5" cy="19.5" r="1" />
      <circle className="sidebar-icon-bubble" cx="14.2" cy="18.8" r="0.85" />
      <circle className="sidebar-icon-bubble" cx="12" cy="20.2" r="0.75" />
    </g>
  ),
};

const SIDEBAR_ORDER_KEY = "sidebar-section-order";

function loadSavedOrder(available: string[]): string[] {
  try {
    const raw = localStorage.getItem(SIDEBAR_ORDER_KEY);
    if (raw) {
      const parsed = JSON.parse(raw) as string[];
      const filtered = parsed.filter((id) => available.includes(id));
      const missing = available.filter((id) => !filtered.includes(id));
      const result = [...filtered];
      for (const id of missing) {
        if (id === "help") {
          const aboutIndex = result.indexOf("about");
          if (aboutIndex >= 0) {
            result.splice(aboutIndex, 0, id);
            continue;
          }
        }
        result.push(id);
      }
      return result;
    }
  } catch {
    // ignore parse errors
  }
  return [...available];
}

interface SidebarProps {
  activeSection: SidebarSection;
  onSectionChange: (section: SidebarSection) => void;
  onSearchHelp: (query: string) => void;
}

export const Sidebar: React.FC<SidebarProps> = ({
  activeSection,
  onSectionChange,
  onSearchHelp,
}) => {
  const isMulticolor = useIsMulticolor();
  const isWorkspace = useIsWorkspace();
  const iconSize = isMulticolor ? 18 : 20;
  const { t } = useTranslation();
  const { settings } = useSettings();
  const [notesAvailable, setNotesAvailable] = useState(isNotesAvailable);
  useEffect(() => {
    void notesAvailability.then(setNotesAvailable);
  }, []);
  // Builds without Notes do not list them in search at all.
  const searchEntries = useMemo(
    () =>
      notesAvailable
        ? SETTINGS_SEARCH_ENTRIES
        : SETTINGS_SEARCH_ENTRIES.filter(
            (entry) => entry.section !== "notes" && entry.id !== "beta-notes",
          ),
    [notesAvailable],
  );

  const availableSections = useMemo(
    () =>
      Object.entries(SECTIONS_CONFIG)
        .filter(([_, config]) => config.enabled(settings))
        .map(([id]) => id),
    [settings],
  );

  const [order, setOrder] = useState<string[]>(() =>
    loadSavedOrder(availableSections),
  );

  const navigateFromSearch = useCallback(
    (sectionId: string, anchorId?: string, expandAnchorId?: string, fallbackAnchorId?: string) => {
      const section = sectionId as SidebarSection;
      navigateToSettingsSearchTarget(
        () => onSectionChange(section), section, anchorId, expandAnchorId, fallbackAnchorId);
    },
    [onSectionChange],
  );

  // Keep order in sync when availableSections changes
  const prevAvailableRef = useRef(availableSections.join(","));
  useEffect(() => {
    const key = availableSections.join(",");
    if (key !== prevAvailableRef.current) {
      prevAvailableRef.current = key;
      setOrder((prev) => {
        const filtered = prev.filter((id) => availableSections.includes(id));
        const missing = availableSections.filter((id) => !filtered.includes(id));
        return [...filtered, ...missing];
      });
    }
  }, [availableSections]);

  const itemRefs = useRef<Map<string, HTMLDivElement>>(new Map());
  const scrollRef = useRef<HTMLDivElement>(null);

  // ── Drag to reorder ──────────────────────────────────────────────────────
  // The drag preview moves items with transforms only, so the rendered order
  // stays the saved order until the drop commits a new one.
  const visualOrder = order;

  const commitOrder = useCallback((next: string[]) => {
    setOrder(next);
    try {
      localStorage.setItem(SIDEBAR_ORDER_KEY, JSON.stringify(next));
    } catch {
      /* ignore */
    }
  }, []);

  const drag = useDragReorder({
    order,
    itemRefs,
    scrollRef,
    onReorder: commitOrder,
    onActivate: (id) => onSectionChange(id as SidebarSection),
  });

  // ── Section tooltip (hidden while dragging) ─────────────────────────────
  const tooltipId = useId();
  const tooltip = useTooltipOpen();
  const [tooltipSection, setTooltipSection] = useState<SidebarSection | null>(null);

  const showSectionTooltip = useCallback(
    (sectionId: SidebarSection) => {
      if (drag.isDragging()) {
        tooltip.hide();
        return;
      }
      setTooltipSection(sectionId);
      tooltip.show();
    },
    [drag, tooltip],
  );

  const hideSectionTooltip = useCallback(() => {
    tooltip.hide();
  }, [tooltip]);

  useEffect(() => {
    if (tooltipSection && !availableSections.includes(tooltipSection)) {
      tooltip.hide();
      setTooltipSection(null);
    }
  }, [availableSections, tooltip, tooltipSection]);

  // ── Sliding active indicator ────────────────────────────────────────────
  const navListRef = useRef<HTMLDivElement>(null);
  const indicatorRef = useRef<HTMLDivElement>(null);
  const indicatorBarRef = useRef<HTMLDivElement>(null);
  const indicatorTopRef = useRef<number | null>(null);
  const barAnimationRef = useRef<Animation | null>(null);

  const updateIndicator = useCallback(
    (animate: boolean) => {
      const indicator = indicatorRef.current;
      if (!indicator) return;

      const activeEl = itemRefs.current.get(activeSection);
      if (!activeEl) {
        indicator.style.opacity = "0";
        indicatorTopRef.current = null;
        return;
      }

      // Layout position (ignores transient FLIP transforms on items)
      const top = activeEl.offsetTop;
      const height = activeEl.offsetHeight;
      const prevTop = indicatorTopRef.current;
      if (!animate && top === prevTop && indicator.style.height === `${height}px`) {
        return; // geometry unchanged; do not interrupt a running glide
      }
      const shouldAnimate = animate && prevTop !== null;

      if (!shouldAnimate) {
        // Jump without transition (first paint, resizes)
        indicator.style.transition = "none";
      }
      indicator.style.transform = `translateY(${top}px)`;
      indicator.style.height = `${height}px`;
      indicator.style.opacity = "1";
      if (!shouldAnimate) {
        void indicator.offsetHeight; // force reflow before restoring transitions
        indicator.style.transition = "";
      }
      indicatorTopRef.current = top;

      // Liquid stretch of the indicator, proportional to travel distance
      const distance = prevTop === null ? 0 : Math.abs(top - prevTop);
      const bar = indicatorBarRef.current;
      const reduceMotion = window.matchMedia(
        "(prefers-reduced-motion: reduce)",
      ).matches;
      if (
        shouldAnimate &&
        distance > 1 &&
        bar &&
        typeof bar.animate === "function" &&
        !reduceMotion
      ) {
        // The Multicolor slab is a full row, so it deforms far less.
        const [stretch, squash, settle] = isMulticolor
          ? [Math.min(1 + distance / 500, 1.6), 0.94, "1.01, 0.94"]
          : [Math.min(1 + distance / 100, 2.6), 0.7, "1.15, 0.85"];
        barAnimationRef.current?.cancel();
        barAnimationRef.current = bar.animate(
          [
            { transform: "scale(1, 1)" },
            { transform: `scale(${squash}, ${stretch})`, offset: 0.3 },
            { transform: `scale(${settle})`, offset: 0.72 },
            { transform: "scale(1, 1)" },
          ],
          { duration: 520, easing: "cubic-bezier(0.22, 1, 0.36, 1)" },
        );
      }
    },
    [activeSection, isMulticolor],
  );

  // Search, back/forward and links can open a section that is scrolled away
  useEffect(() => {
    if (!isWorkspace) return;
    itemRefs.current.get(activeSection)?.scrollIntoView?.({ block: "nearest" });
  }, [activeSection, isWorkspace]);

  // Re-measure on section change and on any order change (drag preview, commit)
  useLayoutEffect(() => {
    updateIndicator(true);
  }, [updateIndicator, visualOrder]);

  // Keep the indicator aligned if the list itself resizes. Uses a ref so the
  // observer is not re-created (and does not fire) on every section change.
  const updateIndicatorRef = useRef(updateIndicator);
  updateIndicatorRef.current = updateIndicator;
  useEffect(() => {
    const list = navListRef.current;
    if (!list || typeof ResizeObserver === "undefined") return;
    const observer = new ResizeObserver(() =>
      updateIndicatorRef.current(false),
    );
    observer.observe(list);
    return () => observer.disconnect();
  }, []);

  // ── Hover icon motion ───────────────────────────────────────────────────
  // Plays the icon's own motion (SidebarIconMotion.css) once per hover. It
  // always runs to completion, and re-entering mid-motion does not restart it.
  const playIconMotion = useCallback((item: HTMLElement) => {
    if (drag.isDragging()) return;
    const icon = item.querySelector<HTMLElement>(".sidebar-icon-motion");
    const svg = icon?.querySelector("svg");
    if (!icon || !svg || icon.dataset.motion) return;
    if (typeof svg.getAnimations !== "function") return;

    icon.dataset.motion = "play";
    // Reading the animations flushes styles, so the new ones are included
    const animations = svg.getAnimations({ subtree: true });
    void Promise.allSettled(animations.map((a) => a.finished)).then(() => {
      delete icon.dataset.motion;
    });
  }, [drag]);

  return (
    <div className={`adobe-sidebar flex flex-col w-56 h-full items-center px-3 py-4 multi:w-58 multi:shrink-0 multi:pe-2 multi:pb-3 ${isWorkspace ? "relay-sidebar" : ""}`}>
      {/* Logo — fixed at top */}
      {isWorkspace ? (
        <RelayBrand />
      ) : (
        <div className="w-full p-3 mb-2 shrink-0 multi:mb-4 multi:px-2 multi:py-0">
          <HandyTextLogo />
        </div>
      )}

      {/* Gradient Divider */}
      {!isMulticolor && !isWorkspace && <div className="section-divider w-full mb-4 shrink-0" />}

      <div className={isWorkspace ? "relay-search" : "contents"}>
      <SettingsSearch
        entries={searchEntries}
        settings={settings}
        availableSections={availableSections}
        sectionLabelKey={(section) =>
          SECTIONS_CONFIG[section as SidebarSection]?.labelKey ?? null
        }
        onNavigate={navigateFromSearch}
        onSearchHelp={onSearchHelp}
      />
      </div>

      {/* Navigation Items — scrollable */}
      <div
        ref={scrollRef}
        onScroll={hideSectionTooltip}
        className="sidebar-nav-scroll flex-1 w-full min-h-0 overflow-y-auto"
      >
        <div
          ref={navListRef}
          className="sidebar-nav-list has-sliding-indicator relative flex flex-col w-full gap-1 multi:gap-0.5"
        >
          {/* Shared active indicator; clipped layer prevents scroll overflow */}
          <div className="sidebar-indicator-layer" aria-hidden="true">
            <div ref={indicatorRef} className="sidebar-indicator">
              <div ref={indicatorBarRef} className="sidebar-indicator__bar" />
            </div>
          </div>
          {visualOrder.map((id) => {
            const sectionId = id as SidebarSection;
            const section = SECTIONS_CONFIG[sectionId];
            if (!section) return null;

            const Icon: React.ComponentType<IconProps> = section.icon;
            const isActive = activeSection === id;
            const isTooltipTarget = tooltip.open && tooltipSection === sectionId && !drag.isDragging();

            return (
              <div
                key={id}
                data-testid={`sidebar-section-${id}`}
                role="button"
                tabIndex={0}
                aria-current={isActive ? "page" : undefined}
                aria-describedby={isTooltipTarget ? tooltipId : undefined}
                ref={(el) => {
                  if (el) itemRefs.current.set(id, el);
                  else itemRefs.current.delete(id);
                }}
                onPointerEnter={(e) => {
                  playIconMotion(e.currentTarget);
                  showSectionTooltip(sectionId);
                }}
                onPointerLeave={hideSectionTooltip}
                onPointerDown={(e) => {
                  hideSectionTooltip();
                  drag.onPointerDown(e, id);
                }}
                onPointerMove={(e) => {
                  if (drag.isDragging()) hideSectionTooltip();
                  drag.onPointerMove(e);
                }}
                onPointerUp={drag.onPointerUp}
                onPointerCancel={drag.onPointerCancel}
                onLostPointerCapture={drag.onPointerCancel}
                onFocus={(e) => {
                  if (e.currentTarget.matches(":focus-visible")) {
                    showSectionTooltip(sectionId);
                  }
                }}
                onBlur={hideSectionTooltip}
                onKeyDown={(event) => {
                  if (event.key === "Escape" && tooltip.open) {
                    event.preventDefault();
                    hideSectionTooltip();
                    return;
                  }
                  if (event.key === "Enter" || event.key === " ") {
                    event.preventDefault();
                    hideSectionTooltip();
                    onSectionChange(sectionId);
                  }
                }}
                className={`adobe-sidebar-item flex gap-3 multi:gap-2.5 items-center w-full select-none hover:cursor-grab focus-visible:outline focus-visible:outline-2 focus-visible:outline-(--accent,#ff4d8d)/70 ${
                  isActive ? "active" : ""
                }`}
              >
                {/* Icon */}
                <div
                  className={`sidebar-item-icon sidebar-icon-motion shrink-0 transition-all duration-200 multi:text-inherit multi:drop-shadow-none multi:transition-none ${
                    isActive
                      ? "text-[#ff4d8d] drop-shadow-[0_0_6px_rgba(255,77,141,0.5)]"
                      : "text-[#b8b8b8]"
                  }`}
                >
                  <Icon width={iconSize} height={iconSize} aria-hidden="true">
                    {ICON_MOTION_EXTRAS[sectionId]}
                  </Icon>
                </div>

                {/* Label */}
                <p
                  className={`text-sm font-medium truncate transition-colors duration-200 multi:text-[13px] multi:leading-normal multi:text-inherit multi:transition-none ${
                    isActive ? "text-[#f5f5f5]" : "text-[#b8b8b8]"
                  }`}
                >
                  {t(section.labelKey)}
                </p>
              </div>
            );
          })}
        </div>
      </div>

      {tooltipSection && (
        <SidebarItemTooltip
          anchorEl={itemRefs.current.get(tooltipSection) ?? null}
          title={t(SECTIONS_CONFIG[tooltipSection].labelKey)}
          description={t(SECTIONS_CONFIG[tooltipSection].descriptionKey)}
          open={tooltip.open && !drag.isDragging()}
          tooltipId={tooltipId}
        />
      )}
      {/* Footer — fixed at bottom */}
      {!isMulticolor && !isWorkspace && (
        <>
          <div className="section-divider w-full mt-4 shrink-0" />
          <div className="w-full py-3 px-2 text-center shrink-0">
            <span className="text-xs text-[#707070]">{"AivoRelay"}</span>
          </div>
        </>
      )}
    </div>
  );
};
