//! Reducer tests of the frequency range a view starts on and Home goes back to.

use super::*;
use ac2_scene::view::FreqRange;

fn at_rate(t: &mut T, rate: u32) {
    t.remirror(|s| {
        s.stream.open.as_mut().expect("session").sample_rate_hz = rate;
    });
}

/// A 96 kHz session's view runs up to 48 kHz, a 192 kHz one's to 96 kHz; at 48 kHz it is
/// the audio band. Home goes back there, and a range the operator zoomed to stays when
/// the rate changes.
#[test]
fn the_view_runs_up_to_a_high_rate_sessions_nyquist() {
    let mut t = T::new();
    assert_eq!(t.st.nav.target, FreqRange::default());
    at_rate(&mut t, 96_000);
    assert_eq!((t.st.nav.target.lo, t.st.nav.target.hi), (20.0, 48_000.0));
    at_rate(&mut t, 192_000);
    assert_eq!(t.st.nav.target.hi, 96_000.0);
    // Zoomed by hand: Home returns to the session's range, not to 20 kHz.
    t.key("I");
    assert_ne!(t.st.nav.target.hi, 96_000.0);
    t.key("Home");
    assert_eq!(t.st.nav.target.hi, 96_000.0);
    t.key("I");
    let zoomed = t.st.nav.target;
    at_rate(&mut t, 48_000);
    assert_eq!(t.st.nav.target, zoomed, "the operator's range stays");
    t.key("Home");
    assert_eq!(t.st.nav.target, FreqRange::default());
}

/// A 96 kHz range cut on a 48 kHz rig is the operator's still: it is saved uncut, and a
/// 96 kHz rig shows it whole again. Navigating on the cut makes a new range of the operator's.
#[test]
fn a_range_cut_at_a_slower_rigs_nyquist_stays_the_operators() {
    let mut t = T::new();
    at_rate(&mut t, 96_000);
    let wide = FreqRange {
        lo: 100.0,
        hi: 40_000.0,
    };
    t.st.nav = crate::anim::FreqNav::new(wide);
    t.st.view.freq = wide;
    at_rate(&mut t, 48_000);
    assert_eq!(t.st.nav.target.hi, 24_000.0, "drawn within the rig's band");
    assert_eq!(t.st.layout_prefs().freq, wide, "saved as chosen");
    at_rate(&mut t, 96_000);
    assert_eq!(t.st.nav.target, wide, "back whole on the faster rig");
    at_rate(&mut t, 48_000);
    t.key("I");
    let zoomed = t.st.nav.target;
    assert_eq!(t.st.layout_prefs().freq, zoomed);
    at_rate(&mut t, 96_000);
    assert_eq!(t.st.nav.target, zoomed);
}

/// Navigating off a cut range forgets the wide one: coming back to exactly the cut later is
/// the operator's new choice, saved as such, not the old wide range resurrected.
#[test]
fn back_on_the_cut_range_after_navigating_is_the_operators_new_range() {
    let mut t = T::new();
    at_rate(&mut t, 96_000);
    let wide = FreqRange {
        lo: 100.0,
        hi: 40_000.0,
    };
    t.st.nav = crate::anim::FreqNav::new(wide);
    t.st.view.freq = wide;
    at_rate(&mut t, 48_000);
    let cut = t.st.nav.target;
    assert_eq!(t.st.layout_prefs().freq, wide);
    t.key("I");
    assert_ne!(t.st.nav.target, cut);
    // Back exactly on the cut's range (as a pan and zoom can land).
    t.st.nav.set_target(cut);
    t.tick(1.0);
    assert_eq!(t.st.layout_prefs().freq, cut, "what the operator set");
    at_rate(&mut t, 96_000);
    assert_eq!(t.st.nav.target, cut, "no wide range comes back");
}
