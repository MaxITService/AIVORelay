use super::*;

pub(super) const NEON_BARS: Spec = Spec {
    timed: false,
    ..Spec::dark((160, 38), (66., 19.), |c, p| c.bars(p))
};

pub(super) const FLOW_WAVE: Spec = Spec {
    accent: 0x9fe5e0,
    ..Spec::dark((160, 38), (67., 16.), |c, p| c.wave(p))
};

pub(super) const PULSE_ORB: Spec = Spec {
    accent: 0xe2bbf5,
    base: |c, phase| {
        c.glass(false, true);
        if phase == Phase::Processing {
            c.orb(phase, 0., 0., true);
        }
    },
    processing: (20., 20.),
    ..Spec::dark((46, 46), (23., 23.), |c, p| c.orb(p.phase, p.energy(), p.angle, false))
};

pub(super) const LIGHT_INK: Spec = Spec {
    light: true,
    timed: false,
    accent: 0x656c80,
    base: |c, phase| {
        c.glass(true, false);
        if phase == Phase::Processing {
            for side in [-1., 1.] {
                c.capsule((side * 22., 0.), 1.5, 0., INK, 0.33, false);
                c.capsule((side * 33., 0.), 1.2, 0., INK, 0.19, false);
            }
        }
    },
    processing: (16., 6.),
    ..Spec::dark((158, 36), (66., 14.), |c, p| c.light_ink(p))
};

const INK: u32 = 0x191f30;

