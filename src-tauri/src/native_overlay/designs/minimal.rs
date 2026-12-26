use super::*;

pub(super) const TINY_DOT: Spec = Spec {
    accent: 0x41ffd2,
    base: |c, phase| {
        c.body([0x061614, 0x233736], 0xbcffed, false);
        if phase == Phase::Processing {
            c.arc((0., 0.), 7.6, 1., (0., TAU), 0x63ffe1, 0.34);
            c.capsule((0., 0.), 2.3, 0., 0xb7ffdf, 0.9, true);
        }
    },
    processing: (9.5, 9.5),
    ..Spec::dark((22, 22), (10., 10.), |c, p| c.tiny_dot(p))
};

pub(super) const HAIRLINE: Spec = Spec {
    accent: 0xff9a42,
    timed: false,
    base: |c, _| {
        c.body([0x110e12, 0x322c34], 0xffeee0, false);
        c.polyline((-52., 52.), &[0., 0.], 2., [0xc1b8c5; 3], 0.22, 0.);
    },
    ..Spec::dark((120, 12), (57., 5.), |c, p| c.hairline(p))
};

pub(super) const PAPER_WAVE: Spec = Spec {
    light: true,
    accent: 0x478fea,
    base: |c, _| c.body([0xf7f5f3, 0xffffff], 0xc3bfc9, true),
    processing: (63., 12.),
    ..Spec::dark((156, 36), (63., 15.), |c, p| c.paper_wave(p))
};

pub(super) const CONSTELLATION: Spec = Spec {
    accent: 0x8dbdff,
    base: |c, _| c.body([0x0b1023, 0x202d51], 0xc4d8ff, false),
    ..Spec::dark((152, 38), (67., 18.), |c, p| c.constellation(p))
};

