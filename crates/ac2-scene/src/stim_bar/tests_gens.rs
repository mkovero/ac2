//! The bar with generators per measurement: the focused one in full, the others as chips.

use ac2_proto::model::{GenKey, Signal};
use ac2_proto::units::{Dbfs, Hz, MeasId, Rev};

use super::tests::{at, line};
use super::*;
use crate::stimulus::Elsewhere;

fn meas(id: u32) -> GenKey {
    GenKey::Meas { meas: MeasId(id) }
}

const PINK_PA: OtherGen<'static> = OtherGen {
    name: Some("Pink PA"),
    key: GenKey::Meas { meas: MeasId(2) },
    firing: true,
    level: Dbfs(-30.0),
};
const ROOM_RTA: OtherGen<'static> = OtherGen {
    name: Some("Room RTA"),
    key: GenKey::Meas { meas: MeasId(3) },
    firing: false,
    level: Dbfs(-40.0),
};
const ADHOC_GEN: OtherGen<'static> = OtherGen {
    name: None,
    key: GenKey::Adhoc { lease: Rev(7) },
    firing: true,
    level: Dbfs(-20.0),
};

/// The design's line, without trims: the focused measurement's sine armed on two
/// outputs, a playing and an armed measurement of the same rig beside it.
fn studer() -> BarInputs<'static> {
    BarInputs {
        plays: Plays::Generator {
            signal: Signal::Sine {
                freq: Hz(1000.0),
                on_bin: false,
            },
            band: None,
        },
        level: Dbfs(-8.0),
        outputs: &[2, 3],
        source: BarSource::Meas("Studer link"),
        others: &[ROOM_RTA, PINK_PA],
        ..at(StimState::Armed)
    }
}

/// Every hover the tests below build, for the one-line, 80-character check.
fn tips(b: &StimBar) -> Vec<String> {
    let mut v: Vec<String> = b
        .gen_chips
        .iter()
        .flat_map(|c| [c.tip.clone(), c.stop_tip.clone()])
        .collect();
    v.extend(b.gen_more.as_ref().map(|m| m.tip.clone()));
    v.push(b.stop_tip.clone());
    v.push(b.level.tip.clone());
    v.extend(b.source.as_ref().map(|s| s.tip.clone()));
    v
}

fn assert_tips_fit(b: &StimBar) {
    for t in tips(b) {
        assert!(
            !t.contains('\n') && t.chars().count() <= 80,
            "hover too long or not one line: {t:?}"
        );
    }
}

#[test]
fn the_bar_shows_the_focused_generator_and_chips_for_the_others() {
    let b = bar(&studer());
    assert_eq!(
        b.source.as_ref().map(|s| s.text.as_str()),
        Some("Studer link")
    );
    assert_eq!(
        line(&b),
        "ARMED | Sine | 1000 Hz | −8.0 dBFS | max −10.0 dBFS | out 3, 4 | Space disarms | ▶ \
         Fire: Enter | ▶ Pink PA −30.0 dBFS ■ | Room RTA armed −40.0 dBFS ■ | ■ Stop stimulus: \
         Shift+Esc"
    );
    // No trim anywhere: the outputs read by name alone.
    assert_eq!(b.outputs.text, "out 3, 4");
    assert_eq!(b.gen_chips[0].key, meas(2));
    assert_eq!(b.gen_chips[1].key, meas(3));
    assert_tips_fit(&b);
}

#[test]
fn a_firing_chip_and_an_armed_chip_read_apart() {
    let b = bar(&studer());
    let [firing, armed] = &b.gen_chips[..] else {
        panic!("two chips: {:?}", b.gen_chips)
    };
    assert_eq!(
        (firing.text.as_str(), firing.tone),
        ("▶ Pink PA −30.0 dBFS", Tone::Fault)
    );
    assert_eq!(
        (armed.text.as_str(), armed.tone),
        ("Room RTA armed −40.0 dBFS", Tone::Warn)
    );
    assert_eq!(
        firing.tip,
        "Pink PA's generator plays · click shows it in the bar"
    );
    assert_eq!(
        armed.tip,
        "Room RTA's generator is armed · click shows it in the bar"
    );
    assert_eq!(firing.stop_tip, "stops Pink PA's generator");
    // Something else plays: the stop is offered with the shown generator off.
    let off = bar(&BarInputs {
        others: &[ROOM_RTA],
        ..at(StimState::Off)
    });
    assert!(off.stop.is_some());
    assert_tips_fit(&off);
}

