//! CPU overlays for a persistent, tightly packed top-down premultiplied BGRA DIB.
//! Update the phase first, then set any text, size the DIB with pixel_size(), and
//! render. Keep the pixels between calls, or call invalidate() on replacement.

use crate::settings::LowMemoryOverlayDesign as Design;
use std::f32::consts::TAU;

#[path = "designs/mod.rs"]
mod designs;
use designs::spec;

/// Size is the full logical body. Recording/processing are logical half-extents
/// around the center including every dynamic AA/glow pixel. Arming paints once.
/// Timed designs advance during speech. All designs stop at settled silence.
struct Spec {
    size: (u32, u32),
    light: bool,
    accent: u32,
    base: fn(&mut Canvas, Phase),
    recording: (f32, f32),
    processing: (f32, f32),
    draw: fn(&mut Canvas, &Painter),
    timed: bool,
}

impl Spec {
    /// Dark glass defaults. Override fields with struct update syntax.
    const fn dark(size: (u32, u32), extent: (f32, f32), draw: fn(&mut Canvas, &Painter)) -> Self {
        Self {
            size,
            light: false,
            accent: 0xbfc4de,
            base: |c, _| c.glass(false, false),
            recording: extent,
            processing: extent,
            draw,
            timed: true,
        }
    }

