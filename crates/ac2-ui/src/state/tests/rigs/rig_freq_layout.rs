//! A rig in the background keeps its own panes' layout, frequency range included: its
//! traffic (another client's layout edits, frames, its link coming and going) neither
//! sends it a layout nor puts anything of its own on the screen up. Its range comes on
//! screen when it is shown, and the screen left keeps the operator's.

use super::*;
use ac2_proto::model::PaneLayout;
use ac2_proto::model::layout as wire;
use ac2_proto::model::layout::AxisSpan;
use ac2_scene::view::FreqRange;

/// The layout calls among `r`, by rig.
pub(super) fn layout_calls(r: &[(RigId, Request)]) -> Vec<(RigId, MeasId, Option<PaneLayout>)> {
    r.iter()
        .filter_map(|(rig, q)| match q {
            Request::Call {
                cmd: Command::MeasLayout { meas, layout, .. },
                ..
            } => Some((*rig, *meas, layout.clone())),
            _ => None,
        })
        .collect()
}

/// `l` with every frequency pane stored on `freq`.
pub(super) fn with_freq(l: &PaneLayout, freq: Option<AxisSpan>) -> PaneLayout {
    let mut l = l.clone();
    for p in l.panes_mut() {
        if matches!(
            p.kind,
            wire::PaneKind::Transfer | wire::PaneKind::Spectrum | wire::PaneKind::Distortion
        ) {
            p.display.freq_hz = freq;
        }
    }
    l
}

/// Pupu's state at `rate`, its measurement `meas` laid out as `l`.
pub(super) fn pupu_state(rate: u32, meas: MeasId, l: Option<&PaneLayout>) -> State {
    let mut s = with_spl();
    s.stream.open.as_mut().expect("session").sample_rate_hz = rate;
    for m in &mut s.measurements {
        if m.id == meas {
            m.layout = l.cloned();
        }
    }
    s
}

/// Pupu shown once (its first screen stored on its first measurement, the call answered
/// and mirrored), then the first rig shown again. Returns that measurement and its layout.
pub(super) fn pupu_laid_out(t: &mut T) -> (MeasId, PaneLayout) {
    let r = pick(t, RigRow::Rig(PUPU));
    let calls = layout_calls(&r);
    let [(rig, meas, Some(l))] = calls.as_slice() else {
        panic!("one layout stored on pupu: {r:?}");
    };
    assert_eq!(*rig, PUPU);
    for (_, q) in &r {
        if let Request::Call {
            cmd: Command::MeasLayout { .. },
            what,
        } = q
        {
            to(
                t,
                PUPU,
                ConnEvent::Reply {
                    what: what.clone(),
                    result: Ok(()),
                },
            );
        }
    }
    to(t, PUPU, mirror(pupu_state(48_000, *meas, Some(l))));
    let back = pick(t, RigRow::Rig(RIG));
    assert!(layout_calls(&back).is_empty(), "{back:?}");
    (*meas, l.clone())
}

/// What of the screen up pupu's traffic must leave: the axis and the panes.
type Screen = (
    FreqRange,
    FreqRange,
    FreqRange,
    Option<u32>,
    Option<(FreqRange, FreqRange)>,
    PaneNode,
    BTreeMap<PaneId, View>,
);

fn screen(t: &T) -> Screen {
    (
        t.st.nav.target,
        t.st.view.freq,
        t.st.freq_home,
        t.st.freq_rate,
        t.st.freq_uncut,
        t.st.layout.root.clone(),
        t.st.layout.views.clone(),
    )
}

pub(super) fn tick(t: &mut T, now_s: &mut f64) -> Vec<(RigId, Request)> {
    *now_s += 0.05;
    t.st.update(
        Msg::Tick {
            now_s: *now_s,
            dt_s: 0.05,
        },
        &t.keys,
    )
}

/// Pupu's traffic at `rate`: another client lays its measurement out on another range,
/// then on its home range, then back; frames; its link drops and comes back. No layout
/// call goes anywhere and the screen up stays, after each message and the tick after it.
fn pupu_traffic(t: &mut T, now_s: &mut f64, rate: u32, meas: MeasId, l: &PaneLayout) {
    let before = screen(t);
    let span = Some(AxisSpan {
        lo: 100.0,
        hi: 1_000.0,
    });
    let events = [
        mirror(pupu_state(rate, meas, Some(&with_freq(l, span)))),
        spectrum_at(7, -30.0),
        mirror(pupu_state(rate, meas, Some(&with_freq(l, None)))),
        levels(-20.0),
        ConnEvent::Failed {
            down: ac2_scene::chrome::RigDown::Unreachable,
            target: "pupu".into(),
            error: "not responding".into(),
            retry_in: std::time::Duration::from_secs(2),
        },
        ConnEvent::Connecting {
            target: "pupu".into(),
        },
        mirror(pupu_state(rate, meas, Some(l))),
    ];
    for (i, e) in events.into_iter().enumerate() {
        let r = to(t, PUPU, e);
        assert!(layout_calls(&r).is_empty(), "message {i} at {rate}: {r:?}");
        assert!(screen(t) == before, "message {i} at {rate}");
        let r = tick(t, now_s);
        assert!(layout_calls(&r).is_empty(), "tick {i} at {rate}: {r:?}");
        assert!(screen(t) == before, "tick {i} at {rate}");
    }
}

