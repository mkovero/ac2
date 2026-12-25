//! The SPL / Leq page: where its tables' cells stand.

use super::*;
use ac2_ui::leq_dialog::{BandFocus, Col, Focus, PredictedCol};
use ac2_ui::state::{LeqMsg, Msg};

/// The page of the rig's SPL meter.
fn open(h: &mut Harness<'_, App>) {
    step_until(h, "live frames", live);
    h.key_press_modifiers(Modifiers::SHIFT, Key::L);
    step_until(h, "the SPL / Leq page", |a| a.state.overlay.leq().is_some());
}

fn send(h: &mut Harness<'_, App>, m: LeqMsg) {
    h.state_mut().dispatch(Msg::Leq(m));
    for _ in 0..3 {
        step(h);
    }
}

/// The left edges of the ‹ and › on the line of each `text` drawn, first line first.
fn arrows(h: &Harness<'_, App>, text: &str) -> Vec<Vec<i32>> {
    let lines: Vec<f32> = h
        .query_all_by_label(text)
        .map(|n| n.rect().center().y)
        .collect();
    lines
        .into_iter()
        .map(|y| {
            let mut x: Vec<i32> = ["‹", "›"]
                .iter()
                .flat_map(|a| h.query_all_by_label(a))
                .map(|n| n.rect())
                .filter(|r| (r.center().y - y).abs() < 3.0)
                .map(|r| r.left().round() as i32)
                .collect();
            x.sort_unstable();
            x
        })
        .collect()
}

/// A value's width moves no ‹ or ›: a pointer stepping one stays on it, and the columns
/// read as columns.
#[test]
fn the_arrows_keep_their_place_whatever_the_value() {
    if !have_gpu("the_arrows_keep_their_place_whatever_the_value") {
        return;
    }
    let _rig = Rig::start();
    let mut h = harness(options());
    open(&mut h);
    let length = Focus::Window {
        row: 0,
        col: Col::Length,
    };
    let text = |h: &Harness<'_, App>| {
        let d = h.state().state.overlay.leq().expect("the page");
        d.rows[0].cell(Col::Length)
    };
    let of_window = |h: &Harness<'_, App>| arrows(h, &text(h))[0].clone();
    let (before, first) = (text(&h), of_window(&h));
    assert_eq!(
        first.len(),
        4,
        "the length's and the weighting's: {first:?}"
    );
    for _ in 0..3 {
        send(&mut h, LeqMsg::Cycle(length, 1));
        assert_eq!(of_window(&h), first, "{}", text(&h));
    }
    assert_ne!(text(&h), before);

    // A band window of each band 20 … 200 Hz.
    let meter = Focus::Band(BandFocus::Field(ac2_ui::leq_dialog::BandField::Meter));
    send(&mut h, LeqMsg::Cycle(meter, 2));
    send(
        &mut h,
        LeqMsg::Focus(Focus::Band(BandFocus::Predicted(PredictedCol::Day))),
    );
    let first = arrows(&h, "20 Hz")[0].clone();
    assert_eq!(first.len(), 6, "{first:?}");
    for band in ["31.5 Hz", "40 Hz", "125 Hz", "200 Hz"] {
        assert_eq!(arrows(&h, band)[0], first, "{band}");
    }
}
