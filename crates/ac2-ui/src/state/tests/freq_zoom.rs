//! The frequency axis kept with the measurement's panes: every frequency pane of the layout
//! carries the one range (`PaneDisplay::freq_hz`, `None` on the home range), stored once a
//! zoom or pan rests, never while it moves; another app's range comes on at rest.

use super::meas_layout::*;
use super::*;
use ac2_proto::model::PaneLayout;
use ac2_proto::model::layout as wire;
use ac2_scene::view::FreqRange;

fn tick(t: &mut T, now_s: f64) -> Vec<Request> {
    t.st.apply(Msg::Tick { now_s, dt_s: 0.016 }, &t.keys)
}

/// The frequency axes of `l`'s frequency panes.
fn freq_axes(l: &PaneLayout) -> Vec<Option<wire::AxisSpan>> {
    l.panes()
        .into_iter()
        .filter(|p| {
            matches!(
                p.kind,
                wire::PaneKind::Transfer | wire::PaneKind::Spectrum | wire::PaneKind::Distortion
            )
        })
        .map(|p| p.display.freq_hz)
        .collect()
}

fn span(r: FreqRange) -> Option<wire::AxisSpan> {
    Some(wire::AxisSpan { lo: r.lo, hi: r.hi })
}

/// The daemon answers `TF 1`'s layout call and mirrors `l` back.
fn stored(t: &mut T, l: PaneLayout) {
    t.conn(ConnEvent::Reply {
        what: format!("TF 1: {}", ac2_scene::format::own_panes(3)),
        result: Ok(()),
    });
    let mut s = rig();
    s.measurements[1].layout = Some(l);
    t.conn(mirror(s));
}

/// `TF 1`'s panes on screen, connected to the 48 kHz rig.
fn on_tf1() -> T {
    let mut t = T::fresh();
    t.connect(rig());
    select(&mut t, 2);
    t
}

/// The rig with `TF 1`'s panes on frequency axis `freq`.
fn rig_on(freq: Option<wire::AxisSpan>) -> State {
    let mut s = rig();
    let mut l = three_transfer(2);
    for p in l.panes_mut() {
        p.display.freq_hz = freq;
    }
    s.measurements[1].layout = Some(l);
    s
}

/// Wheel steps, pan drags and held zoom and pan keys send nothing while they come; once
/// they rest the layout goes out once, every frequency pane on the range zoomed to.
#[test]
fn a_frequency_zoom_is_stored_once_it_rests() {
    let mut t = on_tf1();
    assert!(freq_axes(&t.st.pane_layout()).iter().all(Option::is_none));
    let start = t.st.now_s;
    let mut r = Vec::new();
    for i in 0..5 {
        r.extend(t.st.apply(
            Msg::Zoom {
                about_hz: 1_000.0,
                factor: 1.2,
            },
            &t.keys,
        ));
        r.extend(t.st.apply(Msg::Pan { octaves: 0.1 }, &t.keys));
        r.extend(t.key("I"));
        r.extend(t.key("Ctrl+Right"));
        r.extend(tick(&mut t, start + 0.05 * f64::from(i)));
    }
    assert!(layout_calls(&r).is_empty(), "not while it moves: {r:?}");
    let zoomed = t.st.nav.target;
    assert_ne!(zoomed, FreqRange::default());
    let r = tick(&mut t, start + 1.0);
    let calls = layout_calls(&r);
    assert_eq!(calls.len(), 1, "once it rests: {r:?}");
    let sent = calls[0].1.clone().expect("a layout");
    let axes = freq_axes(&sent);
    assert_eq!(axes.len(), 3);
    assert!(axes.iter().all(|a| *a == span(zoomed)), "{axes:?}");
    assert!(layout_calls(&tick(&mut t, start + 2.0)).is_empty());
    stored(&mut t, sent);
    // Home again (a key pressed once, no gesture) is stored as home at once, so a rate
    // change moves it with home.
    let calls = layout_calls(&t.key("Home"));
    assert_eq!(calls.len(), 1);
    let sent = calls[0].1.clone().expect("a layout");
    assert!(freq_axes(&sent).iter().all(Option::is_none));
}

