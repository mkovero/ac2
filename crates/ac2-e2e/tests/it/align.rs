//! The alignment aid from an empty daemon: two transfer curves aligned in their overlap.

use super::harness::{DEADLINE, Driver, R, measuring_kept};
use ac2_proto::model::{MathExpr, MeasKind};
use ac2_scene::theme::Theme;
use ac2_ui::forms::{FieldId, FormKind};
use ac2_ui::state::{AppState, Msg, Overlay, PaneKind, TransferView};
use std::time::{Duration, Instant};

/// The readout of the alignment view the focused pane shows.
fn readout(s: &AppState) -> Option<ac2_scene::align::Readout> {
    let now = ac2_ui::scenes::Now {
        instant: Instant::now(),
        wall: ac2_proto::units::WallNs(0),
    };
    let size = ac2_scene::primitives::Viewport::new(1200.0, 700.0);
    ac2_ui::scenes::alignment(s, s.layout.focus, &Theme::dark(), size, now).readout
}

/// Waits for the open dialog's band, with the app's frame ticks: its clock, which paces the
/// questions to the daemon, runs on them.
fn band_prefilled(d: &mut Driver) -> R {
    let start = Instant::now();
    loop {
        d.send(Msg::Tick {
            now_s: start.elapsed().as_secs_f64(),
            dt_s: 0.02,
        });
        d.pump();
        match &d.st.overlay {
            Overlay::Form(f) if !f.text(FieldId::AlignFrom).is_empty() => return Ok(()),
            o if start.elapsed() > DEADLINE => {
                return Err(format!("no band prefilled: {o:?}").into());
            }
            _ => std::thread::sleep(Duration::from_millis(20)),
        }
    }
}

/// From an empty daemon: a transfer measurement and its capture (Ctrl+1) are two curves of
/// one path. With the stimulus playing again, Alt+M opens the math dialog on align with A
/// the live curve, B the capture and the band prefilled where they are alike; Enter makes
/// it, and it opens in a pane of its own showing the alignment view: no delay, normal
/// polarity, the two adding fully.
#[test]
fn alignment_from_an_empty_daemon() -> R {
    let (_daemon, mut d) = measuring_kept()?;
    let live = d.st.selected_meas().map(|m| m.id).ok_or("measurement")?;
    d.tf_frames(live, 336)?;
    d.key("Ctrl+1");
    d.until("the capture in slot 1", |s| {
        s.daemon()
            .is_some_and(|x| x.traces.iter().any(|t| t.edit.slot == Some(1)))
    })?;
    d.until("the capture's curve", |s| !s.rig.traces.is_empty())?;
    // A live operand under NO REFERENCE is left out of math (its held average is no longer
    // what the system does), and `measure_from_empty` stopped the stimulus (its level is still
    // set): the live curve needs it playing again for the alignment to have both operands.
    d.arm()?;
    d.play()?;
    // Playing again is new sound, so the live averages start over: wait for a full curve.
    d.tf_frames(live, 336)?;

    d.key("Alt+M");
    band_prefilled(&mut d)?;
    let Overlay::Form(f) = &d.st.overlay else {
        return Err(format!("{:?}", d.st.overlay).into());
    };
    assert_eq!(f.kind, FormKind::Math);
    let rows: Vec<(String, String)> = f
        .fields
        .iter()
        .map(|x| (x.label.clone(), x.display()))
        .collect();
    // The operator, the name and the smoothing, then A and B.
    assert!(rows[0].1.starts_with("↔  aligned"), "{rows:?}");
    assert!(rows[3].1.ends_with("(live)"), "{rows:?}");
    assert!(
        rows[4].1.ends_with(" S1)") && rows[4].1.contains("(stored, "),
        "{rows:?}"
    );
    assert!(!f.text(FieldId::AlignFrom).is_empty(), "{rows:?}");
    assert!(!f.text(FieldId::AlignTo).is_empty(), "{rows:?}");
    assert!(f.text(FieldId::Name).contains(" ↔ "), "{rows:?}");
    d.key("Enter");
    d.until("the alignment, running", |s| {
        s.measurements().iter().any(|m| {
            m.running
                && matches!(&m.config.kind, MeasKind::Math { config }
                    if matches!(config.expr, MathExpr::Align { .. }))
        })
    })?;
    assert_eq!(d.st.layout.views.len(), 1, "a screen of its own");
    let v = d.st.layout.view(d.st.layout.focus).ok_or("focused pane")?;
    assert_eq!(
        (v.kind, v.modes.transfer),
        (PaneKind::Transfer, TransferView::Alignment)
    );
    d.until("the alignment's fit", |s| readout(s).is_some_and(|r| r.fit))?;
    let r = readout(&d.st).ok_or("readout")?;
    // One path twice: no delay. The live curve keeps averaging fresh noise, so the fit may
    // land a few µs off zero, which the readout's third decimal shows on either curve.
    assert!(
        r.headline == "no delay · polarity normal"
            || (r.headline.contains(": delay 0.00") && r.headline.ends_with("polarity normal")),
        "{r:?}"
    );
    assert!(r.lines[0].contains("summation"), "{r:?}");
    d.stop()
}

/// The dialog opened on a live curve that has just begun again and has no result yet: the
/// daemon's first answer is empty, and the band is filled in once the curve is there.
#[test]
fn the_band_is_prefilled_once_the_live_curve_has_begun() -> R {
    let (_daemon, mut d) = measuring_kept()?;
    let live = d.st.selected_meas().map(|m| m.id).ok_or("measurement")?;
    d.tf_frames(live, 336)?;
    d.key("Ctrl+1");
    d.until("the capture's curve", |s| !s.rig.traces.is_empty())?;
    d.arm()?;
    d.play()?;
    d.tf_frames(live, 336)?;
    d.key("R");
    d.key("Alt+M");
    band_prefilled(&mut d)
}
