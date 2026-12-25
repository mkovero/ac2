//! The sine's bin lock in the app: what the daemon plays and why, read from its generator
//! state, and the lock turned on or off from the bar or the palette.

use ac2_proto::model::{BinLock, GenState, Generator, MeasKind};
use ac2_scene::bin_lock::{Fired, LockShown};

use super::*;

impl AppState {
    /// The daemon's generator state and the generator the bar shows, firing the sine typed
    /// at `freq` with the lock `on_bin`; `None` while it fires anything else (or this sine
    /// before the change is taken). A measurement's generator plays the sine its
    /// measurement stores.
    fn firing_sine(&self, freq: Hz, on_bin: bool) -> Option<(&Generator, &GenState)> {
        let d = self.daemon()?;
        let s = self.shown_gen_state().filter(|s| s.firing)?;
        let m = super::gen_mirror::Mirrored::of(s, Some(d))?;
        let sine = matches!(m.signal, Some((Signal::Sine { freq: f, on_bin: b }, _))
            if f == freq && b == on_bin);
        sine.then_some((&d.generator, s))
    }

    /// The frequency the rig's own sine plays at while it fires.
    pub fn sine_played(&self) -> Option<Hz> {
        let s = self.rig.stimulus.sine;
        let (_, g) = self.firing_sine(s.freq, s.on_bin)?;
        g.played.map(|p| p.freq)
    }

    /// The sine typed at `freq` with the lock `on_bin` as the bar says it: the frequency
    /// played and the lock's state while it fires, each spectrum it judged by name.
    pub fn sine_lock(&self, freq: Hz, on_bin: bool) -> LockShown {
        let g = self.firing_sine(freq, on_bin);
        let names = self.measurements();
        let locks: Vec<(String, BinLock)> = g
            .map(|(g, _)| {
                g.bin_lock
                    .iter()
                    .map(|b| {
                        let name = names.iter().find(|m| m.id == b.meas).map_or_else(
                            || format!("measurement {}", b.meas.0),
                            |m| m.config.name.clone(),
                        );
                        (name, b.lock)
                    })
                    .collect()
            })
            .unwrap_or_default();
        let fired = g.and_then(|(_, s)| s.played).map(|played| Fired {
            played,
            locks: &locks,
            fs: self.open_stream().map(|o| o.sample_rate_hz),
            spectra_running: names
                .iter()
                .any(|m| m.running && matches!(m.config.kind, MeasKind::Spectrum { .. })),
        });
        // Stopped, the lock reads as it will once fired: with every running spectrum on
        // another rig's input there is no spectrum on this rig's clock to lock to.
        let mut spectra = names.iter().filter_map(|m| match &m.config.kind {
            MeasKind::Spectrum { config } if m.running => Some(config.input),
            _ => None,
        });
        let remote_only = spectra.clone().next().is_some()
            && spectra.all(|input| self.remote_input(input).is_some());
        ac2_scene::bin_lock::shown(freq, on_bin, fired.as_ref(), remote_only)
    }

    /// The bar's lock item clicked, or the palette's command: the sine's lock turned on or
    /// off, sent at once while armed or playing (the daemon moves the sine in place), kept
    /// with the measurement shown as every signal change is. The bar shows the new state,
    /// so nothing else says it.
    pub(super) fn toggle_sine_lock(&mut self, out: &mut Vec<Request>) {
        if let Some(why) = self.bar_locked(false) {
            self.warn(why.text());
            return;
        }
        let s = self.rig.stimulus.sine;
        if self.rig.stimulus.generator != SignalKind::Sine {
            self.warn(ac2_scene::bin_lock::NOT_A_SINE);
            return;
        }
        let choice = SignalChoice::Sine {
            freq: s.freq,
            on_bin: !s.on_bin,
        };
        self.choose_signal(choice, out);
    }
}
