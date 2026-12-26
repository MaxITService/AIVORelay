use super::*;

pub(super) const HALO_RING: Spec = Spec {
    accent: 0xff7468,
    timed: false,
    base: |c, _| {
        c.body([0x0d0a10, 0x33252f], 0xffc9c4, false);
        c.capsule((0., 0.), 8.2, 0., 0x070509, 0.8, false);
    },
    ..Spec::dark((50, 50), (25.5, 25.5), |c, p| c.halo_ring(p))
};

pub(super) const RIPPLE: Spec = Spec {
    accent: 0x4c9dff,
    base: |c, _| c.body([0x030f29, 0x133b71], 0x8ddcff, false),
    ..Spec::dark((112, 38), (54., 17.5), |c, p| c.ripple(p))
};

pub(super) const ECLIPSE: Spec = Spec {
    accent: 0xffb83d,
    base: |c, _| {
        c.body([0x0b0a12, 0x2a2738], 0xffe2b0, false);
        c.capsule((0., 0.), MOON, 0., 0x030306, 1., false);
    },
    processing: (21., 21.),
    ..Spec::dark((52, 52), (24.5, 24.5), |c, p| c.eclipse(p))
};

pub(super) const LIQUID_BLOB: Spec = Spec {
    accent: 0x2fe39a,
    base: |_, _| {},
    ..Spec::dark((48, 48), (29., 29.), |c, p| c.liquid_blob(p))
};

const MOON: f32 = 10.5;

/// Coverage of a shape at logical signed distance d.
#[inline(always)]
fn cover(d: f32, scale: f32) -> f32 {
    (0.5 - d * scale).clamp(0., 1.)
}

