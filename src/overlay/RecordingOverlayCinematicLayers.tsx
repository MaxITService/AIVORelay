import React from "react";
import {
  mixRecordingOverlayHexColors,
  recordingOverlayHexToRgba,
  shiftRecordingOverlayHue,
} from "./recordingOverlayAppearance";
import "./RecordingOverlayCinematicLayers.css";

type CssVariables = React.CSSProperties & Record<`--${string}`, string | number>;

interface CinematicLayerProps {
  accent: string;
  /** Average voice level, 0..1. */
  energy: number;
  transitionMs: number;
}

function fraction(value: number): number {
  return value - Math.floor(value);
}

/** Evenly spread but irregular numbers in 0..1, the same on every render. */
function scatter(index: number, step: number, offset = 0): number {
  return fraction(index * step + offset);
}

function useSvgIdPrefix(name: string): string {
  return `${name}-${React.useId().replace(/[^a-zA-Z0-9_-]/g, "")}`;
}

/** Scenes are drawn in this box and stretched to the overlay's width. */
const SCENE_WIDTH = 240;
const SCENE_HEIGHT = 36;
const SCENE_BOX = `0 0 ${SCENE_WIDTH} ${SCENE_HEIGHT}`;

/* ---------------------------- Aurora curtains ---------------------------- */

const CURTAIN_RAY_WIDTH = 3.6;

/**
 * Each curtain is a row of vertical rays. The bottom ends follow a folded edge
 * and every ray is brightest at its own bottom, like a real aurora.
 */
const AURORA_CURTAINS = [
  { base: 17, fold: 4.5, wave: 0.052, phase: 0.4, height: 25, hue: 118, strength: 0.55, duration: 11, delay: 3 },
  { base: 23, fold: 3.6, wave: 0.071, phase: 2.6, height: 26, hue: 0, strength: 1.25, duration: 8, delay: 0 },
  { base: 27, fold: 3, wave: 0.043, phase: 4.4, height: 20, hue: 24, strength: 1, duration: 9.5, delay: 6 },
].map((curtain, curtainIndex) => ({
  ...curtain,
  rays: Array.from({ length: Math.ceil(SCENE_WIDTH / CURTAIN_RAY_WIDTH) }, (_, index) => {
    const x = index * CURTAIN_RAY_WIDTH;
    const edge =
      Math.sin(x * curtain.wave + curtain.phase) * 0.7 +
      Math.sin(x * curtain.wave * 2.3 + curtain.phase * 1.7) * 0.3;
    // Rays bunch up where the curtain folds back on itself.
    const fold = 0.5 + 0.5 * Math.sin(x * curtain.wave * 1.6 + curtain.phase * 2.1);
    const ray = scatter(index, 0.618034, curtainIndex * 0.29);
    return {
      x,
      bottom: curtain.base + edge * curtain.fold,
      height: curtain.height * (0.62 + 0.38 * scatter(index, 0.754878, curtainIndex * 0.17)),
      opacity: Math.min(1, (0.18 + fold * 0.62) * (0.45 + ray * 0.55) * curtain.strength),
    };
  }),
}));

const AURORA_STARS = Array.from({ length: 22 }, (_, index) => ({
  x: scatter(index, 0.618034, 0.13) * 100,
  y: scatter(index, 0.754878, 0.41) * 58,
  size: 0.8 + scatter(index, 0.569841) * 0.7,
  opacity: 0.3 + scatter(index, 0.381966) * 0.55,
}));

const FAR_RIDGE =
  "M 0 28 L 14 24 L 24 27 L 41 19 L 52 25 L 63 22 L 80 28 L 97 23 L 112 27 L 131 20 L 146 26 L 158 23 L 176 28 L 194 18 L 208 25 L 222 21 L 240 27 L 240 36 L 0 36 Z";
