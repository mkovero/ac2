//! The generator's sine as a frame carries it, and what of its reading is told: a level only
//! where the lobe holds that tone alone, the sine only where it stands out of the noise.
//!
//! The evidence ([`judge_alone`], and a column that holds less than the reading, as beside a
//! louder tone further off in the lobe) is of one frame, and on a steady signal it moves with the
//! noise and with the beat between two tones. Each doubt is therefore held for [`HOLD_FFTS`]
//! FFT lengths after the last frame that showed it, and a frame shows it more easily while it
//! is held: a steady signal near a threshold reads one state.

use ac2_core::harmonics::{Alone, SineAt, harmonic_lobe, is_on_bin, judge_alone, read_harmonics};
use ac2_core::spectrum::PowerSpectrum;
use ac2_core::thdn::{Thdn, ThdnUnreadable, band};
use ac2_proto::frame::{
    HarmonicReading, HarmonicUnreadable, SpecHarmonics, ThdnReading, ThdnUnreadable as Untold,
};
use ac2_proto::model::SpecLevel;

use super::{Engine, HARMONIC_MAX_ORDER, Spectrum, fill_corrected, tones};
use crate::conv;

/// FFT lengths a doubt outlasts its last evidence. Frames less than one apart share samples;
/// two hold two readings of the noise that share none, and a whole beat of tones half a bin
/// apart.
const HOLD_FFTS: f64 = 2.0;

/// A doubt that stood long enough to be told, or came back, is no passing one: it outlasts its
/// last evidence by this many FFT lengths, and this many seconds. Two tones beat, and the
/// frames, an eighth of a length apart and more, sample the beat: the phase that shows the other
/// tone may stay away for seconds.
const STAY_FFTS: f64 = 4.0;
const STAY_S: f64 = 4.0;

/// FFT lengths the sine must be in doubt before the plate says why: a step of its level or a
/// click is in every frame for one length, and is neither another tone nor no sine.
const TELL_FFTS: f64 = 1.25;

/// The sine is told from the noise at this much over it (as a harmonic is), dB...
const PRESENT_DB: f64 = 6.0;
/// ...and once it was not, at this much.
const PRESENT_AGAIN_DB: f64 = 9.0;

/// A distortion figure stands while what other tones may have put into it moves it by less
/// than this, dB.
const FIGURE_DB: f64 = 0.1;

/// How long doubts last, in samples.
#[derive(Debug, Clone, Copy)]
struct Times {
    /// [`HOLD_FFTS`].
    hold: u64,
    /// [`TELL_FFTS`].
    tell: u64,
    /// [`STAY_FFTS`] and [`STAY_S`].
    stay: u64,
}

/// A doubt, held past the frames that show it. Times in samples since the sine changed.
#[derive(Debug, Clone, Copy, Default)]
struct Held {
    since: u64,
    /// Of the last evidence.
    last: u64,
    until: Option<u64>,
}

impl Held {
    /// The doubt at `now`, `strength` being this frame's evidence for it: 1 raises it, half of
    /// that keeps it. How long there has been evidence for it, `None` without it.
    fn at(&mut self, now: u64, strength: f64, t: Times) -> Option<u64> {
        let held = self.until.is_some_and(|u| now < u);
        if strength >= if held { 0.5 } else { 1.0 } {
            // One that comes back soon never went: the input is as it was.
            let same = self.until.is_some_and(|u| now < u + t.stay);
            if !same {
                self.since = now;
            }
            self.last = now;
            let stood = now - self.since;
            self.until = Some(now + if stood >= t.tell { t.stay } else { t.hold });
        } else if !held {
            return None;
        }
        Some(self.last - self.since)
    }
}

/// The doubts about one sine's reading, from frame to frame.
#[derive(Debug, Clone)]
pub(super) struct Doubts {
    times: Times,
    absent: Held,
    /// By order less one: another tone in its lobe.
    other: [Held; HARMONIC_MAX_ORDER as usize],
    /// By order less one: its column holds less than its reading.
    thin: [Held; HARMONIC_MAX_ORDER as usize],
    /// By order less one: its column measured above it.
    louder: [Held; HARMONIC_MAX_ORDER as usize],
    thd: Held,
    thd_n: Held,
}

impl Doubts {
    /// For frames of an `n`-point FFT at `fs`.
    pub(super) fn new(n: usize, fs: f64) -> Self {
        let n = n as f64;
        Self::of(Times {
            hold: (HOLD_FFTS * n) as u64,
            tell: (TELL_FFTS * n) as u64,
            stay: (STAY_FFTS * n).max(STAY_S * fs) as u64,
        })
    }

