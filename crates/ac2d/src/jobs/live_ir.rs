//! The live impulse response of a transfer job: [`ac2_core::live_ir`] fed beside the
//! transfer curve's own averages, and its `ir` frame. The averages always run, as the
//! curve's do, because a capture keeps the response whether or not anyone watches it; the
//! response is formed from them only when asked for.

use ac2_core::ir_view::amp_db;
use ac2_core::live_ir::LiveIr;
use ac2_core::mtw::{Averaging, SampleGate, StageSpec};
use ac2_proto::frame::{IrFrame, IrMeta};
use ac2_proto::model::IrPeak;
use ac2_proto::units::{Hz, MeasId, Seconds};

use super::stale::{At, Dates};

pub(super) struct IrStage {
    est: LiveIr,
    fs: f64,
    /// Advances whenever the response may have changed. Its blocks are longer than the
    /// curve's, so it changes less often.
    generation: u64,
    dates: Dates,
}

impl IrStage {
    /// Beside a transfer curve of `curve` averaging, whose full-rate stage is `stage`; its
    /// average is stale once it has stood still for `stale_after` samples.
    pub(super) fn new(
        fs: f64,
        curve: Averaging,
        stage: &StageSpec,
        delay_samples: f64,
        stale_after: u64,
    ) -> Result<Self, String> {
        let mut est = LiveIr::new(fs, curve, stage, delay_samples).map_err(|e| e.to_string())?;
        est.set_stale_after(stale_after);
        Ok(Self {
            est,
            fs,
            generation: 0,
            dates: Dates::default(),
        })
    }

    pub(super) fn generation(&self) -> u64 {
        self.generation
    }

    /// What the frame says beside its samples changed (its delay, its config revision).
    pub(super) fn touch(&mut self) {
        self.generation += 1;
    }

    pub(super) fn push(&mut self, start: u64, r: &[f32], m: &[f32], gate: SampleGate) {
        // The curve's push of the same block reports the only error there is.
        if let Ok(o) = self.est.push(start, r, m, gate)
            && (o.blocks_accumulated > 0 || o.restarted || o.stale_changed)
        {
            self.touch();
        }
    }

    pub(super) fn set_delay(&mut self, samples: f64) {
        self.est.set_delay(samples);
        self.touch();
    }

    pub(super) fn restart(&mut self) {
        self.est.restart();
        self.touch();
    }

    pub(super) fn reset_averages(&mut self) {
        self.est.reset_averages();
        self.touch();
    }

    /// The `ir` frame, time zero at the inserted delay `delay_s`; `None` before the first
    /// block. `at`: where the job is.
    pub(super) fn frame(&mut self, meas: MeasId, delay_s: f64, at: At) -> Option<IrFrame> {
        let fs = self.fs;
        let stale = self.dates.age(self.est.stale_newest(), at);
        let r = self.est.response()?;
        let mut f = IrFrame {
            meas,
            meta: IrMeta {
                sample_rate_hz: Hz(fs),
                t0: Seconds(-(r.before as f64) / fs),
                dt: Seconds(1.0 / fs),
                inserted_delay: Seconds(delay_s),
                peak: IrPeak {
                    amplitude: None,
                    etc: None,
                },
                stale,
            },
            linear: r.linear.iter().map(|v| *v as f32).collect(),
            etc: Some(r.envelope.iter().map(|v| amp_db(*v) as f32).collect()),
        };
        // Of the values the app draws: 0 dB is at the peak it draws.
        let (linear, etc) = f.as_decoded();
        f.meta.peak = ac2_traces::readings::ir_peak(&linear, etc.as_deref());
        Some(f)
    }
}