const NEAR_RIDGE =
  "M 0 32 L 18 29 L 33 33 L 58 28 L 74 32 L 92 30 L 118 34 L 141 29 L 163 33 L 183 28 L 201 32 L 219 29 L 240 33 L 240 36 L 0 36 Z";

export const AuroraCurtain: React.FC<CinematicLayerProps> = ({
  accent,
  energy,
  transitionMs,
}) => {
  const idPrefix = useSvgIdPrefix("roc-aurora");
  return (
    <div className="rod-layer">
      <div
        className="roc-aurora__sky"
        style={{ "--roc-glow": recordingOverlayHexToRgba(accent, 0.24) } as CssVariables}
      />
      {AURORA_STARS.map((star, index) => (
        <div
          key={index}
          className="roc-star"
          style={{
            left: `${star.x.toFixed(2)}%`,
            top: `${star.y.toFixed(2)}%`,
            width: `${star.size.toFixed(2)}px`,
            height: `${star.size.toFixed(2)}px`,
            opacity: star.opacity,
          }}
        />
      ))}
      <div
        className="roc-aurora__curtains"
        style={{
          opacity: 0.62 + energy * 0.5,
          transform: `scaleY(${(0.86 + energy * 0.3).toFixed(3)})`,
          transition: `opacity ${transitionMs}ms ease-out, transform ${transitionMs * 2}ms cubic-bezier(0.22, 1, 0.36, 1)`,
        }}
      >
        {AURORA_CURTAINS.map((curtain, curtainIndex) => {
          const color = shiftRecordingOverlayHue(accent, curtain.hue);
          const crest = shiftRecordingOverlayHue(accent, curtain.hue + 70);
          const gradientId = `${idPrefix}-${curtainIndex}`;
          return (
            <svg
              key={curtainIndex}
              className="roc-aurora__curtain"
              viewBox={SCENE_BOX}
              preserveAspectRatio="none"
              style={{
                "--rod-duration": `${curtain.duration}s`,
                "--rod-delay": `${-curtain.delay}s`,
              } as CssVariables}
            >
              <defs>
                <linearGradient id={gradientId} x1="0" y1="0" x2="0" y2="1">
                  <stop offset="0" stopColor={crest} stopOpacity={0} />
                  <stop offset="0.42" stopColor={crest} stopOpacity={0.4} />
                  <stop offset="0.76" stopColor={color} stopOpacity={0.85} />
                  <stop offset="0.9" stopColor={mixRecordingOverlayHexColors(color, "#ffffff", 0.45)} />
                  <stop offset="1" stopColor={color} stopOpacity={0} />
                </linearGradient>
                <filter id={`${gradientId}-soft`} x="-5%" y="-20%" width="110%" height="140%">
                  <feGaussianBlur stdDeviation="1.1 0.5" />
                </filter>
              </defs>
              <g filter={`url(#${gradientId}-soft)`}>
                {curtain.rays.map((ray, index) => (
                  <rect
                    key={index}
                    x={ray.x.toFixed(2)}
                    y={(ray.bottom - ray.height).toFixed(2)}
                    width={CURTAIN_RAY_WIDTH + 0.5}
                    height={ray.height.toFixed(2)}
                    fill={`url(#${gradientId})`}
                    opacity={ray.opacity.toFixed(3)}
                  />
                ))}
              </g>
            </svg>
          );
        })}
      </div>
      <svg className="roc-scene" viewBox={SCENE_BOX} preserveAspectRatio="none">
        <path
          d={FAR_RIDGE}
          fill={mixRecordingOverlayHexColors(accent, "#04070f", 0.86)}
          stroke={recordingOverlayHexToRgba(accent, 0.38)}
          strokeWidth={0.6}
          vectorEffect="non-scaling-stroke"
        />
        <path d={NEAR_RIDGE} fill="#02040a" />
      </svg>
    </div>
  );
};

/* ------------------------------- Neon rain ------------------------------- */