impl Canvas<'_> {
    /// Visit every pixel of a centered disk with its logical offset from the center.
    #[inline(always)]
    fn each_in_disk(&mut self, radius: f32, mut paint: impl FnMut(f32, f32, &mut u32)) {
        let (cx, cy) = (self.w as f32 * 0.5, self.h as f32 * 0.5);
        let (r, inv) = (radius * self.s, 1. / self.s);
        for row in (cy - r) as usize..((cy + r).ceil() as usize).min(self.h) {
            let dy = row as f32 + 0.5 - cy;
            let half = (r * r - dy * dy).max(0.).sqrt();
            let left = (cx - half) as usize;
            let right = ((cx + half).ceil() as usize).min(self.w);
            for (i, pixel) in self.pixels[row * self.w + left..row * self.w + right].iter_mut().enumerate() {
                paint(((left + i) as f32 + 0.5 - cx) * inv, dy * inv, pixel);
            }
        }
    }

    /// Round-ended radial stroke along the unit vector, with a soft halo.
    fn ray(&mut self, (ux, uy): (f32, f32), (from, to): (f32, f32), r: f32, color: u32, opacity: f32, halo: f32) {
        const REACH: f32 = 2.6;
        let color = self.tint(color);
        let (cx, cy, inv) = (self.w as f32 * 0.5, self.h as f32 * 0.5, 1. / self.s);
        let pad = r + REACH;
        let range = |u: f32, c: f32, n: usize| {
            let (a, b) = (u * from, u * to);
            let lo = c + (a.min(b) - pad) * self.s;
            let hi = c + (a.max(b) + pad) * self.s;
            lo.max(0.) as usize..(hi.ceil() as usize).min(n)
        };
        let cols = range(ux, cx, self.w);
        for row in range(uy, cy, self.h) {
            let y = (row as f32 + 0.5 - cy) * inv;
            for col in cols.clone() {
                let x = (col as f32 + 0.5 - cx) * inv;
                let along = (x * ux + y * uy).clamp(from, to);
                let d2 = (x - along * ux).powi(2) + (y - along * uy).powi(2);
                if d2 < pad * pad {
                    let d = d2.sqrt() - r;
                    let soft = halo * (1. - d.max(0.) / REACH).powi(2);
                    over(&mut self.pixels[row * self.w + col], color, opacity * cover(d, self.s).max(soft));
                }
            }
        }
    }

    fn halo_ring(&mut self, p: &Painter) {
        const RAYS: usize = 20;
        let energy = p.energy();
        for k in 0..RAYS {
            let angle = k as f32 * TAU / RAYS as f32;
            let (ux, uy) = angle.sin_cos();
            // 0 at the top, 1 at the bottom: both sides mirror each other.
            let m = k.min(RAYS - k) as f32 / (RAYS / 2) as f32;
            let (power, opacity) = match p.phase {
                Phase::Arming => (0.13, 0.45),
                Phase::Processing => {
                    // Use the entire circle so the crest never leaves the dial.
                    let wave = 0.5 + 0.5 * (p.angle - angle).cos();
                    (0.08 + 0.68 * wave.powi(5), 0.46 + 0.54 * wave * wave)
                }
                _ => {
                    let band = (1. - m) * 8.;
                    let i = (band as usize).min(7);
                    let level = p.levels[i] + (p.levels[i + 1] - p.levels[i]) * (band - i as f32);
                    (0.13 + 0.7 * level + 0.17 * energy, 1.)
                }
            };
            let color = spectrum([0xffc16b, 0xff6a5e, 0xf23c92], m);
            let highlight = if p.phase == Phase::Processing { 0.88 } else { 0.25 };
            let color = gradient(color, 0xffe9d2, highlight * power);
            self.ray((ux, -uy), (12.2, 12.2 + 8.4 * power), 1.05, color, opacity, 0.1 + 0.3 * power);
        }
    }

    fn ripple(&mut self, p: &Painter) {
        const N: usize = 512;
        const STEP: f32 = 56. / N as f32;
        const GAP: f32 = 14.;
        // The round pool is seen at an angle.
        const TILT: f32 = 2.15;
        let (arming, processing) = (p.phase == Phase::Arming, p.phase == Phase::Processing);
        let energy = p.energy();
        let (drop, reach, travel) = if processing {
            // Listening sends rings out, thinking draws them in.
            (4., 54., -p.angle / TAU)
        } else {
            (2.6 + 2.6 * energy, 16. + 60. * energy * (1.4 - 0.4 * energy), 2. * p.angle / TAU)
        };
        let flow = if processing { 1. } else { (8. * energy).min(1.) };
        let calm = if processing { 0. } else { 0.7 * (1. - 5. * energy).max(0.) };
        let colors = [0xe4ffff, 0x58dfff, 0x5084ff].map(|c| self.tint(c));
        // The water only depends on the distance from the center.
        let mut water = [(0u32, 0f32); N];
        for (i, ring) in water.iter_mut().enumerate() {
            let r = (i as f32 + 0.5) * STEP;
            let t = (r / 54.).min(1.);
            let phase = ((r / GAP - travel).rem_euclid(1.) - 0.5) * GAP;
            // The projected crests are thinner vertically, so soften their coverage ramp.
            let crest = cover(phase.abs() - 1.5 + 0.5 * t, self.s * 0.62);
            // The glowing slope trails behind the moving crest.
            let behind = if processing { phase } else { -phase };
            let slope = if behind > 0. { 0.58 * (1. - behind / 7.).powi(2) } else { 0. };
            let fade = (1. - r / reach).max(0.);
            let born = ((r - drop * TILT - 2.) / 5.).clamp(0., 1.);
            let wave = crest.max(slope) * born * fade * (2. - fade) * flow;
            let still = calm * cover((r - 15.).abs() - 1.3, self.s * 0.62);
            *ring = (spectrum(colors, t), if arming { still } else { wave.max(still) });
        }
        let (cx, cy, inv) = (self.w as f32 * 0.5, self.h as f32 * 0.5, 1. / self.s);
        // Half length of the straight part of the pill: 10 px of padding, 19 px of end cap.
        let flat = cx * inv - 10. - 19.;
        for row in (cy - 17. * self.s) as usize..self.h.div_ceil(2) {
            let y = (cy - row as f32 - 0.5) * inv;
            let mirror_row = self.h - 1 - row;
            for col in (cx - 53. * self.s) as usize..self.w.div_ceil(2) {
                let x = (cx - col as f32 - 0.5) * inv;
                let r = (x * x + y * y * TILT * TILT).sqrt();
                let (color, light) = water[((r / STEP) as usize).min(N - 1)];
                if light < 0.004 {
                    continue;
                }
                // Rings end softly just inside the rim of the pill, and the near side is brighter.
                let end = (x - flat).max(0.);
                let light = light * ((17.5 - (end * end + y * y).sqrt()) * 0.22).clamp(0., 1.);
                let side = 0.2 * y * TILT / r;
                let mirror_col = self.w - 1 - col;
                let mut pair = |row: usize, light| {
                    let i = row * self.w;
                    over(&mut self.pixels[i + col], color, light);
                    if mirror_col != col {
                        over(&mut self.pixels[i + mirror_col], color, light);
                    }
                };
                pair(row, light * (0.8 - side));
                if mirror_row != row {
                    pair(mirror_row, light * (0.8 + side));
                }
            }
        }
        if processing {
            self.arc((0., 0.), drop, 2., (p.angle, TAU * 0.72), 0xd5ffff, 1.);
        } else {
            self.capsule((0., 0.), drop, 0., 0xffffff, if arming { 0.5 } else { 1. }, !arming);
        }
    }

    fn eclipse(&mut self, p: &Painter) {
        const SUN: f32 = 11.3;
        const LIMIT: f32 = 24.;
        const N: usize = 64;
        let recording = p.phase == Phase::Recording;
        let power = (p.energy() * 1.35).min(1.);
        let (hy, hx) = (p.angle - 0.8).sin_cos();
        let (hot, opacity) = if p.phase == Phase::Arming { (0xffc65c, 0.55) } else { (0xfff4d2, 1.) };
        let [hot, gold, ember, moon] = [hot, 0xffb02e, 0xf2401c, 0x030306].map(|c| self.tint(c));
        let light: [(u32, f32); N] = std::array::from_fn(|i| {
            let t = i as f32 / N as f32;
            (spectrum([hot, gold, ember], (t * 1.7).min(1.)), 0.92 * (1. - t).powf(1.7) * opacity)
        });
        let s = self.s;
        if !recording {
            // The sun peeks out from behind the moon as a crescent.
            self.each_in_disk(20.5, |x, y, pixel| {
                let r2 = x * x + y * y;
                if r2 < (MOON - 1.).powi(2) {
                    return;
                }
                let d = ((x - hx * 2.8).powi(2) + (y - hy * 2.8).powi(2)).sqrt() - SUN;
                let (color, glow) = light[((d.max(0.) * (N as f32 / 6.4)) as usize).min(N - 1)];
                over(pixel, color, glow.max(cover(d, s) * opacity));
                over(pixel, moon, cover(r2.sqrt() - MOON, s));
            });
            return;
        }
        let l = &p.levels;
        let [a2, a6, a10] = [(l[0] + l[1], 1.), (l[3] + l[4], -2.), (l[6] + l[7], 3.)].map(|(v, k)| {
            let (sn, cs) = (k * 0.36 * p.angle.sin()).sin_cos();
            (cs * v, sn * v)
        });
        let mul = |a: (f32, f32), b: (f32, f32)| (a.0 * b.0 - a.1 * b.1, a.0 * b.1 + a.1 * b.0);
        let dot = |a: (f32, f32), b: (f32, f32)| a.0 * b.0 + a.1 * b.1;
        let base = 3. + 10.5 * power;
        let bound = (base + 7. * power + SUN).min(LIMIT);
        // Even harmonics make the corona point-symmetric: paint opposite pixels together.
        let (cx, cy, inv) = (self.w as f32 * 0.5, self.h as f32 * 0.5, 1. / s);
        for row in (cy - bound * s) as usize..self.h.div_ceil(2) {
            let y = (row as f32 + 0.5 - cy) * inv;
            let half = (bound * bound - y * y).max(0.).sqrt() * s;
            // On an odd-sized surface, the left half also paints the right half of this row.
            let right = if row == self.h / 2 { self.w / 2 } else { (cx + half).ceil() as usize };
            for col in (cx - half) as usize..right {
                let x = (col as f32 + 0.5 - cx) * inv;
                let r2 = x * x + y * y;
                if r2 < (MOON - 1.).powi(2) || r2 > LIMIT * LIMIT {
                    continue;
                }
                let r = r2.sqrt();
                // Powers of the unit vector give the angle's multiples without atan.
                let c2 = ((x * x - y * y) / r2, 2. * x * y / r2);
                let c4 = mul(c2, c2);
                let c6 = mul(c4, c2);
                let petals = 2. * dot(c2, a2) + 2. * dot(c6, a6) + 0.9 * dot(mul(c6, c4), a10);
                let d = r - SUN;
                let t = d.max(0.) / (base + petals).max(2.5);
                let (color, glow) = light[((t * N as f32) as usize).min(N - 1)];
                let glow = (glow * ((LIMIT - r) * 0.4).min(1.)).max(cover(d, s));
                let shade = cover(r - MOON, s);
                let i = row * self.w + col;
                for i in [i, self.w * self.h - 1 - i] {
                    let pixel = &mut self.pixels[i];
                    over(pixel, color, glow);
                    if shade > 0. {
                        over(pixel, moon, shade);
                    }
                }
            }
        }
    }

    /// Metaballs: f sums w / (d² + soft) and the surface is at f = 1. The gradient of
    /// 1 / f grows evenly from the middle of a drop, so it doubles as a surface slope.
    fn liquid_blob(&mut self, p: &Painter) {
        const SHADOW: f32 = 6.;
        const N: usize = 128;
        const LANES: usize = 8;
        let l = &p.levels;
        let mut balls = [(0f32, 0f32, 0f32); 4];
        // A soft field melts the lobes into one skin; the parting drops keep their own domes.
        let (soft, bound);
        if p.phase == Phase::Processing {
            // One drop stretches, almost parts and flows back together while it turns.
            let (sn, cs) = (3. * p.slow).sin_cos();
            let split = 6. - 4. * p.angle.cos();
            balls[0] = (cs * split, sn * split, 85.);
            balls[1] = (-1.15 * cs * split, -1.15 * sn * split, 58.);
            (soft, bound) = (9., 21.5);
        } else {
            let grow = 1. + 0.95 * p.energy();
            balls[0].2 = 80. * grow;
            let bands = [(l[0] + l[1], 52.), (l[3] + l[4], 48.), (l[6] + l[7], 44.)];
            for (i, (band, weight)) in bands.into_iter().enumerate() {
                let turn = i as f32 * TAU / 3.;
                let (sn, cs) = (0.25 * p.angle.sin() + 0.6 + turn).sin_cos();
                let push = 2.5 + band * (1.6 - 0.3 * band) * (5.4 + 1.6 * (p.angle + turn).sin());
                balls[i + 1] = (cs * push, sn * push, weight * grow);
            }
            (soft, bound) = (80., 13. + 11. * p.energy().sqrt());
        }
        let steep = 2.4 * balls.iter().map(|b| b.2).sum::<f32>().sqrt();
        let dim = if p.phase == Phase::Arming { 0.5 } else { 1. };
        let dusk = self.tint(0x26343a);
        let [bounce, deep, body, light] =
            [0x6fffd4, 0x034e66, 0x03c58f, 0xb5ff89].map(|c| gradient(dusk, self.tint(c), dim));
        let glint = gradient(light, 0xffffff, 2. * dim - 0.8);
        // Colors by light, from the far rim lit by the glow below to the window reflection.
        let shades: [u32; N] = std::array::from_fn(|i| {
            let lit = 2. * i as f32 / N as f32 - 1.;
            let color = spectrum([deep, body, light], 0.39 + 0.64 * lit);
            let color = gradient(color, bounce, (-lit - 0.23) * 2.2);
            gradient(color, glint, (lit - 0.91) * 13.)
        });
        let (cx, cy, inv) = (self.w as f32 * 0.5, self.h as f32 * 0.5, 1. / self.s);
        let (s, reach) = (self.s, (bound + SHADOW).min(28.));
        for row in (cy - reach * s) as usize..((cy + reach * s).ceil() as usize).min(self.h) {
            let py = (row as f32 + 0.5 - cy) * inv;
            let half = (reach * reach - py * py).max(0.).sqrt() * s;
            let left = (cx - half) as usize;
            let right = ((cx + half).ceil() as usize).min(self.w);
            let line = &mut self.pixels[row * self.w + left..row * self.w + right];
            for (k, chunk) in line.chunks_mut(LANES).enumerate() {
                // Plain loops over lanes, so that the compiler can vectorize the field.
                let px: [f32; LANES] = std::array::from_fn(|i| ((left + k * LANES + i) as f32 + 0.5 - cx) * inv);
                let (mut f, mut gx, mut gy) = ([0f32; LANES], [0f32; LANES], [0f32; LANES]);
                for (x, y, w) in balls {
                    let dy = py - y;
                    for i in 0..LANES {
                        let dx = px[i] - x;
                        let near = 1. / (dx * dx + dy * dy + soft);
                        let q = w * near;
                        f[i] += q;
                        gx[i] += q * near * dx;
                        gy[i] += q * near * dy;
                    }
                }
                let (mut dist, mut lit, mut below) = ([0f32; LANES], [0f32; LANES], [0f32; LANES]);
                for i in 0..LANES {
                    let g = (gx[i] * gx[i] + gy[i] * gy[i] + 1e-12).sqrt();
                    dist[i] = (1. - f[i].sqrt()) * f[i] / g;
                    below[i] = gy[i] / g;
                    let m = steep / (f[i] * f[i]);
                    let slope = (1. + (g * m) * (g * m)).sqrt();
                    lit[i] = (0.54 - (0.5 * gx[i] + 0.68 * gy[i]) * m) / slope;
                }
                for (i, pixel) in chunk.iter_mut().enumerate() {
                    let d = dist[i];
                    let inside = cover(d, s);
                    if inside < 1. && d < SHADOW {
                        let shadow = 1. - d.max(0.) / SHADOW;
                        over(pixel, 0x08080c, 0.3 * shadow * shadow * (0.65 + 0.35 * below[i]));
                    }
                    if inside > 0. {
                        // A narrow refracted edge keeps the highlight legible on a white desktop.
                        let rim = (1. + d * 0.45).max(0.);
                        let light = lit[i] - 0.65 * rim * rim;
                        over(pixel, shades[(((light * 0.5 + 0.5) * N as f32) as usize).min(N - 1)], inside);
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn halo_keeps_a_bright_crest_throughout_processing() {
        let mut painter = Painter::new(Design::HaloRing, 1.);
        let (w, h) = painter.pixel_size();
        let mut pixels = vec![0; w * h];
        for _ in 0..27 {
            painter.update(50., Phase::Processing, &[]);
            painter.render(&mut pixels).unwrap();
            assert!(pixels.iter().any(|pixel| (pixel >> 16) & 255 > 200));
        }
    }

    #[test]
    fn rings_cross_the_middle_row_at_fractional_scales() {
        for (design, scale) in [(Design::Ripple, 1.5), (Design::Eclipse, 1.1)] {
            let mut painter = Painter::new(design, scale);
            painter.update(200., Phase::Recording, &[1.; 9]);
            let (w, h) = painter.pixel_size();
            assert_eq!(h % 2, 1);
            let mut pixels = vec![0; w * h];
            painter.render(&mut pixels).unwrap();
            let middle = &pixels[h / 2 * w..][..w];
            // Exclude the center dot. Both sides must have a bright ring.
            let gap = (8. * scale) as usize;
            for side in [&middle[..w / 2 - gap], &middle[w / 2 + gap..]] {
                assert!(side.iter().any(|pixel| (pixel >> 8) & 255 > 110), "{design:?}");
            }
        }
    }
}
