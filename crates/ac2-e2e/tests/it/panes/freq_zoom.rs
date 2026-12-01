//! The frequency axis kept with the measurement's panes in the daemon: one app's zoom,
//! stored once it rests, comes on in a second app showing the same panes; two apps zooming
//! at once end on one range, each having stored it once.

use crate::harness::{Driver, NAME, R, measuring};
use ac2_proto::Command;
use ac2_proto::model::layout::{AxisSpan, PaneKind as WireKind};
use ac2_proto::units::MeasId;
use ac2_scene::view::FreqRange;
use ac2_ui::conn::Request;
use ac2_ui::state::{AppState, Msg};

/// `msg` through `d` as [`Driver::send`] does it; how many layout stores it sent.
fn send_counting(d: &mut Driver, msg: Msg) -> usize {
    let mut reqs = d.st.update(msg, &d.keys);
    reqs.extend(d.st.sync_link());
    let mut n = 0;
    for (_, r) in reqs {
        if matches!(
            r,
            Request::Call {
                cmd: Command::MeasLayout { .. },
                ..
            }
        ) {
            n += 1;
        }
        d.conn.send(r);
    }
    n
}

/// [`Driver::pump`], counting the layout stores the events made `d` send.
fn pump_counting(d: &mut Driver) -> usize {
    let mut n = 0;
    for e in d.conn.drain() {
        let rig = d.st.active();
        n += send_counting(d, Msg::Conn(rig, Box::new(e)));
    }
    n
}

/// A wheel gesture on `d`'s frequency axis, five steps of `factor` over 0.2 s of its clock,
/// then a tick once it rests; the layout stores it sent while moving and at rest.
fn wheel(d: &mut Driver, factor: f64) -> (usize, usize) {
    let start = d.st.now_s;
    let mut moving = 0;
    for i in 0..5 {
        moving += send_counting(
            d,
            Msg::Zoom {
                about_hz: 1_000.0,
                factor,
            },
        );
        moving += send_counting(
            d,
            Msg::Tick {
                now_s: start + 0.05 * f64::from(i),
                dt_s: 0.05,
            },
        );
    }
    let rest = send_counting(
        d,
        Msg::Tick {
            now_s: start + 1.0,
            dt_s: 0.05,
        },
    );
    (moving, rest)
}

fn span(r: FreqRange) -> AxisSpan {
    AxisSpan { lo: r.lo, hi: r.hi }
}

/// The frequency axis measurement `m`'s layout keeps, as the daemon mirrors it: the range
/// on every frequency pane, `None` for home (or panes that disagree, which never happens).
fn kept(s: &AppState, m: MeasId) -> Option<Option<AxisSpan>> {
    let l = s.meas(m)?.layout.clone()?;
    let axes: Vec<_> = l
        .panes()
        .into_iter()
        .filter(|p| matches!(p.kind, WireKind::Transfer | WireKind::Spectrum))
        .map(|p| p.display.freq_hz)
        .collect();
    let first = *axes.first()?;
    axes.iter().all(|a| *a == first).then_some(first)
}

#[test]
fn a_second_app_follows_a_frequency_zoom_and_two_at_once_end_on_one_range() -> R {
    let (daemon, mut d) = measuring()?;
    let m = d.st.selected_meas().map(|m| m.id).ok_or("measurement")?;
    d.until("the measurement's panes kept", |s| kept(s, m) == Some(None))?;
    let mut other = Driver::connect(daemon.client_config(NAME), &daemon.describe())?;
    other.synced()?;
    other.send(Msg::SelectMeas(m));
    other.until("the panes on the second app", |s| {
        s.pane_layout() == d.st.pane_layout()
    })?;
    let home = other.st.nav.target;

    // One app zooms: nothing goes out while the wheel turns, one store once it rests.
    assert_eq!(wheel(&mut d, 1.5), (0, 1));
    let zoomed = d.st.nav.target;
    assert_ne!(zoomed, home);
    d.until("the daemon keeps the range", |s| {
        kept(s, m) == Some(Some(span(zoomed)))
    })?;
    other.until("the second app on the range", |s| s.nav.target == zoomed)?;

    // Both at once, in and out: each stores once at rest, and both end on one range, the
    // daemon's.
    let (a, b) = (wheel(&mut d, 1.3), wheel(&mut other, 1.0 / 1.3));
    assert_eq!((a, b), ((0, 1), (0, 1)));
    let (mut more_d, mut more_other) = (0, 0);
    let end = std::time::Instant::now() + std::time::Duration::from_secs(10);
    loop {
        more_d += pump_counting(&mut d);
        more_other += pump_counting(&mut other);
        let stored = kept(&d.st, m).flatten();
        if d.st.nav.target == other.st.nav.target
            && stored == Some(span(d.st.nav.target))
            && kept(&other.st, m).flatten() == stored
        {
            break;
        }
        if std::time::Instant::now() > end {
            return Err(format!(
                "no one range: {:?} / {:?}, kept {stored:?}",
                d.st.nav.target, other.st.nav.target
            )
            .into());
        }
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    assert!(
        more_d + more_other <= 1,
        "the echoes answered with stores: {more_d} + {more_other}"
    );
    Ok(())
}