impl Canvas<'_> {
    fn light_ink(&mut self, p: &Painter) {
        if p.phase == Phase::Processing {
            // Ink gathers into an ellipsis, with a soft trail on either side.
            for i in -1..=1 {
                let x = i as f32;
                let pulse = (0.5 + 0.5 * (p.angle - 1.3 * x).cos()).powi(2);
                self.capsule((11. * x, 1. - 2.5 * pulse), 2.1 + pulse, 0., INK, 0.6 + 0.4 * pulse, false);
            }
            return;
        }

        let arming = p.phase == Phase::Arming;
        let dot = if arming { 0x999fad } else { 0xf23748 };
        self.capsule((-57., 0.), 4. + p.energy(), 0., dot, 1., false);
        // Read the spectrum from left to right, like a line of ink on paper.
        for i in 0..=16 {
            let k = i / 2;
            let level = if i % 2 == 0 { p.levels[k] } else { (p.levels[k] + p.levels[k + 1]) * 0.5 };
            let t = (i as f32 - 8.) / 8.;
            let weight = 1. - 0.76 * t * t;
            let half = 0.55 + 10.5 * weight * level;
            let alpha = if arming { 0.42 } else { 0.6 + 0.4 * weight };
            self.capsule((10. + 6. * (i as f32 - 8.), 0.), 1.25, half, INK, alpha, false);
        }
    }

    fn bars(&mut self, p: &Painter) {
        let arming = p.phase == Phase::Arming;
        let processing = p.phase == Phase::Processing;
        let count = 8i32;
        for i in -count..=count {
            let t = i as f32 / count as f32;
            let color = spectrum([0xff4d8d, 0xa868ff, 0x4fe9ff], t * 0.5 + 0.5);
            let (half, alpha, color) = if arming {
                (0., 0.4, color)
            } else if processing {
                let dx = (t + 1.6 - 3.2 * (p.angle / TAU)).abs();
                let sweep = (1. - dx * 1.75).max(0.).powi(2);
                (0.8 + 4.8 * sweep, 0.48 + 0.52 * sweep, gradient(color, 0xffffff, sweep * 0.7))
            } else {
                let strength = p.levels[i.unsigned_abs() as usize] * (1. - 0.88 * t.abs() * t.abs().sqrt());
                (0.55 + 10.2 * strength, 1., color)
            };
            self.capsule((i as f32 * 7., 0.), 1.95, half, color, alpha, !arming);
        }
    }

    fn wave(&mut self, p: &Painter) {
        let processing = p.phase == Phase::Processing;
        let arming = p.phase == Phase::Arming;
        let energy = p.energy();
        const N: usize = 72;
        let heights: [f32; N + 1] = std::array::from_fn(|j| {
            let t = 2. * j as f32 / N as f32 - 1.;
            let height = if processing {
                // Opposing waves open and close around a traveling crest.
                6. + 5. * (0.5 + 0.5 * (t * 0.5 * TAU - p.angle).cos()).powi(2)
            } else {
                let band = (t + 1.) * 4.;
                let k = (band as usize).min(7);
                let f = band - k as f32;
                let local = p.levels[k] + (p.levels[k + 1] - p.levels[k]) * f * f * (3. - 2. * f);
                (4.8 * energy + 7.6 * local) * (1.6 - 0.6 * energy)
            };
            height * (1. - t * t).powi(2)
        });
        let layers: &[(f32, f32, f32)] = if processing {
            &[(0.92, TAU * 0.5, 0.77), (1., 0., 1.)]
        } else {
            &[(0.58, 1.65, 0.38), (0.82, -1.28, 0.58), (1., 0., 1.)]
        };
        // Keep a shallow, stationary wave between words. Only the voice-driven part moves.
        let rest = if processing { 0. } else { 2.7 * (1. - 3. * energy).max(0.) };
        for &(gain, shift, alpha) in layers {
            let mut ys = [0.; N + 1];
            let bend = if gain == 1. { 4. * rest } else { -4. * rest };
            let step = TAU * if processing { 1.6 } else { 2.15 } / N as f32;
            let (sn, cs) = step.sin_cos();
            let (mut a, mut b) = (shift - p.angle + 0.6).sin_cos();
            for (j, (y, height)) in ys.iter_mut().zip(heights).enumerate() {
                let t = 2. * j as f32 / N as f32 - 1.;
                let idle = bend * t * (1. - t * t).powi(3);
                *y = gain * (a * height + idle);
                (a, b) = (a * cs + b * sn, b * cs - a * sn);
            }

            let width = if gain == 1. { 2.24 } else { 1.56 };
            let opacity = alpha * if arming { 0.38 } else { 1. };
            self.polyline((-63., 63.), &ys, width, [0x46fcd3, 0x51baff, 0xbc76ff], opacity, 1. / 9.);
        }
    }

    fn orb(&mut self, phase: Phase, power: f32, angle: f32, cache_core: bool) {
        let processing = phase == Phase::Processing;
        let arming = phase == Phase::Arming;
        let radius = if arming { 7. } else if processing { 10. } else { 9. + 6. * power };
        let inv_radius = 1. / radius;
        let inv_halo = 1. / (22. - radius);
        let ring = 17.5 + 2. * power;
        let (sn, cs) = angle.sin_cos();
        let opacity = if arming { 0.46 } else { 1. };
        let c = self.w as f32 * 0.5;
        let inv = 1. / self.s;
        // During processing only the rotating arc needs repainting.
        let ring_only = processing && !cache_core;
        let ring_band = (ring - 1.5).powi(2)..=(ring + 1.5).powi(2);
        let start = (c - 22. * self.s) as usize;
        let [aura, deep, lilac, violet, peach, head_color] =
            [0xad4af3, 0x7326df, 0xe9baff, 0x9d6aff, 0xffb5c6, 0xfff1de].map(|c| self.tint(c));
        let core = [0xffefd4, 0xff846b, 0xfe409a].map(|c| self.tint(c));
        for y in start..self.h - start {
            let dy = (y as f32 + 0.5 - c) * inv;
            for x in start..self.w - start {
                let dx = (x as f32 + 0.5 - c) * inv;
                let r2 = dx * dx + dy * dy;
                if r2 > 22. * 22. || (ring_only && !ring_band.contains(&r2)) {
                    continue;
                }
                let r = r2.sqrt();
                let pixel = &mut self.pixels[y * self.w + x];
                if !ring_only && r > radius - 1. {
                    let halo = (22. - r) * inv_halo;
                    over(pixel, aura, halo * halo * 0.49 * opacity);
                }
                if r < radius + 0.5 {
                    let u = dx * inv_radius + 0.29 - 0.13 * power * cs;
                    let v = dy * inv_radius + 0.38 - 0.13 * power * sn;
                    let light = (u * u + v * v).sqrt();
                    let warm = spectrum(core, light);
                    let edge = (r * inv_radius).powi(4);
                    let body = gradient(warm, deep, 0.48 * light.powi(2) + 0.52 * edge);
                    let color = gradient(body, lilac, 0.57 * edge.powi(4));
                    over(pixel, color, (0.5 + (radius - r) * self.s).min(1.) * opacity);
                }
                let d = (r - ring).abs();
                if !cache_core && d < 1.5 {
                    // Dot and cross against the moving head give a directional
                    // falloff without evaluating an angle for every ring pixel.
                    let head = (dx * sn - dy * cs) / r;
                    let trailing = (dx * cs + dy * sn) / r;
                    let tail = if processing {
                        let f = 0.5 + 0.5 * head;
                        if trailing < 0. { f * f } else { (1. - 12. * trailing).max(0.) * f }
                    } else {
                        0.
                    };
                    let color = gradient(gradient(violet, peach, 0.5 - 0.42 * dy / r), head_color, tail);
                    let coverage = (0.5 + (0.54 + 0.38 * tail - d) * self.s).clamp(0., 1.);
                    over(pixel, color, coverage * (0.44 + 0.32 * power + 0.56 * tail) * opacity);
                }
            }
        }
    }
}