    fn metrics(&self, phase: Phase, text_width: u32) -> Metrics {
        let (w, h) = if phase.has_text() {
            (text_width.min(288) + 52, 38)
        } else {
            self.size
        };
        Metrics { w, h, pad: 10 }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Phase {
    Arming,
    Recording,
    Processing,
    Error,
    Message,
}

impl Phase {
    pub(super) fn has_text(self) -> bool {
        matches!(self, Self::Error | Self::Message)
    }
}

/// Logical body size, plus transparent padding on each side.
#[derive(Clone, Copy, Debug)]
pub struct Metrics {
    pub w: u32,
    pub h: u32,
    pub pad: u32,
}

/// text_width excludes the icon and margins. Ellipsize at 288 logical pixels.
pub fn metrics(design: Design, phase: Phase, text_width: u32) -> Metrics {
    spec(design).metrics(phase, text_width)
}

/// Physical pixels. The coverage mask has one byte per pixel, no row padding.
pub struct TextMask<'a> {
    pub w: usize,
    pub h: usize,
    pub data: &'a [u8],
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DirtyRect {
    pub x: usize,
    pub y: usize,
    pub w: usize,
    pub h: usize,
}

pub(super) fn audible_level(value: f32) -> f32 {
    if value > 0.004 { value } else { 0. }
}

pub struct Painter {
    spec: &'static Spec,
    scale: f32,
    phase: Phase,
    text_width: u32,
    tint: Option<Tint>,
    pub(super) reduced_motion: bool,
    levels: [f32; 9],
    angle: f32,
    /// Like angle, eight times slower, for drifting shapes.
    slow: f32,
    base: Vec<u32>,
    full: bool,
    dirty: bool,
}

impl Painter {
    pub fn new(design: Design, scale: f32) -> Self {
        Self {
            spec: spec(design),
            scale: scale.clamp(1.0, 12.0),
            phase: Phase::Arming,
            text_width: 0,
            tint: None,
            reduced_motion: false,
            levels: [0.; 9],
            angle: 0.,
            slow: 0.,
            base: Vec::new(),
            full: true,
            dirty: true,
        }
    }

    pub fn set_scale(&mut self, scale: f32) {
        let scale = scale.clamp(1.0, 12.0);
        if self.scale != scale {
            self.scale = scale;
            self.reset_base();
        }
    }

    /// Keep the current meter envelope and animation clocks during live edits.
    pub(super) fn restyle(&mut self, design: Design, color: Option<u32>) {
        self.spec = spec(design);
        self.set_color(color);
        self.reset_base();
    }

    /// Recolor the design around 0xRRGGBB, keeping its brightness. None restores its own colors.
    pub fn set_color(&mut self, color: Option<u32>) {
        let tint = color.map(|to| Tint::new(self.spec.accent, to));
        if self.tint != tint {
            self.tint = tint;
            self.reset_base();
        }
    }

    fn reset_base(&mut self) {
        self.base.clear();
        self.text_width = 0;
        self.invalidate();
    }

    pub fn invalidate(&mut self) {
        self.full = true;
        self.dirty = true;
    }

    pub fn pixel_size(&self) -> (usize, usize) {
        let m = self.spec.metrics(self.phase, self.text_width);
        let px = |n| ((n + 2 * m.pad) as f32 * self.scale).round() as usize;
        (px(m.w), px(m.h))
    }

    /// Call once per new Error/Message, and again after a phase or DPI change.
    pub fn set_text(&mut self, mask: TextMask<'_>) {
        if self.phase.has_text() {
            self.text_width = (mask.w as f32 / self.scale).ceil() as u32;
            self.cache(Some(mask));
            self.invalidate();
        }
    }

    /// Advance the visual state with 9â€“16 normalized frequency bands, low first.
    /// An empty slice means silence. Time is in milliseconds.
    pub fn update(&mut self, dt_ms: f32, phase: Phase, levels: &[f32]) {
        if phase != self.phase {
            self.phase = phase;
            self.levels.fill(0.);
            self.angle = 0.;
            self.slow = 0.;
            self.reset_base();
        }
        let dt = dt_ms.clamp(0., 250.);
        if dt == 0. || phase.has_text() || phase == Phase::Arming {
            return;
        }

        let processing = phase == Phase::Processing;
        if !processing {
            let attack = 1. - (-dt / 38.).exp();
            let decay = 1. - (-dt / 116.).exp();
            let mut active = false;
            for (i, v) in self.levels.iter_mut().enumerate() {
                // Preserve narrow peaks between display bands.
                let band = &levels[i * levels.len() / 9..(i + 1) * levels.len() / 9];
                let sample = band.iter().copied().fold(0., f32::max).min(1.);
                let target = audible_level(sample);
                let k = if target > *v { attack } else { decay };
                let next = *v + (target - *v) * k;
                let next = if (target - next).abs() < 0.001 { target } else { next };
                self.dirty |= next != *v;
                *v = next;
                active |= next > 0.;
            }
            if !active || !self.spec.timed {
                return;
            }
        }
        // Preserve the level meter but stop all time-driven movement.
        if self.reduced_motion {
            return;
        }
        let step = dt * TAU / if processing { 1350. } else { 1900. };
        self.angle = (self.angle + step) % TAU;
        self.slow = (self.slow + step / 8.) % TAU;
        self.dirty = true;
    }

    fn cache(&mut self, mask: Option<TextMask<'_>>) {
        let (w, h) = self.pixel_size();
        if self.base.capacity() != w * h {
            self.base = vec![0; w * h];
        } else {
            self.base.resize(w * h, 0);
        }
        let mut canvas = Canvas { pixels: &mut self.base, w, h, s: self.scale, tint: self.tint };
        if self.phase.has_text() {
            let error = self.phase == Phase::Error;
            if error {
                // Keep error pills visually distinct from warm-accent info pills
                // across every design and custom user tint.
                canvas.tint = None;
                let (colors, rim) = if self.spec.light {
                    ([0xfef0ef, 0xffffff], 0xe05246)
                } else {
                    ([0x210d11, 0x3d1920], 0xff6b63)
                };
                canvas.body(colors, rim, self.spec.light);
            } else {
                canvas.glass(self.spec.light, false);
            }
            canvas.notice(self.spec, error, mask);
        } else {
            (self.spec.base)(&mut canvas, self.phase);
        }
    }

    /// Returns physical damage bounds. A wrong-sized destination leaves damage pending.
    pub fn render(&mut self, pixels: &mut [u32]) -> Option<DirtyRect> {
        if !self.dirty {
            return None;
        }
        let (w, h) = self.pixel_size();
        if pixels.len() != w * h {
            return None;
        }
        if self.base.is_empty() {
            self.cache(None);
        }
        let s = self.scale;
        let mut rect = DirtyRect { x: 0, y: 0, w, h };
        if self.full {
            pixels.copy_from_slice(&self.base);
        } else {
            let (rx, ry) = if self.phase == Phase::Processing {
                self.spec.processing
            } else {
                self.spec.recording
            };
            let x = (w as f32 * 0.5 - rx * s).floor() as usize;
            let y = (h as f32 * 0.5 - ry * s).floor() as usize;
            rect = DirtyRect { x, y, w: w - x * 2, h: h - y * 2 };
            for row in y..h - y {
                let i = row * w + x;
                pixels[i..i + rect.w].copy_from_slice(&self.base[i..i + rect.w]);
            }
        }
        self.full = false;
        self.dirty = false;
        if !self.phase.has_text() {
            let mut canvas = Canvas { pixels, w, h, s, tint: self.tint };
            (self.spec.draw)(&mut canvas, self);
        }
        Some(rect)
    }

    fn energy(&self) -> f32 {
        self.levels.iter().sum::<f32>() / 9.
    }
}

// Pack all four channels into 16-bit lanes. Each weighted sum fits
// in one lane even after adding the half-unit for rounding.
#[inline(always)]
fn mix(a: u32, b: u32, t: u32) -> u32 {
    const MASK: u64 = 0x00ff00ff00ff00ff;
    let pack = |x: u32| (x as u64 | (x as u64) << 24) & MASK;
    let v = pack(a) * (256 - t as u64) + pack(b) * t as u64 + 0x0080008000800080;
    let lanes = (v >> 8) & MASK;
    (lanes | lanes >> 24) as u32
}

/// Composite straight RGB with normalized coverage over a premultiplied pixel.
#[inline(always)]
fn over(dst: &mut u32, rgb: u32, coverage: f32) {
    let t = (coverage * 256. + 0.5).clamp(0., 256.) as u32;
    *dst = mix(*dst, rgb | 0xff000000, t);
}

/// Interpolate two 0xRRGGBB colors with t in [0, 1].
fn gradient(a: u32, b: u32, t: f32) -> u32 {
    mix(a, b, (t.clamp(0., 1.) * 256.) as u32)
}

/// Three evenly spaced color stops with t in [0, 1].
fn spectrum(colors: [u32; 3], t: f32) -> u32 {
    if t < 0.5 {
        gradient(colors[0], colors[1], 2. * t)
    } else {
        gradient(colors[1], colors[2], 2. * t - 1.)
    }
}

/// User color: turns every hue toward it, keeping luma and a hint of the design's own hue range.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Tint {
    from: f32,
    to: f32,
    saturation: f32,
}

impl Tint {
    fn new(from: u32, to: u32) -> Self {
        let (_, _, from) = Self::split(from);
        let (rgb, chroma, to) = Self::split(to);
        let max = rgb[0].max(rgb[1]).max(rgb[2]).max(1.);
        Self { from, to, saturation: chroma / max }
    }