const CITY_BLOCKS = Array.from({ length: 19 }, (_, index) => {
  const width = 9 + scatter(index, 0.754878, 0.2) * 9;
  const height = 8 + scatter(index, 0.618034, 0.35) * 17;
  return { x: index * 12.9 - 3, width, height, tone: scatter(index, 0.381966) };
});

const CITY_WINDOWS = CITY_BLOCKS.flatMap((block, blockIndex) =>
  Array.from({ length: 9 }, (_, index) => ({
    x: block.x + 1.6 + (index % 3) * (block.width / 3.4),
    y: SCENE_HEIGHT - block.height + 2.2 + Math.floor(index / 3) * 3.4,
    lit: scatter(blockIndex * 9 + index, 0.618034, 0.07),
  })).filter((window) => window.lit > 0.56),
);

const CITY_BOKEH = [
  { x: 6, y: 34, size: 15, tint: 0 },
  { x: 19, y: 70, size: 10, tint: 1 },
  { x: 31, y: 26, size: 8, tint: 2 },
  { x: 44, y: 62, size: 13, tint: 1 },
  { x: 58, y: 30, size: 11, tint: 0 },
  { x: 71, y: 68, size: 9, tint: 2 },
  { x: 82, y: 32, size: 16, tint: 1 },
  { x: 94, y: 64, size: 12, tint: 0 },
];

const RAIN_STREAKS = Array.from({ length: 34 }, (_, index) => {
  const near = scatter(index, 0.754878, 0.3);
  const duration = 1.05 - near * 0.5;
  return {
    left: scatter(index, 0.618034, 0.05) * 108 - 2,
    length: 7 + near * 11,
    opacity: 0.22 + near * 0.5,
    duration,
    delay: scatter(index, 0.569841, 0.6) * duration,
    rest: scatter(index, 0.381966, 0.2) * 40 - 6,
    tint: index % 3,
  };
});

export const NeonRain: React.FC<CinematicLayerProps> = ({ accent, energy, transitionMs }) => {
  const second = shiftRecordingOverlayHue(accent, -140);
  const tints = [accent, second, "#ffc37a"];
  return (
    <div className="rod-layer">
      <div
        className="roc-rain__sky"
        style={{
          "--roc-low": recordingOverlayHexToRgba(accent, 0.5),
          "--roc-mid": recordingOverlayHexToRgba(shiftRecordingOverlayHue(accent, -60), 0.3),
        } as CssVariables}
      />
      <svg className="roc-scene" viewBox={SCENE_BOX} preserveAspectRatio="none">
        {CITY_BLOCKS.map((block, index) => (
          <rect
            key={index}
            x={block.x.toFixed(2)}
            y={(SCENE_HEIGHT - block.height).toFixed(2)}
            width={block.width.toFixed(2)}
            height={block.height.toFixed(2)}
            fill={mixRecordingOverlayHexColors("#0a0818", "#191334", block.tone)}
          />
        ))}
        {CITY_WINDOWS.map((window, index) => (
          <rect
            key={index}
            x={window.x.toFixed(2)}
            y={window.y.toFixed(2)}
            width={1.3}
            height={1.1}
            fill={tints[index % 3]}
            opacity={0.35 + window.lit * 0.4}
          />
        ))}
      </svg>
      <div
        className="rod-layer"
        style={{
          opacity: 0.42 + energy * 0.58,
          transition: `opacity ${transitionMs}ms ease-out`,
        }}
      >
        {CITY_BOKEH.map((light, index) => (
          <div
            key={index}
            className="roc-rain__bokeh"
            style={{
              left: `${light.x}%`,
              top: `${light.y}%`,
              width: `${light.size}px`,
              height: `${light.size}px`,
              background: `radial-gradient(circle, ${recordingOverlayHexToRgba(tints[light.tint], 0.4)} 0%, ${recordingOverlayHexToRgba(tints[light.tint], 0.3)} 58%, ${recordingOverlayHexToRgba(tints[light.tint], 0.5)} 64%, ${recordingOverlayHexToRgba(tints[light.tint], 0)} 72%)`,
            }}
          />
        ))}
        <div
          className="roc-rain__puddle"
          style={{
            background: `linear-gradient(90deg, ${recordingOverlayHexToRgba(accent, 0)} 0%, ${accent} 22%, ${second} 50%, ${accent} 78%, ${recordingOverlayHexToRgba(accent, 0)} 100%)`,
          }}
        />
      </div>
      <div className="roc-rain__fall">
        {RAIN_STREAKS.map((streak, index) => (
          <div
            key={index}
            className="roc-rain__streak"
            style={{
              left: `${streak.left.toFixed(2)}%`,
              height: `${streak.length.toFixed(1)}px`,
              opacity: streak.opacity,
              background: `linear-gradient(180deg, rgba(255,255,255,0) 0%, ${mixRecordingOverlayHexColors(tints[streak.tint === 2 ? 1 : streak.tint], "#ffffff", 0.62)} 100%)`,
              transform: `translateY(${streak.rest.toFixed(1)}px)`,
              "--rod-duration": `${streak.duration.toFixed(2)}s`,
              "--rod-delay": `${(-streak.delay).toFixed(2)}s`,
            } as CssVariables}
          />
        ))}
      </div>
    </div>
  );
};

