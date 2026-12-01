//! A transfer measurement's curve settings (polarity, coherence mask, phase reference) are
//! the daemon's: one app sets them, another app showing the same measurement draws them,
//! and a client connecting afresh finds them.

use crate::harness::{Driver, NAME, R, measuring};
use ac2_proto::model::{CurveRef, Polarity};
use ac2_proto::units::MeasId;
use ac2_scene::primitives::Viewport;
use ac2_scene::theme::Theme;
use ac2_scene::trace::TraceKey;
use ac2_ui::keys::CommandId;
use ac2_ui::state::{AppState, Msg, PaneKind};
use std::time::Instant;

const SIZE: Viewport = Viewport::new(2400.0, 900.0);

/// The tags of `meas`'s live curve in the first transfer pane drawing it.
fn live_tags(s: &AppState, meas: MeasId) -> Option<Vec<String>> {
    let now = ac2_ui::scenes::Now {
        instant: Instant::now(),
        wall: ac2_proto::units::WallNs(0),
    };
    s.visible_panes()
        .into_iter()
        .filter(|p| s.layout.kind(*p) == PaneKind::Transfer)
        .find_map(|p| {
            let scene = ac2_ui::scenes::transfer(s, p, &Theme::dark(), SIZE, now);
            scene
                .legend
                .into_iter()
                .find(|e| e.key == TraceKey::Live(meas))
                .map(|e| e.tags)
        })
}

fn settings(s: &AppState, m: MeasId) -> Option<(Polarity, Option<f64>, Option<CurveRef>)> {
    s.meas(m)
        .map(|m| (m.polarity, m.coherence_mask, m.phase_reference))
}

/// U, the coherence mask and E in one app: a second app connected beside it draws the live
/// curve inverted (its legend's `inv`) and holds the same mask and reference; a third,
/// connecting afresh, finds all three.
#[test]
fn a_second_app_draws_the_live_curves_polarity_mask_and_reference() -> R {
    let (daemon, mut d) = measuring()?;
    let m = d.st.selected_meas().map(|m| m.id).ok_or("measurement")?;
    let mut other = Driver::connect(daemon.client_config(NAME), &daemon.describe())?;
    other.synced()?;
    other.send(Msg::SelectMeas(m));
    if live_tags(&other.st, m).is_none() {
        let f = other.st.layout.focus;
        other.drop_meas(f, m);
    }
    assert_eq!(settings(&other.st, m), Some((Polarity::Normal, None, None)));
    other.until("the live curve drawn as measured", |s| {
        live_tags(s, m).is_some_and(|t| !t.contains(&"inv".to_string()))
    })?;

    assert_eq!(d.st.layout.focus_kind(), PaneKind::Transfer);
    d.key("U");
    d.send(Msg::Command(CommandId::CoherenceMask));
    d.key("E");
    let want = Some((
        Polarity::Inverted,
        Some(0.3),
        Some(CurveRef::Live { meas: m }),
    ));
    d.until("the daemon keeps all three", |s| settings(s, m) == want)?;
    assert!(
        live_tags(&d.st, m).is_some_and(|t| t.contains(&"inv".to_string())),
        "{:?}",
        live_tags(&d.st, m)
    );

    other.until("the other app holds all three", |s| settings(s, m) == want)?;
    other.until("the other app draws the live curve inverted", |s| {
        live_tags(s, m).is_some_and(|t| t.contains(&"inv".to_string()))
    })?;
    drop(other);
    drop(d);

    let mut d = Driver::connect(daemon.client_config(NAME), &daemon.describe())?;
    d.synced()?;
    assert_eq!(settings(&d.st, m), want);
    Ok(())
}
