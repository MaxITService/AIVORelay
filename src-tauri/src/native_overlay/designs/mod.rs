//! Register each family here. Each module imports super::* and exports constant Specs.
use super::*;

mod bars;
mod core;
mod lines;
mod minimal;
mod rounds;

pub(super) fn spec(design: Design) -> &'static Spec {
    match design {
        Design::NeonBars => &core::NEON_BARS,
        Design::FlowWave => &core::FLOW_WAVE,
        Design::PulseOrb => &core::PULSE_ORB,
        Design::LightInk => &core::LIGHT_INK,
        Design::EmberBars => &bars::EMBER_BARS,
        Design::DotMatrix => &bars::DOT_MATRIX,
        Design::Ribbon => &bars::RIBBON,
        Design::VuMeter => &bars::VU_METER,
        Design::Aurora => &lines::AURORA,
        Design::Heartbeat => &lines::HEARTBEAT,
        Design::Phosphor => &lines::PHOSPHOR,
        Design::Helix => &lines::HELIX,
        Design::HaloRing => &rounds::HALO_RING,
        Design::Ripple => &rounds::RIPPLE,
        Design::Eclipse => &rounds::ECLIPSE,
        Design::LiquidBlob => &rounds::LIQUID_BLOB,
        Design::TinyDot => &minimal::TINY_DOT,
        Design::Hairline => &minimal::HAIRLINE,
        Design::PaperWave => &minimal::PAPER_WAVE,
        Design::Constellation => &minimal::CONSTELLATION,
    }
}

#[test]
fn drifting_shapes_repeat_in_the_settings_preview() {
    for design in [Design::Aurora, Design::Eclipse, Design::LiquidBlob, Design::TinyDot, Design::Constellation] {
        let mut painter = Painter::new(design, 2.);
        let (w, h) = painter.pixel_size();
        let mut frame = || {
            // Same 38 frames as the gallery. Hold the input steady to isolate drift.
            for _ in 0..38 {
                painter.update(50., Phase::Recording, &[0.6; 9]);
            }
            let mut pixels = vec![0; w * h];
            painter.invalidate();
            painter.render(&mut pixels).unwrap();
            pixels
        };
        let (a, b) = (frame(), frame());
        // Allow isolated rounding differences as the clock wraps.
        let changed = a.iter().zip(&b).filter(|(x, y)| x != y).count();
        assert!(changed < w * h / 200, "{design:?}: {changed} pixels changed");
    }
}