/* -------------------------------- Kintsugi -------------------------------- */

const KINTSUGI_MAIN =
  "M -2 25 L 9 21 L 17 23.5 L 30 15 L 44 18 L 53 11.5 L 70 16 L 84 25 L 101 21.5 L 117 27 L 133 19 L 149 22 L 161 13 L 178 17 L 190 10 L 207 14.5 L 222 8.5 L 242 12";
const KINTSUGI_BRANCHES = [
  "M 30 15 L 26 8 L 31 3 L 28 -2",
  "M 53 11.5 L 61 6 L 66 -2",
  "M 44 18 L 49 26 L 45 31 L 50 38",
  "M 84 25 L 81 31 L 86 38",
  "M 101 21.5 L 106 12 L 103 6 L 109 -2",
  "M 133 19 L 138 10 L 134 4 L 139 -2",
  "M 149 22 L 156 29 L 153 38",
  "M 178 17 L 184 26 L 180 32 L 185 38",
  "M 207 14.5 L 213 23 L 224 27 L 228 38",
  "M 190 10 L 187 4 L 192 -2",
  "M 224 27 L 242 24",
];
const KINTSUGI_JOINTS: Array<[number, number, number]> = [
  [30, 15, 1.5], [53, 11.5, 1.3], [44, 18, 1.2], [84, 25, 1.5], [101, 21.5, 1.4],
  [133, 19, 1.5], [149, 22, 1.2], [178, 17, 1.5], [207, 14.5, 1.4], [190, 10, 1.2],
];
const KINTSUGI_DUST = Array.from({ length: 46 }, (_, index) => ({
  x: scatter(index, 0.618034, 0.31) * SCENE_WIDTH,
  y: scatter(index, 0.754878, 0.62) * SCENE_HEIGHT,
  r: 0.22 + scatter(index, 0.569841) * 0.42,
  opacity: 0.2 + scatter(index, 0.381966) * 0.6,
}));

