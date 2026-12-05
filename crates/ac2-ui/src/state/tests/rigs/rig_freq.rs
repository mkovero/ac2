//! The frequency axis and the pictures' framing are the screen's: a message of a rig in the
//! background, handled with that rig in `rig`, leaves them as the rig shown has them.

use super::*;
use ac2_scene::view::FreqRange;

/// The shown screen's frequency axis: target, drawn range, home, rate, a cut range's choice.
type Axis = (
    FreqRange,
    FreqRange,
    FreqRange,
    Option<u32>,
    Option<(FreqRange, FreqRange)>,
);

fn axis(t: &T) -> Axis {
    (
        t.st.nav.target,
        t.st.view.freq,
        t.st.freq_home,
        t.st.freq_rate,
        t.st.freq_uncut,
    )
}

fn at_rate(s: &mut State, rate: u32) {
    s.stream.open.as_mut().expect("session").sample_rate_hz = rate;
}

/// Frame ticks until the axis spring rests.
fn settle(t: &mut T, now_s: &mut f64) {
    for _ in 0..200 {
        *now_s += 0.05;
        t.st.apply(
            Msg::Tick {
                now_s: *now_s,
                dt_s: 0.05,
            },
            &t.keys,
        );
    }
}

/// pupu's link busy as a rig retrying or measuring makes it, each message followed by a frame
/// tick of the app: the axis stays as it was before every one.
fn pupu_busy_leaves_the_axis(t: &mut T, now_s: &mut f64, pupu_state: Option<&State>) {
    let before = axis(t);
    let mut events = vec![
        ConnEvent::Connecting {
            target: "pupu".into(),
        },
        ConnEvent::Failed {
            down: ac2_scene::chrome::RigDown::Unreachable,
            target: "pupu".into(),
            error: "not responding".into(),
            retry_in: std::time::Duration::from_secs(2),
        },
        levels(-20.0),
        spectrum_at(1, -30.0),
    ];
    if let Some(s) = pupu_state {
        events.insert(0, mirror_of(s.clone(), 1, Some("c2")));
        events.push(mirror_of(s.clone(), 1, Some("c2")));
    }
    for (i, e) in events.into_iter().enumerate() {
        to(t, PUPU, e);
        assert_eq!(axis(t), before, "after pupu's message {i}");
        *now_s += 0.05;
        t.st.apply(
            Msg::Tick {
                now_s: *now_s,
                dt_s: 0.05,
            },
            &t.keys,
        );
        assert_eq!(axis(t), before, "after the tick after pupu's message {i}");
    }
}

/// The rig shown at 96 kHz runs its axis to 48 kHz; pupu with no stream (its home the audio
/// band) moves it neither with its connection nor with its frames.
#[test]
fn a_background_rig_without_a_stream_leaves_the_shown_axis() {
    let mut t = two_rigs();
    let mut now_s = 0.0;
    t.remirror(|s| at_rate(s, 96_000));
    settle(&mut t, &mut now_s);
    assert_eq!(t.st.nav.target.hi, 48_000.0);
    assert_eq!(t.st.view.freq, t.st.nav.target);
    pupu_busy_leaves_the_axis(&mut t, &mut now_s, None);
}

/// The rig shown with no stream stays on the audio band while pupu, at 96 kHz, mirrors and
/// sends frames.
#[test]
fn a_faster_background_rig_leaves_the_shown_axis() {
    let mut t = two_rigs();
    let mut now_s = 0.0;
    t.remirror(|s| s.stream.open = None);
    settle(&mut t, &mut now_s);
    assert_eq!(t.st.nav.target, FreqRange::default());
    let mut fast = paired(daemon_state());
    at_rate(&mut fast, 96_000);
    pupu_busy_leaves_the_axis(&mut t, &mut now_s, Some(&fast));
}

/// A range the operator zoomed to stays, and so does a wide one cut at the shown rig's
/// Nyquist frequency (kept to show whole on a faster rig), while a 96 kHz rig in the
/// background is busy.
#[test]
fn the_operators_range_and_its_cut_survive_a_background_rig() {
    let mut t = two_rigs();
    let mut now_s = 0.0;
    let mut fast = paired(daemon_state());
    at_rate(&mut fast, 96_000);
    t.key("I");
    settle(&mut t, &mut now_s);
    assert_ne!(t.st.nav.target, t.st.freq_home, "zoomed");
    pupu_busy_leaves_the_axis(&mut t, &mut now_s, Some(&fast));

    t.remirror(|s| at_rate(s, 96_000));
    let wide = FreqRange {
        lo: 100.0,
        hi: 40_000.0,
    };
    t.st.nav = crate::anim::FreqNav::new(wide);
    t.st.view.freq = wide;
    t.remirror(|s| at_rate(s, 48_000));
    settle(&mut t, &mut now_s);
    assert_eq!(t.st.nav.target.hi, 24_000.0, "cut at the shown rig's band");
    assert_eq!(t.st.chosen_freq(), wide);
    pupu_busy_leaves_the_axis(&mut t, &mut now_s, Some(&fast));
    assert_eq!(
        t.st.chosen_freq(),
        wide,
        "the wide range is still the choice"
    );
}

/// The IR axes the operator zoomed on the shown rig's IR pane stay while pupu's link is
/// busy and after the shown rig's next messages: pupu's messages do not make the pane's
/// picture new, so neither they nor the way back frame it.
#[test]
fn a_background_rig_leaves_the_shown_ir_zoom() {
    let mut t = two_rigs();
    let mut now_s = 0.0;
    t.conn(crate::state::tests::ir_nav_tests::ir_event(1));
    t.key("Alt+3");
    t.key("I");
    let pane = t.ir_pane();
    let zoomed = t.st.pane_modes(pane).ir;
    assert!(zoomed.time_ms.is_some(), "zoomed");
    let framed = t.st.level_axes.framed.get(&pane).cloned();
    assert!(framed.is_some(), "the IR picture framed once");
    for e in [
        levels(-20.0),
        ConnEvent::Connecting {
            target: "pupu".into(),
        },
    ] {
        to(&mut t, PUPU, e);
        assert_eq!(t.st.pane_modes(pane).ir, zoomed);
        // The shown rig's own messages after: a frame tick, its next IR frame.
        now_s += 0.05;
        t.st.apply(Msg::Tick { now_s, dt_s: 0.05 }, &t.keys);
        t.conn(crate::state::tests::ir_nav_tests::ir_event(1));
        assert_eq!(t.st.pane_modes(pane).ir, zoomed);
        assert_eq!(t.st.level_axes.framed.get(&pane).cloned(), framed);
    }
}
