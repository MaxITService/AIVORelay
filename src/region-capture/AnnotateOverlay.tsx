import { withDiagnosticCode } from "@/lib/diagnosticCode";
import { useCallback, useEffect, useRef, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { useTranslation } from "react-i18next";
import {
  ArrowUpRight,
  Check,
  Crop,
  Maximize,
  Pencil,
  Square,
  Trash2,
  Undo2,
  X,
} from "lucide-react";

import {
  regionFromPoints,
  resolveExportRegion,
  shapePaths,
  type MonitorGeometry,
  type Shape,
  type Tool,
} from "./annotation";
import {
  MIN_REGION_SIZE,
  type Point,
  type Region,
  type VirtualScreenGeometry,
} from "./geometry";

export interface AnnotateData {
  screenshot: string | null;
  virtual_screen: VirtualScreenGeometry;
  monitors: MonitorGeometry[];
  active_monitor_index: number | null;
}

interface Drawing {
  shapes: Shape[];
  crop: Region | null;
}

interface Draft {
  pointerId: number;
  tool: Tool;
  color: string;
  width: number;
  points: Point[];
}

const STROKE_WIDTH = 4;
const MIN_STROKE_LENGTH = 3;

const COLORS = [
  { name: "red", value: "#ff3b30" },
  { name: "yellow", value: "#ffd60a" },
  { name: "green", value: "#32d74b" },
  { name: "cyan", value: "#22d3ee" },
];

const TOOLS = [
  { tool: "pen", Icon: Pencil },
  { tool: "arrow", Icon: ArrowUpRight },
  { tool: "rect", Icon: Square },
  { tool: "crop", Icon: Crop },
] as const;

/** The drawing with `draft` added; unchanged when the drag was too small. */
function applyDraft(
  drawing: Drawing,
  draft: Draft | null,
  pixelScale: number,
): Drawing {
  if (!draft) return drawing;
  const { tool, color, width, points } = draft;
  const box = regionFromPoints(points);

  if (tool === "crop") {
    const minimum = MIN_REGION_SIZE * pixelScale;
    return box.width < minimum || box.height < minimum
      ? drawing
      : { ...drawing, crop: box };
  }

  return Math.max(box.width, box.height) < MIN_STROKE_LENGTH * pixelScale
    ? drawing
    : {
        ...drawing,
        shapes: [...drawing.shapes, { kind: tool, color, width, points }],
      };
}

function ShapeView({ shape }: { shape: Shape }) {
  const paths = shapePaths(shape);
  return (
    <>
      <path
        d={paths.stroke}
        fill="none"
        stroke={shape.color}
        strokeWidth={shape.width}
        strokeLinecap="round"
        strokeLinejoin="round"
      />
      {paths.fill && <path d={paths.fill} fill={shape.color} />}
    </>
  );
}

export default function AnnotateOverlay({ data }: { data: AnnotateData }) {
  const { t } = useTranslation();
  const screen = data.virtual_screen;
  const [size, setSize] = useState({
    width: window.innerWidth,
    height: window.innerHeight,
  });
  const [tool, setTool] = useState<Tool>("pen");
  const [color, setColor] = useState(COLORS[0].value);
  const [drawing, setDrawing] = useState<Drawing>({ shapes: [], crop: null });
  const [history, setHistory] = useState<{ drawing: Drawing; fullMonitor: boolean }[]>([]);
  const [draft, setDraft] = useState<Draft | null>(null);
  const [fullMonitor, setFullMonitor] = useState(false);
  const [error, setError] = useState<string | null>(null);

  const imageRef = useRef<HTMLImageElement>(null);
  const draftRef = useRef<Draft | null>(null);
  const sentRef = useRef(false);
  // A clicked toolbar button keeps focus, but only Tab makes it an Enter target.
  const tabFocusRef = useRef(false);

  // Screenshot pixels per CSS pixel; the window covers the whole virtual desktop.
  const scaleX = screen.total_width / (size.width || 1);
  const scaleY = screen.total_height / (size.height || 1);
  const current = applyDraft(drawing, draft, scaleX);
  const exportRegion = resolveExportRegion({
    ...current,
    fullMonitor,
    monitors: data.monitors,
    activeMonitorIndex: data.active_monitor_index,
    screen,
  });

  useEffect(() => {
    const handleResize = () =>
      setSize({ width: window.innerWidth, height: window.innerHeight });
    window.addEventListener("resize", handleResize);
    return () => window.removeEventListener("resize", handleResize);
  }, []);

  const updateDraft = (next: Draft | null) => {
    draftRef.current = next;
    setDraft(next);
  };

  const commit = (next: Drawing) => {
    if (next === drawing) return;
    setHistory([...history, { drawing, fullMonitor }]);
    setDrawing(next);
    if (next.crop !== drawing.crop && next.crop) setFullMonitor(false);
  };

  const undo = () => {
    if (draftRef.current) {
      updateDraft(null);
    } else if (history.length > 0) {
      const previous = history[history.length - 1];
      // Changing the crop also changes the export mode. Undoing a pen
      // stroke alone should leave a later full-monitor choice untouched.
      if (previous.drawing.crop !== drawing.crop) setFullMonitor(previous.fullMonitor);
      setDrawing(previous.drawing);
      setHistory(history.slice(0, -1));
    }
  };

  const clear = () => {
    updateDraft(null);
    if (drawing.shapes.length > 0 || drawing.crop) {
      commit({ shapes: [], crop: null });
    }
  };

  const isFullMonitor = fullMonitor && !current.crop;
  const toggleFullMonitor = () => {
    setFullMonitor(!isFullMonitor);
    if (!isFullMonitor && drawing.crop) commit({ ...drawing, crop: null });
  };

  const cancel = () => void invoke("region_capture_cancel");

  const confirm = useCallback(async () => {
    const image = imageRef.current;
    if (sentRef.current || !image?.complete || !image.naturalWidth) return;
    sentRef.current = true;

    try {
      const final = applyDraft(drawing, draftRef.current, scaleX);
      const region = resolveExportRegion({
        ...final,
        fullMonitor,
        monitors: data.monitors,
        activeMonitorIndex: data.active_monitor_index,
        screen,
      });
      const canvas = document.createElement("canvas");
      canvas.width = region.width;
      canvas.height = region.height;
      const context = canvas.getContext("2d");
      if (!context) throw new Error("Canvas is unavailable");

      context.drawImage(
        image,
        region.x,
        region.y,
        region.width,
        region.height,
        0,
        0,
        region.width,
        region.height,
      );
      context.translate(-region.x, -region.y);
      context.lineCap = "round";
      context.lineJoin = "round";
      for (const shape of final.shapes) {
        const paths = shapePaths(shape);
        context.strokeStyle = shape.color;
        context.lineWidth = shape.width;
        context.stroke(new Path2D(paths.stroke));
        if (paths.fill) {
          context.fillStyle = shape.color;
          context.fill(new Path2D(paths.fill));
        }
      }

      await invoke("region_capture_confirm_annotated", {
        imageBase64: canvas.toDataURL("image/png"),
      });
    } catch (confirmError) {
      console.error("Failed to confirm annotated screenshot:", confirmError);
      sentRef.current = false;
      setError(String(confirmError));
    }
  }, [data, drawing, fullMonitor, scaleX, screen]);

  useEffect(() => {
    const handleKeyDown = (e: KeyboardEvent) => {
      if (e.key === "Escape") {
        e.preventDefault();
        cancel();
      } else if (e.key === "Tab") {
        if (!e.altKey && !e.ctrlKey && !e.metaKey) tabFocusRef.current = true;
      } else if (e.key === "Enter") {
        const onToolbarButton =
          tabFocusRef.current && document.activeElement?.closest("button");
        // Let the browser press the focused button, but not on key repeat.
        if (onToolbarButton && !e.repeat) return;
        e.preventDefault();
        if (!e.repeat) void confirm();
      } else if ((e.ctrlKey || e.metaKey) && e.code === "KeyZ") {
        // `code` keeps Ctrl+Z working on non-Latin keyboard layouts.
        e.preventDefault();
        undo();
      }
    };

    window.addEventListener("keydown", handleKeyDown);
    return () => window.removeEventListener("keydown", handleKeyDown);
  });

  const toImagePoint = (e: React.PointerEvent): Point => ({
    x: Math.min(Math.max(e.clientX * scaleX, 0), screen.total_width),
    y: Math.min(Math.max(e.clientY * scaleY, 0), screen.total_height),
  });

  const handlePointerDown = (e: React.PointerEvent) => {
    if (e.button !== 0 || draftRef.current) return;
    e.currentTarget.setPointerCapture(e.pointerId);
    const point = toImagePoint(e);
    updateDraft({
      pointerId: e.pointerId,
      tool,
      color,
      width: STROKE_WIDTH * scaleX,
      points: tool === "pen" ? [point] : [point, point],
    });
  };

  const handlePointerMove = (e: React.PointerEvent) => {
    const active = draftRef.current;
    if (!active || active.pointerId !== e.pointerId) return;
    const point = toImagePoint(e);
    updateDraft({
      ...active,
      points:
        active.tool === "pen"
          ? [...active.points, point]
          : [active.points[0], point],
    });
  };

  const handlePointerUp = (e: React.PointerEvent) => {
    if (draftRef.current?.pointerId !== e.pointerId) return;
    commit(applyDraft(drawing, draftRef.current, scaleX));
    updateDraft(null);
  };

  const cancelPointer = (e: React.PointerEvent) => {
    if (draftRef.current?.pointerId === e.pointerId) updateDraft(null);
  };

  // The toolbar sits at the top center of the monitor the user was working on.
  const activeMonitor = data.monitors[data.active_monitor_index ?? 0];
  const toolbarPosition = activeMonitor
    ? {
        left: (activeMonitor.x + activeMonitor.width / 2) / scaleX,
        top: activeMonitor.y / scaleY + 12,
      }
    : { left: size.width / 2, top: 12 };

  const draftShape =
    draft && draft.tool !== "crop"
      ? current.shapes[current.shapes.length - 1]
      : null;
  const region = exportRegion;
  const regionPath = `M ${region.x} ${region.y} h ${region.width} v ${region.height} h ${-region.width} Z`;

  return (
    <div
      className="region-capture-container"
      onPointerDownCapture={() => {
        tabFocusRef.current = false;
      }}
      onContextMenu={(e) => e.preventDefault()}
    >
      {data.screenshot && (
        <img
          ref={imageRef}
          src={`data:image/png;base64,${data.screenshot}`}
          alt=""
          className="annotate-background"
          draggable={false}
        />
      )}

      <svg
        className="annotate-canvas"
        viewBox={`0 0 ${screen.total_width} ${screen.total_height}`}
        preserveAspectRatio="none"
        onPointerDown={handlePointerDown}
        onPointerMove={handlePointerMove}
        onPointerUp={handlePointerUp}
        onPointerCancel={cancelPointer}
        onLostPointerCapture={cancelPointer}
      >
        {current.crop && (
          <path
            className="annotate-dim"
            fillRule="evenodd"
            d={`M 0 0 H ${screen.total_width} V ${screen.total_height} H 0 Z ${regionPath}`}
          />
        )}
        {drawing.shapes.map((shape, index) => (
          <ShapeView key={index} shape={shape} />
        ))}
        {draftShape && draftShape !== drawing.shapes[drawing.shapes.length - 1] && (
          <ShapeView shape={draftShape} />
        )}
        {(current.crop || current.shapes.length > 0) && (
          <path
            d={regionPath}
            className={
              current.crop ? "annotate-crop-outline" : "annotate-auto-outline"
            }
          />
        )}
      </svg>

      <div className="annotate-toolbar-anchor" style={toolbarPosition}>
        <div className="annotate-toolbar">
          {TOOLS.map(({ tool: value, Icon }) => (
            <button
              key={value}
              type="button"
              className={tool === value ? "active" : ""}
              aria-pressed={tool === value}
              title={t(`annotateOverlay.tools.${value}`)}
              onClick={() => setTool(value)}
            >
              <Icon size={18} />
            </button>
          ))}
          <span className="annotate-separator" />
          {COLORS.map(({ name, value }) => (
            <button
              key={name}
              type="button"
              className={color === value ? "active" : ""}
              aria-pressed={color === value}
              title={t(`annotateOverlay.colors.${name}`)}
              onClick={() => setColor(value)}
            >
              <span className="annotate-swatch" style={{ background: value }} />
            </button>
          ))}
          <span className="annotate-separator" />
          <button
            type="button"
            title={t("annotateOverlay.undo")}
            disabled={history.length === 0}
            onClick={undo}
          >
            <Undo2 size={18} />
          </button>
          <button
            type="button"
            title={t("annotateOverlay.clear")}
            disabled={drawing.shapes.length === 0 && !drawing.crop}
            onClick={clear}
          >
            <Trash2 size={18} />
          </button>
          <button
            type="button"
            className={isFullMonitor ? "active" : ""}
            aria-pressed={isFullMonitor}
            title={t("annotateOverlay.fullMonitor")}
            onClick={toggleFullMonitor}
          >
            <Maximize size={18} />
          </button>
          <span className="annotate-separator" />
          <button
            type="button"
            className="annotate-done"
            title={t("annotateOverlay.done")}
            onClick={() => void confirm()}
          >
            <Check size={18} />
          </button>
          <button
            type="button"
            title={t("annotateOverlay.cancel")}
            onClick={cancel}
          >
            <X size={18} />
          </button>
        </div>
        <div className="annotate-hint">
          {error
            ? withDiagnosticCode(error, "E_CAPTURE")
            : t("annotateOverlay.hint")}
        </div>
      </div>
    </div>
  );
}
