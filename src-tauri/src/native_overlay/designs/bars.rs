use super::*;

pub(super) const EMBER_BARS: Spec = Spec {
    accent: 0xff8a2a,
    base: |c, _| c.body([0x120907, 0x2b1a15], 0xffc39c, false),
    ..Spec::dark((160, 38), (62., 17.5), |c, p| c.flames(p))
};

pub(super) const DOT_MATRIX: Spec = Spec {
    accent: 0x5aa8ff,
    base: |c, _| {
        c.body([0x070a12, 0x1a2133], 0xb9d4ff, false);
        let off = c.tint(0x5d75a8);
        c.dots(|_, _| (0.8, off, 0.3));
    },
    timed: false,
    ..Spec::dark((160, 38), (77.5, 17.5), |c, p| c.dot_matrix(p))
};

pub(super) const RIBBON: Spec = Spec {
    accent: 0x3ce69a,
    base: |c, _| c.body([0x07100f, 0x1a2a29], 0xb4f5dc, false),
    ..Spec::dark((160, 38), (68., 17.5), |c, p| c.ribbon(p))
};

pub(super) const VU_METER: Spec = Spec {
    accent: 0x4fe07f,
    base: |c, _| {
        c.body([0x0c0c10, 0x26262d], 0xffffff, false);
        for i in 0..SEGMENTS {
            c.segment(i, 0.);
        }
    },
    timed: false,
    ..Spec::dark((136, 44), (51., 20.), |c, p| c.vu_meter(p))
};

/// Smooth (cubic B-spline) level at a fractional band, mirrored around band 0.
fn band(levels: &[f32; 9], u: f32) -> f32 {
    let i = u.min(7.99).floor();
    let f = u - i;
    let knot = |k: f32| levels.get(k.abs() as usize).copied().unwrap_or(0.);
    let g = 1. - f;
    (g * g * g * knot(i - 1.)
        + (3. * f * f * f - 6. * f * f + 4.) * knot(i)
        + (3. * g * g * g - 6. * g * g + 4.) * knot(i + 1.)
        + f * f * f * knot(i + 2.))
        / 6.
}

const SEGMENTS: usize = 15;
/// Radius, center height (below the pill) and half-sweep of the dial.
const DIAL: (f32, f32, f32) = (69., 58., 0.66);