impl Canvas<'_> {
    fn tiny_dot(&mut self, p: &Painter) {
        if p.phase == Phase::Processing {
            let (y, x) = p.angle.sin_cos();
            self.arc((0., 0.), 7.6, 1.35, (p.angle - 1.9, 1.9), 0x44fdd2, 0.85);
            self.arc((0., 0.), 7.6, 1.1, (p.angle - 2.95, 1.2), 0x44fdd2, 0.40);
            self.capsule((7.6 * x, 7.6 * y), 1.55, 0., 0xe7fff1, 1., false);
            return;
        }
        let dim = if p.phase == Phase::Arming { 0.55 } else { 1. };
        let level = p.energy();
        let seed = 2.25 + 2.1 * level;
        let radius = 5.9 + 2.1 * level;
        // The squared harmonic below repeats after half a turn.
        let (sn, cs) = (0.5 * p.angle).sin_cos();
        let [aqua, lime, halo, light] = [0x1bd7e0, 0xcaff8d, 0x00ffbb, 0xf0ffdc].map(|c| self.tint(c));
        let c = self.w as f32 * 0.5;
        let start = (c - 10. * self.s) as usize;
        for y in start..self.h - start {
            let dy = (y as f32 + 0.5 - c) / self.s;
            for x in start..self.w - start {
                let dx = (x as f32 + 0.5 - c) / self.s;
                let r2 = dx * dx + dy * dy;
                if r2 >= 100. {
                    continue;
                }
                let r = r2.sqrt();
                let pixel = &mut self.pixels[y * self.w + x];
                let bloom = (1. - r * 0.1).powi(2);
                over(pixel, halo, bloom * (0.32 + 0.7 * level) * dim);
                if r < seed + 0.5 {
                    let t = (0.5 + (seed - r) * self.s).min(1.);
                    over(pixel, gradient(light, halo, r2 / (seed * seed) * 0.76), dim * t);
                } else {
                    // A fourth harmonic rounds the ring into a gently turning diamond.
                    let q = ((dx * dx - dy * dy) * cs + 2. * dx * dy * sn) / r2;
                    let ring = radius + (0.36 + 0.44 * level) * (2. * q * q - 1.);
                    let t = (0.5 + (0.64 - (r - ring).abs()) * self.s).clamp(0., 1.);
                    let color = gradient(aqua, lime, 0.5 + (dx - dy) * 0.044);
                    over(pixel, color, t * dim * (0.8 + 0.2 * level));
                }
            }
        }
    }

    fn hairline(&mut self, p: &Painter) {
        let dim = if p.phase == Phase::Arming { 0.55 } else { 1. };
        let level = p.energy();
        let (pos, half) = if p.phase == Phase::Processing {
            let (sn, cs) = p.angle.sin_cos();
            (-42. * cs, 9. + 11. * sn * sn)
        } else {
            (0., 6. + 46. * level * (1.35 - 0.35 * level))
        };
        let colors = [0xfff8cf, 0xffaa26, 0xff4421].map(|c| self.tint(c));
        let cx = self.w as f32 * 0.5 + pos * self.s;
        let cy = self.h as f32 * 0.5;
        let reach = (half + 5.) * self.s;
        for x in (cx - reach) as usize..(cx + reach).ceil() as usize {
            let dx = ((x as f32 + 0.5 - cx) / self.s).abs();
            let tip = dx - half;
            let flare = (1. - (tip * 0.21).powi(2)).max(0.).powi(3);
            let ink = gradient(spectrum(colors, dx / half), colors[0], flare * 0.93);
            for y in (cy - 5. * self.s) as usize..self.h.div_ceil(2) {
                let dy = (cy - y as f32 - 0.5) / self.s;
                let d = (tip.max(0.).powi(2) + dy * dy).sqrt();
                let beam = (0.5 + (1. + 0.28 * level + 0.25 * flare - d) * self.s).clamp(0., 1.);
                let bloom = (1. - d / 5.).max(0.).powi(2) * (0.39 + 0.46 * level + 0.15 * flare);
                let mut paint = |row: usize| {
                    let pixel = &mut self.pixels[row * self.w + x];
                    over(pixel, ink, (beam + (1. - beam) * bloom) * dim);
                };
                paint(y);
                if y < self.h / 2 {
                    paint(self.h - 1 - y);
                }
            }
        }
    }

    fn paper_wave(&mut self, p: &Painter) {
        let dim = if p.phase == Phase::Arming { 0.46 } else { 1. };
        let processing = p.phase == Phase::Processing;
        let energy = p.energy();
        let cy = self.h as f32 * 0.5;
        let left = self.w as f32 * 0.5 - 63. * self.s;
        let step = 1. / (126. * self.s);
        let start = (left + 0.5) as usize;
        let u0 = (start as f32 + 0.5 - left) * step;
        // Let the folds settle between words, leaving the washes open at rest.
        let turn = if processing { p.angle } else { 1.4 * (energy * 4.).min(1.) * p.angle.sin() };
        // Each wash has a leading and trailing edge a little under half a cycle apart.
        let mut layers = [
            (0xff9173, 0xe44527, 1.28, 1.92 + turn, 0.92, -0.6),
            (0xc299ff, 0x7d37c4, 1.48, -1.65 - turn, 0.95, 0.),
            (0x4ab9fc, 0x075fbf, 1.54, 0.28 - turn, 1., 0.6),
        ].map(|(fill, edge, cycles, phase, gain, lane)| {
            let (cycles, phase, gain) = if processing {
                (1., -p.angle + 1.5 * lane, lane)
            } else {
                (cycles, phase, gain)
            };
            let rot = (TAU * cycles * step).sin_cos();
            let wave = (TAU * cycles * u0 + phase).sin_cos();
            (self.tint(fill), self.tint(edge), rot, wave, gain, (0., 0.))
        });
        let reach = 0.5 + 0.62 * self.s;
        for x in start..self.w - start {
            let u = (x as f32 + 0.5 - left) * step;
            let alpha = (u.min(1. - u) * 10.).min(1.) * dim;
            let env = 1. - (2. * u - 1.).powi(2);
            let amp = if processing {
                10.
            } else {
                let band = u * 8.;
                let k = (band as usize).min(7);
                let f = band - k as f32;
                let local = p.levels[k] + (p.levels[k + 1] - p.levels[k]) * f * f * (3. - 2. * f);
                let voice = 0.6 * energy + 0.4 * local;
                4.4 + 8.5 * voice * (1.6 - 0.6 * voice)
            };
            let scale = amp * env * (0.28 + 0.72 * env) * self.s;
            let fill_weight = (alpha * 106. + 0.5) as u32;
            let edge_weight = alpha * 218.;
            for &mut (fill, edge, (sn, cs), ref mut wave, gain, ref mut prev) in &mut layers {
                let (s, c) = *wave;
                *wave = (s * cs + c * sn, c * cs - s * sn);
                let (a, b) = if processing {
                    // Keep the three washes in order during processing.
                    let offset = gain + 0.29 * s;
                    (scale * (offset - 0.17), scale * (offset + 0.17))
                } else {
                    (scale * gain * s, scale * gain * (-0.42 * s - (0.30 + 0.42 * u) * c))
                };
                let (lo, hi) = (a.min(b), a.max(b));
                // Account for slope so the outline keeps its weight on steep sections.
                let top = (1. + (prev.0 - lo).powi(2)).sqrt();
                let bottom = (1. + (prev.1 - hi).powi(2)).sqrt();
                *prev = (lo, hi);
                let y0 = (cy + lo - reach * top + 0.5) as usize;
                let y1 = (cy + hi + reach * bottom + 0.5) as usize;
                let (it, ib) = (1. / top, 1. / bottom);
                for y in y0..y1 {
                    let py = y as f32 + 0.5 - cy;
                    let d = ((py - lo) * it).min((hi - py) * ib);
                    let pixel = &mut self.pixels[y * self.w + x];
                    let (ink, weight) = if d >= reach {
                        (fill, fill_weight)
                    } else if d > reach - 1. {
                        let t = reach - d;
                        let weight = fill_weight as f32 * (1. - t) + edge_weight * t;
                        (gradient(fill, edge, t), (weight + 0.5) as u32)
                    } else {
                        (edge, ((reach + d).clamp(0., 1.) * edge_weight + 0.5) as u32)
                    };
                    *pixel = mix(*pixel, ink | 0xff000000, weight);
                }
            }
        }
    }

    fn constellation(&mut self, p: &Painter) {
        // Consecutive stars form the main path, with lighter chords across its folds.
        const STARS: [(f32, f32); 13] = [
            (-59., 2.), (-50., -7.), (-42., 8.), (-33., -2.), (-23., 5.),
            (-15., -10.), (-3., 1.), (7., 9.), (16., -5.), (28., -10.),
            (36., 7.), (47., -3.), (59., 3.),
        ];
        let dim = if p.phase == Phase::Arming { 0.54 } else { 1. };
        let energy = p.energy();
        let mut points = [(0., 0., 0.); STARS.len()];
        let processing = p.phase == Phase::Processing;
        for (i, &(x, y)) in STARS.iter().enumerate() {
            let a = i as f32 * 2.4;
            let (sn, cs) = (a + p.angle).sin_cos();
            let power = if processing {
                (0.5 + 0.5 * (p.angle - x * 0.044).cos()).powi(4)
            } else {
                let voice = 0.42 * energy + 0.58 * p.levels[i * 9 / STARS.len()];
                voice * (1.45 - 0.45 * voice)
            };
            points[i] = (x + 1.2 * cs, y * (0.4 + 0.6 * power) + 1.1 * sn, power);
        }
        let mut link = |i: usize, j: usize, opacity: f32| {
            let (x, y, a) = points[i];
            let (u, v, b) = points[j];
            let color = gradient(0x71a4ff, 0xd6e8ff, (a + b) * 0.5);
            self.starlight_link((x, y), (u, v), color, dim * opacity * (0.64 + 0.18 * (a + b)));
        };
        for i in 1..STARS.len() {
            link(i - 1, i, 0.8);
        }
        if !processing {
            for i in [0, 1, 3, 4, 6, 8, 9, 10] {
                link(i, i + 2, 0.34);
            }
        }
        for (i, &(x, y, power)) in points.iter().enumerate() {
            let anchor = !processing && matches!(i, 1 | 5 | 10);
            let color = if processing {
                gradient(0x62aaff, 0xffc66b, power)
            } else if anchor { 0xffc66b } else { 0x62aaff };
            self.glow((x, y), 3.2 + 3.2 * power, color, dim * (0.48 + 0.5 * power));
            let ink = gradient(color, 0xffffff, 0.44 + 0.5 * power);
            if processing {
                self.capsule((x, y), 1.1 + 0.6 * power, 0., ink, 0.6 + 0.4 * power, false);
                if power > 0.01 {
                    self.twinkle(x, y, 1. + 5. * power, ink, power);
                }
            } else if anchor {
                self.twinkle(x, y, 2.4 + 2.35 * power, ink, dim);
            } else {
                let r = if i % 3 == 0 { 0.94 } else { 1.2 } + 0.82 * power;
                self.capsule((x, y), r, 0., ink, dim, false);
            }
        }
    }

    fn twinkle(&mut self, x: f32, y: f32, r: f32, color: u32, opacity: f32) {
        let color = self.tint(color);
        let cx = self.w as f32 * 0.5 + x * self.s;
        let cy = self.h as f32 * 0.5 + y * self.s;
        let r = r * self.s;
        // Two vertical samples keep the side points from flickering at 1x.
        for row in (cy - r) as usize..(cy + r).ceil() as usize {
            let dy = row as f32 + 0.5 - cy;
            let width = |v: f32| r * (1. - v.abs() / r).max(0.).powi(2) * 0.77;
            let (a, b) = (width(dy - 0.25), width(dy + 0.25));
            let reach = a.max(b) + 0.5;
            for col in (cx - reach) as usize..(cx + reach).ceil() as usize {
                let dx = (col as f32 + 0.5 - cx).abs();
                let coverage = |w: f32| (w + 0.5 - dx).clamp(0., 1.).min(2. * w);
                let alpha = 0.5 * (coverage(a) + coverage(b)) * opacity;
                over(&mut self.pixels[row * self.w + col], color, alpha);
            }
        }
    }

    // Stars cover the endpoints, so a link needs just a narrow strip between their centers.
    fn starlight_link(&mut self, a: (f32, f32), b: (f32, f32), color: u32, alpha: f32) {
        let color = self.tint(color);
        let slope = (b.1 - a.1) / (b.0 - a.0);
        let span = (1. + slope * slope).sqrt();
        let inv = 1. / span;
        let reach = 0.5 + 0.55 * self.s;
        let left = self.w as f32 * 0.5 + a.0 * self.s;
        let right = self.w as f32 * 0.5 + b.0 * self.s;
        let y0 = self.h as f32 * 0.5 + a.1 * self.s;
        for x in (left + 0.5) as usize..(right + 0.5) as usize {
            let y = y0 + (x as f32 + 0.5 - left) * slope;
            for row in (y - span * reach + 0.5) as usize..(y + span * reach + 0.5) as usize {
                let d = (row as f32 + 0.5 - y).abs() * inv;
                over(&mut self.pixels[row * self.w + x], color, (reach - d).min(1.) * alpha);
            }
        }
    }
}
