//! A Leq or band history that could not be read from the meter's log: the strip says so
//! while it is missing, and it is asked for again without an operator's hand.

use super::band_strip::{METER, answer, asked, band_view, bands};
use super::leq::{backfill_asked, rebuilt};
use super::leq_strip::{browsing, span_asked, span_reply};
use super::*;
use ac2_proto::frame::LeqFlags;

const UNREAD: &str = "could not be read from the log: daemon did not answer";

fn no_answer<T>() -> Result<T, String> {
    Err("daemon did not answer".into())
}

/// Whether pane `pane`'s picture says its history could not be read.
fn says(t: &T, pane: PaneId) -> bool {
    let now = crate::scenes::Now {
        instant: Instant::now(),
        wall: WallNs(0),
    };
    let size = ac2_scene::primitives::Viewport::new(900.0, 700.0);
    let theme = ac2_scene::theme::Theme::dark();
    let s = crate::scenes::spl_pane(&t.st, pane, &t.keys, &theme, size, now).expect("drawn");
    assert!(s.strip.is_some(), "no strip");
    let mut labels = s.scene.layers.iter().flat_map(|l| &l.labels);
    labels.any(|l| l.text.contains(UNREAD))
}

fn tick(t: &mut T, now_s: f64) -> Vec<Request> {
    t.st.apply(Msg::Tick { now_s, dt_s: 0.016 }, &t.keys)
}

/// The Leq windows' history: said in the live strip until it is there, asked for again
/// after 5 s, then 10 s, one toast for all the tries.
#[test]
fn a_leq_history_not_read_is_said_in_the_strip_and_asked_for_again() {
    let mut t = T::new();
    let (meas, ask) = backfill_asked(&t.conn(mirror(with_spl()))).expect("asked for");
    let data = |seq, at| leq_data_logged(seq, seq, at, 80.0, LeqFlags::LIMIT);
    t.conn(data(40_001, 50_000));
    t.key("Alt+4");
    t.st.modes_mut().leq.history = true;
    t.st.modes_mut().spl = SplMode::Leq;
    let pane = t.st.layout.focus;
    assert!(!says(&t, pane));
    let toasts = t.st.toasts.list.len();
    let fail = |t: &mut T, ask| {
        t.conn(ConnEvent::LeqBackfill {
            meas,
            ask,
            result: no_answer(),
        })
    };
    assert_eq!(backfill_asked(&fail(&mut t, ask)), None, "not at once");
    assert!(says(&t, pane));
    assert_eq!(t.st.toasts.list.len(), toasts + 1);
    // Still there once the toast is gone, and with frames coming in.
    assert_eq!(backfill_asked(&tick(&mut t, 4.9)), None);
    assert_eq!(backfill_asked(&t.conn(data(40_002, 50_001))), None);
    assert!(says(&t, pane));
    let (_, again) = backfill_asked(&tick(&mut t, 5.0)).expect("asked again");
    assert_eq!(backfill_asked(&tick(&mut t, 30.0)), None, "one at a time");
    assert!(says(&t, pane));
    let toasts = t.st.toasts.list.len();
    fail(&mut t, again);
    assert_eq!(t.st.toasts.list.len(), toasts, "said once");
    assert_eq!(backfill_asked(&tick(&mut t, 39.9)), None);
    let (_, third) = backfill_asked(&tick(&mut t, 40.0)).expect("asked a third time");
    t.conn(ConnEvent::LeqBackfill {
        meas,
        ask: third,
        result: Ok(Box::new(rebuilt(600, 50_000))),
    });
    assert!(!says(&t, pane));
    assert_eq!(backfill_asked(&tick(&mut t, 1000.0)), None);
    assert!(t.st.rig.leq.history[&meas].1.oldest().expect("points") < 49_500.0);
}

/// A new link asks at once: what the last one could not read is past.
#[test]
fn a_reconnect_does_not_wait_for_the_next_try() {
    let mut t = T::new();
    let (meas, ask) = backfill_asked(&t.conn(mirror(with_spl()))).expect("asked for");
    t.conn(ConnEvent::LeqBackfill {
        meas,
        ask,
        result: no_answer(),
    });
    t.conn(ConnEvent::Connected {
        target: "local daemon".into(),
        server: "ac2d test".into(),
        client_id: ClientId("c1".into()),
        rig_id: RIG,
        name: "test rig".into(),
    });
    assert!(backfill_asked(&t.conn(mirror(with_spl()))).is_some());
    assert_eq!(backfill_asked(&tick(&mut t, 100.0)), None, "asked once");
}

/// The band strip's, as the Leq windows'.
#[test]
fn a_band_history_not_read_is_said_in_the_strip_and_asked_for_again() {
    let (mut t, pane) = band_view();
    let r = t.st.apply(Msg::Command(CommandId::SplLeqHistory), &t.keys);
    let a = asked(&r)[0];
    assert!(!says(&t, pane));
    let r = t.conn(ConnEvent::BandHistory {
        meas: METER,
        window: a.0,
        ask: a.2,
        result: no_answer(),
    });
    assert!(asked(&r).is_empty());
    assert!(says(&t, pane));
    assert!(asked(&t.conn(bands(2, 50_001, 1))).is_empty());
    assert!(asked(&tick(&mut t, 4.9)).is_empty());
    let b = asked(&tick(&mut t, 5.0));
    assert_eq!((b.len(), b[0].0, b[0].1), (1, a.0, a.1));
    answer(&mut t, b[0], 600);
    assert!(!says(&t, pane));
    assert!(asked(&tick(&mut t, 1000.0)).is_empty());
}

/// A span looked back at: said over the strip while it is missing, asked for again, and
/// past once the strip shows something it has.
#[test]
fn a_span_not_read_is_said_in_the_strip_and_asked_for_again() {
    let (mut t, pane) = browsing();
    let (a, b, step, ask) = span_asked(&t.key("O")).expect("asked");
    let fail = |t: &mut T, ask| {
        t.conn(ConnEvent::LeqSpan {
            meas: MeasId(4),
            ask,
            result: no_answer(),
        });
    };
    fail(&mut t, ask);
    assert!(says(&t, pane));
    assert_eq!(span_asked(&tick(&mut t, 4.9)), None);
    let (a2, b2, step2, again) = span_asked(&tick(&mut t, 5.0)).expect("asked again");
    assert_eq!((a, b, step), (a2, b2, step2));
    let n = ((b - a) / f64::from(step)) as u64;
    t.conn(ConnEvent::LeqSpan {
        meas: MeasId(4),
        ask: again,
        result: Ok(Box::new(span_reply(b as u64, step, n))),
    });
    assert!(!says(&t, pane));
    assert_eq!(span_asked(&tick(&mut t, 1000.0)), None);

    // Live again there is nothing missing, and nothing to ask for.
    for _ in 0..6 {
        if let Some((.., ask)) = span_asked(&t.key("O")) {
            fail(&mut t, ask);
            break;
        }
    }
    assert!(says(&t, pane));
    t.key("Home");
    assert!(!says(&t, pane));
    assert_eq!(span_asked(&tick(&mut t, 2000.0)), None);
}
