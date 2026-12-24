import { describe, expect, test } from "bun:test";

import {
  ANNOTATION_CROP_PADDING,
  resolveExportRegion,
  shapePaths,
  type MonitorGeometry,
  type Shape,
} from "./annotation";

const monitors: MonitorGeometry[] = [
  { x: 0, y: 0, width: 1920, height: 1080, scale_factor: 1 },
  { x: 1920, y: 0, width: 2560, height: 1440, scale_factor: 1.5 },
];
const screen = { total_width: 4480, total_height: 1440, scale_factor: 1 };

const pen = (...points: [number, number][]): Shape => ({
  kind: "pen",
  color: "#f00",
  width: 4,
  points: points.map(([x, y]) => ({ x, y })),
});

const resolve = (
  options: Partial<Parameters<typeof resolveExportRegion>[0]>,
) =>
  resolveExportRegion({
    shapes: [],
    crop: null,
    fullMonitor: false,
    monitors,
    activeMonitorIndex: 0,
    screen,
    ...options,
  });

describe("annotated screenshot export region", () => {
  test("without annotations the active monitor is exported", () => {
    expect(resolve({})).toEqual({ x: 0, y: 0, width: 1920, height: 1080 });
    expect(resolve({ activeMonitorIndex: 1 })).toEqual({
      x: 1920,
      y: 0,
      width: 2560,
      height: 1440,
    });
  });

  test("annotations are cropped with padding", () => {
    const padding = ANNOTATION_CROP_PADDING;
    expect(resolve({ shapes: [pen([600, 500], [700, 560])] })).toEqual({
      x: 600 - padding,
      y: 500 - padding,
      width: 100 + padding * 2,
      height: 60 + padding * 2,
    });
  });

  test("padding follows the scale and edges of the monitor drawn on", () => {
    // Drawn on the second monitor while the first one is active.
    expect(resolve({ shapes: [pen([2000, 100], [2100, 100])] })).toEqual({
      x: 1920,
      y: 0,
      width: 2100 + 270 - 1920,
      height: 100 + 270,
    });
  });

  test("strokes across monitors keep both", () => {
    expect(
      resolve({
        shapes: [pen([100, 100], [150, 150]), pen([4000, 1300], [4100, 1350])],
        fullMonitor: true,
      }),
    ).toEqual({ x: 0, y: 0, width: 4480, height: 1440 });
  });

  test("the full monitor toggle ignores the annotation box", () => {
    expect(
      resolve({ shapes: [pen([600, 500], [700, 560])], fullMonitor: true }),
    ).toEqual({ x: 0, y: 0, width: 1920, height: 1080 });
  });

  test("an explicit crop wins and stays inside the screenshot", () => {
    expect(
      resolve({
        shapes: [pen([600, 500], [700, 560])],
        crop: { x: 4400.5, y: 10.2, width: 500, height: 20 },
      }),
    ).toEqual({ x: 4400, y: 10, width: 80, height: 21 });
  });

  test("an arrow ends in a filled head at the pointer", () => {
    const paths = shapePaths({
      kind: "arrow",
      color: "#f00",
      width: 4,
      points: [
        { x: 0, y: 0 },
        { x: 100, y: 0 },
      ],
    });
    expect(paths.stroke).toBe("M 0 0 L 84 0");
    expect(paths.fill?.startsWith("M 100 0 L")).toBe(true);
  });
});