    /// Channels, chroma and hue in sixths of a turn.
    fn split(rgb: u32) -> ([f32; 3], f32, f32) {
        let [b, g, r, _] = rgb.to_le_bytes().map(f32::from);
        let max = r.max(g).max(b);
        let chroma = max - r.min(g).min(b);
        let hue = if chroma == 0. {
            0.
        } else if max == r {
            (g - b) / chroma
        } else if max == g {
            2. + (b - r) / chroma
        } else {
            4. + (r - g) / chroma
        };
        ([r, g, b], chroma, hue)
    }

    fn apply(self, rgb: u32) -> u32 {
        const LUMA: [f32; 3] = [0.299, 0.587, 0.114];
        let luma = |c: [f32; 3]| c[0] * LUMA[0] + c[1] * LUMA[1] + c[2] * LUMA[2];
        let (c, chroma, hue) = Self::split(rgb);
        if chroma == 0. {
            return rgb;
        }
        let offset = (hue - self.from + 9.).rem_euclid(6.) - 3.;
        let hue = self.to + offset.clamp(-1., 1.) * 0.25;
        let pure = [0., 4., 2.].map(|k| (((hue + k).rem_euclid(6.) - 3.).abs() - 1.).clamp(0., 1.));
        let (y, mid) = (luma(c), luma(pure));
        // The largest chroma that stays inside the RGB cube at this luma.
        let room = pure.iter().fold(chroma * self.saturation, |room, v| {
            let d = v - mid;
            if d > 0. { room.min((255. - y) / d) } else if d < 0. { room.min(-y / d) } else { room }
        });
        let [r, g, b] = pure.map(|v| (y + room * (v - mid) + 0.5) as u8);
        u32::from_le_bytes([b, g, r, 0])
    }
}

/// Shapes and bodies below apply the user color themselves. Pass colors through
/// tint() once, before the pixel loop, only when writing pixels directly.
struct Canvas<'a> {
    pixels: &'a mut [u32],
    w: usize,
    h: usize,
    s: f32,
    tint: Option<Tint>,
}

