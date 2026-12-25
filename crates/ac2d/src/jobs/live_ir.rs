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

pub(super) struct IrStage {
    est: LiveIr,
    fs: f64,
    /// Advances whenever the response may have changed. Its blocks are longer than the
    /// curve's, so it changes less often.
    generation: u64,
}

impl IrStage {
    /// Beside a transfer curve of `curve` averaging, whose full-rate stage is `stage`.
    pub(super) fn new(
        fs: f64,
        curve: Averaging,
        stage: &StageSpec,
        delay_samples: f64,
    ) -> Result<Self, String> {
        Ok(Self {
            est: LiveIr::new(fs, curve, stage, delay_samples).map_err(|e| e.to_string())?,
            fs,
            generation: 0,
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
            && (o.blocks_accumulated > 0 || o.restarted)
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
    /// block.
    pub(super) fn frame(&mut self, meas: MeasId, delay_s: f64) -> Option<IrFrame> {
        let fs = self.fs;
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
