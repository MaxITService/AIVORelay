// Annotation shapes and smart cropping. All coordinates are screenshot pixels.

import type { Point, Region, VirtualScreenGeometry } from "./geometry";

export type ShapeKind = "pen" | "arrow" | "rect";
export type Tool = ShapeKind | "crop";

export interface Shape {
  kind: ShapeKind;
  color: string;
  width: number;
  /** Pen: the whole path. Arrow and rectangle: start and end. */
  points: Point[];
}

export interface MonitorGeometry extends Region {
  scale_factor: number;
}

/** Logical pixels of context kept around the annotations. */
export const ANNOTATION_CROP_PADDING = 180;

const ARROW_HEAD_ANGLE = 0.45;
const ARROW_HEAD_LENGTH_IN_WIDTHS = 5;

export function regionFromPoints(points: Point[]): Region {
  const xs = points.map((point) => point.x);
  const ys = points.map((point) => point.y);
  const x = Math.min(...xs);
  const y = Math.min(...ys);
  return { x, y, width: Math.max(...xs) - x, height: Math.max(...ys) - y };
}

function arrowHead(shape: Shape) {
  const start = shape.points[0];
  const tip = shape.points[shape.points.length - 1];
  const angle = Math.atan2(tip.y - start.y, tip.x - start.x);
  const length = Math.min(
    shape.width * ARROW_HEAD_LENGTH_IN_WIDTHS,
    Math.hypot(tip.x - start.x, tip.y - start.y),
  );
  const back = (turn: number, distance: number): Point => ({
    x: tip.x - distance * Math.cos(angle + turn),
    y: tip.y - distance * Math.sin(angle + turn),
  });
  return {
    start,
    tip,
    left: back(-ARROW_HEAD_ANGLE, length),
    right: back(ARROW_HEAD_ANGLE, length),
    // The shaft stops inside the head so its round cap does not blunt the tip.
    shaftEnd: back(0, length * 0.8),
  };
}

/** SVG path data, shared by the live preview and the exported canvas. */
export function shapePaths(shape: Shape): {
  stroke: string;
  fill: string | null;
} {
  const at = (point: Point) => `${point.x} ${point.y}`;
  const [first, ...rest] = shape.points;

  if (shape.kind === "arrow") {
    const head = arrowHead(shape);
    return {
      stroke: `M ${at(head.start)} L ${at(head.shaftEnd)}`,
      fill: `M ${at(head.tip)} L ${at(head.left)} L ${at(head.right)} Z`,
    };
  }

  if (shape.kind === "rect") {
    const box = regionFromPoints(shape.points);
    return {
      stroke: `M ${box.x} ${box.y} h ${box.width} v ${box.height} h ${-box.width} Z`,
      fill: null,
    };
  }

  return {
    stroke: [`M ${at(first)}`, ...rest.map((point) => `L ${at(point)}`)].join(
      " ",
    ),
    fill: null,
  };
}

function shapeBounds(shape: Shape): Region {
  if (shape.kind !== "arrow") return regionFromPoints(shape.points);
  const head = arrowHead(shape);
  return regionFromPoints([head.start, head.tip, head.left, head.right]);
}

function union(regions: Region[]): Region {
  return regionFromPoints(
    regions.flatMap((region) => [
      { x: region.x, y: region.y },
      { x: region.x + region.width, y: region.y + region.height },
    ]),
  );
}

function intersect(a: Region, b: Region): Region | null {
  const x = Math.max(a.x, b.x);
  const y = Math.max(a.y, b.y);
  const right = Math.min(a.x + a.width, b.x + b.width);
  const bottom = Math.min(a.y + a.height, b.y + b.height);
  return right > x && bottom > y
    ? { x, y, width: right - x, height: bottom - y }
    : null;
}

/** A straight horizontal or vertical stroke has a zero-sized box. */
function isOnMonitor(box: Region, monitor: Region): boolean {
  return (
    box.x < monitor.x + monitor.width &&
    box.x + box.width >= monitor.x &&
    box.y < monitor.y + monitor.height &&
    box.y + box.height >= monitor.y
  );
}

function wholePixels(region: Region): Region {
  const x = Math.floor(region.x);
  const y = Math.floor(region.y);
  return {
    x,
    y,
    width: Math.ceil(region.x + region.width) - x,
    height: Math.ceil(region.y + region.height) - y,
  };
}

/**
 * The part of the screenshot to export: the explicit crop, otherwise the
 * annotations with padding, otherwise (or with `fullMonitor`) the whole monitor.
 * The monitor is the one drawn on, or the active one when nothing is drawn.
 */
export function resolveExportRegion({
  shapes,
  crop,
  fullMonitor,
  monitors,
  activeMonitorIndex,
  screen,
}: {
  shapes: Shape[];
  crop: Region | null;
  fullMonitor: boolean;
  monitors: MonitorGeometry[];
  activeMonitorIndex: number | null;
  screen: VirtualScreenGeometry;
}): Region {
  const whole: MonitorGeometry = {
    x: 0,
    y: 0,
    width: screen.total_width,
    height: screen.total_height,
    scale_factor: screen.scale_factor,
  };

  if (crop) {
    const cropped = intersect(crop, whole);
    if (cropped) return wholePixels(cropped);
  }

  const active = monitors[activeMonitorIndex ?? 0] ?? monitors[0] ?? whole;
  const boxes = shapes.map(shapeBounds);
  const drawnOn = monitors.filter((monitor) =>
    boxes.some((box) => isOnMonitor(box, monitor)),
  );
  const target = drawnOn.length > 0 ? union(drawnOn) : active;

  if (fullMonitor || boxes.length === 0) return wholePixels(target);

  const scale = (drawnOn[0] ?? active).scale_factor || 1;
  const padding = ANNOTATION_CROP_PADDING * scale;
  const box = union(boxes);
  const padded = {
    x: box.x - padding,
    y: box.y - padding,
    width: box.width + padding * 2,
    height: box.height + padding * 2,
  };
  return wholePixels(intersect(padded, target) ?? target);
}
