use super::*;

pub(super) const AURORA: Spec = Spec {
    accent: 0x43ffbb,
    base: |c, _| c.aurora_sky(),
    ..Spec::dark((160, 38), (68., 17.), |c, p| c.aurora(p))
};

pub(super) const HEARTBEAT: Spec = Spec {
    accent: 0xff4865,
    base: |c, _| c.body([0x160c17, 0x34202d], 0xffc7cf, false),
    processing: (66., 10.),
    ..Spec::dark((144, 38), (66., 19.), |c, p| c.heartbeat(p))
};

pub(super) const PHOSPHOR: Spec = Spec {
    accent: 0x5dff77,
    base: |c, _| c.phosphor_grid(),
    processing: (67., 15.),
    ..Spec::dark((154, 38), (67., 17.), |c, p| c.phosphor(p))
};

pub(super) const HELIX: Spec = Spec {
    accent: 0x61dfff,
    base: |c, _| c.body([0x0d0b1c, 0x242340], 0xd8cdff, false),
    processing: (40., 12.),
    ..Spec::dark((136, 38), (56., 15.), |c, p| c.helix(p))
};

fn band(p: &Painter, t: f32) -> f32 {
    let v = t.clamp(0., 1.) * 8.;
    let i = (v as usize).min(7);
    let f = v - i as f32;
    p.levels[i] + (p.levels[i + 1] - p.levels[i]) * f * f * (3. - 2. * f)
}