    fn of(times: Times) -> Self {
        Self {
            times,
            absent: Held::default(),
            other: Default::default(),
            thin: Default::default(),
            louder: Default::default(),
            thd: Held::default(),
            thd_n: Held::default(),
        }
    }

    pub(super) fn clear(&mut self) {
        *self = Self::of(self.times);
    }

    /// Whether the column of tone `order` is said to have measured above it, `over_db` being
    /// how much it did and `margin_db` how much it may.
    pub(super) fn louder(&mut self, now: u64, order: u32, over_db: f64, margin_db: f64) -> bool {
        let Some(l) = self.louder.get_mut(order as usize - 1) else {
            return over_db > margin_db;
        };
        // At the margin itself the reading stands.
        let strength = if over_db > margin_db {
            1.0
        } else {
            (over_db / margin_db).clamp(0.0, 1.0 - f64::EPSILON)
        };
        l.at(now, strength, self.times).is_some()
    }

    /// Takes from `h` every figure that may be another tone's: `alone` and `floor` as
    /// [`ac2_core::harmonics::judge_alone`] gives them of the spectrum `h` was read from,
    /// `missing` by order what [`tones::missing_db`] says of each.
    pub(super) fn apply(
        &mut self,
        now: u64,
        h: &mut SpecHarmonics,
        floor: f64,
        fundamental: f64,
        alone: &[Alone],
        missing: &[(u32, f64)],
    ) {
        let HarmonicReading::Read {
            harmonics,
            thd,
            thd_bound,
            ..
        } = &mut h.reading
        else {
            return;
        };
        let times = self.times;
        let over_db = 10.0 * (fundamental / floor).log10();
        let absent = PRESENT_DB - over_db;
        let absent = if absent >= 0.0 {
            1.0
        } else {
            0.5 * f64::from(u8::from(over_db < PRESENT_AGAIN_DB))
        };
        let absent = self.absent.at(now, absent, times);
        let mut foreign = 0.0;
        let mut sine = None;
        for (i, held) in self.other.iter_mut().enumerate() {
            let order = i + 1;
            let doubt = alone
                .iter()
                .find(|a| a.order as usize == order)
                .map_or(0.0, Alone::doubt);
            let missing = missing.iter().find(|m| m.0 as usize == order);
            let missing = missing.map_or(0.0, |m| m.1 / tones::MARGIN_DB);
            // A harmonic as weak as the noise can lose its bin to it: its lobe's sum is then
            // no more than a bound, and no sign of another tone.
            let thin = self.thin[i].at(now, missing, times).is_some();
            // Noise alone does the same to the lobe of a sine that is not there.
            let doubt = if order == 1 && absent.is_none() {
                doubt.max(missing)
            } else {
                doubt
            };
            let Some(stood) = held.at(now, doubt, times) else {
                if let Some(k) = harmonics.iter_mut().find(|k| usize::from(k.order) == order) {
                    k.resolved &= !thin;
                }
                continue;
            };
            if order == 1 {
                sine = Some(stood);
            } else if let Some(k) = harmonics
                .iter_mut()
                .find(|k| usize::from(k.order) == order && k.resolved)
            {
                k.resolved = false;
                k.other_tone = true;
                if h.f0.0 * order as f64 <= h.band.hi_hz.0 {
                    foreign += 10f64.powf(k.level.0 / 10.0);
                }
            }
        }
        // Another tone there is said before a sine missing: the lobe is not at the noise.
        let why = match (sine, absent) {
            (Some(s), _) => Some((s, HarmonicUnreadable::OtherTone)),
            (None, Some(s)) => Some((s, HarmonicUnreadable::NoFundamental)),
            (None, None) => None,
        };
        if let Some((stood, reason)) = why {
            let told = stood >= times.tell;
            h.reading = if told {
                HarmonicReading::Unreadable { reason }
            } else {
                HarmonicReading::Settling
            };
            // A fit of a lobe that is not one tone's finds a frequency between two, or none.
            let never = matches!(
                h.thd_n,
                ThdnReading::Unreadable {
                    reason: Untold::TooFewCycles | Untold::OutOfBand
                }
            );
            if !never {
                h.thd_n = ThdnReading::Unreadable {
                    reason: match reason {
                        _ if !told => Untold::Settling,
                        HarmonicUnreadable::NoFundamental => Untold::NoSine,
                        _ => Untold::OtherTone,
                    },
                };
            }
            return;
        }
        if foreign <= 0.0 {
            self.thd = Held::default();
            self.thd_n = Held::default();
            return;
        }
        // The share of a figure that moves it by `FIGURE_DB` when taken out.
        let share = 1.0 - 10f64.powf(-FIGURE_DB / 10.0);
        let doubt = |ratio_db: f64| foreign / 10f64.powf(ratio_db / 10.0) / share;
        let figure = thd.or(*thd_bound).map_or(0.0, |t| doubt(t.0));
        if self.thd.at(now, figure, times).is_some() {
            *thd = None;
            *thd_bound = None;
        }
        let figure = match h.thd_n {
            ThdnReading::Read { ratio, .. } => doubt(ratio.0),
            ThdnReading::Unreadable { .. } => 0.0,
        };
        if self.thd_n.at(now, figure, times).is_some()
            && matches!(h.thd_n, ThdnReading::Read { .. })
        {
            h.thd_n = ThdnReading::Unreadable {
                reason: Untold::OtherTone,
            };
        }
    }
}