/// Pupu's traffic, at its rate or another, sends no layout and leaves the screen up and its
/// axis: zoomed, at home, at a home equal to pupu's, and at a home above it.
#[test]
fn background_traffic_sends_no_layout_and_leaves_the_screen_up() {
    let mut t = two_mirrored();
    let mut now_s = 0.0;
    let (meas, l) = pupu_laid_out(&mut t);
    // Zoomed on 48 kHz.
    t.key("I");
    for _ in 0..100 {
        tick(&mut t, &mut now_s);
    }
    assert_ne!(t.st.nav.target, t.st.freq_home);
    pupu_traffic(&mut t, &mut now_s, 96_000, meas, &l);
    pupu_traffic(&mut t, &mut now_s, 48_000, meas, &l);
    // At home, the same home as pupu's at 48 kHz.
    t.key("Home");
    for _ in 0..100 {
        tick(&mut t, &mut now_s);
    }
    assert_eq!(t.st.nav.target, FreqRange::default());
    pupu_traffic(&mut t, &mut now_s, 48_000, meas, &l);
    pupu_traffic(&mut t, &mut now_s, 96_000, meas, &l);
    // At home on 96 kHz, above pupu's.
    t.remirror(|s| {
        s.stream.open.as_mut().expect("session").sample_rate_hz = 96_000;
    });
    for _ in 0..100 {
        tick(&mut t, &mut now_s);
    }
    assert_eq!(t.st.nav.target.hi, 48_000.0);
    pupu_traffic(&mut t, &mut now_s, 48_000, meas, &l);
    pupu_traffic(&mut t, &mut now_s, 96_000, meas, &l);
}

/// Shown again, pupu's screen takes the layout another client gave its measurement
/// meanwhile, on its range at its rate; the first rig shown again is on the range the
/// operator left it on.
#[test]
fn a_rig_shown_brings_its_own_range_and_back_the_screen_left_keeps_its_own() {
    let mut t = two_mirrored();
    let mut now_s = 0.0;
    let (meas, l) = pupu_laid_out(&mut t);
    t.key("I");
    for _ in 0..100 {
        tick(&mut t, &mut now_s);
    }
    let zoomed = t.st.nav.target;
    let span = AxisSpan {
        lo: 200.0,
        hi: 30_000.0,
    };
    let theirs = with_freq(&l, Some(span));
    let r = to(
        &mut t,
        PUPU,
        mirror(pupu_state(96_000, meas, Some(&theirs))),
    );
    assert!(layout_calls(&r).is_empty(), "{r:?}");
    assert_eq!(t.st.nav.target, zoomed);

    let r = pick(&mut t, RigRow::Rig(PUPU));
    assert!(layout_calls(&r).is_empty(), "nothing stored back: {r:?}");
    let want = FreqRange {
        lo: 200.0,
        hi: 30_000.0,
    };
    assert_eq!(t.st.nav.target, want, "pupu's range, whole at 96 kHz");
    assert_eq!(t.st.freq_rate, Some(96_000));
    assert_eq!(t.st.freq_home.hi, 48_000.0);
    assert_eq!(t.st.pane_layout(), theirs, "pupu's panes as laid out");
    for _ in 0..100 {
        let r = tick(&mut t, &mut now_s);
        assert!(layout_calls(&r).is_empty(), "{r:?}");
    }
    assert_eq!(t.st.view.freq, want);

    let r = pick(&mut t, RigRow::Rig(RIG));
    assert!(layout_calls(&r).is_empty(), "{r:?}");
    assert_eq!(t.st.nav.target, zoomed, "the range the operator left");
    assert_eq!(t.st.view.freq, zoomed);
    assert_eq!(t.st.freq_rate, Some(48_000));
    assert_eq!(t.st.freq_home, FreqRange::default());
    // And pupu again: its screen as left, on its range.
    pick(&mut t, RigRow::Rig(PUPU));
    assert_eq!(t.st.nav.target, want);
}
