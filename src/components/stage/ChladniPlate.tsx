import React, { useEffect, useRef } from "react";
import { prefersReducedMotion } from "@/lib/motion";
import {
  createField,
  createSand,
  kickSand,
  scatterSand,
  stepSand,
  type PlateField,
  type Sand,
} from "./chladni";
import type { PlateMode } from "./sectionFamily";

const GRAINS = 16000;
const SETTLE_FRAMES = 110;
/** Opening frames of a new note, when the strike throws the sand off its old lines. */
const SCATTER_FRAMES = 14;
const SCATTER_REACH = 0.11;
/** A pointer kick only needs a short note to fall back into place. */
const KICK_FRAMES = 60;

interface ChladniPlateProps {
  mode: PlateMode;
  className?: string;
}

/**
 * Decorative plate that draws the standing-wave figure of `mode` in sand. It
 * takes its colour from CSS `color`, animates only while sand is moving, and
 * shows the finished figure at once when motion is reduced or nobody is looking.
 */
export const ChladniPlate: React.FC<ChladniPlateProps> = ({
  mode,
  className = "",
}) => {
  const canvasRef = useRef<HTMLCanvasElement>(null);
  const sandRef = useRef<Sand | null>(null);
  const strikeRef = useRef<((field: PlateField) => void) | null>(null);

  useEffect(() => {
    const canvas = canvasRef.current;
    const context = canvas?.getContext("2d");
    if (!canvas || !context) return;

    const sand = (sandRef.current ??= createSand(GRAINS));
    let field: PlateField | null = null;
    let frame = 0;
    let framesLeft = 0;
    let noteFrames = SETTLE_FRAMES;
    let scatterLeft = 0;

    const draw = () => {
      const { width, height } = canvas;
      const grain = Math.max(1, Math.round(window.devicePixelRatio * 0.9));
      context.clearRect(0, 0, width, height);
      context.fillStyle = getComputedStyle(canvas).color;
      // Two tones give the sand some depth.
      const pale = GRAINS * 0.6;
      context.globalAlpha = 0.55;
      for (let i = 0; i < GRAINS; i++) {
        if (i === pale) context.globalAlpha = 1;
        context.fillRect(sand.x[i] * width, sand.y[i] * height, grain, grain);
      }
    };

    const tick = () => {
      frame = 0;
      if (!field) return;
      if (scatterLeft > 0) {
        scatterLeft -= 1;
        scatterSand(sand, SCATTER_REACH);
      }
      stepSand(sand, field, framesLeft / noteFrames);
      draw();
      framesLeft -= 1;
      if (framesLeft > 0) frame = requestAnimationFrame(tick);
    };

    const play = (frames: number) => {
      if (!field) return;
      if (document.hidden || prefersReducedMotion()) {
        cancelAnimationFrame(frame);
        frame = 0;
        for (; scatterLeft > 0; scatterLeft--) scatterSand(sand, SCATTER_REACH);
        for (let i = SETTLE_FRAMES; i > 0; i--) {
          stepSand(sand, field, i / SETTLE_FRAMES);
        }
        draw();
        return;
      }
      noteFrames = frames;
      framesLeft = frames;
      if (!frame) frame = requestAnimationFrame(tick);
    };

    strikeRef.current = (next) => {
      field = next;
      scatterLeft = SCATTER_FRAMES;
      play(SETTLE_FRAMES);
    };

    const observer = new ResizeObserver(() => {
      const scale = window.devicePixelRatio;
      const width = Math.round(canvas.clientWidth * scale);
      const height = Math.round(canvas.clientHeight * scale);
      if (!width || !height) return;
      if (canvas.width === width && canvas.height === height) return;
      canvas.width = width;
      canvas.height = height;
      draw();
    });
    observer.observe(canvas);

    // The stage sits above the canvas in the tree, so listen there: the title
    // stays selectable and the sand still feels the pointer pass over it.
    const stage = canvas.parentElement;
    let lastX = 0;
    let lastY = 0;
    const onPointerMove = (event: PointerEvent) => {
      if (prefersReducedMotion()) return;
      const bounds = canvas.getBoundingClientRect();
      const speed = Math.hypot(event.clientX - lastX, event.clientY - lastY);
      lastX = event.clientX;
      lastY = event.clientY;
      const x = (event.clientX - bounds.left) / bounds.width;
      const y = (event.clientY - bounds.top) / bounds.height;
      if (x < -0.1 || x > 1.1 || speed < 1) return;
      kickSand(sand, x, y, 0.1, Math.min(0.06, speed * 0.004));
      play(KICK_FRAMES);
    };
    stage?.addEventListener("pointermove", onPointerMove);

    return () => {
      cancelAnimationFrame(frame);
      observer.disconnect();
      stage?.removeEventListener("pointermove", onPointerMove);
      strikeRef.current = null;
    };
  }, []);

  const [n, m, sign] = mode;
  useEffect(() => {
    strikeRef.current?.(createField([n, m, sign]));
  }, [n, m, sign]);

  return <canvas ref={canvasRef} className={className} aria-hidden="true" />;
};
