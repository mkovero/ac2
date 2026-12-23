//! What the daemon hands the output path: a generator or a train of sweeps as a
//! [`SignalSource`], the generator's level control as the handle's [`LevelSink`], and the
//! level ceiling. The lease gate lives in the handle, per slot: the callback fades a slot
//! whose deadline passed, so an expired lease silences the output even if the control
//! thread is stuck.

use ac2_audio::{LevelError, LevelSink, MaxLevel, SignalSource, SourceLevel};
use ac2_core::generator::{Generator, LevelControl, dbfs_to_rms, rms_to_dbfs};
use std::sync::Arc;

/// An `ac2-core` generator on the audio thread. `fill` allocates, locks and blocks
/// nothing.
pub(crate) struct CoreSource(pub(crate) Generator);

impl SignalSource for CoreSource {
    fn fill(&mut self, out: &mut [f32]) {
        self.0.fill(out);
    }

    fn sweeps(&self) -> bool {
        self.0.sweeps()
    }
}

/// A generator's level control as the handle sets it, once the handle admitted the level.
struct CoreLevel {
    control: LevelControl,
    /// The ceiling the generator was built with: a level the handle admitted at its own
    /// ceiling may come back from dB a few ulps above it.
    ceiling_dbfs: f64,
}

impl LevelSink for CoreLevel {
    fn set_rms(&self, rms: f64) {
        let mut db = rms_to_dbfs(rms);
        if db > self.ceiling_dbfs && db - self.ceiling_dbfs < 1e-9 {
            db = self.ceiling_dbfs;
        }
        if let Err(e) = self.control.set_level_dbfs(db) {
            tracing::warn!("generator level {db:.2} dBFS not taken: {e}");
        }
    }
}

/// What `g`, built at `level_dbfs` under `ceiling_dbfs`, declares to its slot: its level,
/// its crest and its level control.
pub(crate) fn controlled_level(g: &Generator, level_dbfs: f64, ceiling_dbfs: f64) -> SourceLevel {
    SourceLevel::controlled(
        dbfs_to_rms(level_dbfs),
        g.crest_factor(),
        Arc::new(CoreLevel {
            control: g.level_control(),
            ceiling_dbfs,
        }),
    )
}

/// What a source with no level control played at `level_dbfs` with `crest` declares.
pub(crate) fn fixed_level(level_dbfs: f64, crest: f64) -> SourceLevel {
    SourceLevel::fixed(dbfs_to_rms(level_dbfs), crest)
}

/// `count` synchronised sweeps, each followed by `gap` samples of silence: one generator
/// per sweep (a sweep generator plays once), all built before the train is handed to the
/// audio thread.
pub(crate) struct SweepTrain {
    sweeps: Vec<Generator>,
    sweep_len: usize,
    gap: usize,
    /// Sweep playing (or whose gap is playing).
    index: usize,
    /// Samples into the current sweep + gap.
    pos: usize,
}

impl SweepTrain {
    pub(crate) fn new(sweeps: Vec<Generator>, sweep_len: usize, gap: usize) -> Self {
        Self {
            sweeps,
            sweep_len,
            gap,
            index: 0,
            pos: 0,
        }
    }
}

impl SignalSource for SweepTrain {
    fn fill(&mut self, out: &mut [f32]) {
        let mut done = 0;
        while done < out.len() {
            let Some(g) = self.sweeps.get_mut(self.index) else {
                out[done..].fill(0.0);
                return;
            };
            let rest = out.len() - done;
            let n = if self.pos < self.sweep_len {
                let n = rest.min(self.sweep_len - self.pos);
                g.fill(&mut out[done..done + n]);
                n
            } else {
                let n = rest.min(self.sweep_len + self.gap - self.pos);
                out[done..done + n].fill(0.0);
                n
            };
            done += n;
            self.pos += n;
            if self.pos >= self.sweep_len + self.gap {
                self.index += 1;
                self.pos = 0;
            }
        }
    }

    fn sweeps(&self) -> bool {
        self.sweeps.iter().any(Generator::sweeps)
    }
}

