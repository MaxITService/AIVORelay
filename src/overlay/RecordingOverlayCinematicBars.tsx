import React from "react";
import {
  mixRecordingOverlayHexColors,
  recordingOverlayHexToRgba,
  shiftRecordingOverlayHue,
} from "./recordingOverlayAppearance";
import {
  clampUnit,
  useLivingLevels,
  usePrefersReducedMotion,
  useSmoothedLevels,
} from "./visualizerMotion";

export type RecordingOverlayCinematicBarStyle =
  | "lightning"
  | "neon_tube"
  | "ink_brush"
  | "flame"
  | "vu_meter";

export function isCinematicBarStyle(
  style: string,
): style is RecordingOverlayCinematicBarStyle {
  return (
    style === "lightning" ||
    style === "neon_tube" ||
    style === "ink_brush" ||
    style === "flame" ||
    style === "vu_meter"
  );
}

interface CinematicBarsProps {
  levels: number[];
  widthPx: number;
  heightPx: number;
  barWidthPx: number;
  accent: string;
  animated: boolean;
  softness: number;
}

function useSvgIdPrefix(name: string): string {
  return `${name}-${React.useId().replace(/[^a-zA-Z0-9_-]/g, "")}`;
}

const svgStyle: React.CSSProperties = { display: "block", overflow: "visible" };
const format = (value: number) => value.toFixed(2);

/** A repeatable pseudo-random number in 0..1 for a pair of integers. */
function hash(a: number, b: number): number {
  const value = Math.sin(a * 127.1 + b * 311.7) * 43758.5453;
  return value - Math.floor(value);
}

/** Smooth noise in -1..1 along x; the seed picks an independent curve. */
function noise(x: number, seed: number): number {
  const cell = Math.floor(x);
  const t = x - cell;
  const eased = t * t * (3 - 2 * t);
  return (hash(cell, seed) * (1 - eased) + hash(cell + 1, seed) * eased) * 2 - 1;
}

/** Level at a position 0..1 along the track, interpolated between the bands. */
function sampleLevel(levels: number[], position: number): number {
  if (levels.length === 0) {
    return 0;
  }
  const scaled = clampUnit(position) * (levels.length - 1);
  const index = Math.min(levels.length - 1, Math.floor(scaled));
  const next = Math.min(levels.length - 1, index + 1);
  return clampUnit(levels[index] + (levels[next] - levels[index]) * (scaled - index));
}

function average(levels: number[]): number {
  if (levels.length === 0) {
    return 0;
  }
  return levels.reduce((total, level) => total + clampUnit(level), 0) / levels.length;
}

function polyline(points: Array<[number, number]>): string {
  return points
    .map(([x, y], index) => `${index === 0 ? "M" : "L"} ${format(x)} ${format(y)}`)
    .join(" ");
}

/* ------------------------------- Lightning ------------------------------- */

const ARC_FRAME_MS = 50;

/**
 * An electric arc held between two electrodes. A slow curve carries the shape
 * and a jitter redrawn each frame makes it crackle. Brightness follows only the
 * smoothed voice, so the arc never strobes.
 */
