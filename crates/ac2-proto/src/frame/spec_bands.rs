//! The windows behind a spectrum's columns, and when the audio each column shows was.

use serde::{Deserialize, Serialize};

use super::{HarmonicReading, RtaMeta, SpecMeta};
use crate::model::{SpecLevel, Unresolved};
use crate::units::{Hz, Seconds};

/// The windows of a multi-resolution spectrum as of this frame
/// (`docs/design/multires-spectrum.md`). Band `b` alone serves the columns at its
/// `sole` frequency; between two bands' `sole` frequencies a column blends both, so the
/// columns below the first follow the longest window and those above the last the
/// shortest.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SpecBands {
    /// Bands, longest window first.
    pub bands: Vec<SpecBand>,
    /// Where the columns are finer than the band serving them resolves.
    pub unresolved: Unresolved,
}

/// One window of a multi-resolution spectrum.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SpecBand {
    /// Window length.
    pub window: Seconds,
    /// Time between the band's spectra: how often the columns it serves change.
    pub hop: Seconds,
    /// Where this band is the only estimate.
    pub sole: Hz,
    /// From the end of the band's newest spectrum to the end of this frame's
    /// (`audio_sample`); `None` before its first, when its columns have no value.
    pub age: Option<Seconds>,
}

/// How far back the middle of the audio behind a column lies.
///
/// A spectrum is of a whole window of audio: a sound shows most in the one whose window is
/// centred on it, not in the one that ends with it. So a column's time is the middle of its
/// window (every window is symmetric), and of a mean of the last spectra the middle of
/// those middles. An exponential average has no such middle: it follows a sound at once and
/// then decays, so it counts as its newest spectrum.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AudioCentre {
    /// The column this holds for; between two entries the age is linear in frequency, as
    /// the blend of the two bands is, and outside them the nearest one's.
    pub at: Hz,
    /// From there to the end of the frame's audio (`audio_sample`).
    pub age: Seconds,
    /// Time between the spectra: the stretch around its middle each stands for.
    pub hop: Seconds,
}

/// How far back the middle of the audio behind an RTA's bands lies: `age + cycles / f` for
/// the band centred at `f`.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RtaCentre {
    /// From the middle of the averaged intervals to the end of the frame's audio
    /// (`audio_sample`); an exponential average counts as its newest interval.
    pub age: Seconds,
    /// The band filters' delay in periods of the band's centre: the bands are equally
    /// wide in octaves, so it is one number for all of them.
    pub cycles: f64,
    /// Length of the newest interval: the stretch around its middle it stands for.
    pub hop: Seconds,
}

/// When the audio behind one column was, s.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct ColumnTime {
    /// From its middle to the end of the frame's audio.
    pub age: f64,
    /// The stretch around its middle the column stands for.
    pub hop: f64,
}

impl SpecMeta {
    /// Per column centred at `hz` (ascending), when the audio behind it was
    /// ([`AudioCentre`]); at the frame's end without any. A column that shows a tone of the
    /// generator's sine at its reading is as old as the longest window, which is what the
    /// reading is made from.
    pub fn column_times(&self, hz: &[f64]) -> Vec<ColumnTime> {
        let c = &self.centres;
        let own = |p: &AudioCentre| ColumnTime {
            age: p.age.0,
            hop: p.hop.0,
        };
        let mut times: Vec<ColumnTime> = hz
            .iter()
            .map(|&f| {
                let i = c.partition_point(|p| p.at.0 <= f);
                match (i.checked_sub(1).and_then(|k| c.get(k)), c.get(i)) {
                    (Some(a), Some(b)) => {
                        let t = (f - a.at.0) / (b.at.0 - a.at.0);
                        ColumnTime {
                            age: a.age.0 + t * (b.age.0 - a.age.0),
                            hop: a.hop.0 + t * (b.hop.0 - a.hop.0),
                        }
                    }
                    (Some(p), None) | (None, Some(p)) => own(p),
                    (None, None) => ColumnTime::default(),
                }
            })
            .collect();
        if let (Some(longest), true) = (c.first(), c.len() > 1) {
            for i in self.read_tones().filter_map(|f| nearest(hz, f)) {
                times[i] = own(longest);
            }
        }
        times
    }