/// The sample-peak limit the output path enforces for an RMS ceiling
/// ([`ac2_core::generator::peak_limit_db`]).
pub(crate) fn peak_limit(ceiling_dbfs: f64) -> Result<MaxLevel, LevelError> {
    if !ceiling_dbfs.is_finite() {
        return Err(LevelError::NotFinite);
    }
    MaxLevel::from_peak_db(ac2_core::generator::peak_limit_db(ceiling_dbfs))
}

#[cfg(test)]
mod tests {
    use super::*;
    use ac2_core::generator::{BandLimit, GeneratorConfig, Signal};

    fn sine(level_dbfs: f64, ceiling_dbfs: f64) -> Generator {
        Generator::new(&GeneratorConfig {
            signal: Signal::Sine { freq_hz: 1000.0 },
            sample_rate: 48_000.0,
            seed: 1,
            band: BandLimit::NONE,
            level_dbfs,
            ceiling_dbfs,
        })
        .expect("generator")
    }

    #[test]
    fn a_sweep_train_plays_each_sweep_after_its_gap() {
        use ac2_core::generator::EssConfig;
        let fs = 48_000.0;
        let ess = EssConfig {
            start_hz: 100.0,
            end_hz: 1000.0,
            duration_s: 0.1,
            fade_in_s: 0.005,
            fade_out_s: 0.005,
        };
        let plan = ac2_core::generator::EssPlan::new(&ess, fs).expect("plan");
        let make = || {
            Generator::new(&GeneratorConfig {
                signal: Signal::Ess(ess),
                sample_rate: fs,
                seed: 1,
                band: BandLimit::NONE,
                level_dbfs: -20.0,
                ceiling_dbfs: -10.0,
            })
            .expect("sweep")
        };
        let gap = 1000;
        let mut t = SweepTrain::new(vec![make(), make()], plan.len, gap);
        let mut out = vec![1.0f32; 2 * (plan.len + gap) + 500];
        // Odd block sizes: the train does not depend on how the stream is cut.
        for c in out.chunks_mut(97) {
            SignalSource::fill(&mut t, c);
        }
        let mut one = vec![0.0f32; plan.len];
        make().fill(&mut one);
        let second = plan.len + gap;
        assert_eq!(&out[..plan.len], &one[..]);
        assert!(out[plan.len..second].iter().all(|v| *v == 0.0));
        assert_eq!(&out[second..second + plan.len], &one[..]);
        assert!(out[second + plan.len..].iter().all(|v| *v == 0.0));
    }

    #[test]
    fn the_level_sink_sets_the_generator_and_takes_its_ceiling_exactly() {
        let g = sine(-30.0, -12.0);
        let lc = g.level_control();
        let level = controlled_level(&g, -30.0, -12.0);
        assert!((level.rms() - dbfs_to_rms(-30.0)).abs() < 1e-15);
        assert!((level.crest() - std::f64::consts::SQRT_2).abs() < 1e-9);
        let (mut h, _port) = ac2_audio::generator(1).expect("outputs");
        h.set_ceiling_rms(dbfs_to_rms(-12.0)).expect("ceiling");
        h.set_source(
            ac2_audio::Slot::FIRST,
            Box::new(CoreSource(g)),
            level.clone(),
        )
        .expect("within the ceiling");
        h.set_level(ac2_audio::Slot::FIRST, dbfs_to_rms(-20.0))
            .expect("level");
        assert!((lc.level_dbfs() + 20.0).abs() < 1e-9);
        // At the ceiling exactly: the round trip through dB must not refuse it.
        h.set_level(ac2_audio::Slot::FIRST, dbfs_to_rms(-12.0))
            .expect("the ceiling");
        assert!((lc.level_dbfs() + 12.0).abs() < 1e-9);
        assert!(
            h.set_level(ac2_audio::Slot::FIRST, dbfs_to_rms(-11.9))
                .is_err()
        );
    }

    #[test]
    fn peak_limit_follows_ceiling() {
        let m = peak_limit(-20.0).expect("finite");
        // -20 dBFS RMS = 0.0707 FS RMS; × 6 = 0.424 FS peak ≈ -7.4 dB.
        assert!(
            (m.peak_db() - (20.0 * (0.1 * std::f64::consts::FRAC_1_SQRT_2 * 6.0f64).log10())).abs()
                < 1e-9
        );
        assert_eq!(peak_limit(0.0).expect("finite").peak_db(), 0.0);
        assert!(peak_limit(f64::NAN).is_err());
    }
}
