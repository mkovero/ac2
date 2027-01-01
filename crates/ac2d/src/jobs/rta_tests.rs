//! What an RTA says while its narrow low bands still fill: a band filter passes a steady
//! sound at its full level only a few periods after it starts, so what it gives before is
//! no level of the sound.

use ac2_audio::BlockFlags;
use ac2_proto::frame::{RtaFrame, ValidityMask};
use ac2_proto::model::{BandFraction, RtaConfig, SpecAveraging};
use ac2_proto::units::{MeasId, Rev};

use super::pace_tests::Rig;
use super::rta::Rta;
use super::{Analysis, JobCmd};
use crate::calstore::InputCal;
use crate::fanout::Block;

const FS: u32 = 48_000;
/// 16 ms, one result interval.
const HOP: u32 = 768;

fn rta(fraction: BandFraction, averaging: SpecAveraging) -> Rta {
    let cfg = RtaConfig {
        averaging,
        ..RtaConfig::on_input(0, fraction)
    };
    Rta::new(MeasId(1), cfg, FS, 0, InputCal::none(), Rev(1)).expect("rta")
}

/// One interval from `at` of a full-scale tone at each of `hz`, scaled to 0.1, already
/// sounding when the RTA starts.
fn tones(at: u64, hz: &[f64]) -> Block {
    let data = (0..HOP)
        .map(|k| {
            let t = (at + u64::from(k)) as f64 / f64::from(FS);
            let x: f64 = hz
                .iter()
                .map(|f| (std::f64::consts::TAU * f * t).sin())
                .sum();
            (0.1 * x) as f32
        })
        .collect();
    Block::new(at, HOP, 1, BlockFlags::NONE, 1, data)
}

/// Every interval's frame of `secs` of the tones at `hz` from sample `at`, as it is sent.
fn frames(r: &Rig, a: &mut Rta, at: &mut u64, hz: &[f64], secs: f64) -> Vec<RtaFrame> {
    let n = (secs * f64::from(FS) / f64::from(HOP)).round() as usize;
    (0..n)
        .map(|_| {
            a.push(&tones(*at, hz));
            *at += u64::from(HOP);
            let _ = a.emit(&r.em);
            a.frame().expect("a frame")
        })
        .collect()
}

/// The default range holds every band any of 20 Hz … 20 kHz lies in, so none of it is
/// blank; in thirds those are the standard's 31, nominally 20 Hz … 20 kHz.
#[test]
fn the_default_range_has_no_blank_at_either_end() {
    for (fraction, bands) in [
        (BandFraction::Octave, 11),
        (BandFraction::Third, 31),
        (BandFraction::Sixth, 61),
        (BandFraction::Twelfth, 121),
        (BandFraction::TwentyFourth, 241),
    ] {
        let cfg = RtaConfig::on_input(0, fraction);
        let grid = super::rta::grid(&cfg, &super::rta::bank(&cfg, FS).expect("bank"));
        let e = grid.edges();
        assert_eq!(e.len(), bands, "{fraction:?}");
        let (first, last) = (e[0], e[e.len() - 1]);
        assert!(first.0 <= 20.0 && 20.0 < first.1, "{fraction:?}: {first:?}");
        assert!(
            last.0 < 20_000.0 && 20_000.0 <= last.1,
            "{fraction:?}: {last:?}"
        );
    }
}

/// At the default settings a band under a steady tone shows no level before it has it: what
/// it reads from its first value on is, over whole periods, the tone's; until then it is
/// marked as settling, the narrow low bands the longest.
#[test]
fn a_band_gives_no_level_before_its_filter_has_filled() {
    let r = Rig::new("rta-fill");
    for (fraction, longest) in [
        (BandFraction::Octave, 0.21),
        (BandFraction::Third, 0.48),
        (BandFraction::TwentyFourth, 3.8),
    ] {
        let cfg = RtaConfig::on_input(0, fraction);
        let centres = super::rta::grid(&cfg, &super::rta::bank(&cfg, FS).expect("bank")).centres();
        let near = |f: f64| *centres.iter().find(|c| **c >= f).expect("a band");
        let hz = [centres[0], near(100.0), near(1000.0)];
        let mut a = rta(fraction, SpecAveraging::Off);
        let mut at = 0;
        let got = frames(&r, &mut a, &mut at, &hz, longest + 1.6);
        assert!(
            got[0].validity.iter().all(|v| *v == ValidityMask::SETTLING),
            "nothing has filled in the first interval"
        );
        let mut before = f64::INFINITY;
        for f in hz {
            let i = centres.iter().position(|c| *c == f).expect("its band");
            let first = got
                .iter()
                .position(|g| g.validity[i] == ValidityMask::NONE)
                .expect("a level at last");
            let wait = first as f64 * f64::from(HOP) / f64::from(FS);
            eprintln!("{fraction:?} {f:.2} Hz: a level after {wait:.3} s");
            assert!(wait <= longest && wait <= before, "{f} Hz waits {wait} s");
            before = wait;
            for g in &got[..first] {
                assert_eq!(g.validity[i], ValidityMask::SETTLING, "{f} Hz");
                assert!(g.level[i].is_nan());
            }
            let n = 90.min(got.len() - first);
            let mean = got[first..first + n]
                .iter()
                .map(|g| 10f64.powf(f64::from(g.level[i]) / 10.0))
                .sum::<f64>()
                / n as f64;
            let read = 10.0 * mean.log10();
            assert!((read + 20.0).abs() < 0.15, "{fraction:?} {f} Hz: {read}");
        }
    }
}

/// An average holds none of what the filters gave while they filled, or it would read low
/// for ten times as long; and a reset of the averages alone leaves the filters full.
#[test]
fn an_average_leaves_out_what_the_filling_bands_gave() {
    let r = Rig::new("rta-fill-average");
    let averages = [
        SpecAveraging::Fifo { frames: 600 },
        SpecAveraging::Exponential {
            time_constant: ac2_proto::units::Seconds(4.0),
        },
    ];
    for averaging in averages {
        let hz = crate::conv::band_fraction(BandFraction::Third).centres(19.9, 32.0);
        let mut a = rta(BandFraction::Third, averaging);
        let mut at = 0;
        let got = frames(&r, &mut a, &mut at, &hz, 1.0);
        let last = got.last().expect("a frame");
        for (i, f) in hz.iter().enumerate() {
            let read = last.level[i];
            assert!((read + 20.0).abs() < 0.4, "{averaging:?} {f} Hz: {read}");
        }
        a.command(JobCmd::Reset);
        let again = frames(&r, &mut a, &mut at, &hz, 0.016);
        assert!(
            again[0].validity[..3]
                .iter()
                .all(|v| *v == ValidityMask::NONE)
        );
    }
}

/// Nothing is captured before a band has a level: there is no result yet.
#[test]
fn nothing_is_captured_before_a_band_has_a_level() {
    let r = Rig::new("rta-fill-capture");
    let mut a = rta(BandFraction::Third, SpecAveraging::Off);
    let mut at = 0;
    frames(&r, &mut a, &mut at, &[1000.0], 0.016);
    assert!(a.capture().is_none());
    frames(&r, &mut a, &mut at, &[1000.0], 0.016);
    assert!(a.capture().is_some());
}