impl Canvas<'_> {
    /// Flame tongues: round at the bed, swaying and pointed at the tip.
    fn flames(&mut self, p: &Painter) {
        const N: usize = 13;
        const PITCH: f32 = 9.;
        let arming = p.phase == Phase::Arming;
        let processing = p.phase == Phase::Processing;
        let [hot, amber, orange, red, light] =
            [0xfff3c4, 0xff9f28, 0xff591e, 0xff2545, 0xff5a14].map(|c| self.tint(c));
        let mut tongues = [(0f32, 0f32); N];
        for (i, tongue) in tongues.iter_mut().enumerate() {
            let n = i as f32 - 6.;
            // Neighbors flicker out of step.
            let flicker = (p.angle * 2. + n * 2.4).sin();
            *tongue = if arming {
                (7., 0.)
            } else if processing {
                let wave = n * 0.72 - p.angle;
                let crest = (0.5 + 0.5 * wave.cos()).powi(3);
                (7. + 12. * crest, -2.4 * crest * wave.sin())
            } else {
                let level = band(&p.levels, n.abs() * 1.2);
                let level = level * (1.35 - 0.35 * level) * (1. - 0.012 * n * n);
                (7. + 17. * level * (1. + 0.08 * flicker), 3.2 * level * (p.angle + n * 1.9).sin())
            };
        }
        let cx = self.w as f32 * 0.5;
        // Keep the bed steady during speech. A narrow peak can still reach the top.
        let baseline = if processing { 6. } else { 4. + 6.5 * p.energy() };
        for (height, _) in &mut tongues {
            *height = height.min(15. + baseline);
        }
        let bed = self.h as f32 * 0.5 + baseline * self.s;
        let inv = 1. / self.s;

        // Light of the fire on the glass behind it.
        if !arming {
            let span = (61. * self.s) as usize;
            let mid = self.w / 2;
            for x in mid - span..mid + span {
                let u = ((x as f32 + 0.5 - cx) * inv / PITCH + 6.).clamp(0., 11.99);
                let i = u as usize;
                let h = tongues[i].0 + (tongues[i + 1].0 - tongues[i].0) * (u - i as f32);
                let end = ((61. - (x as f32 + 0.5 - cx).abs() * inv) / 9.).clamp(0., 1.);
                let reach = (h * 0.8 + 3.) * self.s;
                let weight = end * (0.12 + 0.015 * h);
                for y in (bed - reach).max(0.) as usize..(bed + 4. * self.s) as usize {
                    let d = bed - y as f32 - 0.5;
                    let g = if d > 0. { 1. - d / reach } else { 1. + d * inv * 0.25 };
                    over(&mut self.pixels[y * self.w + x], light, weight * g * g);
                }
            }
        }

        for (i, &(height, sway)) in tongues.iter().enumerate() {
            let root = cx + (i as f32 - 6.) * PITCH * self.s;
            // While working, a bright crest travels over a bed of cooler embers.
            let hotness = if arming { 0. } else if processing { (height - 7.) / 12. } else { 1. };
            let opacity = 0.65 + 0.35 * hotness;
            let cold = 0.52 * (1. - hotness);
            let heat = 1.25 * hotness;
            let radius = 3.35f32;
            for y in (bed - height * self.s) as usize..bed.ceil() as usize {
                let coverage = (bed - y as f32).min(1.);
                let rise = (bed - y as f32 - 0.5 * coverage) * inv;
                let v = (rise / height).min(1.);
                let foot = (1. - rise / radius).max(0.);
                let half = radius * (1. - v) * (1. + 0.92 * v) * (1. - foot * foot).sqrt() * self.s;
                let x0 = root + sway * v * (2. * v - 1.) * self.s;
                let body = spectrum([amber, orange, red], v.max(cold));
                for x in (x0 - half) as usize..(x0 + half).ceil() as usize {
                    let dx = x as f32 + 0.5 - x0;
                    let cover = ((dx + 0.5).min(half) - (dx - 0.5).max(-half)).clamp(0., 1.);
                    let core = heat * (1. - dx.abs() / half.max(0.5)).max(0.) * (1. - v);
                    let color = gradient(body, hot, core);
                    over(&mut self.pixels[y * self.w + x], color, cover * coverage * opacity);
                }
            }
        }
    }

    /// Dots filling the pill silhouette. The callback returns radius, tinted color and opacity.
    fn dots(&mut self, light: impl Fn(f32, f32) -> (f32, u32, f32)) {
        for (row, col) in (-3..=3).flat_map(|row| (-14..=14).map(move |col| (row, col))) {
            let (x, y) = (col as f32 * 5., row as f32 * 5.);
            let (r, color, alpha) = light(x, y);
            let corner = (x.abs() - 56.).max(0.);
            if alpha <= 0. || corner * corner + y * y > 231. {
                continue;
            }
            let r = r * self.s + 0.5;
            let cx = self.w as f32 * 0.5 + x * self.s;
            let cy = self.h as f32 * 0.5 + y * self.s;
            for py in (cy - r) as usize..(cy + r).ceil() as usize {
                let dy = py as f32 + 0.5 - cy;
                for px in (cx - r) as usize..(cx + r).ceil() as usize {
                    let dx = px as f32 + 0.5 - cx;
                    let cover = (r - (dx * dx + dy * dy).sqrt()).clamp(0., 1.);
                    over(&mut self.pixels[py * self.w + px], color, alpha * cover);
                }
            }
        }
    }

    /// Halftone: the voice sets both size and brightness of every light.
    fn dot_matrix(&mut self, p: &Painter) {
        let colors = [0x2458e8, 0x62b4ff, 0xffffff].map(|c| self.tint(c));
        let columns: [f32; 15] = std::array::from_fn(|i| {
            let t = i as f32 / 14.;
            let level = band(&p.levels, 8. * t);
            level * (1. - 0.72 * t * t)
        });
        self.dots(|x, y| {
            let t = x / 78.;
            let v = match p.phase {
                Phase::Arming => if y == 0. { 0.48 - 0.32 * t * t } else { 0. },
                Phase::Processing => {
                    let wave = 0.5 + 0.5 * (x * 0.085 + y * 0.075 - p.angle).cos();
                    wave * wave * (1. - t * t)
                }
                _ => {
                    let level = columns[x.abs() as usize / 5];
                    let q = y * 0.2 / (0.86 + 2.95 * level);
                    (1. - q * q) * (0.68 + 0.43 * level).min(1.) * (1. - 0.45 * t * t)
                }
            };
            // Start the opacity ramp at the cutoff so dim dots fade in smoothly.
            if v <= 0.02 {
                return (0., 0, 0.);
            }
            (0.7 + 1.35 * v, spectrum(colors, v), (3.2 * (v - 0.02)).min(1.))
        });
    }

    /// Satin band that turns over in space: its visible width follows the cosine of the twist.
    fn ribbon(&mut self, p: &Painter) {
        const HALF: f32 = 67.;
        let arming = p.phase == Phase::Arming;
        let processing = p.phase == Phase::Processing;
        let front = [0x10cfc0, 0x34e58c, 0xc9f95a].map(|c| self.tint(c));
        let back = [0x07747f, 0x0b7d62, 0x2f8f3c].map(|c| self.tint(c));
        let sheen = self.tint(0xf4fff4);
        let opacity = if arming { 0.5 } else { 1. };
        let cx = self.w as f32 * 0.5;
        let cy = self.h as f32 * 0.5;
        let inv = 1. / self.s;
        let energy = p.energy();
        for col in (cx - HALF * self.s).ceil() as usize..(cx + HALF * self.s) as usize {
            let t = (col as f32 + 0.5 - cx) * inv / HALF;
            let ends = 1. - t * t;
            let (width, lift, turn, face) = if processing {
                // Unfold into one narrow band with a highlight running along it.
                let (sn, cs) = (t * 0.5 * TAU - p.angle).sin_cos();
                (2. + 4. * (0.5 + 0.5 * cs).powi(3), 4.5, sn, 1.)
            } else {
                // Mostly loudness, so the edges stay silky; the bands add local swell.
                let level = 0.5 * band(&p.levels, t.abs() * 8.) + 0.5 * energy;
                let (turn, face) = (t * 5.2 - p.angle + 0.5).sin_cos();
                (2.8 + 9.8 * level * (1.8 - 0.8 * level), 1. + 3.4 * energy, turn, face)
            };
            let center = cy + lift * ends * (t * 4.2 - p.angle).sin() * self.s;
            let half = ((width * face).powi(2) + 0.8).sqrt() * ends.powf(0.8) * self.s;
            // Blend through edge-on turns instead of switching faces in one column.
            let facing = (0.5 + 3. * face).clamp(0., 1.);
            let u = t * 0.5 + 0.5;
            let color = if facing == 1. {
                spectrum(front, u)
            } else if facing == 0. {
                spectrum(back, u)
            } else {
                gradient(spectrum(back, u), spectrum(front, u), facing)
            };
            for row in (center - half).max(0.) as usize..((center + half).ceil() as usize).min(self.h) {
                let dy = row as f32 + 0.5 - center;
                let cover = ((dy + 0.5).min(half) - (dy - 0.5).max(-half)).clamp(0., 1.);
                let v = dy / half.max(1.);
                let gloss = (1. - (v - 0.7 * turn).abs()).max(0.).powi(2);
                let shine = gloss * (0.25 + 0.3 * facing);
                over(&mut self.pixels[row * self.w + col], gradient(color, sheen, shine), cover * opacity);
            }
        }
    }

    /// One radial window of the dial. lit = 0 paints the dark lens.
    fn segment(&mut self, i: usize, lit: f32) {
        let k = i as f32 / (SEGMENTS - 1) as f32;
        let (radius, below, sweep) = DIAL;
        let (sn, cs) = ((2. * k - 1.) * sweep).sin_cos();
        let color = self.tint(if i < 9 { 0x35e07a } else if i < 12 { 0xffc72e } else { 0xff4a3a });
        let cx = self.w as f32 * 0.5 + radius * sn * self.s;
        let cy = self.h as f32 * 0.5 + (below - radius * cs) * self.s;
        let (opacity, halo) = if lit > 0. { (lit, 3. * self.s) } else { (0.28, 0.5) };
        let round = 0.9 * self.s;
        let (wide, long) = (1.12 * self.s, 3.55 * self.s);
        let reach = round + halo;
        let ex = wide * cs + long * sn.abs() + reach;
        let ey = wide * sn.abs() + long * cs + reach;
        for y in (cy - ey) as usize..(cy + ey).ceil() as usize {
            let dy = y as f32 + 0.5 - cy;
            for x in (cx - ex) as usize..(cx + ex).ceil() as usize {
                let dx = x as f32 + 0.5 - cx;
                let u = ((dx * cs + dy * sn).abs() - wide).max(0.);
                let v = ((dy * cs - dx * sn).abs() - long).max(0.);
                let d2 = u * u + v * v;
                if d2 < reach * reach {
                    let d = d2.sqrt() - round;
                    let core = (0.5 - d).clamp(0., 1.);
                    let glow = if lit > 0. { 0.24 * (1. - d.max(0.) / halo).powi(2) } else { 0. };
                    over(&mut self.pixels[y * self.w + x], color, opacity * core.max(glow));
                }
            }
        }
    }

    fn vu_meter(&mut self, p: &Painter) {
        let arming = p.phase == Phase::Arming;
        let processing = p.phase == Phase::Processing;
        let e = p.energy();
        let level = if processing { 0.5 - 0.44 * p.angle.cos() } else { (e * (1.8 - 0.8 * e)).min(1.) };
        let head = level * (SEGMENTS - 1) as f32;
        for i in 0..SEGMENTS {
            let ahead = i as f32 - head;
            let lit = if processing { (1. - ahead.abs() / 3.).max(0.).powi(2) } else { (0.6 + 0.4 * level - ahead).clamp(0., 1.) };
            if lit > 0. && !arming {
                self.segment(i, lit);
            }
        }
        // A tapered pointer pivots just above the lower rim.
        let (radius, below, sweep) = DIAL;
        let (sn, cs) = ((2. * level - 1.) * sweep).sin_cos();
        let ink = self.tint(0xfff6ea);
        let opacity = if arming { 0.45 } else { 1. };
        let cx = self.w as f32 * 0.5;
        let cy = self.h as f32 * 0.5;
        let pivot = cy + 14. * self.s;
        let dx = (radius - 6.) * sn * self.s;
        let dy = (14. - below + (radius - 6.) * cs) * self.s;
        let length = (dx * dx + dy * dy).sqrt();
        let (ux, uy) = (dx / length, dy / length);
        let pad = 1.45 * self.s + 0.5;
        let reach = pad / uy;
        let left = cx + dx.min(0.) - pad;
        let right = cx + dx.max(0.) + pad;
        for row in (pivot - dy - pad) as usize..(pivot + pad).ceil() as usize {
            let y = pivot - row as f32 - 0.5;
            let mid = cx + y * ux / uy;
            for col in (mid - reach).max(left) as usize..(mid + reach).min(right).ceil() as usize {
                let x = col as f32 + 0.5 - cx;
                let along = (x * ux + y * uy).clamp(0., length);
                let d = ((x - along * ux).powi(2) + (y - along * uy).powi(2)).sqrt();
                let width = (1.45 - 0.75 * along / length) * self.s;
                over(&mut self.pixels[row * self.w + col], ink, opacity * (0.5 + width - d).clamp(0., 1.));
            }
        }
        self.capsule((0., 14.), 3.2, 0., 0xfff6ea, opacity, false);
        self.capsule((0., 14.), 1.65, 0., 0x23232c, 1., false);
    }
}
