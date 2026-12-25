//! The reducer's side of the stimulus signal rows of Settings › Audio I/O.

use ac2_scene::stimulus::{SignalKind, SignalRow};

use super::{AppState, Overlay};

impl AppState {
    /// A stimulus signal row acted on: ←/→ (`d`) on a choice row, Enter on the frequency
    /// row. It changes what a new measurement starts from, whatever is armed or plays.
    pub(super) fn signal_row(&mut self, row: SignalRow, d: i32) {
        if !self.connected() {
            self.warn("not connected");
            return;
        }
        let rate = self
            .daemon()
            .and_then(|s| s.stream.open.as_ref())
            .map(|o| o.sample_rate_hz);
        let mut p = self.stimulus_default();
        match row {
            SignalRow::Signal => p.signal = SignalKind::step(p.signal, d),
            SignalRow::Frequency => {
                let Overlay::Settings(s) = &mut self.overlay else {
                    return;
                };
                let Some(freq) = s.signal.enter(rate) else {
                    return;
                };
                p.sine.freq = freq;
            }
        }
        self.set_stimulus_default(p);
    }
}