const RecordingOverlayLightning: React.FC<CinematicBarsProps> = ({
  levels: rawLevels,
  widthPx,
  heightPx,
  accent,
  animated,
  softness,
}) => {
  const reducedMotion = usePrefersReducedMotion();
  const live = animated && !reducedMotion;
  const { levels, time } = useLivingLevels(rawLevels, live, 50 + softness * 70, ARC_FRAME_MS);
  const frame = live ? Math.floor((time * 1000) / ARC_FRAME_MS) : 7;
  const energy = average(levels);
  const centerY = heightPx / 2;
  const pointCount = Math.max(12, Math.round(widthPx / 5));
  const reach = centerY - 1;

  const arc = (seed: number, scale: number): Array<[number, number]> =>
    Array.from({ length: pointCount + 1 }, (_, index) => {
      const position = index / pointCount;
      const pinned = Math.pow(Math.sin(position * Math.PI), 0.45);
      const level = sampleLevel(levels, position);
      const sweep = noise(position * 5 + time * 1.7, seed) * 0.75;
      const crackle = (hash(index, frame * 13 + seed) - 0.5) * 1.25;
      const swing = (0.1 + Math.pow(level, 0.8) * 0.9) * reach * scale;
      const offset = (sweep + crackle) * swing * pinned;
      return [
        position * widthPx + (index % pointCount === 0 ? 0 : (hash(index, seed + frame) - 0.5) * 2.4),
        centerY + Math.max(-reach, Math.min(reach, offset)),
      ];
    });

  const main = arc(1, 1);
  const companion = arc(5, 0.8);

  // Side branches leave the main arc and die out after a few short segments.
  const branches = [0.24, 0.47, 0.7].map((origin, branchIndex) => {
    const wander = Math.floor(hash(branchIndex, Math.floor(frame / 3)) * 3) - 1;
    const start = Math.max(1, Math.min(pointCount - 3, Math.round(origin * pointCount) + wander));
    const level = sampleLevel(levels, start / pointCount);
    const direction = main[start][1] > centerY ? -1 : 1;
    const points: Array<[number, number]> = [main[start]];
    for (let step = 1; step <= 3; step += 1) {
      const [x, y] = points[step - 1];
      points.push([
        x + 2.5 + hash(step, frame + branchIndex * 7) * 3,
        Math.max(0.5, Math.min(heightPx - 0.5, y + direction * level * (2 + hash(step, frame * 3 + branchIndex) * 5))),
      ]);
    }
    return { path: polyline(points), opacity: clampUnit(level * 1.5 - 0.2) };
  });

  const white = mixRecordingOverlayHexColors(accent, "#ffffff", 0.88);
  const bright = mixRecordingOverlayHexColors(accent, "#ffffff", 0.35);
  const mainPath = polyline(main);
  const strength = 0.55 + energy * 0.45;

  return (
    <svg
      width={widthPx}
      height={heightPx}
      viewBox={`0 0 ${widthPx} ${heightPx}`}
      style={svgStyle}
      aria-hidden="true"
      fill="none"
      strokeLinejoin="round"
      strokeLinecap="round"
    >
      <path d={polyline(companion)} stroke={accent} strokeWidth={2.4} opacity={0.16 + energy * 0.2} />
      <path d={polyline(companion)} stroke={bright} strokeWidth={0.7} opacity={0.35 + energy * 0.35} />
      <path d={mainPath} stroke={accent} strokeWidth={8} opacity={0.12 * strength} />
      <path d={mainPath} stroke={accent} strokeWidth={4.6} opacity={0.26 * strength} />
      <path d={mainPath} stroke={bright} strokeWidth={2.2} opacity={0.75 * strength} />
      <path d={mainPath} stroke={white} strokeWidth={1} opacity={strength} />
      {branches.map((branch, index) => (
        <g key={index} opacity={branch.opacity}>
          <path d={branch.path} stroke={accent} strokeWidth={2.6} opacity={0.3} />
          <path d={branch.path} stroke={white} strokeWidth={0.7} />
        </g>
      ))}
      {[0, widthPx].map((x) => (
        <g key={x}>
          <circle cx={x} cy={centerY} r={5.5} fill={accent} opacity={0.18 * strength} />
          <circle cx={x} cy={centerY} r={3.2} fill={accent} opacity={0.45 * strength} />
          <circle cx={x} cy={centerY} r={1.7} fill={white} />
        </g>
      ))}
    </svg>
  );
};

/* ------------------------------- Neon tube ------------------------------- */

/**
 * One glass tube bent up and down through every band, the way a sign maker
 * bends neon. Each bend reaches as far as the voice in the two bands it joins.
 */
