//! The reducer's side of the stimulus signal rows of Settings › Audio I/O.

use ac2_scene::stim_bar::{parse_period, typed_band};
use ac2_scene::stimulus::{SignalKind, SignalRow, typed_sine_freq};

use super::{AppState, Overlay};

impl AppState {
    /// A stimulus signal row acted on: ←/→ (`d`) on a choice row, Enter on a typed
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
        let Overlay::Settings(s) = &mut self.overlay else {
            return;
        };
        // What Enter sets is on the screen: a row the default signal does not use is not.
        if !SignalRow::shown(p.signal).contains(&row) {
            return;
        }
        let read = match row {
            SignalRow::Signal => {
                p.signal = SignalKind::step(p.signal, d);
                Some(())
            }
            SignalRow::Frequency => s
                .signal
                .enter(|t| typed_sine_freq(t, rate))
                .map(|f| p.sine.freq = f),
            SignalRow::Band => s.signal.enter(|t| typed_band(t, rate)).map(|b| p.band = b),
            SignalRow::Period => s.signal.enter(parse_period).map(|n| p.period = n),
        };
        if read.is_none() {
            return;
        }
        self.set_stimulus_default(p);
    }
}