export const Kintsugi: React.FC<CinematicLayerProps> = ({ accent, energy, transitionMs }) => {
  const idPrefix = useSvgIdPrefix("roc-kintsugi");
  const light = mixRecordingOverlayHexColors(accent, "#fff4cf", 0.72);
  const dark = mixRecordingOverlayHexColors(accent, "#3a1c02", 0.55);
  const seams = (width: number, stroke: string, branchShare = 0.72) => (
    <g fill="none" stroke={stroke} strokeLinejoin="round" strokeLinecap="round">
      <path d={KINTSUGI_MAIN} strokeWidth={width} vectorEffect="non-scaling-stroke" />
      <path
        d={KINTSUGI_BRANCHES.join(" ")}
        strokeWidth={width * branchShare}
        vectorEffect="non-scaling-stroke"
      />
    </g>
  );
  return (
    <div className="rod-layer">
      <div className="roc-kintsugi__lacquer" />
      <div className="roc-kintsugi__seams">
        <svg
          className="roc-scene roc-kintsugi__glow"
          viewBox={SCENE_BOX}
          preserveAspectRatio="none"
          style={{
            opacity: 0.12 + energy * 0.95,
            transition: `opacity ${transitionMs}ms ease-out`,
          }}
        >
          {seams(5, accent)}
        </svg>
        <svg className="roc-scene" viewBox={SCENE_BOX} preserveAspectRatio="none">
          <defs>
            <linearGradient id={`${idPrefix}-gold`} gradientUnits="userSpaceOnUse" x1="0" y1="0" x2="34" y2="22" spreadMethod="reflect">
              <stop offset="0" stopColor={dark} />
              <stop offset="0.35" stopColor={accent} />
              <stop offset="0.62" stopColor={light} />
              <stop offset="1" stopColor={accent} />
            </linearGradient>
          </defs>
          {KINTSUGI_DUST.map((dust, index) => (
            <circle
              key={index}
              cx={dust.x.toFixed(2)}
              cy={dust.y.toFixed(2)}
              r={dust.r.toFixed(2)}
              fill={accent}
              opacity={dust.opacity.toFixed(2)}
            />
          ))}
          <g transform="translate(0.5 0.8)">{seams(2.7, "rgba(0,0,0,0.75)")}</g>
          {seams(1.9, `url(#${idPrefix}-gold)`)}
          {KINTSUGI_JOINTS.map(([x, y, r]) => (
            <circle key={x} cx={x} cy={y} r={r} fill={`url(#${idPrefix}-gold)`} />
          ))}
          <g transform="translate(-0.2 -0.35)" opacity={0.75}>
            {seams(0.5, light)}
          </g>
          {/* A glint that runs along the main seam. */}
          <path
            className="roc-kintsugi__glint"
            d={KINTSUGI_MAIN}
            pathLength={100}
            fill="none"
            stroke="#fffbe9"
            strokeWidth={1.5}
            strokeLinecap="round"
            vectorEffect="non-scaling-stroke"
          />
        </svg>
      </div>
    </div>
  );
};

/* ------------------------------- Black hole ------------------------------- */

export const BlackHole: React.FC<CinematicLayerProps & { placement: React.CSSProperties }> = ({
  accent,
  energy,
  transitionMs,
  placement,
}) => {
  const hot = mixRecordingOverlayHexColors(shiftRecordingOverlayHue(accent, 8), "#ffffff", 0.78);
  const warm = mixRecordingOverlayHexColors(accent, "#ffffff", 0.2);
  const outer = shiftRecordingOverlayHue(accent, -18);
  // The far half of the disc goes behind the hole and the near half in front.
  const disc = (half: "far" | "near") => (
    <div className={`roc-hole__half roc-hole__half--${half}`}>
      <div className="roc-hole__flat">
        <div className="roc-hole__disc" />
        <div className="roc-hole__streaks" />
      </div>
    </div>
  );
  return (
    <div
      className="roc-hole"
      style={{
        ...placement,
        "--roc-hot": hot,
        "--roc-warm": warm,
        "--roc-warm-soft": recordingOverlayHexToRgba(warm, 0.55),
        "--roc-outer": recordingOverlayHexToRgba(outer, 0.55),
        "--roc-clear": recordingOverlayHexToRgba(outer, 0),
        "--roc-halo": recordingOverlayHexToRgba(accent, 0.5),
      } as CssVariables}
    >
      <div
        className="roc-hole__halo"
        style={{
          opacity: 0.4 + energy * 0.6,
          transition: `opacity ${transitionMs}ms ease-out`,
        }}
      />
      <div className="roc-hole__tilt">
        {disc("far")}
        <div className="roc-hole__lens" />
        <div className="roc-hole__shadow" />
        <div className="roc-hole__photon" />
        {disc("near")}
      </div>
    </div>
  );
};