impl Canvas<'_> {
    fn aurora_sky(&mut self) {
        self.body([0x060b1d, 0x142343], 0xa2d5ff, false);
        for (x, y, r) in [
            (-59., -6., 0.62), (-43., -12., 0.75), (-25., -9., 0.45),
            (-9., -14., 0.52), (19., -10., 0.7), (39., -13., 0.48), (58., -5., 0.62),
        ] {
            self.capsule((x, y), r, 0., 0xc3eeff, 0.8, false);
        }
    }

    fn aurora(&mut self, p: &Painter) {
        let arming = p.phase == Phase::Arming;
        let processing = p.phase == Phase::Processing;
        let energy = p.energy();
        // Let the curtain sway slowly while still closing the 1.9 s preview loop.
        let phase = if processing { p.angle } else { 0.62 * p.angle.sin() };
        let colors = [0x3dffa0, 0x2aa8ff, 0xb554ff].map(|c| self.tint(c));
        let ice = self.tint(0xe4fffb);
        let cx = self.w as f32 * 0.5;
        let cy = self.h as f32 * 0.5;
        let inv = 1. / self.s;
        let start = (cx - 68. * self.s) as usize;
        for col in start..self.w - start {
            let x = (col as f32 + 0.5 - cx) * inv;
            let u = x / 68.;
            let fade = (1. - u.powi(4)).max(0.);
            let wave = if processing { (3.4 * u - phase).cos() } else { (5.7 * u - phase).sin() };
            let fold = (11. * u + 1.9 * wave + phase).sin();
            let voice = if processing {
                0.19 + 0.81 * (0.5 + 0.5 * wave).powi(3)
            } else {
                0.54 * energy + 0.46 * band(p, u * 0.5 + 0.5)
            };
            let edge = if processing {
                2. + 5. * wave + fold
            } else {
                4. + (2.5 + 3.5 * voice) * wave + (1.5 + voice) * fold
            };
            let ray = 0.54 + 0.30 * (0.63 * x + 3.5 * fold).sin() + 0.16 * (1.37 * x - phase).sin();
            let height = (8. + 11. * voice + 6. * ray).min(edge + 17.);
            let color = spectrum(colors, 0.48 + 0.63 * u + 0.13 * wave);
            let hem = gradient(color, ice, 0.2 + 0.45 * voice);
            let light = fade * if arming { 0.28 } else { 0.62 + 0.6 * voice };
            let strength = light * (0.53 + 0.58 * ray);
            let y = cy + edge * self.s;
            let top = (y - height * self.s + 0.5) as usize;
            let seam = (y - 1.8 * self.s + 0.5) as usize;
            let bottom = (y + 3.5 * self.s + 0.5) as usize;
            let falloff = inv / height;
            let mut ramp = 1. - (y - top as f32 - 0.5) * falloff;
            let weight = 256. * strength.min(1.);
            // Only the narrow lower rim mixes in the icy highlight.
            for row in top..seam {
                let dst = &mut self.pixels[row * self.w + col];
                *dst = mix(*dst, color | 0xff000000, (weight * ramp * ramp + 0.5) as u32);
                ramp += falloff;
            }
            for row in seam..bottom {
                let d = (y - row as f32 - 0.5) * inv;
                let mist = (1. - d * (falloff * self.s)).min(1. + d / 3.5);
                let line = (1. - d.abs() * (1. / 1.8)).max(0.);
                let rgb = mix(color, hem, (256. * line) as u32);
                over(&mut self.pixels[row * self.w + col], rgb, mist * mist * strength + 0.29 * line * light);
            }
        }
    }

    fn heartbeat(&mut self, p: &Painter) {
        let arming = p.phase == Phase::Arming;
        let processing = p.phase == Phase::Processing;
        let power = p.energy();
        let h = 0.22 + 0.78 * power * (1.4 - 0.4 * power);
        // Round P and T waves on both sides of a sharp QRS spike.
        let bump = |x: f32, half: f32| (-(x / half).powi(2)).exp();
        let mut ys: [f32; 57] = std::array::from_fn(|i| {
            let x = i as f32 * 2. - 56.;
            -3.6 * bump(x + 20., 4.4) - 5. * bump(x - 21., 6.)
        });
        ys[25..=32].copy_from_slice(&[0., 3., -5.2, -13.4, -1.7, 10., 4., 0.]);
        let t = (p.angle / TAU + 0.13).fract();
        // Keep the travel time of each segment fixed as the pulse changes height.
        let lengths: [f32; 56] = std::array::from_fn(|i| {
            let dy = if processing { 0. } else { (ys[i + 1] - ys[i]) * 0.8 };
            (4. + dy * dy).sqrt()
        });
        for (i, y) in ys.iter_mut().enumerate() {
            if processing {
                let k = (i as f32 / 56. - t) * TAU;
                *y = -7.8 * (3. * k).sin() * (0.5 + 0.5 * k.cos()).powi(8);
            } else {
                *y *= h;
            }
        }
        let opacity = if arming { 0.38 } else { 0.82 + 0.18 * power };
        let colors = [0xff2856, 0xff6d6c, 0xff3459];
        self.polyline((-56., 56.), &ys, 2.2, colors, opacity, 0.14);
        if arming {
            return;
        }

        let mut dist = t * lengths.iter().sum::<f32>();
        for (i, len) in lengths.into_iter().enumerate() {
            if dist <= len {
                let f = dist / len;
                let point = (-56. + (i as f32 + f) * 2., ys[i] + f * (ys[i + 1] - ys[i]));
                let alpha = (t.min(1. - t) * 10.).min(1.);
                self.glow(point, 9.5 - 0.35 * point.1.abs(), 0xff2648, alpha * 0.94);
                self.glow(point, 5., 0xff8f8a, alpha);
                self.capsule(point, 1.9, 0., 0xfffbeb, alpha, false);
                break;
            }
            dist -= len;
        }
    }

    fn phosphor_grid(&mut self) {
        self.body([0x02130e, 0x09251b], 0x82ffab, false);
        let green = self.tint(0x44f58a);
        let inv = 1. / self.s;
        for (i, pixel) in self.pixels.iter_mut().enumerate() {
            let x = ((i % self.w) as f32 + 0.5 - self.w as f32 * 0.5).abs() * inv;
            let y = ((i / self.w) as f32 + 0.5 - self.h as f32 * 0.5).abs() * inv;
            let fade = ((72. - x).min(17. - y) * 0.23).clamp(0., 1.);
            let d = ((x + 4.) % 8. - 4.).abs().min(((y + 4.) % 8. - 4.).abs());
            let alpha = if x.min(y) < 1. { 0.27 } else { 0.14 };
            over(pixel, green, alpha * fade * (0.5 + (0.45 - d) * self.s).clamp(0., 1.));
        }
    }

    fn phosphor(&mut self, p: &Painter) {
        let processing = p.phase == Phase::Processing;
        let energy = p.energy();
        let [green, hot] = [0x27ff60, 0xceffb2].map(|c| self.tint(c));
        let cx = self.w as f32 * 0.5;
        let cy = self.h as f32 * 0.5;
        let inv = 1. / self.s;
        let start = (cx - 67. * self.s) as usize;
        for col in start..self.w - start {
            let x = (col as f32 + 0.5 - cx) * inv;
            let u = x / 67.;
            let t = 0.5 + 0.5 * u;
            let fade = (6. * (1. - u.abs())).clamp(0., 1.);
            let (y, slope, alpha) = if processing {
                let age = (p.angle / TAU - t).rem_euclid(1.);
                let (s, c) = (0.18 * x).sin_cos();
                let beam = (1. - 28. * age).max(0.);
                if beam > 0. {
                    for row in (cy - 15. * self.s) as usize..(cy + 15. * self.s).ceil() as usize {
                        let dy = (row as f32 + 0.5 - cy).abs() * inv;
                        over(&mut self.pixels[row * self.w + col], green, beam * fade * 0.44 * (1. - dy / 15.));
                    }
                }
                (6. * s, 1.08 * c, 0.19 + 0.81 * (1. - age).powi(2) + 0.45 * beam)
            } else {
                let voice = 0.42 * energy + 0.58 * band(p, t);
                let amp = (1.75 + 10. * voice) * (1. - u * u);
                let (s, c) = (0.26 * x - p.angle).sin_cos();
                let (s2, c2) = (0.49 * x + 2. * p.angle).sin_cos();
                let alpha = if p.phase == Phase::Arming { 0.32 } else { 1. };
                (amp * (0.78 * s + 0.22 * s2), amp * (0.203 * c + 0.108 * c2), alpha)
            };
            let y = cy + y * self.s;
            let normal = 1. / (1. + slope * slope).sqrt();
            let reach = (1.25 / normal + 3.) * self.s;
            let falloff = 1. / reach;
            for row in (y - reach) as usize..(y + reach).ceil() as usize {
                let dy = (row as f32 + 0.5 - y).abs();
                let d = dy * normal;
                let core = (0.5 + 1.05 * self.s - d).clamp(0., 1.);
                let glow = 0.59 * (1. - dy * falloff).max(0.).powi(2);
                let rgb = gradient(green, hot, (1. - d * inv).max(0.) * 0.75);
                over(&mut self.pixels[row * self.w + col], rgb, (core + glow * (1. - core)) * fade * alpha);
            }
        }
    }

    fn helix(&mut self, p: &Painter) {
        let processing = p.phase == Phase::Processing;
        let power = p.energy();
        let cx = self.w as f32 * 0.5;
        let cy = self.h as f32 * 0.5;
        let inv = 1. / self.s;
        let span = if processing { 40. } else { 56. };
        // At rest keep the helix still. While listening it rocks with the voice,
        // then winds continuously through the shorter span while working.
        let turn = if processing { p.angle } else { 1.25 * (power * 4.).min(1.) * p.angle.sin() };
        let twist = if processing { 6.2 } else { 4.8 };
        let rung = self.tint(0xb9c7ff);
        let start = (cx - span * self.s) as usize;
        let strands = [[0x164f9a, 0x54efff, 0xd5ffff], [0x7223ae, 0xff73be, 0xffecf4]]
            .map(|palette| palette.map(|c| self.tint(c)));
        for col in start..self.w - start {
            let x = (col as f32 + 0.5 - cx) * inv;
            let u = x / span;
            let fade = (1. - u.powi(4)).max(0.);
            let (s, c) = (u * twist - turn).sin_cos();
            let h = if processing { 7.4 } else { 5. + 4. * power + 3. * band(p, 0.5 + u * 0.5) };
            let envelope = 0.2 + 0.8 * fade;
            let dy = h * s * envelope;
            let slope = h * (twist * c * envelope - 3.2 * u.powi(3) * s) / span;
            let normal = 1. / (1. + slope * slope).sqrt();
            let alpha = if p.phase == Phase::Arming { 0.4 } else { 1. };
            if !processing {
                // Short translucent bridges inside the open parts of the spiral.
                let dx = (x - (x / 6.).round() * 6.).abs();
                let a = (0.5 + (0.62 - dx) * self.s).clamp(0., 1.);
                let length = dy.abs() * self.s;
                if a > 0. {
                    for row in (cy - length).ceil() as usize..(cy + length) as usize {
                        over(&mut self.pixels[row * self.w + col], rung, a * alpha * fade * 0.45);
                    }
                }
            }
            for sign in [-1., 1.] {
                let front = sign > 0.;
                let first = (c > 0.) == front;
                let colors = strands[usize::from(!first)];
                let depth = sign * c.abs();
                // Fades out where the strands swap sides, so the crossing has no seam.
                let shadow = if front { 0. } else { (1. - dy.abs() / 4.).max(0.) * (3. * c.abs()).min(1.) };
                let color = gradient(colors[0], colors[1], 0.59 + 0.41 * depth - 0.22 * shadow);
                let radius = (1.95 + 0.62 * depth) * fade.sqrt();
                let y = cy + (if first { dy } else { -dy }) * self.s;
                let reach = (radius * self.s + 0.5) / normal;
                for row in (y - reach) as usize..(y + reach).ceil() as usize {
                    let d = (row as f32 + 0.5 - y) * normal;
                    let a = (radius * self.s + 0.5 - d.abs()).clamp(0., 1.);
                    let shine = (1. - (d * inv + 0.65).abs() * 0.72).max(0.);
                    let rgb = gradient(color, colors[2], shine * (0.40 + 0.26 * depth));
                    over(&mut self.pixels[row * self.w + col], rgb, a * alpha * fade * (1. - 0.45 * shadow));
                }
            }
        }
    }
}