    /// The tones the frame draws at the level the sine's reading gives them.
    fn read_tones(&self) -> impl Iterator<Item = f64> + '_ {
        let tone_axis = self.level == SpecLevel::Tone;
        (self.harmonics.as_deref().filter(|_| tone_axis).into_iter()).flat_map(|h| {
            let read = match &h.reading {
                HarmonicReading::Read { harmonics, .. } => Some(harmonics),
                HarmonicReading::Settling | HarmonicReading::Unreadable { .. } => None,
            };
            read.into_iter()
                .flat_map(|k| {
                    let above = k.iter().filter(|k| k.resolved).map(|k| k.order);
                    std::iter::once(1).chain(above)
                })
                .filter(|order| h.louder.iter().all(|l| l.order != *order))
                .map(|order| h.f0.0 * f64::from(order))
        })
    }
}

/// The column of `hz` (ascending) nearest `f` on a log scale.
fn nearest(hz: &[f64], f: f64) -> Option<usize> {
    let i = hz.partition_point(|c| *c < f);
    match (i.checked_sub(1), hz.get(i)) {
        (Some(k), Some(above)) => Some(if f * f < hz[k] * above { k } else { i }),
        (Some(k), None) => Some(k),
        (None, _) => (!hz.is_empty()).then_some(0),
    }
}

impl RtaMeta {
    /// As [`SpecMeta::column_times`], for the bands centred at `hz`.
    pub fn column_times(&self, hz: &[f64]) -> Vec<ColumnTime> {
        hz.iter()
            .map(|&f| {
                self.centre.map_or(ColumnTime::default(), |c| ColumnTime {
                    age: c.age.0 + c.cycles / f,
                    hop: c.hop.0,
                })
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Between two bands a column's time moves linearly, as their blend does; outside them
    /// it is the nearest band's.
    #[test]
    fn a_column_between_two_bands_is_between_their_times() {
        let mut m = crate::samples::frames()
            .into_iter()
            .find_map(|f| match f.data {
                crate::frame::FrameData::Spec(s) => Some(s.meta),
                _ => None,
            })
            .expect("a sample");
        let at = |hz: f64, age: f64, hop: f64| AudioCentre {
            at: Hz(hz),
            age: Seconds(age),
            hop: Seconds(hop),
        };
        m.centres = vec![at(100.0, 0.4, 0.2), at(200.0, 0.2, 0.1)];
        let got = m.column_times(&[20.0, 100.0, 150.0, 200.0, 5000.0]);
        let want = [(0.4, 0.2), (0.4, 0.2), (0.3, 0.15), (0.2, 0.1), (0.2, 0.1)];
        for (g, (age, hop)) in got.iter().zip(want) {
            assert!(
                (g.age - age).abs() < 1e-12 && (g.hop - hop).abs() < 1e-12,
                "{g:?}"
            );
        }
        m.centres.clear();
        assert_eq!(m.column_times(&[100.0]), [ColumnTime::default()]);
    }

    /// A tone drawn at its reading is as old as the longest window, wherever it stands; a
    /// harmonic that was not resolved is not drawn, nor any tone on a density axis.
    #[test]
    fn a_read_tone_is_as_old_as_the_longest_window() {
        use crate::units::Db;
        let mut m = crate::samples::frames()
            .into_iter()
            .find_map(|f| match f.data {
                crate::frame::FrameData::Spec(s) if s.meta.harmonics.is_some() => Some(s.meta),
                _ => None,
            })
            .expect("a sample with a sine");
        let at = |hz: f64, age: f64| AudioCentre {
            at: Hz(hz),
            age: Seconds(age),
            hop: Seconds(0.1),
        };
        m.centres = vec![at(100.0, 0.4), at(200.0, 0.2)];
        m.level = SpecLevel::Tone;
        let h = m.harmonics.as_mut().expect("a sine");
        h.f0 = Hz(1000.0);
        h.louder.clear();
        let harmonic = |order: u8, resolved: bool| crate::frame::HarmonicLevel {
            order,
            level: Db(-40.0),
            floor: Db(-80.0),
            resolved,
            below: None,
        };
        h.reading = HarmonicReading::Read {
            fundamental: -20.0,
            harmonics: vec![harmonic(2, true), harmonic(3, false)],
            thd: None,
            thd_bound: None,
        };
        let hz = [500.0, 1010.0, 1500.0, 1990.0, 3000.0];
        let ages = |m: &SpecMeta| {
            m.column_times(&hz)
                .iter()
                .map(|t| t.age)
                .collect::<Vec<_>>()
        };
        assert_eq!(ages(&m), [0.2, 0.4, 0.2, 0.4, 0.2]);
        m.level = SpecLevel::Density;
        assert_eq!(ages(&m), [0.2; 5]);
    }
}