const RecordingOverlayNeonTube: React.FC<CinematicBarsProps> = ({
  levels: rawLevels,
  widthPx,
  heightPx,
  barWidthPx,
  accent,
  animated,
  softness,
}) => {
  const levels = useSmoothedLevels(rawLevels, animated, 45 + softness * 75);
  const gradientId = useSvgIdPrefix("roc-neon");
  const energy = average(levels);
  const centerY = heightPx / 2;
  const tube = Math.max(1.8, Math.min(3, barWidthPx * 0.36));
  const reach = centerY - tube / 2 - 0.5;
  const pitch = widthPx / (levels.length + 1);
  const radius = pitch / 2;

  let path = `M 0 ${format(centerY)}`;
  // The tube crosses the middle in every lane and turns between two lanes.
  const turns = Array.from({ length: levels.length }, (_, index) => {
    const level = Math.max(clampUnit(levels[index]), clampUnit(levels[index + 1] ?? 0) * 0.8);
    return 1 + Math.pow(level, 0.8) * (reach - 1);
  });
  turns.forEach((height, index) => {
    const x = pitch * (index + 0.5);
    const direction = index % 2 === 0 ? -1 : 1;
    const bend = Math.min(radius, height);
    const shoulder = centerY + direction * (height - bend);
    if (index === 0) {
      path += ` L ${format(x - radius * 0.2)} ${format(centerY)} Q ${format(x)} ${format(centerY)} ${format(x)} ${format(shoulder)}`;
    } else {
      path += ` L ${format(x)} ${format(shoulder)}`;
    }
    path += ` A ${format(radius)} ${format(bend)} 0 0 ${direction < 0 ? 1 : 0} ${format(x + pitch)} ${format(shoulder)}`;
  });
  const endX = pitch * (turns.length + 0.5);
  path += ` L ${format(endX)} ${format(centerY)} L ${format(widthPx)} ${format(centerY)}`;

  const second = shiftRecordingOverlayHue(accent, -140);
  const strength = 0.7 + energy * 0.3;
  return (
    <svg
      width={widthPx}
      height={heightPx}
      viewBox={`0 0 ${widthPx} ${heightPx}`}
      style={svgStyle}
      aria-hidden="true"
      fill="none"
      strokeLinejoin="round"
      strokeLinecap="round"
    >
      <defs>
        {[
          { key: "tube", lift: 0 },
          { key: "core", lift: 0.78 },
        ].map(({ key, lift }) => (
          <linearGradient key={key} id={`${gradientId}-${key}`} gradientUnits="userSpaceOnUse" x1={0} y1={0} x2={widthPx} y2={0}>
            <stop offset="0.12" stopColor={mixRecordingOverlayHexColors(accent, "#ffffff", lift)} />
            <stop offset="0.88" stopColor={mixRecordingOverlayHexColors(second, "#ffffff", lift)} />
          </linearGradient>
        ))}
      </defs>
      <path d={path} stroke={`url(#${gradientId}-tube)`} strokeWidth={tube + 7} opacity={0.1 * strength} />
      <path d={path} stroke={`url(#${gradientId}-tube)`} strokeWidth={tube + 3.4} opacity={0.24 * strength} />
      <path d={path} stroke={`url(#${gradientId}-tube)`} strokeWidth={tube} opacity={strength} />
      <path d={path} stroke={`url(#${gradientId}-core)`} strokeWidth={tube * 0.42} opacity={strength} />
      {/* The electrode caps where the tube enters its mounts. */}
      {[0, widthPx].map((x) => (
        <rect
          key={x}
          x={x - 1.6}
          y={centerY - tube * 0.85}
          width={3.2}
          height={tube * 1.7}
          rx={0.8}
          fill="#1b1a22"
          stroke="rgba(255,255,255,0.35)"
          strokeWidth={0.5}
        />
      ))}
    </svg>
  );
};

/* ------------------------------- Ink brush ------------------------------- */

/** Dry streaks the bristles leave; most of them open toward the end. */
const INK_BRISTLES = Array.from({ length: 15 }, (_, index) => ({
  offset: (index + 0.5) / 15,
  start: 0.12 + Math.pow(hash(index, 3), 0.7) * 0.66,
  length: 0.16 + hash(index, 5) * 0.4,
  width: 0.3 + hash(index, 4) * 0.6,
}));