/* ------------------------------- Jellyfish ------------------------------- */

const JELLY_BELL =
  "M -13 3 C -14.5 -8, -8 -14, 0 -14 C 8 -14, 14.5 -8, 13 3 C 11.4 5.2, 9.6 2.4, 7.6 4 C 5.8 5.4, 4 2.6, 2 4.2 C 0.8 5, -0.8 5, -2 4.2 C -4 2.6, -5.8 5.4, -7.6 4 C -9.6 2.4, -11.4 5.2, -13 3 Z";
const JELLY_TENTACLES = [
  "M -11 2 C -14 12, -7 18, -11 28 S -9 40, -13 47",
  "M -7.5 3 C -10 13, -3 20, -7 31 S -5 44, -8 52",
  "M -2.5 3 C -5 14, 2 22, -2 33 S 0 46, -3 55",
  "M 2.5 3 C 0 14, 7 21, 3 32 S 5 45, 2 54",
  "M 7.5 3 C 5 13, 12 19, 8 30 S 10 42, 7 50",
  "M 11 2 C 9 12, 15 17, 12 26 S 14 37, 11 45",
];
const JELLY_ARMS = [
  "M -4 2 C -8 9, -1 13, -5 20 S -2 27, -5 33",
  "M 0 2 C -3 10, 4 15, 0 23 S 3 30, 0 37",
  "M 4 2 C 1 9, 8 13, 4 20 S 7 27, 4 32",
];

const JELLIES = [
  { x: 27, y: 53, size: 1, turn: 66, hue: 0, opacity: 1, duration: 2.6, delay: 0 },
  { x: 74, y: 40, size: 0.72, turn: 48, hue: 62, opacity: 0.86, duration: 2.1, delay: 0.9 },
  { x: 93, y: 72, size: 0.4, turn: 58, hue: 24, opacity: 0.6, duration: 1.7, delay: 1.3 },
  { x: 52, y: 26, size: 0.34, turn: 52, hue: -20, opacity: 0.45, duration: 1.9, delay: 0.4 },
];

const JELLY_PLANKTON = Array.from({ length: 24 }, (_, index) => ({
  x: scatter(index, 0.618034, 0.22) * 100,
  y: scatter(index, 0.754878, 0.11) * 100,
  size: 0.8 + scatter(index, 0.569841) * 1.2,
  opacity: 0.25 + scatter(index, 0.381966) * 0.55,
  duration: 5 + scatter(index, 0.244) * 5,
  delay: scatter(index, 0.71) * 8,
}));