#[test]
fn an_adhoc_generator_is_named_so() {
    let b = bar(&BarInputs {
        others: &[ADHOC_GEN],
        ..at(StimState::Off)
    });
    let c = &b.gen_chips[0];
    assert_eq!(c.text, "▶ ad-hoc generator −20.0 dBFS");
    assert_eq!(c.key, GenKey::Adhoc { lease: Rev(7) });
    assert_eq!(c.tip, "an ad-hoc generator plays: no measurement's");
    assert_eq!(c.stop_tip, "stops this ad-hoc generator");
    // Firing first, then armed, each in the order given.
    let order = bar(&BarInputs {
        others: &[ROOM_RTA, ADHOC_GEN, PINK_PA],
        ..at(StimState::Off)
    });
    let names: Vec<&str> = order.gen_chips.iter().map(|c| c.name.as_str()).collect();
    assert_eq!(names, ["ad-hoc generator", "Pink PA", "Room RTA"]);
    assert_tips_fit(&b);
}

#[test]
fn chips_collapse_to_plus_n_before_any_field_gives_way() {
    let b = bar(&studer());
    let lines: Vec<String> = (0..StimBar::STEPS).map(|n| line(&b.narrowed(n))).collect();
    assert_eq!(
        lines,
        [
            "ARMED | Sine | 1000 Hz | −8.0 dBFS | max −10.0 dBFS | out 3, 4 | Space disarms | ▶ Fire: Enter | ▶ Pink PA −30.0 dBFS ■ | Room RTA armed \
             −40.0 dBFS ■ | ■ Stop stimulus: Shift+Esc",
            // The chips first; every field whole.
            "ARMED | Sine | 1000 Hz | −8.0 dBFS | max −10.0 dBFS | out 3, 4 | Space disarms | ▶ Fire: Enter | +2 | ■ Stop stimulus: Shift+Esc",
            // Then the steps as before, one later each.
            "ARMED | Sine | 1000 Hz | −8.0 dBFS | max −10.0 dBFS | out 3, 4 | ▶ Fire: Enter | +2 \
             | ■ Stop stimulus: Shift+Esc",
            "ARMED | Sine | 1000 Hz | −8.0 dBFS | max −10.0 dBFS | out 3, 4 | ▶ Fire: Enter | +2 \
             | ■ Stop stimulus: Shift+Esc",
            "ARMED | Sine | 1000 Hz | −8.0 dBFS | max −10.0 dBFS | out 3, 4 | ▶ Fire: Enter | +2 \
             | ■ Stop stimulus: Shift+Esc",
            "ARMED | Sine | 1000 Hz | −8.0 dBFS | out 3, 4 | ▶ Fire: Enter | +2 | ■ Stop \
             stimulus: Shift+Esc",
            "ARMED | Sine | 1000 Hz | −8.0 dBFS | out 3, 4 | ▶ Fire: Enter | +2 | ■ Stop",
        ]
    );
    let more = b.narrowed(1).gen_more.expect("+N");
    assert_eq!(more.tone, Tone::Fault, "one of them plays");
    assert_eq!(b.narrowed(1).badge, "ARMED");
    assert_tips_fit(&b.narrowed(1));
}

#[test]
fn the_plus_n_tip_names_them() {
    let b = bar(&studer()).narrowed(1);
    let more = b.gen_more.expect("+N");
    assert_eq!(more.text, "+2");
    assert_eq!(more.tip, "Pink PA, Room RTA");
    // Past one line's room the rest are counted.
    let many: Vec<OtherGen<'_>> = (0..12)
        .map(|n| OtherGen {
            key: meas(10 + n),
            ..ROOM_RTA
        })
        .collect();
    let wide = bar(&BarInputs {
        others: &many,
        ..at(StimState::Off)
    })
    .narrowed(1);
    let more = wide.gen_more.expect("+N");
    assert!(more.tip.ends_with(" more"), "{}", more.tip);
    assert!(more.tip.chars().count() <= 80, "{}", more.tip);
    assert_eq!(more.tone, Tone::Warn, "all armed");
}