const INK_SPLASHES = [
  { x: 0.05, y: 0.1, r: 0.8 },
  { x: 0.16, y: 0.95, r: 0.6 },
  { x: 0.34, y: 0.02, r: 0.55 },
  { x: 0.58, y: 0.98, r: 0.9 },
  { x: 0.74, y: 0.05, r: 1 },
  { x: 0.83, y: 0.9, r: 0.55 },
];

/**
 * A single sweep of a wet brush. The voice in each band presses the brush, so
 * the stroke swells and thins along its length, and it runs dry toward the
 * end. The accent color is the seal.
 */
const RecordingOverlayInkBrush: React.FC<CinematicBarsProps> = ({
  levels: rawLevels,
  widthPx,
  heightPx,
  accent,
  animated,
  softness,
}) => {
  const reducedMotion = usePrefersReducedMotion();
  const live = animated && !reducedMotion;
  const { levels, time } = useLivingLevels(rawLevels, live, 70 + softness * 90, 32);
  const maskId = useSvgIdPrefix("roc-ink");
  const energy = average(levels);
  const sealSize = Math.min(10, heightPx * 0.42);
  const strokeWidth = widthPx - sealSize - 5;
  const centerY = heightPx / 2;
  const steps = Math.max(60, Math.round(strokeWidth));

  const upper: Array<[number, number]> = [];
  const lower: Array<[number, number]> = [];
  for (let index = 0; index <= steps; index += 1) {
    const position = index / steps;
    const pressure = Math.pow(sampleLevel(levels, position), 0.85);
    // The brush lands round and heavy, then leaves the paper in a long tail.
    const landing = Math.sqrt(clampUnit(position / 0.05));
    const leaving = Math.pow(clampUnit((1 - position) / 0.3), 0.7);
    const shape = landing * (0.18 + leaving * 0.82);
    const drift =
      (noise(position * 3.2 - time * 0.5, 21) * 0.2 + noise(position * 8 - time * 1.1, 22) * 0.1) *
      centerY *
      (0.35 + pressure * 0.65);
    const thickness = (1.1 + pressure * (centerY - 2)) * shape;
    // The two edges fray on their own, more so where the brush is dry.
    const fray = 0.5 + position * 0.9;
    const top = thickness * (0.92 + noise(position * 17, 23) * 0.16) + noise(position * 60, 24) * fray * shape;
    const bottom = thickness * (0.92 + noise(position * 14, 25) * 0.2) + noise(position * 54, 26) * fray * shape;
    const x = position * strokeWidth;
    upper.push([x, Math.max(0, centerY + drift - Math.max(0.3, top))]);
    lower.push([x, Math.min(heightPx, centerY + drift + Math.max(0.3, bottom))]);
  }
  const brush = `${polyline(upper)} ${polyline(lower.reverse()).replace("M", "L")} Z`;
  const ink = "var(--recording-overlay-ink, #f3ede0)";
  const sealX = widthPx - sealSize;
  const sealY = centerY - sealSize / 2;
  const sealInk = mixRecordingOverlayHexColors(accent, "#ffffff", 0.88);

  return (
    <svg
      width={widthPx}
      height={heightPx}
      viewBox={`0 0 ${widthPx} ${heightPx}`}
      style={svgStyle}
      aria-hidden="true"
    >
      <defs>
        <linearGradient id={`${maskId}-fade`} x1="0" x2="1" y1="0" y2="0">
          <stop offset="0" stopColor="#fff" />
          <stop offset="0.55" stopColor="#fff" />
          <stop offset="1" stopColor="#b4b4b4" />
        </linearGradient>
        <mask id={maskId} maskUnits="userSpaceOnUse" x={-4} y={-4} width={widthPx + 8} height={heightPx + 8}>
          <rect x={-4} y={-4} width={strokeWidth + 8} height={heightPx + 8} fill={`url(#${maskId}-fade)`} />
          {INK_BRISTLES.map((bristle, index) => (
            <path
              key={index}
              d={`M ${format(strokeWidth * bristle.start)} ${format(heightPx * bristle.offset)} q ${format(strokeWidth * bristle.length * 0.5)} ${format((index % 2 === 0 ? 1 : -1) * 0.9)} ${format(strokeWidth * bristle.length)} 0`}
              stroke="#000"
              strokeWidth={bristle.width}
              strokeLinecap="round"
              fill="none"
            />
          ))}
        </mask>
      </defs>
      <path d={brush} style={{ fill: ink }} opacity={0.14} stroke="none" transform="translate(0.6 0.9)" />
      <path d={brush} style={{ fill: ink }} mask={`url(#${maskId})`} />
      {INK_SPLASHES.map((splash, index) => (
        <circle
          key={index}
          cx={format(splash.x * strokeWidth)}
          cy={format(splash.y * heightPx)}
          r={format(splash.r * (0.35 + energy * 0.9))}
          style={{ fill: ink }}
          opacity={format(clampUnit(energy * 1.6 - 0.15) * 0.8)}
        />
      ))}
      <g transform={`rotate(-4 ${format(sealX + sealSize / 2)} ${format(centerY)})`}>
        <rect x={sealX} y={sealY} width={sealSize} height={sealSize} rx={1.6} fill={accent} />
        {/* The character for "sound": a stand over a sun. */}
        <path
          d={[
            `M ${format(sealX + sealSize * 0.5)} ${format(sealY + sealSize * 0.13)} v ${format(sealSize * 0.12)}`,
            `M ${format(sealX + sealSize * 0.24)} ${format(sealY + sealSize * 0.27)} h ${format(sealSize * 0.52)}`,
            `M ${format(sealX + sealSize * 0.16)} ${format(sealY + sealSize * 0.45)} h ${format(sealSize * 0.68)}`,
            `M ${format(sealX + sealSize * 0.3)} ${format(sealY + sealSize * 0.57)} h ${format(sealSize * 0.4)} v ${format(sealSize * 0.3)} h ${format(-sealSize * 0.4)} z`,
            `M ${format(sealX + sealSize * 0.3)} ${format(sealY + sealSize * 0.72)} h ${format(sealSize * 0.4)}`,
          ].join(" ")}
          stroke={sealInk}
          strokeWidth={0.75}
          fill="none"
        />
      </g>
    </svg>
  );
};

