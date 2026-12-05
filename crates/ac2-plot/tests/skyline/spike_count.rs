//! Spike count: the same room on the fewest spikes of the full tier, on 4× (the most
//! the lighter tiers draw) and on 16×, the full tier's most.

use super::*;

fn sky_at(step: spectrograph_3d::SpikeCount) -> Sky {
    let (cols, rows) = spectrograph_3d::grid(SkylineTier::Full, step);
    let (cols, rows) = (cols as u32, rows as u32 + 1);
    let mut s = Sky::new(cols, rows, pink_room(cols, rows));
    s.tier = SkylineTier::Full;
    s.phase = 0.4;
    s.glow = true;
    s
}

fn count_golden(step: spectrograph_3d::SpikeCount, name: &str) {
    golden_of(name, &sky_at(step));
}

#[test]
fn skyline_count_goldens() {
    for (step, name) in [
        (
            spectrograph_3d::SpikeCount::Quarter,
            "skyline_spike_count_quarter_pink_room",
        ),
        (
            spectrograph_3d::SpikeCount::X4,
            "skyline_spike_count_x4_pink_room",
        ),
    ] {
        count_golden(step, name);
    }
}

/// 16×: 768 columns × 385 rows, 296 000 spikes in one instanced draw from a ring texture
/// of that size.
#[test]
fn skyline_spike_count_x16_golden() {
    count_golden(
        spectrograph_3d::SpikeCount::X16,
        "skyline_spike_count_x16_pink_room",
    );
}

/// What the 16× golden must show, checked on the renderer's input without a GPU or an
/// image: the grid it draws, and the pink room's 45 Hz mode standing where and as high as
/// at 4× — at the same frequency within the mode's width (0.08 octave: the cells' ±1.2 dB
/// of movement can move the tallest within it), the same height within that movement.
#[test]
fn skyline_x16_draws_the_room_where_4x_does() {
    use spectrograph_3d::{FLOOR_HALF_W, MAX_HEIGHT, SpikeCount, spike_foot, spike_height};
    let peak = |step| {
        let s = sky_at(step);
        let p = s.primitive();
        let (cols, rows) = (p.cols as usize, p.rows as usize);
        let front = p.data[p.newest as usize].clone().expect("a front row");
        assert_eq!(front.len(), cols);
        // The tallest spike of the front row between 30 and 70 Hz: the 45 Hz mode.
        let (col, level) = (0..cols)
            .map(|c| (c, front[c]))
            .filter(|(c, _)| {
                let f = 20.0 * 1000f64.powf((*c as f64 + 0.5) / cols as f64);
                (30.0..70.0).contains(&f)
            })
            .max_by(|a, b| a.1.total_cmp(&b.1))
            .expect("columns there");
        let foot = spike_foot(cols, rows, (col, 0), f64::from(p.phase), p.newest_id);
        let hz = 20.0 * 1000f64.powf((foot[0] + FLOOR_HALF_W) / (2.0 * FLOOR_HALF_W));
        let range = (f64::from(p.range[0]), f64::from(p.range[1]));
        let height = MAX_HEIGHT * spike_height(f64::from(level), range.0, range.1);
        ((p.cols, p.rows), hz, height, range)
    };
    let (grid4, hz4, h4, range) = peak(SpikeCount::X4);
    let (grid16, hz16, h16, _) = peak(SpikeCount::X16);
    assert_eq!(grid4, (384, 193));
    assert_eq!(grid16, (768, 385));
    let width_oct = 0.08;
    assert!(
        (hz16 / hz4).log2().abs() <= width_oct,
        "{hz4} Hz at 4×, {hz16} Hz at 16×"
    );
    for hz in [hz4, hz16] {
        assert!((hz / 45.0).log2().abs() <= width_oct, "{hz} Hz");
    }
    let jitter = 3.0 * MAX_HEIGHT / (range.1 - range.0);
    assert!((h16 - h4).abs() <= jitter, "{h4} at 4×, {h16} at 16×");
}