/// Another app's range comes on at rest; one arriving mid-gesture leaves the axis under
/// the pointer, and the gesture's range is what goes out once it rests.
#[test]
fn another_apps_frequency_zoom_comes_on_at_rest() {
    let mut t = on_tf1();
    let theirs = FreqRange {
        lo: 200.0,
        hi: 5_000.0,
    };
    let r = t.conn(mirror(rig_on(span(theirs))));
    assert!(layout_calls(&r).is_empty(), "{r:?}");
    assert_eq!(t.st.nav.target, theirs);
    let start = t.st.now_s;
    t.st.apply(
        Msg::Zoom {
            about_hz: 1_000.0,
            factor: 1.5,
        },
        &t.keys,
    );
    let ours = t.st.nav.target;
    assert_ne!(ours, theirs);
    let r = t.conn(mirror(rig_on(span(FreqRange {
        lo: 30.0,
        hi: 300.0,
    }))));
    assert!(layout_calls(&r).is_empty(), "{r:?}");
    assert_eq!(t.st.nav.target, ours, "the axis stays under the pointer");
    let calls = layout_calls(&tick(&mut t, start + 1.0));
    assert_eq!(calls.len(), 1);
    let sent = calls[0].1.clone().expect("a layout");
    assert!(freq_axes(&sent).iter().all(|a| *a == span(ours)));
}

/// Another measurement's panes bring its range, and back on the first its range returns.
#[test]
fn each_measurements_panes_bring_their_range() {
    let mut s = rig_on(span(FreqRange {
        lo: 100.0,
        hi: 1_000.0,
    }));
    s.measurements.push(meas(4, "TF 2", transfer()));
    s.measurements[3].layout = Some(three_transfer(4));
    let mut t = T::fresh();
    t.connect(s);
    select(&mut t, 2);
    assert_eq!(t.st.nav.target.hi, 1_000.0);
    let r = select(&mut t, 4);
    assert!(layout_calls(&r).is_empty(), "{r:?}");
    assert_eq!(
        t.st.nav.target,
        FreqRange::default(),
        "its panes are on home"
    );
    select(&mut t, 2);
    assert_eq!(t.st.nav.target.hi, 1_000.0);
}

/// A range stored from a 96 kHz session shows cut at 24 kHz on a 48 kHz rig, and a zoom
/// elsewhere aside, the layout this app writes carries it uncut.
#[test]
fn a_range_above_the_rigs_nyquist_shows_cut_and_stays_stored_whole() {
    let wide = FreqRange {
        lo: 100.0,
        hi: 40_000.0,
    };
    let mut t = T::fresh();
    t.connect(rig_on(span(wide)));
    select(&mut t, 2);
    assert_eq!(
        t.st.nav.target,
        FreqRange {
            lo: 100.0,
            hi: 24_000.0
        }
    );
    assert!(
        freq_axes(&t.st.pane_layout())
            .iter()
            .all(|a| *a == span(wide))
    );
    // A pane edit stores the layout: the range in it is the one stored, not the cut.
    let r = t.st.apply(Msg::Command(CommandId::PhaseView), &t.keys);
    let calls = layout_calls(&r);
    assert_eq!(calls.len(), 1, "{r:?}");
    let sent = calls[0].1.clone().expect("a layout");
    assert!(
        freq_axes(&sent).iter().all(|a| *a == span(wide)),
        "{sent:?}"
    );
}

/// Panes on home follow home as the session's rate changes, and store nothing for it.
#[test]
fn panes_on_home_follow_a_rate_change() {
    let mut t = on_tf1();
    let r = t.remirror(|s| {
        s.stream.open.as_mut().expect("session").sample_rate_hz = 96_000;
    });
    assert!(layout_calls(&r).is_empty(), "{r:?}");
    assert_eq!(t.st.nav.target.hi, 48_000.0);
    assert!(freq_axes(&t.st.pane_layout()).iter().all(Option::is_none));
    let later = t.st.now_s + 1.0;
    assert!(layout_calls(&tick(&mut t, later)).is_empty());
}

/// A range another client stored past what a zoom reaches (0.5 Hz – 500 kHz: within what
/// the daemon keeps) shows within 1 Hz and the rig's Nyquist frequency, and is stored as it
/// came.
#[test]
fn a_range_past_the_zoom_limits_shows_within_them_and_stays_stored() {
    let far = FreqRange {
        lo: 0.5,
        hi: 500_000.0,
    };
    let mut t = T::fresh();
    t.connect(rig_on(span(far)));
    select(&mut t, 2);
    assert_eq!(
        t.st.nav.target,
        FreqRange {
            lo: 1.0,
            hi: 24_000.0
        }
    );
    assert!(
        freq_axes(&t.st.pane_layout())
            .iter()
            .all(|a| *a == span(far))
    );
}
