import type { PlateMode } from "./sectionFamily";

/**
 * Sand on a vibrating plate. Grains are thrown about where the plate moves and
 * come to rest along the lines where it stands still, so the drawing needs no
 * frames once it has settled.
 */
const GRID = 160;

export interface Sand {
  x: Float32Array;
  y: Float32Array;
  /** Plate movement each grain can ignore. Heavy grains settle further out. */
  rest: Float32Array;
}

export interface PlateField {
  /** Signed displacement, GRID × GRID, scaled to −1…1. */
  u: Float32Array;
}

export const createSand = (count: number): Sand => {
  const x = new Float32Array(count);
  const y = new Float32Array(count);
  const rest = new Float32Array(count);
  for (let i = 0; i < count; i++) {
    x[i] = Math.random();
    y[i] = Math.random();
    // Dense along the still lines, thinning out to a loose dusting beside them.
    rest[i] = 0.012 + 0.34 * Math.random() ** 3;
  }
  return { x, y, rest };
};

export const createField = ([n, m, sign]: PlateMode): PlateField => {
  const u = new Float32Array(GRID * GRID);
  let peak = 0;
  for (let row = 0; row < GRID; row++) {
    const y = (row / (GRID - 1)) * Math.PI;
    for (let col = 0; col < GRID; col++) {
      const x = (col / (GRID - 1)) * Math.PI;
      const value =
        Math.cos(n * x) * Math.cos(m * y) +
        sign * Math.cos(m * x) * Math.cos(n * y);
      u[row * GRID + col] = value;
      peak = Math.max(peak, Math.abs(value));
    }
  }
  for (let i = 0; i < u.length; i++) u[i] /= peak;
  return { u };
};

/** Reflect a coordinate back onto the plate. */
const reflect = (value: number) =>
  value < 0 ? -value : value > 1 ? 2 - value : value;

/** Move every grain once. `energy` fades from 1 to 0 as the note dies away. */
export const stepSand = (
  { x, y, rest }: Sand,
  { u }: PlateField,
  energy: number,
) => {
  const last = GRID - 1;
  for (let i = 0; i < x.length; i++) {
    // Bilinear sample, so grains do not line up with the grid.
    const px = Math.min(x[i] * last, last - 0.001);
    const py = Math.min(y[i] * last, last - 0.001);
    const col = Math.floor(px);
    const row = Math.floor(py);
    const fx = px - col;
    const fy = py - row;
    const at = row * GRID + col;
    const top = u[at] + (u[at + 1] - u[at]) * fx;
    const bottom = u[at + GRID] + (u[at + GRID + 1] - u[at + GRID]) * fx;
    const level = top + (bottom - top) * fy;
    const force = Math.abs(level);
    if (force < rest[i]) continue;

    // Newton step towards the nearest still line, plus the bounce of the plate.
    const left = u[at] + (u[at + GRID] - u[at]) * fy;
    const right = u[at + 1] + (u[at + GRID + 1] - u[at + 1]) * fy;
    const gx = (right - left) * last;
    const gy = (bottom - top) * last;
    const slope = gx * gx + gy * gy + 6;
    const pull = 0.1;
    const bounce = 0.03 * force * energy;
    x[i] = reflect(x[i] - (pull * level * gx) / slope + (Math.random() - 0.5) * bounce);
    y[i] = reflect(y[i] - (pull * level * gy) / slope + (Math.random() - 0.5) * bounce);
  }
};

/** Throw all grains into the air, as when the plate is struck. */
export const scatterSand = ({ x, y }: Sand, reach: number) => {
  for (let i = 0; i < x.length; i++) {
    x[i] = reflect(x[i] + (Math.random() - 0.5) * reach);
    y[i] = reflect(y[i] + (Math.random() - 0.5) * reach);
  }
};

/** Kick grains away from a point given in plate coordinates. */
export const kickSand = (
  { x, y }: Sand,
  atX: number,
  atY: number,
  radius: number,
  strength: number,
) => {
  for (let i = 0; i < x.length; i++) {
    const dx = x[i] - atX;
    const dy = y[i] - atY;
    const distance = Math.hypot(dx, dy);
    if (distance > radius) continue;
    const push = (1 - distance / radius) * strength * (0.4 + Math.random());
    const angle = Math.atan2(dy, dx) + (Math.random() - 0.5) * 1.6;
    x[i] = reflect(x[i] + Math.cos(angle) * push);
    y[i] = reflect(y[i] + Math.sin(angle) * push);
  }
};
