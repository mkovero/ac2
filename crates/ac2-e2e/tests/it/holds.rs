//! A curve's peak hold and min / max band are the daemon's: two apps showing the curve draw
//! the same ones, and R in either starts them over for both.

use crate::harness::{Cli, Driver, NAME, R, measuring_kept, noise};
use ac2_proto::FrameData;
use ac2_proto::topic::{HoldKind, Topic};
use ac2_proto::units::MeasId;
use ac2_scene::primitives::Viewport;
use ac2_scene::theme::Theme;
use ac2_ui::state::{AppState, Msg, PaneKind};
use std::time::Instant;

/// Whether the focused transfer pane draws a band behind its curves.
fn band_drawn(s: &AppState) -> bool {
    let now = ac2_ui::scenes::Now {
        instant: Instant::now(),
        wall: ac2_proto::units::WallNs(0),
    };
    let size = Viewport::new(2400.0, 900.0);
    ac2_ui::scenes::transfer(s, s.layout.focus, &Theme::dark(), size, now)
        .scene
        .layers
        .iter()
        .any(|l| !l.bands.is_empty())
}

/// Whether the newest hold `hold` of `meas` has a level in it.
fn held(s: &AppState, meas: MeasId, hold: HoldKind) -> bool {
    let d = s.rig.data.as_ref();
    let f = d.and_then(|d| d.latest.get(&Topic::Hold { meas, hold }));
    matches!(f.map(|f| &f.frame.data), Some(FrameData::Hold(h)) if h.hi.iter().any(|v| v.is_finite()))
}

/// The top of `meas`'s band, column by column.
fn tops(s: &AppState, meas: MeasId) -> Vec<f32> {
    let hold = HoldKind::MinMax;
    let d = s.rig.data.as_ref();
    match d.and_then(|d| d.latest.get(&Topic::Hold { meas, hold })) {
        Some(f) => match &f.frame.data {
            FrameData::Hold(h) => h.hi.clone(),
            _ => Vec::new(),
        },
        None => Vec::new(),
    }
}

#[test]
fn two_apps_draw_one_hold_and_either_starts_it_over() -> R {
    let (daemon, mut d) = measuring_kept()?;
    let cli = Cli::connect(daemon.endpoints())?;
    let _playing = noise(&cli)?;
    let m = d.st.selected_meas().map(|m| m.id).ok_or("measurement")?;
    let mut other = Driver::connect(daemon.client_config(NAME), &daemon.describe())?;
    other.synced()?;
    other.send(Msg::SelectMeas(m));
    if other.st.layout.kind(other.st.layout.focus) != PaneKind::Transfer {
        return Err("the other app's focus is on no transfer pane".into());
    }
    if !band_drawn(&d.st) {
        d.key("M");
    }
    if !other.st.modes().min_max {
        other.key("M");
    }
    d.key("P");
    for (who, app) in [("the first app", &mut d), ("the other app", &mut other)] {
        app.until(&format!("{who} has both"), |s| {
            band_drawn(s) && HoldKind::ALL.iter().all(|&h| held(s, m, h))
        })?;
    }

    // Started over in one app, some column's top falls in the other.
    let before = tops(&other.st, m);
    d.key("R");
    other.until("the other app's band starts over", |s| {
        let now = tops(s, m);
        now.len() == before.len() && now.iter().zip(&before).any(|(n, b)| n < b)
    })?;
    other.until("and is drawn again", band_drawn)?;
    Ok(())
}