/* --------------------------------- Flame --------------------------------- */

const FLAME_LAYERS = [
  { height: 1, width: 1, seed: 1, speed: 1 },
  { height: 0.74, width: 0.74, seed: 2, speed: 1.2 },
  { height: 0.5, width: 0.54, seed: 3, speed: 1.45 },
  { height: 0.28, width: 0.36, seed: 4, speed: 1.7 },
];
const FLAME_SPARK_COUNT = 9;

/**
 * A row of fire tongues in four nested layers, dark at the edge and nearly
 * white inside. The voice feeds the height; every tongue flickers and leans on
 * its own.
 */
const RecordingOverlayFlame: React.FC<CinematicBarsProps> = ({
  levels: rawLevels,
  widthPx,
  heightPx,
  accent,
  animated,
  softness,
}) => {
  const reducedMotion = usePrefersReducedMotion();
  const live = animated && !reducedMotion;
  const { levels, time } = useLivingLevels(rawLevels, live, 55 + softness * 85, 32);
  const idPrefix = useSvgIdPrefix("roc-flame");
  const energy = average(levels);
  const tongueCount = Math.max(6, Math.round(widthPx / 9));
  const pitch = widthPx / tongueCount;
  const colors = [
    [mixRecordingOverlayHexColors(shiftRecordingOverlayHue(accent, -16), "#000000", 0.28), shiftRecordingOverlayHue(accent, -10)],
    [accent, shiftRecordingOverlayHue(accent, 8)],
    [mixRecordingOverlayHexColors(shiftRecordingOverlayHue(accent, 20), "#ffffff", 0.1), shiftRecordingOverlayHue(accent, 16)],
    [mixRecordingOverlayHexColors(shiftRecordingOverlayHue(accent, 28), "#ffffff", 0.82), mixRecordingOverlayHexColors(shiftRecordingOverlayHue(accent, 26), "#ffffff", 0.45)],
  ];

  const layerPath = (layer: (typeof FLAME_LAYERS)[number]) =>
    Array.from({ length: tongueCount }, (_, index) => {
      const position = (index + 0.5) / tongueCount;
      const level = sampleLevel(levels, position);
      const clock = time * 3.1 * layer.speed;
      const flicker = 0.8 + noise(clock + index * 7.3, layer.seed * 31 + index) * 0.26;
      const shoulder = 0.72 + 0.28 * Math.sin(position * Math.PI);
      const height = Math.min(
        heightPx + 1,
        (heightPx * 0.24 + Math.pow(level, 0.7) * heightPx * 0.92) * flicker * layer.height * shoulder,
      );
      const half = pitch * 0.82 * layer.width;
      const lean = noise(clock * 0.8 + index * 3.7, index + 50) * Math.min(5, height * 0.24);
      const x = pitch * (index + 0.5) + noise(clock * 0.5, index + 90) * 0.8;
      const y = (share: number) => format(heightPx - height * share);
      return [
        `M ${format(x - half)} ${format(heightPx)}`,
        `C ${format(x - half * 1.12)} ${y(0.34)}, ${format(x - half * 0.1 - lean * 0.5)} ${y(0.52)}, ${format(x + lean)} ${y(1)}`,
        `C ${format(x + half * 0.28 + lean * 0.3)} ${y(0.6)}, ${format(x + half * 1.12)} ${y(0.4)}, ${format(x + half)} ${format(heightPx)}`,
        "Z",
      ].join(" ");
    }).join(" ");

  return (
    <svg
      width={widthPx}
      height={heightPx}
      viewBox={`0 0 ${widthPx} ${heightPx}`}
      style={svgStyle}
      aria-hidden="true"
    >
      <defs>
        <radialGradient id={`${idPrefix}-glow`}>
          <stop offset="0" stopColor={accent} stopOpacity={0.6} />
          <stop offset="1" stopColor={accent} stopOpacity={0} />
        </radialGradient>
        {/* The root of a flame fades, so the row has no hard floor. */}
        <linearGradient id={`${idPrefix}-root`} x1="0" y1="0" x2="0" y2="1">
          <stop offset="0.9" stopColor="#fff" />
          <stop offset="1" stopColor="#fff" stopOpacity={0.35} />
        </linearGradient>
        <mask id={`${idPrefix}-mask`} maskUnits="userSpaceOnUse" x={-8} y={-4} width={widthPx + 16} height={heightPx + 4}>
          <rect x={-8} y={-4} width={widthPx + 16} height={heightPx + 4} fill={`url(#${idPrefix}-root)`} />
        </mask>
        {colors.map(([base, tip], index) => (
          <linearGradient
            key={index}
            id={`${idPrefix}-${index}`}
            gradientUnits="userSpaceOnUse"
            x1={0}
            y1={heightPx}
            x2={0}
            y2={heightPx * (1 - FLAME_LAYERS[index].height)}
          >
            <stop offset="0" stopColor={base} />
            <stop offset="1" stopColor={tip} stopOpacity={index === 0 ? 0.85 : 0.95} />
          </linearGradient>
        ))}
      </defs>
      <ellipse
        cx={widthPx / 2}
        cy={heightPx * 0.62}
        rx={widthPx * 0.58}
        ry={heightPx * 0.5}
        fill={`url(#${idPrefix}-glow)`}
        opacity={0.35 + energy * 0.6}
      />
      <g mask={`url(#${idPrefix}-mask)`}>
        {FLAME_LAYERS.map((layer, index) => (
          <path key={index} d={layerPath(layer)} fill={`url(#${idPrefix}-${index})`} />
        ))}
      </g>
      {Array.from({ length: FLAME_SPARK_COUNT }, (_, index) => {
        const life = (time * (0.55 + hash(index, 8) * 0.5) + hash(index, 6)) % 1;
        const x = (hash(index, 7) * 0.9 + 0.05) * widthPx + noise(time * 1.4 + index * 5, index) * 4;
        return (
          <circle
            key={index}
            cx={format(x)}
            cy={format(heightPx * (0.72 - life * 0.86))}
            r={format(0.9 - life * 0.5)}
            fill={mixRecordingOverlayHexColors(shiftRecordingOverlayHue(accent, 18), "#ffffff", 0.35)}
            opacity={format(Math.sin(life * Math.PI) * clampUnit(0.15 + energy * 1.3))}
          />
        );
      })}
    </svg>
  );
};

