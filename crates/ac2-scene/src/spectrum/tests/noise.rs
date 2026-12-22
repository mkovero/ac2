//! A spectrum's level over the audio band on the harmonics' plate, read while no sine is.

use super::*;
use crate::plate::PlateKind;
use crate::spectrum::harmonics::noise_row;
use ac2_proto::frame::{NoiseReading, SpecNoise};
use ac2_proto::model::FreqRange;

fn noise(hi_hz: f64, reading: NoiseReading) -> SpecNoise {
    SpecNoise {
        band: FreqRange {
            lo_hz: Hz(20.0),
            hi_hz: Hz(hi_hz),
        },
        reading,
    }
}

const READ: NoiseReading = NoiseReading::Read { level: -107.84 };

fn text(n: &SpecNoise, scale: LevelScale) -> String {
    noise_row(n, scale).text
}

/// The row names the band, never "noise"; a calibrated input reads dB SPL.
#[test]
fn the_row_names_the_band() {
    assert_eq!(
        text(&noise(20_000.0, READ), LevelScale::Dbfs),
        "20 Hz – 20 kHz  −107.8 dBFS"
    );
    assert_eq!(
        text(&noise(20_000.0, READ), LevelScale::DbSpl),
        "20 Hz – 20 kHz  −107.8 dB SPL"
    );
    // At 22.05 kHz the band ends at fs/2, and the row says where.
    assert_eq!(
        text(&noise(11_025.0, READ), LevelScale::Dbfs),
        "20 Hz – 11.025 kHz  −107.8 dBFS"
    );
}

/// An input of digital silence reads at the frame's floor: no value, never −400.0 dBFS.
#[test]
fn a_level_at_the_floor_reads_no_value() {
    let silent = NoiseReading::Read {
        level: ac2_proto::frame::NOISE_DB_MIN,
    };
    assert_eq!(
        text(&noise(20_000.0, silent), LevelScale::Dbfs),
        "20 Hz – 20 kHz  —"
    );
}

/// Until the average has filled, the row keeps its place and says so, dimmed.
#[test]
fn a_settling_row_keeps_its_place() {
    let row = noise_row(&noise(20_000.0, NoiseReading::Settling), LevelScale::Dbfs);
    assert_eq!(row.text, "20 Hz – 20 kHz  settling");
    assert!(row.absent && row.order.is_none());
}

/// The row stands on the harmonics' plate, with no marks on the curve; traces only (T)
/// hides the plate.
#[test]
fn the_row_takes_the_harmonics_plate() {
    let g = third_octaves();
    let (f, e) = (g.centres(), g.edges());
    let level = vec![-100.0; f.len()];
    let n = noise(20_000.0, READ);
    let mut t = rta_trace(&f, &e, &level, LevelScale::Dbfs);
    t.noise = Some(&n);
    let at = |chrome| {
        let v = ViewState {
            chrome,
            ..ViewState::default()
        };
        spectrum_scene(
            std::slice::from_ref(&t),
            &Status::default(),
            &v,
            &Theme::dark(),
            SIZE,
        )
    };
    let s = at(PlotChrome::Full);
    assert_eq!(
        s.harmonic_list.as_deref(),
        Some("20 Hz – 20 kHz  −107.8 dBFS")
    );
    assert_eq!(s.harmonics_box.map(|b| b.kind), Some(PlateKind::Harmonics));
    assert!(s.harmonics[0].marks.is_empty());
    let s = at(PlotChrome::Bare);
    assert_eq!((s.harmonic_list, s.harmonics_box), (None, None));
}

/// With several sines firing and none its own, the plate says so in the harmonics' place,
/// and no band level stands as if nothing played.
#[test]
fn several_tones_text() {
    let g = third_octaves();
    let (f, e) = (g.centres(), g.edges());
    let level = vec![-100.0; f.len()];
    let mut t = rta_trace(&f, &e, &level, LevelScale::Dbfs);
    t.no_tone = Some(ac2_proto::frame::NoTone::SeveralTones);
    let s = spectrum_scene(
        std::slice::from_ref(&t),
        &Status::default(),
        &ViewState::default(),
        &Theme::dark(),
        SIZE,
    );
    assert_eq!(
        s.harmonic_list.as_deref(),
        Some("not read: several tones playing")
    );
    assert_eq!(s.harmonics_box.map(|b| b.kind), Some(PlateKind::Harmonics));
}
