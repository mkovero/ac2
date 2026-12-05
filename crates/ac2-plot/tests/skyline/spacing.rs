//! Spike spacing: the same room on the loosest grid of the full tier, on 4× (the most
//! the lighter tiers draw) and on 16×, the full tier's tightest.

use super::*;

fn spacing_golden(step: spectrograph_3d::SpikeSpacing, name: &str) {
    let (cols, rows) = spectrograph_3d::grid(SkylineTier::Full, step);
    let (cols, rows) = (cols as u32, rows as u32 + 1);
    let mut s = Sky::new(cols, rows, pink_room(cols, rows));
    s.tier = SkylineTier::Full;
    s.phase = 0.4;
    s.glow = true;
    golden_of(name, &s);
}

#[test]
fn skyline_spacing_goldens() {
    for (step, name) in [
        (
            spectrograph_3d::SpikeSpacing::Quarter,
            "skyline_spacing_quarter_pink_room",
        ),
        (
            spectrograph_3d::SpikeSpacing::X4,
            "skyline_spacing_x4_pink_room",
        ),
    ] {
        spacing_golden(step, name);
    }
}

/// 16×: 768 columns × 385 rows, 296 000 spikes in one instanced draw from a ring texture
/// of that size.
#[test]
fn skyline_spacing_x16_golden() {
    spacing_golden(
        spectrograph_3d::SpikeSpacing::X16,
        "skyline_spacing_x16_pink_room",
    );
}