/* -------------------------------- VU meter ------------------------------- */

const VU_SWEEP_DEG = 27;
/** Scale marks from -20 to +3 dB, placed where a real VU scale has them. */
const VU_MARKS = [
  { at: 0, major: true },
  { at: 0.17, major: false },
  { at: 0.31, major: true },
  { at: 0.43, major: false },
  { at: 0.55, major: true },
  { at: 0.65, major: false },
  { at: 0.74, major: true },
  { at: 0.87, major: false },
  { at: 1, major: true },
];
const VU_RED_FROM = 0.74;

/**
 * A stereo pair of backlit needle meters. The left needle listens to the lower
 * half of the bands and the right one to the upper half. A narrow track gets a
 * single meter.
 */
const RecordingOverlayVuMeter: React.FC<CinematicBarsProps> = ({
  levels,
  widthPx,
  heightPx,
  accent,
  animated,
  softness,
}) => {
  const idPrefix = useSvgIdPrefix("roc-vu");
  const meterCount = widthPx >= 100 ? 2 : 1;
  const gap = 5;
  const meterWidth = (widthPx - gap * (meterCount - 1)) / meterCount;
  const half = Math.ceil(levels.length / meterCount);
  const paper = mixRecordingOverlayHexColors(accent, "#fff6df", 0.72);
  const paperEdge = mixRecordingOverlayHexColors(accent, "#5a3208", 0.35);
  const print = "#2a1b0c";
  const red = "#c62f1d";
  // The pivot hides below the window, as on wide hi-fi meters.
  const pivotY = heightPx + meterWidth * 0.42;
  const scaleRadius = pivotY - heightPx * 0.42;
  const onScale = (value: number, radius: number): [number, number] => {
    const angle = ((value * 2 - 1) * VU_SWEEP_DEG * Math.PI) / 180;
    return [meterWidth / 2 + Math.sin(angle) * radius, pivotY - Math.cos(angle) * radius];
  };
  const scaleArc = (from: number, to: number) => {
    const [x1, y1] = onScale(from, scaleRadius);
    const [x2, y2] = onScale(to, scaleRadius);
    return `M ${format(x1)} ${format(y1)} A ${format(scaleRadius)} ${format(scaleRadius)} 0 0 1 ${format(x2)} ${format(y2)}`;
  };

  return (
    <svg
      width={widthPx}
      height={heightPx}
      viewBox={`0 0 ${widthPx} ${heightPx}`}
      style={svgStyle}
      aria-hidden="true"
    >
      <defs>
        <radialGradient id={`${idPrefix}-lamp`} cx="0.5" cy="1.05" r="0.95">
          <stop offset="0" stopColor={mixRecordingOverlayHexColors(paper, "#ffffff", 0.55)} />
          <stop offset="0.5" stopColor={paper} />
          <stop offset="1" stopColor={paperEdge} />
        </radialGradient>
        <linearGradient id={`${idPrefix}-glass`} x1="0" y1="0" x2="0.25" y2="1">
          <stop offset="0" stopColor="#fff" stopOpacity="0.5" />
          <stop offset="0.42" stopColor="#fff" stopOpacity="0.1" />
          <stop offset="0.43" stopColor="#fff" stopOpacity="0" />
        </linearGradient>
        <clipPath id={`${idPrefix}-window`}>
          <rect width={meterWidth} height={heightPx} rx={4} />
        </clipPath>
      </defs>
      {Array.from({ length: meterCount }, (_, meterIndex) => {
        const slice = levels.slice(meterIndex * half, (meterIndex + 1) * half);
        const loud = slice.length > 0 ? Math.max(...slice.map(clampUnit)) : 0;
        const value = clampUnit(average(slice) * 0.7 + loud * 0.45);
        const angle = (value * 2 - 1) * VU_SWEEP_DEG;
        const needleTransition = animated
          ? `transform ${Math.round(170 + softness * 170)}ms cubic-bezier(0.3, 1.25, 0.5, 1)`
          : "none";
        const needleTop = pivotY - scaleRadius - heightPx * 0.16;
        return (
          <g key={meterIndex} transform={`translate(${format(meterIndex * (meterWidth + gap))} 0)`}>
            <g clipPath={`url(#${idPrefix}-window)`}>
              <rect width={meterWidth} height={heightPx} fill={`url(#${idPrefix}-lamp)`} />
              <rect
                width={meterWidth}
                height={heightPx}
                fill="#fff3cf"
                opacity={format(value * 0.3)}
                style={{ transition: animated ? "opacity 200ms ease-out" : "none" }}
              />
              <path d={scaleArc(0, VU_RED_FROM)} stroke={print} strokeWidth={0.7} fill="none" />
              <path d={scaleArc(VU_RED_FROM, 1)} stroke={red} strokeWidth={1.7} fill="none" />
              {VU_MARKS.map((mark) => {
                const [x1, y1] = onScale(mark.at, scaleRadius);
                const [x2, y2] = onScale(mark.at, scaleRadius + heightPx * (mark.major ? 0.17 : 0.1));
                return (
                  <line
                    key={mark.at}
                    x1={format(x1)}
                    y1={format(y1)}
                    x2={format(x2)}
                    y2={format(y2)}
                    stroke={mark.at >= VU_RED_FROM ? red : print}
                    strokeWidth={mark.major ? 0.9 : 0.6}
                  />
                );
              })}
              <text
                x={meterWidth / 2}
                y={heightPx - 3}
                textAnchor="middle"
                fontSize={heightPx * 0.24}
                fontWeight={700}
                fontFamily="Georgia, 'Times New Roman', serif"
                fill={print}
                opacity={0.8}
              >
                VU
              </text>
              <g
                style={{
                  transform: `rotate(${format(angle)}deg)`,
                  transformBox: "view-box",
                  transformOrigin: `${format(meterWidth / 2)}px ${format(pivotY)}px`,
                  transition: needleTransition,
                }}
              >
                <line
                  x1={meterWidth / 2 + 1.1}
                  y1={needleTop + 1}
                  x2={meterWidth / 2 + 1.1}
                  y2={pivotY}
                  stroke="rgba(60,30,5,0.28)"
                  strokeWidth={1.3}
                />
                <line
                  x1={meterWidth / 2}
                  y1={needleTop}
                  x2={meterWidth / 2}
                  y2={pivotY}
                  stroke="#160d06"
                  strokeWidth={1}
                />
              </g>
              <rect width={meterWidth} height={heightPx} fill={`url(#${idPrefix}-glass)`} />
            </g>
            <rect
              x={0.5}
              y={0.5}
              width={meterWidth - 1}
              height={heightPx - 1}
              rx={3.6}
              fill="none"
              stroke="rgba(20,10,2,0.75)"
            />
            <rect
              x={-0.5}
              y={-0.5}
              width={meterWidth + 1}
              height={heightPx + 1}
              rx={4.5}
              fill="none"
              stroke={recordingOverlayHexToRgba(mixRecordingOverlayHexColors(accent, "#ffffff", 0.35), 0.4)}
              strokeWidth={0.7}
            />
          </g>
        );
      })}
    </svg>
  );
};

const CINEMATIC_BARS: Record<
  RecordingOverlayCinematicBarStyle,
  React.FC<CinematicBarsProps>
> = {
  lightning: RecordingOverlayLightning,
  neon_tube: RecordingOverlayNeonTube,
  ink_brush: RecordingOverlayInkBrush,
  flame: RecordingOverlayFlame,
  vu_meter: RecordingOverlayVuMeter,
};

/** Visualizers that draw one picture across the whole track instead of bars. */
export const RecordingOverlayCinematicBars: React.FC<
  CinematicBarsProps & { barStyle: RecordingOverlayCinematicBarStyle }
> = ({ barStyle, ...props }) => {
  const Bars = CINEMATIC_BARS[barStyle];
  return <Bars {...props} />;
};