#[test]
fn one_tone_mapping_for_badge_edge_and_row() {
    assert_eq!(gen_tone(true, false), Some(Tone::Warn));
    assert_eq!(gen_tone(true, true), Some(Tone::Fault));
    assert_eq!(gen_tone(false, false), None);
    for (state, armed, firing) in [
        (StimState::Armed, true, false),
        (StimState::Firing, true, true),
        (StimState::Off, false, false),
    ] {
        let b = bar(&at(state));
        assert_eq!(b.edge, gen_tone(armed, firing), "{state:?} edge");
        assert_eq!(
            b.badge_tone,
            gen_tone(armed, firing).unwrap_or(Tone::Dim),
            "{state:?} badge"
        );
    }
    // The list's row takes the same: `meas_list` tests its rows by this function.
}

#[test]
fn an_owned_output_is_greyed_and_names_its_owner() {
    let rows = output_rows(
        &[2, 3, 4],
        &[],
        &[3],
        None,
        &[(2, Some("Pink PA")), (4, None)],
    );
    let owner: Vec<Option<&str>> = rows.iter().map(|r| r.owner.as_deref()).collect();
    assert_eq!(
        owner,
        [
            Some("out 3 plays Pink PA's generator"),
            None,
            Some("out 5 plays an ad-hoc generator"),
        ]
    );
    for r in &rows {
        assert!(r.owner.as_ref().is_none_or(|t| t.chars().count() <= 80));
    }
}

#[test]
fn the_generators_own_outputs_stay_ticked() {
    // The shown generator plays on out 3: it is its own, not another's.
    let rows = output_rows(&[2], &[], &[2], None, &[(2, Some("Studer link"))]);
    assert!(rows[0].ticked);
    assert_eq!(rows[0].owner, None);
}

#[test]
fn output_owned_text_names_output_and_owner() {
    assert_eq!(
        output_owned("out 3", Some("Pink PA")),
        "out 3 is Pink PA's: stop it there first"
    );
    assert_eq!(
        output_owned("out 3", None),
        "out 3 is an ad-hoc generator's"
    );
}

#[test]
fn rigs_not_shown_keep_their_chips() {
    let away = [Elsewhere {
        rig: "ketunkolo".into(),
        firing: false,
        level: Dbfs(-20.0),
    }];
    let b = bar(&BarInputs {
        rig: Some("pupu"),
        elsewhere: &away,
        others: &[PINK_PA],
        ..at(StimState::Off)
    });
    assert_eq!(b.chips, [("ketunkolo armed −20 dBFS".to_owned(), false)]);
    assert_eq!(b.gen_chips.len(), 1);
    // Collapsing the generators' chips leaves the other rigs' alone.
    assert_eq!(b.narrowed(1).chips, b.chips);
}

#[test]
fn the_stop_tips_name_one_key_each() {
    let one = bar(&BarInputs {
        others: &[PINK_PA],
        ..at(StimState::Off)
    });
    assert_eq!(one.stop_tip, "Shift+Esc stops every generator of this rig");
    let several = bar(&BarInputs {
        rig: Some("pupu"),
        others: &[PINK_PA],
        ..at(StimState::Off)
    });
    assert_eq!(
        several.stop_tip,
        "Shift+Esc stops every generator of every rig"
    );
    for t in [&one.stop_tip, &several.stop_tip] {
        assert_eq!(t.matches("Esc").count(), 1, "{t}");
    }
    assert_tips_fit(&one);
    assert_tips_fit(&several);
}

#[test]
fn the_level_says_how_it_is_typed() {
    let b = bar(&at(StimState::Off));
    assert_eq!(
        b.level.tip,
        "L or click: type a level · − and + (or ↓ and ↑) step 1 dB"
    );
    // The hint stays short; its hover says it.
    assert_eq!(b.hint.as_deref(), Some("Space arms"));
    assert!(
        b.hint_tip.ends_with(" · L or click: type a level"),
        "{}",
        b.hint_tip
    );
    let armed = bar(&at(StimState::Armed));
    assert_eq!(armed.hint_tip, "L or click: type a level");
    // Nothing settable (a window has the keys): no such hover.
    let window = bar(&BarInputs {
        window: true,
        ..at(StimState::Off)
    });
    assert!(!window.hint_tip.contains("type a level"));
    assert_eq!(type_level(NO_KEY), "click: type a level");
}