export const Jellyfish: React.FC<CinematicLayerProps & { driftX: number; driftY: number }> = ({
  accent,
  energy,
  transitionMs,
  driftX,
  driftY,
}) => {
  const idPrefix = useSvgIdPrefix("roc-jelly");
  return (
    <>
      <div
        className="roc-abyss"
        style={{
          "--roc-surface": recordingOverlayHexToRgba(accent, 0.3),
          "--roc-deep": recordingOverlayHexToRgba(shiftRecordingOverlayHue(accent, 45), 0.2),
        } as CssVariables}
      />
      {JELLY_PLANKTON.map((dot, index) => (
        <div
          key={index}
          className="roc-plankton"
          style={{
            left: `${dot.x.toFixed(2)}%`,
            top: `${dot.y.toFixed(2)}%`,
            width: `${dot.size.toFixed(2)}px`,
            height: `${dot.size.toFixed(2)}px`,
            opacity: dot.opacity,
            background: mixRecordingOverlayHexColors(accent, "#ffffff", 0.55),
            "--rod-duration": `${dot.duration.toFixed(1)}s`,
            "--rod-delay": `${(-dot.delay).toFixed(1)}s`,
          } as CssVariables}
        />
      ))}
      {JELLIES.map((jelly, index) => {
        const color = shiftRecordingOverlayHue(accent, jelly.hue);
        const bright = mixRecordingOverlayHexColors(color, "#ffffff", 0.7);
        const id = `${idPrefix}-${index}`;
        const motion = {
          "--rod-duration": `${jelly.duration}s`,
          "--rod-delay": `${-jelly.delay}s`,
        } as CssVariables;
        return (
          <div
            key={index}
            className="roc-jelly"
            style={{
              left: `${jelly.x}%`,
              top: `${jelly.y}%`,
              transform: `translate(${(driftX * jelly.size).toFixed(2)}px, ${(driftY * jelly.size).toFixed(2)}px) rotate(${jelly.turn}deg) scale(${(jelly.size * (0.94 + energy * 0.16)).toFixed(3)})`,
              transition: `transform ${transitionMs * 2}ms cubic-bezier(0.22, 1, 0.36, 1)`,
            }}
          >
            <div className="roc-jelly__swim" style={motion}>
              <div
                className="roc-jelly__glow"
                style={{
                  background: `radial-gradient(circle, ${recordingOverlayHexToRgba(color, 0.62)} 0%, ${recordingOverlayHexToRgba(color, 0)} 68%)`,
                  opacity: jelly.opacity * (0.3 + energy * 0.7),
                  transition: `opacity ${transitionMs}ms ease-out`,
                }}
              />
              <svg className="roc-jelly__part roc-jelly__tentacles" viewBox="-24 -20 48 80" style={{ ...motion, opacity: jelly.opacity }}>
                <defs>
                  <linearGradient id={`${id}-trail`} gradientUnits="userSpaceOnUse" x1="0" y1="2" x2="0" y2="54">
                    <stop offset="0" stopColor={bright} stopOpacity={0.9} />
                    <stop offset="1" stopColor={color} stopOpacity={0} />
                  </linearGradient>
                </defs>
                <path d={JELLY_TENTACLES.join(" ")} fill="none" stroke={`url(#${id}-trail)`} strokeWidth={0.8} strokeLinecap="round" />
              </svg>
              <svg className="roc-jelly__part roc-jelly__arms" viewBox="-24 -20 48 80" style={{ ...motion, opacity: jelly.opacity }}>
                <path d={JELLY_ARMS.join(" ")} fill="none" stroke={`url(#${id}-trail)`} strokeWidth={2.4} strokeLinecap="round" opacity={0.6} />
              </svg>
              <svg className="roc-jelly__part roc-jelly__bell" viewBox="-24 -20 48 80" style={{ ...motion, opacity: jelly.opacity }}>
                <defs>
                  <radialGradient id={`${id}-bell`} gradientUnits="userSpaceOnUse" cx="0" cy="-1" r="15">
                    <stop offset="0" stopColor={bright} stopOpacity={0.75} />
                    <stop offset="0.45" stopColor={color} stopOpacity={0.4} />
                    <stop offset="0.85" stopColor={color} stopOpacity={0.55} />
                    <stop offset="1" stopColor={bright} stopOpacity={0.9} />
                  </radialGradient>
                </defs>
                <path d={JELLY_BELL} fill={`url(#${id}-bell)`} stroke={bright} strokeWidth={0.7} />
                <path
                  d="M -9 2.5 C -8 -4, -5 -9, -2 -12 M -4.4 3 C -4 -3, -2 -9, -0.6 -12.4 M 4.4 3 C 4 -3, 2 -9, 0.6 -12.4 M 9 2.5 C 8 -4, 5 -9, 2 -12"
                  fill="none"
                  stroke={bright}
                  strokeWidth={0.45}
                  opacity={0.6}
                />
                <path d="M -9.5 -5 C -8 -9.4, -5 -11.6, -1.6 -12.2" fill="none" stroke="#ffffff" strokeWidth={1.1} strokeLinecap="round" opacity={0.8} />
              </svg>
            </div>
          </div>
        );
      })}
    </>
  );
};