/// Where the fit says the sine is.
pub(super) fn sine_at(fit: &Result<Thdn, ThdnUnreadable>) -> SineAt {
    match fit {
        Ok(t) => SineAt::Fitted(t.f_fit),
        // Steady, only not where two clocks would have it: the THD+N row names its frequency.
        Err(ThdnUnreadable::OffNominal { f_fit }) => SineAt::Fitted(*f_fit),
        Err(ThdnUnreadable::Settling) => SineAt::Clocks,
        Err(_) => SineAt::NotFitted,
    }
}

impl Spectrum {
    /// The generator's sine: its harmonics read from the averaged spectrum of
    /// [`Engine::finest`], its THD+N from the fitter. `None` without a sine, and before
    /// that FFT's first spectrum.
    ///
    /// Read before the display's smoothing and level scaling. The mic curve is applied
    /// per bin first, as the frame applies it, so the fundamental reads what the frame
    /// shows for it, each harmonic carries the curve's difference between k·f0 and f0,
    /// and the distortion figures agree with the harmonics they sum.
    pub(super) fn harmonics(&mut self) -> Option<Box<SpecHarmonics>> {
        let sine = self.sine.as_ref()?;
        let f0 = sine.tone.hz;
        let window = conv::window(self.cfg.window);
        let curve = self.cal.correction.is_some();
        let spectrum = self.engine.finest().average()?;
        let on_bin = is_on_bin(f0, spectrum.fs(), spectrum.n());
        let thd_n = sine.thd_n();
        let band = band(spectrum.fs());
        let at = sine_at(&thd_n);
        let read = |s: &PowerSpectrum<'_>| {
            let r = read_harmonics(s, window, f0, HARMONIC_MAX_ORDER);
            let judged = r
                .as_ref()
                .map_or_else(|_| (0.0, Vec::new()), |h| judge_alone(s, window, h, at));
            (r, judged)
        };
        let read = if sine.harmonics_settling() {
            None
        } else if curve {
            fill_corrected(
                &self.engine,
                &self.cfg,
                &self.cal,
                &spectrum,
                &mut self.corrected,
            );
            Some(read(&spectrum.with_folded(&self.corrected)))
        } else {
            Some(read(&spectrum))
        };
        let (reading, judged) = read.unzip();
        let fundamental = match &reading {
            Some(Ok(h)) => h.fundamental,
            _ => 0.0,
        };
        let mut h = conv::spec_harmonics(
            f0,
            on_bin,
            band,
            reading,
            thd_n,
            self.cal.sensitivity.unwrap_or(0.0),
        );
        // A density has no level of a tone's to compare.
        let missing: Vec<(u32, f64)> = if self.cfg.level == SpecLevel::Tone {
            tones::tone_lines(Some(&h), self.cfg.level)
                .iter()
                .filter_map(|l| {
                    Some((
                        l.order,
                        tones::missing_db(&self.engine, window, l.hz, l.db?),
                    ))
                })
                .collect()
        } else {
            Vec::new()
        };
        if let Some(s) = &mut self.sine {
            match &judged {
                Some((floor, tones)) => {
                    s.doubts
                        .apply(s.since(), &mut h, *floor, fundamental, tones, &missing);
                }
                None => s.doubts.clear(),
            }
        }
        h.lobe_kept = self.lobe_kept(&h);
        h.louder = self.louder(&h);
        Some(Box::new(h))
    }

    /// Whether a tone `h` reads has bins (columns, multi-resolution) of its own to keep out
    /// of the smoothing, as [`Self::live_levels`] and [`captured_tones`] do.
    fn lobe_kept(&self, h: &SpecHarmonics) -> bool {
        let window = conv::window(self.cfg.window);
        let (fs, n) = (self.fs(), self.engine.finest().config().n);
        tones::tone_lines(Some(h), self.cfg.level)
            .iter()
            .any(|l| match &self.engine {
                Engine::Fixed(_) => harmonic_lobe(h.f0.0, l.order, fs, n, window).is_some(),
                Engine::Multi(_) => true,
            })
    }
}
