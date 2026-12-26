import React, { useEffect, useRef, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";
import { Trans, useTranslation } from "react-i18next";
import { create } from "zustand";
import { useSettings } from "../../../hooks/useSettings";
import { navigateToSettingsAnchor } from "../../../lib/anchorNavigation";
import { useNavigationStore } from "../../../stores/navigationStore";
import {
  LOW_MEMORY_OVERLAY_DESIGNS,
  type LowMemoryOverlayDesign as Design,
} from "../../../stores/settingsStore";
import { SettingContainer } from "../../ui/SettingContainer";
import { ToggleSwitch } from "../../ui/ToggleSwitch";
import "./LowMemoryOverlayDesign.css";

export const LOW_MEMORY_OVERLAY_GROUPS = [
  {
    id: "bars",
    designs: [
      "neon_bars",
      "light_ink",
      "ember_bars",
      "dot_matrix",
      "vu_meter",
      "ribbon",
    ],
  },
  {
    id: "lines",
    designs: [
      "flow_wave",
      "paper_wave",
      "aurora",
      "heartbeat",
      "phosphor",
      "helix",
    ],
  },
  {
    id: "round",
    designs: [
      "pulse_orb",
      "halo_ring",
      "ripple",
      "eclipse",
      "liquid_blob",
    ],
  },
  {
    id: "minimal",
    designs: ["tiny_dot", "hairline", "constellation"],
  },
] as const satisfies readonly { id: string; designs: readonly Design[] }[];

export const MAX_CONCURRENT_PREVIEW_REQUESTS = 2;

const PREVIEW_MAX_HEIGHT_PX = 66;
const COLOR_SAVE_DELAY_MS = 250;
const DEFAULT_CUSTOM_COLOR = "#ff4d8d";
const prefix = "settings.userInterface.lowMemoryOverlay";

const useOverlayDemoStore = create<{
  phase: "idle" | "starting" | "active";
  completion: Promise<void> | null;
  stopping: boolean;
  error: "demoFailed" | "stopDemoFailed" | null;
}>(() => ({ phase: "idle", completion: null, stopping: false, error: null }));

export interface Preview {
  data_url: string;
  frame_count: number;
  frame_width: number;
  frame_height: number;
  frame_duration_ms: number;
}

export function createPreviewQueue<T>(
  load: (design: Design) => Promise<T>,
  maxConcurrent = MAX_CONCURRENT_PREVIEW_REQUESTS,
) {
  const queue: Design[] = [];
  const requested = new Set<Design>();
  let inFlight = 0;
  let disposed = false;

  const pump = (onResult: (design: Design, value: T) => void) => {
    while (!disposed && inFlight < maxConcurrent && queue.length > 0) {
      const design = queue.shift()!;
      inFlight += 1;
      load(design)
        .then((value) => {
          if (!disposed) onResult(design, value);
        })
        .catch(() => {
          // The text and radio control remain usable without a preview.
        })
        .finally(() => {
          inFlight -= 1;
          pump(onResult);
        });
    }
  };

  return {
    enqueue(design: Design, onResult: (design: Design, value: T) => void) {
      if (disposed || requested.has(design)) return;
      requested.add(design);
      queue.push(design);
      pump(onResult);
    },
    dispose() {
      disposed = true;
      queue.length = 0;
    },
  };
}

/** Saves only the last value of a burst. `flush` saves it now and waits for a save in progress. */
export function createDelayedSave<T>(save: (value: T) => Promise<void>, delayMs: number) {
  let pending: { value: T; timer: ReturnType<typeof setTimeout> } | null = null;
  let saving = Promise.resolve();

  const flush = () => {
    if (pending) {
      clearTimeout(pending.timer);
      const { value } = pending;
      pending = null;
      saving = save(value);
    }
    return saving;
  };

  return {
    schedule(value: T) {
      if (pending) clearTimeout(pending.timer);
      pending = { value, timer: setTimeout(() => void flush(), delayMs) };
    },
    flush,
  };
}

type Visibility = Partial<Record<Design, boolean>>;

export function updateVisibleDesigns(
  current: Visibility,
  entries: Pick<IntersectionObserverEntry, "target" | "isIntersecting">[],
): Visibility {
  // Fast scrolling can report both entry and exit for a card in one batch.
  const next = { ...current };
  for (const entry of entries) {
    const design = (entry.target as HTMLElement).dataset.design as Design;
    next[design] = entry.isIntersecting;
  }
  return next;
}

const DesignPreview = ({
  preview,
}: {
  preview: Preview | undefined;
}) => {
  const frameStyle = preview
    ? (() => {
        const maxWidth =
          preview.frame_height > PREVIEW_MAX_HEIGHT_PX
            ? Math.min(
                preview.frame_width,
                (preview.frame_width * PREVIEW_MAX_HEIGHT_PX) /
                  preview.frame_height,
              )
            : preview.frame_width;
        return {
          width: `min(100%, ${maxWidth}px)`,
          aspectRatio: `${preview.frame_width} / ${preview.frame_height}`,
        };
      })()
    : undefined;

  return (
    <div
      aria-hidden="true"
      className="low-memory-overlay-stage mb-2 grid h-[74px] w-full shrink-0 place-items-center overflow-hidden rounded-md px-1.5 py-1"
    >
      {preview && (
        <div className="low-memory-overlay-frame" style={frameStyle}>
          <img
            src={preview.data_url}
            alt=""
            draggable={false}
            decoding="async"
            className="low-memory-overlay-strip"
            data-playing={preview.frame_count > 1 ? "true" : "false"}
            style={{
              "--frame-count": preview.frame_count,
              animationDuration: `${preview.frame_count * preview.frame_duration_ms}ms`,
              animationTimingFunction: `steps(${preview.frame_count})`,
            } as React.CSSProperties}
          />
        </div>
      )}
    </div>
  );
};

const advancedLink = (targetId: string) => (
  <button
    type="button"
    className="font-medium text-primary underline underline-offset-2 hover:text-primary/80 multi:text-(--accent)"
    onClick={() => navigateToSettingsAnchor({
      activateSection: () => useNavigationStore.getState().setSection("advanced"),
      targetId,
      updateHash: false,
    })}
  />
);

export const LowMemoryOverlayDesign = () => {
  const { t } = useTranslation();
  const { getSetting, updateSetting, isUpdating } = useSettings();
  // Only an on-demand window receives this startup marker. Changing the
  // unload preference cannot switch the current session's overlay policy.
  const unloadsOnClose = typeof window !== "undefined" && "__AIVORELAY_RESUME_SECTION__" in window;
  const selected = getSetting("low_memory_overlay_design") ?? "neon_bars";
  const savedColor = getSetting("low_memory_overlay_color") ?? "";
  // The color picker reports every step of a drag, so the draft is saved with a delay.
  const [draftColor, setDraftColor] = useState<string | null>(null);
  const color = draftColor ?? savedColor;
  const [colorSave] = useState(() =>
    createDelayedSave((value: string) => {
      setDraftColor(null);
      return updateSetting("low_memory_overlay_color", value);
    }, COLOR_SAVE_DELAY_MS),
  );
  const pickColor = (value: string) => {
    setDraftColor(value);
    colorSave.schedule(value);
  };
  const { phase: demoPhase, stopping: demoStopping, error: demoError } = useOverlayDemoStore();
  const demoActive = demoPhase === "active";
  const [previews, setPreviews] = useState<Partial<Record<Design, Preview>>>({});
  const [visibleDesigns, setVisibleDesigns] = useState<Visibility>({});
  const [documentVisible, setDocumentVisible] = useState(
    () => typeof document === "undefined" || !document.hidden,
  );
  const cardRefs = useRef<Partial<Record<Design, HTMLLabelElement | null>>>({});

  useEffect(() => {
    if (typeof document === "undefined") return;
    const onVisibilityChange = () => setDocumentVisible(!document.hidden);
    document.addEventListener("visibilitychange", onVisibilityChange);
    return () => {
      document.removeEventListener("visibilitychange", onVisibilityChange);
    };
  }, []);

  useEffect(() => () => void colorSave.flush(), [colorSave]);

  useEffect(() => {
    const queue = createPreviewQueue(
      (design) =>
        invoke<Preview>("get_low_memory_overlay_preview", { design, color: savedColor })
          // No preview is better than one in the previous color.
          .catch(() => undefined),
      MAX_CONCURRENT_PREVIEW_REQUESTS,
    );
    const onPreview = (design: Design, result: Preview | undefined) => {
      setPreviews((current) => ({ ...current, [design]: result }));
    };

    if (typeof IntersectionObserver === "undefined") {
      const allVisible: Visibility = {};
      for (const design of LOW_MEMORY_OVERLAY_DESIGNS) {
        allVisible[design] = true;
        queue.enqueue(design, onPreview);
      }
      setVisibleDesigns(allVisible);
      return () => queue.dispose();
    }

    const nearObserver = new IntersectionObserver(
      (entries) => {
        for (const entry of entries) {
          if (!entry.isIntersecting) continue;
          const design = (entry.target as HTMLElement).dataset.design as Design | undefined;
          if (!design) continue;
          nearObserver.unobserve(entry.target);
          queue.enqueue(design, onPreview);
        }
      },
      { rootMargin: "200px 0px" },
    );

    const visibleObserver = new IntersectionObserver(
      (entries) => {
        setVisibleDesigns((current) => updateVisibleDesigns(current, entries));
      },
      { threshold: 0 },
    );

    for (const design of LOW_MEMORY_OVERLAY_DESIGNS) {
      const node = cardRefs.current[design];
      if (node) {
        nearObserver.observe(node);
        visibleObserver.observe(node);
      }
    }

    return () => {
      queue.dispose();
      nearObserver.disconnect();
      visibleObserver.disconnect();
    };
  }, [savedColor]);

  const toggleDemo = async () => {
    const { getState, setState } = useOverlayDemoStore;
    const { phase, completion, stopping } = getState();
    if (phase !== demoPhase || phase === "starting" || stopping) return;

    if (phase === "active" && completion) {
      setState({ stopping: true, error: null });
      try {
        await invoke("stop_low_memory_overlay_demo");
        await completion.catch(() => undefined);
      } catch (error) {
        console.error("Could not stop overlay preview", error);
        if (getState().completion === completion) {
          setState({ error: "stopDemoFailed" });
        }
      } finally {
        setState({ stopping: false });
      }
      return;
    }

    setState({ phase: "starting", error: null });
    let unlisten: UnlistenFn | undefined;
    let show: Promise<void> | undefined;
    try {
      // The backend draws the demo in the saved color.
      await colorSave.flush();
      unlisten = await listen<null>("low-memory-overlay-demo-started", () => {
        if (show && getState().completion === show && getState().phase === "starting") {
          setState({ phase: "active" });
        }
      });
      show = invoke<void>("show_low_memory_overlay_demo", { design: selected });
      setState({ completion: show });
      await show;
    } catch {
      setState({ error: "demoFailed" });
    } finally {
      unlisten?.();
      setState((state) => ({
        phase: "idle",
        completion: null,
        error: state.error === "stopDemoFailed" ? null : state.error,
      }));
    }
  };

  return (
    <section
      id="low-memory-overlay-design"
      tabIndex={-1}
      className="@container wrap-anywhere space-y-3 px-5 py-4 text-xs text-(--ink-2,#d7d7d7) outline-none"
    >
      <h3 id="low-memory-overlay-heading" className="text-sm font-bold text-(--accent-soft,#ff8ebb)">
        {t(`${prefix}.title`)}
      </h3>
      <p>
        <Trans
          i18nKey={`${prefix}.description`}
          components={{ mode: advancedLink("speech-only-low-memory-settings") }}
        />
      </p>
      {getSetting("low_memory_overlay_enabled") === false && (
        <p className="font-medium">
          <Trans
            i18nKey={`${prefix}.disabled`}
            components={{ toggle: advancedLink("low-memory-overlay-enabled") }}
          />
        </p>
      )}
      <div className="-mx-5 @max-[32rem]:[&>#low-memory-overlay-color]:flex-col @max-[32rem]:[&>#low-memory-overlay-color]:items-stretch">
        <ToggleSwitch
          id="low-memory-overlay-in-normal-mode"
          // Unloading the interface leaves no WebView for the usual overlay.
          checked={unloadsOnClose || (getSetting("low_memory_overlay_in_normal_mode") ?? false)}
          disabled={unloadsOnClose}
          isUpdating={isUpdating("low_memory_overlay_in_normal_mode")}
          onChange={(enabled) =>
            void updateSetting("low_memory_overlay_in_normal_mode", enabled)
          }
          label={t(`${prefix}.inNormalMode.label`)}
          description={t(`${prefix}.inNormalMode.description`)}
          grouped
        />
        {unloadsOnClose && (
          <p className="mx-6 -mt-2 mb-3 text-xs text-(--ink-2,#d7d7d7) multi:mx-5">
            <Trans
              i18nKey={`${prefix}.inNormalMode.required`}
              components={{ setting: advancedLink("unload-webview-on-close") }}
            />
          </p>
        )}
        <SettingContainer
          id="low-memory-overlay-color"
          title={t(`${prefix}.color.label`)}
          description={t(`${prefix}.color.description`)}
          descriptionMode="inline"
          grouped
        >
          <div className="flex flex-wrap items-center gap-3">
            {color && (
              <button
                type="button"
                onClick={() => pickColor("")}
                className="rounded-md border border-(--line,#3c3c3c) bg-(--raised,#202020) px-3 py-1.5 font-medium text-(--ink,#ededed) hover:border-(--accent,#ff4d8d)"
              >
                {t(`${prefix}.color.reset`)}
              </button>
            )}
            <span className="text-(--ink-3,#a0a0a0)">
              {color ? (
                <span className="font-mono">{color}</span>
              ) : (
                t(`${prefix}.color.own`)
              )}
            </span>
            <input
              type="color"
              aria-label={t(`${prefix}.color.label`)}
              value={color || DEFAULT_CUSTOM_COLOR}
              onChange={(event) => pickColor(event.target.value)}
              className="h-8 w-12 shrink-0 rounded border border-(--line,#3c3c3c) bg-transparent"
            />
          </div>
        </SettingContainer>
      </div>
      <div
        role="radiogroup"
        aria-labelledby="low-memory-overlay-heading"
        className="space-y-3"
      >
        {LOW_MEMORY_OVERLAY_GROUPS.map((group) => {
          const groupHeadingId = `low-memory-overlay-group-${group.id}`;
          return (
            <div key={group.id} role="group" aria-labelledby={groupHeadingId} className="space-y-1.5">
              <h4
                id={groupHeadingId}
                className="text-[11px] font-semibold uppercase tracking-wider text-(--ink-3,#a0a0a0)"
              >
                {t(`${prefix}.groups.${group.id}`)}
              </h4>
              <div className="grid auto-rows-fr grid-cols-1 gap-2 @min-[22rem]:grid-cols-2 @min-[34rem]:grid-cols-3 @min-[46rem]:grid-cols-4">
                {group.designs.map((design) => (
                  <label
                    key={design}
                    ref={(node) => {
                      cardRefs.current[design] = node;
                    }}
                    data-design={design}
                    className="relative flex min-w-0 cursor-pointer"
                  >
                    <input
                      type="radio"
                      name="low-memory-overlay-design"
                      className="peer sr-only"
                      checked={selected === design}
                      onChange={() => {
                        if (useOverlayDemoStore.getState().error === "demoFailed") {
                          useOverlayDemoStore.setState({ error: null });
                        }
                        void updateSetting("low_memory_overlay_design", design);
                      }}
                    />
                    <div className={`flex h-full w-full flex-col rounded-lg border p-2 transition-colors peer-focus-visible:outline-2 peer-focus-visible:outline-offset-2 peer-focus-visible:outline-(--accent,#ff4d8d) ${
                      selected === design
                        ? "border-(--accent-soft,#ff78b4) bg-(--accent-dim,#20161c)"
                        : "border-(--line,#323232) bg-(--panel,#191919) hover:border-(--line-strong,#4a4a4a) hover:bg-(--raised,#202020)"
                    }`}>
                      <DesignPreview
                        // Keep compressed strips ready, but release offscreen images and layers.
                        preview={documentVisible && visibleDesigns[design] ? previews[design] : undefined}
                      />
                      <div className="font-semibold leading-snug text-(--ink,#ededed)">
                        {t(`${prefix}.${design}.name`)}
                      </div>
                      <div className="mt-0.5 text-[11px] leading-snug text-(--ink-3,#b8b8b8)">
                        {t(`${prefix}.${design}.description`)}
                      </div>
                    </div>
                  </label>
                ))}
              </div>
            </div>
          );
        })}
      </div>
      <button
        type="button"
        onClick={() => void toggleDemo()}
        disabled={demoPhase === "starting" || demoStopping}
        data-active={demoActive}
        className="inline-flex items-center gap-2 disabled:cursor-wait data-[active=true]:border-(--accent,#ff4d8d) rounded-md border border-(--line,#3c3c3c) bg-(--raised,#202020) px-3 py-1.5 font-medium text-(--ink,#ededed) hover:border-(--accent,#ff4d8d)"
      >
        {demoActive && (
          <span aria-hidden="true" className="size-3 rounded-full border-2 border-current border-r-transparent motion-safe:animate-spin" />
        )}
        <span aria-live="polite">
          {demoActive ? t(`${prefix}.stopDemo`) : t(`${prefix}.demo`)}
        </span>
      </button>
      {demoError && (
        <p role="alert">{t(`${prefix}.${demoError}`)}</p>
      )}
    </section>
  );
};
