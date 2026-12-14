//! The other generators' chips on the bar, and the outputs they own.

use super::stim_gens::{gens, meas_gen};
use super::stim_live::bar;
use super::*;
use crate::conn::GenRef;
use ac2_proto::model::GenKey;

#[test]
fn a_chip_stop_stops_that_generator_only() {
    let mut t = T::new();
    t.go(PaneKind::Transfer);
    gens(
        &mut t,
        vec![
            meas_gen(1, -30.0, &[0], true),
            meas_gen(2, -40.0, &[1], true),
        ],
    );
    let r = bar(&mut t, BarMsg::ChipStop(GenKey::Meas { meas: MeasId(2) }));
    assert!(
        matches!(r.as_slice(), [Request::StimStopGen(g)] if *g == GenRef::meas(MeasId(2))),
        "{r:?}"
    );
    // The shown one plays on.
    assert_eq!(t.st.rig.stimulus.phase, StimPhase::Firing);
}

#[test]
fn a_chip_click_focuses_its_measurement() {
    let mut t = T::new();
    t.go(PaneKind::Transfer);
    gens(&mut t, vec![meas_gen(2, -40.0, &[1], true)]);
    let r = bar(&mut t, BarMsg::Chip(GenKey::Meas { meas: MeasId(2) }));
    let stim = |x: &Request| {
        matches!(
            x,
            Request::StimStopGen(_) | Request::StimStop | Request::StimFire(_)
        )
    };
    assert!(!r.iter().any(stim), "{r:?}");
    assert_eq!(t.st.bar_gen(), GenRef::meas(MeasId(2)));
    assert_eq!(t.st.rig.stimulus.phase, StimPhase::Firing);
}

#[test]
fn an_owned_output_row_does_nothing() {
    let mut t = T::new();
    t.go(PaneKind::Transfer);
    gens(&mut t, vec![meas_gen(2, -40.0, &[1], true)]);
    let rows = t.st.bar_output_rows();
    let owned = rows.iter().find(|r| r.channel == 1).expect("out 2's row");
    assert!(owned.owner.is_some() && !owned.ticked, "{owned:?}");
    let before = t.st.rig.stimulus.outputs.clone();
    let r = bar(&mut t, BarMsg::Output(1));
    assert!(r.is_empty(), "{r:?}");
    assert_eq!(t.st.rig.stimulus.outputs, before);
}

#[test]
fn fullscreen_shows_no_chip_and_space_does_nothing_there() {
    let mut t = T::new();
    t.go(PaneKind::Spectrum);
    gens(&mut t, vec![meas_gen(1, -30.0, &[0], true)]);
    assert_eq!(t.st.stim_bar().gen_chips.len(), 1);
    t.key("W");
    t.key("W");
    assert!(t.st.stage_view());
    // A chip's stop there is no click anyone made: it does nothing.
    let r = bar(&mut t, BarMsg::ChipStop(GenKey::Meas { meas: MeasId(1) }));
    assert!(r.is_empty(), "{r:?}");
    // Space acts on the shown generator alone: the one playing elsewhere plays on.
    let r = t.key("Space");
    assert!(
        !r.iter()
            .any(|x| matches!(x, Request::StimStopGen(g) if *g == GenRef::meas(MeasId(1)))),
        "{r:?}"
    );
}
