//! A measurement's live curves hidden (A) are hidden by the daemon: a second app showing the
//! same measurement leaves them out too, either app shows them again for both, and an app
//! connecting afresh finds them as left.

use crate::harness::{Driver, NAME, R, measuring_kept};
use ac2_proto::units::MeasId;
use ac2_scene::primitives::Viewport;
use ac2_scene::theme::Theme;
use ac2_scene::trace::TraceKey;
use ac2_ui::state::{AppState, Msg, PaneKind};
use std::time::Instant;

const SIZE: Viewport = Viewport::new(2400.0, 900.0);

/// Whether a transfer pane draws `meas`'s live curve (its legend lists it).
fn drawn(s: &AppState, meas: MeasId) -> bool {
    let now = ac2_ui::scenes::Now {
        instant: Instant::now(),
        wall: ac2_proto::units::WallNs(0),
    };
    s.visible_panes()
        .into_iter()
        .filter(|p| s.layout.kind(*p) == PaneKind::Transfer)
        .any(|p| {
            ac2_ui::scenes::transfer(s, p, &Theme::dark(), SIZE, now)
                .legend
                .iter()
                .any(|e| e.key == TraceKey::Live(meas))
        })
}

fn hidden(s: &AppState, meas: MeasId) -> bool {
    s.meas(meas).is_some_and(|m| s.meas_hidden(m))
}

#[test]
fn a_second_app_hides_and_shows_the_same_live_curve() -> R {
    let (daemon, mut d) = measuring_kept()?;
    let m = d.st.selected_meas().map(|m| m.id).ok_or("measurement")?;
    let mut other = Driver::connect(daemon.client_config(NAME), &daemon.describe())?;
    other.synced()?;
    other.send(Msg::SelectMeas(m));
    if !drawn(&other.st, m) {
        let f = other.st.layout.focus;
        other.drop_meas(f, m);
    }
    other.until("the other app draws the live curve", |s| drawn(s, m))?;

    d.key("A");
    d.until("hidden once the daemon keeps it", |s| {
        hidden(s, m) && !drawn(s, m)
    })?;
    other.until("the other app hides it too", |s| {
        hidden(s, m) && !drawn(s, m)
    })?;
    assert!(
        d.st.meas(m).is_some_and(|x| x.running),
        "hidden, it keeps measuring"
    );

    // The other app shows it again, for both.
    other.key("A");
    other.until("shown in the other app", |s| !hidden(s, m) && drawn(s, m))?;
    d.until("shown in the first app", |s| !hidden(s, m) && drawn(s, m))?;

    // Hidden again, and found so by an app connecting afresh.
    d.key("A");
    d.until("hidden again", |s| hidden(s, m))?;
    drop(other);
    drop(d);
    let mut d = Driver::connect(daemon.client_config(NAME), &daemon.describe())?;
    d.synced()?;
    assert!(hidden(&d.st, m));
    Ok(())
}