impl Canvas<'_> {
    #[inline(always)]
    fn tint(&self, color: u32) -> u32 {
        match self.tint {
            Some(tint) => tint.apply(color),
            None => color,
        }
    }

    /// Standard dark or paper pill, optionally with a violet rim.
    fn glass(&mut self, light: bool, orb: bool) {
        let colors = if light { [0xf1f2f6, 0xffffff] } else { [0x0b0b12, 0x292934] };
        let rim = if light { 0xbbbfc9 } else if orb { 0xc3a3ff } else { 0xffffff };
        self.body(colors, rim, light);
    }

    /// Fill the inscribed pill with bottom/top colors, inner rim, grain and shadow.
    fn body(&mut self, colors: [u32; 2], rim: u32, light: bool) {
        let colors = colors.map(|c| self.tint(c));
        let rim = self.tint(rim);
        let r = self.h as f32 * 0.5 / self.s - 10.;
        let flat = self.w.saturating_sub(self.h) as f32 * 0.5 / self.s;
        for (row, pixels) in self.pixels.chunks_exact_mut(self.w).enumerate() {
            let y = (row as f32 + 0.5 - self.h as f32 * 0.5) / self.s;
            let top = (0.5 - 0.5 * y / r).clamp(0., 1.);
            let shade = if light { top } else { top.powi(3) };
            let grain = if light { 0.09 } else { 0.06 };
            let strength = if light { 0.85 } else { 0.13 + 0.17 * top.powi(4) };
            // The straight span shares one shadow and edge profile per row.
            let profile = |dx: f32| {
                let d = (dx * dx + y * y).sqrt() - r;
                let sd = (dx * dx + (y - 2.).powi(2)).sqrt() - r;
                let mut c = 0;
                over(&mut c, 0x08091a, 0.24 * (1. - sd.max(0.) / 7.5).max(0.).powi(2));
                let edge = (0.5 - d * self.s).clamp(0., 1.);
                let border = (0.5 + (d + 1.) * self.s).clamp(0., 1.);
                (c, edge, border)
            };
            let middle = profile(0.);
            for (col, pixel) in pixels.iter_mut().enumerate() {
                let x = (col as f32 + 0.5 - self.w as f32 * 0.5) / self.s;
                let dx = x.abs() - flat;
                let (mut c, edge, border) = if dx <= 0. { middle } else { profile(dx) };
                if edge > 0. {
                    // Screen-anchored grain breaks up 8-bit shading on long flat spans.
                    let i = row * self.w + col;
                    let hash = (i as u32).wrapping_mul(0x9e3779b9);
                    let noise = (hash ^ (hash >> 13)) as u8 as f32 / 255. - 0.5;
                    let fill = gradient(colors[0], colors[1], shade + noise * grain);
                    over(&mut c, gradient(fill, rim, strength * border), edge * if light { 0.985 } else { 0.945 });
                }
                *pixel = c;
            }
        }
    }

    fn notice(&mut self, spec: &Spec, error: bool, mask: Option<TextMask<'_>>) {
        // Errors keep their warning color, whatever the user color is.
        let tint = self.tint;
        if error {
            self.tint = None;
        }
        let light = spec.light;
        let x = 30. - self.w as f32 * 0.5 / self.s;
        let ink = if light { 0x20232b } else { 0xf6f6fc };
        let accent = if error {
            if light { 0xd33922 } else { 0xff5a52 }
        } else {
            spec.accent
        };
        self.capsule((x, 0.), 7.5, 0., accent, 1., false);
        let cut = if light { 0xffffff } else if error { 0x210d11 } else { 0x191922 };
        let sign = if error { 1. } else { -1. };
        self.capsule((x, -sign * 1.45), 0.97, 1.72, cut, 1., false);
        self.capsule((x, sign * 3.05), 1.05, 0., cut, 1., false);
        self.tint = tint;
        if let Some(mask) = mask {
            let left = (45. * self.s).round() as usize;
            let width = mask.w.min((self.w - left).saturating_sub((27. * self.s).round() as usize));
            let height = mask.h.min((26. * self.s) as usize);
            for y in 0..height {
                let dst = ((self.h - height) / 2 + y) * self.w + left;
                let src = ((mask.h - height) / 2 + y) * mask.w;
                for x in 0..width {
                    over(&mut self.pixels[dst + x], ink, mask.data[src + x] as f32 / 255.);
                }
            }
        }
    }

    /// Vertical round-ended bar or disk (half = 0), optionally with a five-pixel halo.
    fn capsule(&mut self, (x, y): (f32, f32), r: f32, half: f32, color: u32, opacity: f32, glow: bool) {
        let color = self.tint(color);
        let cx = self.w as f32 * 0.5 + x * self.s;
        let cy = self.h as f32 * 0.5 + y * self.s;
        let r = r * self.s;
        let half = half * self.s;
        let extent = r + if glow { 5. * self.s } else { 0.5 };
        let weight = 256. * opacity.clamp(0., 1.);
        let falloff = 0.2 / self.s;
        let left = (cx - extent) as usize;
        let right = ((cx + extent).ceil() as usize).min(self.w);
        // Both caps have identical coverage when centered on the midline.
        let bottom = if y == 0. { self.h.div_ceil(2) } else { (cy + half + extent).ceil() as usize };
        for row in (cy - half - extent) as usize..bottom.min(self.h) {
            let dy = ((row as f32 + 0.5 - cy).abs() - half).max(0.);
            let start = row * self.w;
            for col in left..right {
                let dx = col as f32 + 0.5 - cx;
                let d = (dx * dx + dy * dy).sqrt() - r;
                let mut a = (0.5 - d).clamp(0., 1.);
                if glow {
                    a += (1. - a) * 0.29 * (1. - d * falloff).max(0.).powi(2);
                }
                let t = (a * weight + 0.5) as u32;
                if t != 0 {
                    let src = color | 0xff000000;
                    let i = start + col;
                    self.pixels[i] = mix(self.pixels[i], src, t);
                    if y == 0. && row < self.h / 2 {
                        let j = (self.h - 1 - row) * self.w + col;
                        self.pixels[j] = mix(self.pixels[j], src, t);
                    }
                }
            }
        }
    }

    /// Quadratic radial glow with zero contribution at the outer radius.
    fn glow(&mut self, (x, y): (f32, f32), radius: f32, color: u32, opacity: f32) {
        let color = self.tint(color);
        let cx = self.w as f32 * 0.5 + x * self.s;
        let cy = self.h as f32 * 0.5 + y * self.s;
        let r = radius * self.s;
        let inv = 1. / r;
        for row in (cy - r) as usize..((cy + r).ceil() as usize).min(self.h) {
            let dy = row as f32 + 0.5 - cy;
            for col in (cx - r) as usize..((cx + r).ceil() as usize).min(self.w) {
                let dx = col as f32 + 0.5 - cx;
                let d2 = dx * dx + dy * dy;
                if d2 < r * r {
                    over(&mut self.pixels[row * self.w + col], color, opacity * (1. - d2.sqrt() * inv).powi(2));
                }
            }
        }
    }

    /// Round-capped arc, (start, sweep) clockwise radians from +x. Use TAU for a ring.
    fn arc(&mut self, (x, y): (f32, f32), radius: f32, width: f32, angles: (f32, f32), color: u32, opacity: f32) {
        let color = self.tint(color);
        let cx = self.w as f32 * 0.5 + x * self.s;
        let cy = self.h as f32 * 0.5 + y * self.s;
        let r = radius * self.s;
        let reach = 0.5 * (width * self.s + 1.);
        let outer = r + reach;
        let band = (r - reach).max(0.).powi(2)..=outer * outer;
        let (start, sweep) = angles;
        if sweep <= 0. {
            return;
        }
        let (ay, ax) = start.sin_cos();
        let (by, bx) = (start + sweep).sin_cos();
        for row in (cy - outer) as usize..((cy + outer).ceil() as usize).min(self.h) {
            let dy = row as f32 + 0.5 - cy;
            for col in (cx - outer) as usize..((cx + outer).ceil() as usize).min(self.w) {
                let dx = col as f32 + 0.5 - cx;
                let d2 = dx * dx + dy * dy;
                if !band.contains(&d2) {
                    continue;
                }
                let after = ax * dy >= ay * dx;
                let before = bx * dy <= by * dx;
                let inside = if sweep > TAU * 0.5 { after || before } else { after && before };
                let d = if sweep >= TAU || inside {
                    (d2.sqrt() - r).abs()
                } else {
                    let end = |u: f32, v: f32| (dx - r * u).powi(2) + (dy - r * v).powi(2);
                    end(ax, ay).min(end(bx, by)).sqrt()
                };
                over(&mut self.pixels[row * self.w + col], color, opacity * (reach - d).clamp(0., 1.));
            }
        }
    }

    /// Euclidean stroke through evenly spaced y samples over (left, right). Fade is the end fraction.
    #[inline]
    fn polyline(&mut self, (left, right): (f32, f32), ys: &[f32], width: f32, colors: [u32; 3], opacity: f32, fade: f32) {
        if ys.len() < 2 || right <= left {
            return;
        }
        let colors = colors.map(|c| self.tint(c));
        let n = ys.len() - 1;
        let x0 = self.w as f32 * 0.5 + left * self.s;
        let span = (right - left) * self.s;
        let dx = span / n as f32;
        let reach = (width * self.s + 1.) * 0.5;
        let pad = if fade > 0. { 0. } else { reach };
        let y_at = |i: usize| self.h as f32 * 0.5 + ys[i] * self.s;
        for x in (x0 - pad) as usize..((x0 + span + pad).ceil() as usize).min(self.w) {
            let offset = x as f32 + 0.5 - x0;
            let t = offset / span;
            let color = spectrum(colors, t);
            let weight = if fade > 0. { (t.min(1. - t) / fade).clamp(0., 1.) } else { 1. };
            let alpha = opacity * weight;
            // Width and segment spacing usually limit the candidates to three.
            let fast = n >= 3 && dx >= reach;
            let distance2 = |x: f32, y: f32, from: f32, to: f32| {
                let dy = to - from;
                let v = y - from;
                let f = ((x * dx + v * dy) / (dx * dx + dy * dy)).clamp(0., 1.);
                (x - f * dx).powi(2) + (v - f * dy).powi(2)
            };
            let mut paint = |y: usize, d2: f32| {
                if d2 < reach * reach {
                    let aa = (reach - d2.sqrt()).min(1.);
                    over(&mut self.pixels[y * self.w + x], color, aa * alpha);
                }
            };
            let rows = |lo: f32, hi: f32| {
                (lo - reach + 0.5) as usize..((hi + reach + 0.5) as usize).min(self.h)
            };
            if fast {
                let j = ((offset / dx) as usize).clamp(1, n - 2);
                let [a, b, c, d] = [y_at(j - 1), y_at(j), y_at(j + 1), y_at(j + 2)];
                let local = offset - j as f32 * dx;
                for row in rows(a.min(b).min(c).min(d), a.max(b).max(c).max(d)) {
                    let y = row as f32 + 0.5;
                    let d2 = distance2(local, y, b, c)
                        .min(distance2(local + dx, y, a, b))
                        .min(distance2(local - dx, y, c, d));
                    paint(row, d2);
                }
            } else {
                // Very thick strokes or closely spaced samples.
                let start = (((offset - reach) / dx) as usize).min(n - 1);
                let end = (((offset + reach) / dx) as usize + 1).min(n);
                let mut lo = y_at(start);
                let mut hi = lo;
                for j in start + 1..=end {
                    lo = lo.min(y_at(j));
                    hi = hi.max(y_at(j));
                }
                for row in rows(lo, hi) {
                    let mut d2 = reach * reach;
                    for i in start..end {
                        d2 = d2.min(distance2(offset - i as f32 * dx, row as f32 + 0.5, y_at(i), y_at(i + 1)));
                    }
                    paint(row, d2);
                }
            }
        }
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    pub(crate) fn verify(design: Design) {
        all_frames_are_premultiplied_and_clear_at_the_edges(design);
        silence_settles(design);
        incremental_damage_matches_full_repaint(design);
        user_color_reaches_every_pixel(design);
    }

    #[test]
    fn live_restyle_preserves_the_current_meter_and_processing_clock() {
        for phase in [Phase::Recording, Phase::Processing] {
            let mut live = Painter::new(Design::PulseOrb, 1.5);
            let mut expected = Painter::new(Design::FlowWave, 1.5);
            expected.set_color(Some(0x35c2ff));
            for painter in [&mut live, &mut expected] {
                painter.update(120., phase, &[0.8; 16]);
            }
            live.restyle(Design::FlowWave, Some(0x35c2ff));
            let (w, h) = expected.pixel_size();
            let mut a = vec![0; w * h];
            let mut b = a.clone();
            live.render(&mut a).unwrap();
            expected.render(&mut b).unwrap();
            assert!(a == b, "{phase:?}");
        }
    }

    #[test]
    fn packed_mix_rounds_each_channel_independently() {
        for (a, b) in [(0xff00ff00u32, 0x00ff00ffu32), (0x12345678, 0x89abcdef), (u32::MAX, u32::MAX)] {
            for t in 0..=256 {
                let expected = std::array::from_fn(|i| {
                    let x = a.to_le_bytes()[i] as u32;
                    let y = b.to_le_bytes()[i] as u32;
                    ((x * (256 - t) + y * t + 128) >> 8) as u8
                });
                assert_eq!(mix(a, b, t).to_le_bytes(), expected);
            }
        }
    }

    #[test]
    fn tint_keeps_luma_and_takes_the_hue() {
        let tint = Tint::new(0xa868ff, 0xff2020);
        let [b, g, r, _] = tint.apply(0xa868ff).to_le_bytes();
        assert!(r > g && r > b);
        let luma = |c: u32| {
            let [b, g, r, _] = c.to_le_bytes().map(f32::from);
            r * 0.299 + g * 0.587 + b * 0.114
        };
        for c in [0xff4d8d, 0xa868ff, 0x4fe9ff, 0x1d212b, 0xffffff, 0] {
            assert!((luma(tint.apply(c)) - luma(c)).abs() < 1.5);
        }
        assert_eq!(tint.apply(0x808080), 0x808080);
    }

    /// White removes all saturation, so any pixel left colored bypassed Canvas::tint.
    fn user_color_reaches_every_pixel(design: Design) {
        let mut painter = Painter::new(design, 1.);
        painter.set_color(Some(0xffffff));
        for phase in [Phase::Arming, Phase::Recording, Phase::Processing] {
            for level in [1., 0.3] {
                painter.update(200., phase, &[level; 9]);
                let (w, h) = painter.pixel_size();
                let mut pixels = vec![0; w * h];
                painter.invalidate();
                painter.render(&mut pixels).unwrap();
                for c in pixels {
                    let [b, g, r, _] = c.to_le_bytes();
                    assert!(b.max(g).max(r) - b.min(g).min(r) <= 8, "{phase:?} {c:08x}");
                }
            }
        }
    }

    #[test]
    fn neon_bars() { verify(Design::NeonBars); }

    #[test]
    fn flow_wave() { verify(Design::FlowWave); }

    #[test]
    fn pulse_orb() { verify(Design::PulseOrb); }

    #[test]
    fn light_ink() { verify(Design::LightInk); }

    #[test]
    fn reduced_motion_keeps_meter_feedback_without_continuous_animation() {
        let mut painter = Painter::new(Design::FlowWave, 1.);
        painter.reduced_motion = true;
        let (w, h) = painter.pixel_size();
        let mut pixels = vec![0; w * h];
        for phase in [Phase::Processing, Phase::Recording] {
            painter.update(33., phase, &[]);
            assert!(painter.render(&mut pixels).is_some());
            painter.update(33., phase, &[]);
            assert!(painter.render(&mut pixels).is_none());
        }
        painter.update(33., Phase::Recording, &[1.; 16]);
        assert!(painter.render(&mut pixels).is_some());
        assert!(painter.energy() > 0.);
        assert_eq!(painter.angle, 0.);
    }

    #[test]
    fn drawing_primitives() {
        let mut pixels = [0; 64 * 64];
        let mut c = Canvas { pixels: &mut pixels, w: 64, h: 64, s: 1., tint: None };
        c.glow((0., 0.), 10., 0xffffff, 1.);
        c.arc((0., 0.), 20., 2., (0., TAU * 0.25), 0xffffff, 1.);
        assert_ne!(c.pixels[32 * 64 + 32], 0);
        assert_ne!(c.pixels[46 * 64 + 46], 0);
        assert_eq!(c.pixels[18 * 64 + 18], 0);
        c.polyline((-2., 2.), &[-15., 15., 0.], 5., [0xffffff; 3], 1., 0.);
        assert_ne!(c.pixels[47 * 64 + 32], 0);
    }

    fn all_frames_are_premultiplied_and_clear_at_the_edges(design: Design) {
        let mut painter = Painter::new(design, 1.);
        for scale in [1., 1.25, 1.5, 2., 3., 8.] {
            painter.set_scale(scale);
            for phase in [Phase::Arming, Phase::Recording, Phase::Processing, Phase::Error, Phase::Message] {
                painter.update(240., phase, &[1.; 16]);
                if phase.has_text() {
                    painter.set_text(TextMask { w: 400, h: 16, data: &[210; 6400] });
                }
                let (w, h) = painter.pixel_size();
                let mut pixels = vec![u32::MAX; w * h];
                assert!(painter.render(&mut pixels).is_some());
                for (i, c) in pixels.iter().copied().enumerate() {
                    let [b, g, r, a] = c.to_le_bytes();
                    assert!(b.max(g).max(r) <= a);
                    if i < w || i >= (h - 1) * w || i % w == 0 || i % w == w - 1 {
                        assert_eq!(c, 0);
                    }
                }
            }
        }
    }

    fn silence_settles(design: Design) {
        let mut painter = Painter::new(design, 1.);
        let (w, h) = painter.pixel_size();
        let mut pixels = vec![0; w * h];
        painter.update(120., Phase::Recording, &[1.; 9]);
        assert!(painter.render(&mut pixels).is_some());
        for _ in 0..40 {
            painter.update(33., Phase::Recording, &[0.; 9]);
            painter.render(&mut pixels);
        }
        painter.update(33., Phase::Recording, &[]);
        assert_eq!(painter.render(&mut pixels), None);
    }

    fn incremental_damage_matches_full_repaint(design: Design) {
        for s in [1., 1.25, 1.5, 2., 3.] {
            let mut painter = Painter::new(design, s);
            let (w, h) = painter.pixel_size();
            let mut pixels = vec![0; w * h];
            let mut full = pixels.clone();
            for phase in [Phase::Recording, Phase::Processing] {
                for level in [1., 0.1, 0.9, 0.4] {
                    painter.update(200., phase, &[level; 12]);
                    let prev = pixels.clone();
                    let d = painter.render(&mut pixels).unwrap();
                    painter.invalidate();
                    painter.render(&mut full);
                    assert!(pixels == full, "partial redraw at {s}x in {phase:?}");
                    for (i, c) in pixels.iter().enumerate() {
                        if *c != prev[i] {
                            assert!((d.x..d.x + d.w).contains(&(i % w)));
                            assert!((d.y..d.y + d.h).contains(&(i / w)));
                        }
                    }
                }
            }
        }
    }
}
