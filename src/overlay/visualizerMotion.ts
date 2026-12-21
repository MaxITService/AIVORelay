import React from "react";

export function clampUnit(value: number): number {
  if (!Number.isFinite(value)) {
    return 0;
  }
  return Math.max(0, Math.min(1, value));
}

/**
 * Eases displayed levels toward the latest input every frame, so a continuous
 * line does not jump between audio level updates.
 */
export function useSmoothedLevels(
  levels: number[],
  enabled: boolean,
  timeConstantMs: number,
): number[] {
  const [smoothed, setSmoothed] = React.useState(levels);
  const currentRef = React.useRef(levels);

  React.useEffect(() => {
    if (!enabled) {
      currentRef.current = levels;
      return;
    }
    let frameId = 0;
    let lastTime = performance.now();
    const step = (now: number) => {
      const elapsed = Math.min(64, now - lastTime);
      lastTime = now;
      const blend = 1 - Math.exp(-elapsed / timeConstantMs);
      let moving = false;
      const next = levels.map((target, index) => {
        const from = currentRef.current[index] ?? 0;
        const delta = clampUnit(target) - from;
        if (Math.abs(delta) > 0.002) {
          moving = true;
        }
        return from + delta * blend;
      });
      currentRef.current = next;
      setSmoothed(next);
      frameId = moving ? window.requestAnimationFrame(step) : 0;
    };
    frameId = window.requestAnimationFrame(step);
    return () => window.cancelAnimationFrame(frameId);
  }, [enabled, levels, timeConstantMs]);

  return enabled ? smoothed : levels;
}

/**
 * Smoothed levels plus a running clock, for shapes that also move on their own.
 * The clock stays at zero while disabled, which gives a fixed resting shape.
 */
export function useLivingLevels(
  levels: number[],
  enabled: boolean,
  timeConstantMs: number,
  frameMs: number,
): { levels: number[]; time: number } {
  const targetRef = React.useRef(levels);
  targetRef.current = levels;
  const [living, setLiving] = React.useState({ levels, time: 0 });

  React.useEffect(() => {
    if (!enabled) {
      return;
    }
    let current = targetRef.current.map(clampUnit);
    const startTime = performance.now();
    let lastTime = startTime;
    let frameId = 0;
    const step = (now: number) => {
      frameId = window.requestAnimationFrame(step);
      const elapsed = now - lastTime;
      // The small allowance keeps a 60 Hz display from skipping every other slot.
      if (elapsed < frameMs - 2) {
        return;
      }
      lastTime = now;
      const blend = 1 - Math.exp(-Math.min(96, elapsed) / timeConstantMs);
      current = targetRef.current.map((target, index) => {
        const from = current[index] ?? 0;
        return from + (clampUnit(target) - from) * blend;
      });
      setLiving({ levels: current, time: (now - startTime) / 1000 });
    };
    frameId = window.requestAnimationFrame(step);
    return () => window.cancelAnimationFrame(frameId);
  }, [enabled, timeConstantMs, frameMs]);

  return enabled ? living : { levels, time: 0 };
}

/** Catmull-Rom spline through the points, written as cubic Bezier segments. */
export function smoothPath(points: Array<[number, number]>): string {
  const format = (value: number) => value.toFixed(2);
  let path = `M ${format(points[0][0])} ${format(points[0][1])}`;
  for (let index = 0; index < points.length - 1; index += 1) {
    const [x0, y0] = points[index - 1] ?? points[index];
    const [x1, y1] = points[index];
    const [x2, y2] = points[index + 1];
    const [x3, y3] = points[index + 2] ?? points[index + 1];
    path += ` C ${format(x1 + (x2 - x0) / 6)} ${format(y1 + (y2 - y0) / 6)}, ${format(x2 - (x3 - x1) / 6)} ${format(y2 - (y3 - y1) / 6)}, ${format(x2)} ${format(y2)}`;
  }
  return path;
}

export function usePrefersReducedMotion(): boolean {
  const [reducedMotion] = React.useState(
    () => window.matchMedia?.("(prefers-reduced-motion: reduce)").matches ?? false,
  );
  return reducedMotion;
}
