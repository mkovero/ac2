//! One edit changing the outputs and the level or signal of a playing generator, by
//! `gen.settings` and by a `meas.update`: what each output plays while the change happens,
//! read sample by sample off the raw capture of each output's own loop, against the real
//! daemon on the fake three-output rig of [`super::gen_fades`].
//!
//! The rule: an output being left, one that stays in the set included, fades out what it
//! played at the level it had; the new signal and level start from silence on the new set.
#![allow(clippy::unwrap_used)]

use std::time::Duration;

use ac2_proto::model::{ArmWhat, GenKey, Route, StimSignal, StimSpec};
use ac2_proto::units::{Db, Dbfs, Hz, LeaseToken, MeasId, Rev};
use ac2_proto::{Command, GenArmArgs, GenSettingsArgs, ProtoError};

use super::gen_fades::{
    FADE, Rig, at_capture, largest_step, peak, quietest_ms, record, recorded, restim, sine_slope,
    start, with_stim,
};
use crate::common::*;

/// How the generator under test is held and edited.
#[derive(Clone, Copy, Debug)]
enum By {
    Settings,
    MeasUpdate,
}

const BOTH: [By; 2] = [By::Settings, By::MeasUpdate];

/// A playing generator and what an edit of it names.
#[derive(Clone, Copy)]
enum Playing {
    Adhoc(LeaseToken, Rev),
    Meas(MeasId),
}

impl Playing {
    fn key(self) -> GenKey {
        match self {
            Self::Adhoc(_, lease) => GenKey::Adhoc { lease },
            Self::Meas(meas) => GenKey::Meas { meas },
        }
    }

    fn edit(self, c: &mut Client, spec: StimSpec) -> Result<(), ProtoError> {
        match self {
            Self::Adhoc(lease_token, r#gen) => c
                .call(Command::GenSettings(GenSettingsArgs {
                    lease_token,
                    r#gen,
                    spec,
                }))
                .map(|_| ()),
            Self::Meas(meas) => restim(c, meas, spec),
        }
    }
}

/// A sine of `hz` at `level` dBFS on `routes` (output, trim in dB).
fn sine(hz: f64, level: f64, routes: &[(u16, f64)]) -> StimSpec {
    StimSpec {
        signal: StimSignal::Sine {
            freq: Hz(hz),
            on_bin: false,
            level: Dbfs(level),
        },
        routes: routes
            .iter()
            .map(|&(output, trim)| Route {
                output,
                trim: Db(trim),
            })
            .collect(),
    }
}

/// Peak of a sine at `dbfs`.
fn amp(dbfs: f64) -> f32 {
    10f64.powf(dbfs / 20.0) as f32
}

/// `spec` armed and fired, not a block run since.
fn fired(r: &mut Rig, by: By, spec: StimSpec) -> Playing {
    let l = r.c.lease(Command::GenAcquire {
        instance: ac2_proto::units::ClientInstance(1),
    });
    let p = match by {
        By::Settings => {
            r.c.ok(Command::GenArm(GenArmArgs {
                lease_token: l.lease_token,
                what: ArmWhat::Adhoc { spec },
            }));
            Playing::Adhoc(l.lease_token, l.lease)
        }
        By::MeasUpdate => {
            let meas = with_stim(&mut r.c, "A", spec);
            r.c.ok(arm_meas_cmd(l.lease_token, meas));
            Playing::Meas(meas)
        }
    };
    r.c.ok(Command::GenFire {
        lease_token: l.lease_token,
        r#gen: p.key(),
        detach: None,
    });
    p
}

fn firing(r: &mut Rig, p: Playing) -> bool {
    r.c.state()
        .generator
        .gen_of(p.key())
        .is_some_and(|g| g.firing)
}

/// `from` playing for 0.2 s, then each of `edits` with `gap` blocks between them, then
/// 0.3 s more: the three outputs' samples from the first edit on.
fn edited(by: By, name: &str, from: StimSpec, edits: &[StimSpec], gap: u64) -> [Vec<f32>; 3] {
    let mut r = start(&format!("edits-{name}-{by:?}"));
    record(&mut r.c, "e");
    let p = fired(&mut r, by, from);
    run(&mut r.d, 0.2);
    let edit = end_sample(&r.d);
    for e in edits {
        p.edit(&mut r.c, e.clone()).unwrap();
        r.d.run_blocks(gap);
        taken(&r.d);
    }
    run(&mut r.d, 0.3);
    assert!(firing(&mut r, p));
    r.c.ok(Command::RecStop);
    let (outs, first) = recorded(r.rec.path(), "e");
    let at = at_capture(edit, first);
    shutdown_driving(r.h, Some(r.d));
    outs.map(|o| o[at..].to_vec())
}

/// `x` fades from peak `a` to nothing within the fade: at no sample above the envelope.
#[track_caller]
fn only_fades(x: &[f32], a: f32) {
    for (n, v) in x.iter().enumerate() {
        let env = a * (1.0 - n as f32 / FADE as f32).max(0.0);
        assert!(
            v.abs() <= env * 1.001 + 1e-7,
            "sample {n}: {v}, above its old level's fade {env} (peak {})",
            peak(x)
        );
    }
}

/// `x` is silent through the fade, then only a sine of `hz` rising to peak `a`.
#[track_caller]
fn only_starts(x: &[f32], hz: f64, a: f32) {
    assert_eq!(
        peak(&x[..FADE as usize - 1]),
        0.0,
        "nothing before the fade ended"
    );
    assert!(peak(x) <= a * 1.001, "{} above {a}", peak(x));
    assert!(
        largest_step(x) < sine_slope(hz, a) + a / FADE as f32,
        "steeper than {hz} Hz"
    );
    assert!((peak(&x[x.len() - 4800..]) - a).abs() < 0.01 * a);
}

/// −50 dBFS on out 2 to −20 dBFS on out 3 in one edit.
#[test]
fn a_level_raised_with_new_outputs_never_reaches_the_old_ones() {
    for by in BOTH {
        let [_, old, new] = edited(
            by,
            "raise",
            sine(1000.0, -50.0, &[(1, 0.0)]),
            &[sine(1000.0, -20.0, &[(2, 0.0)])],
            0,
        );
        only_fades(&old, amp(-50.0));
        only_starts(&new, 1000.0, amp(-20.0));
    }
}

/// The level lowered and the signal changed with the outputs: the new output never gets
/// the old, louder and faster, sine.
#[test]
fn new_outputs_never_get_the_old_signal_or_level() {
    for by in BOTH {
        let [_, old, new] = edited(
            by,
            "lower",
            sine(4000.0, -20.0, &[(1, 0.0)]),
            &[sine(250.0, -50.0, &[(2, 0.0)])],
            0,
        );
        only_fades(&old, amp(-20.0));
        only_starts(&new, 250.0, amp(-50.0));
    }
}

/// An output that stays while others come and go fades out at its old level like them, and
/// starts again at the new one.
#[test]
fn an_output_that_stays_passes_through_silence_at_its_old_level() {
    for by in BOTH {
        let [gone, stays, new] = edited(
            by,
            "stays",
            sine(1000.0, -50.0, &[(0, 0.0), (1, 0.0)]),
            &[sine(1000.0, -20.0, &[(1, 0.0), (2, 0.0)])],
            0,
        );
        only_fades(&gone, amp(-50.0));
        only_fades(&stays[..FADE as usize], amp(-50.0));
        assert!((peak(&stays[stays.len() - 4800..]) - amp(-20.0)).abs() < 0.001);
        only_starts(&new, 1000.0, amp(-20.0));
    }
}

/// A trim is part of what an output plays: the level up and the trim down by as much never
/// plays the new level at the old trim.
#[test]
fn a_level_raised_with_a_trim_lowered_never_plays_untrimmed() {
    for by in BOTH {
        let [_, out, _] = edited(
            by,
            "trim",
            sine(1000.0, -50.0, &[(1, 0.0)]),
            &[sine(1000.0, -20.0, &[(1, -30.0)])],
            0,
        );
        only_fades(&out[..FADE as usize], amp(-50.0));
        assert!(peak(&out) <= amp(-50.0) * 1.001, "{}", peak(&out));
        assert!((peak(&out[out.len() - 4800..]) - amp(-50.0)).abs() < 0.01 * amp(-50.0));
    }
}

/// The outputs in one edit, the level in the next while the first still fades: the old
/// output keeps fading at its own level.
#[test]
fn a_level_raised_while_the_outputs_still_change_never_reaches_the_old_ones() {
    for by in BOTH {
        let [_, old, new] = edited(
            by,
            "two",
            sine(1000.0, -50.0, &[(1, 0.0)]),
            &[
                sine(1000.0, -50.0, &[(2, 0.0)]),
                sine(1000.0, -20.0, &[(2, 0.0)]),
            ],
            1,
        );
        only_fades(&old, amp(-50.0));
        only_starts(&new, 1000.0, amp(-20.0));
    }
}

/// The level lowered, then the outputs changed, one block after the fire, the slot still
/// fading in: the new output starts at the lowered level, not on the ramp down to it.
#[test]
fn outputs_changed_before_a_lowered_level_was_reached_start_at_that_level() {
    for by in BOTH {
        let mut r = start(&format!("edits-ramp-{by:?}"));
        record(&mut r.c, "e");
        let p = fired(&mut r, by, sine(1000.0, -20.0, &[(1, 0.0)]));
        r.d.run_blocks(1);
        taken(&r.d);
        p.edit(&mut r.c, sine(1000.0, -50.0, &[(1, 0.0)])).unwrap();
        p.edit(&mut r.c, sine(1000.0, -50.0, &[(2, 0.0)])).unwrap();
        run(&mut r.d, 0.3);
        r.c.ok(Command::RecStop);
        let ([_, _, new], _) = recorded(r.rec.path(), "e");
        assert!(peak(&new) <= amp(-50.0) * 1.001, "{}", peak(&new));
        assert!((peak(&new[new.len() - 4800..]) - amp(-50.0)).abs() < 0.01 * amp(-50.0));
        shutdown_driving(r.h, Some(r.d));
    }
}

/// An edit that leaves the outputs as they are, in whatever order it lists them, ramps the
/// level in place: no gap on any output.
#[test]
fn a_level_edit_naming_the_same_outputs_makes_no_gap() {
    for by in BOTH {
        let [_, a, b] = edited(
            by,
            "same",
            sine(1000.0, -26.0, &[(1, 0.0), (2, -6.0)]),
            &[sine(1000.0, -20.0, &[(2, -6.0), (1, 0.0)])],
            0,
        );
        for (x, trim) in [(a, 0.0), (b, -6.0)] {
            assert!(quietest_ms(&x) > 0.9 * amp(-26.0 + trim), "a gap");
            assert!(largest_step(&x) < sine_slope(1000.0, amp(-20.0 + trim)));
            assert!((peak(&x[x.len() - 4800..]) - amp(-20.0 + trim)).abs() < 0.001);
        }
    }
}

/// Edits of the outputs faster than the callback takes them: the one that finds no room is
/// refused before anything changes, and the last one taken plays.
#[test]
fn an_edit_the_output_path_has_no_room_for_leaves_the_last_one_playing() {
    for by in BOTH {
        let mut r = start(&format!("edits-full-{by:?}"));
        record(&mut r.c, "e");
        let p = fired(&mut r, by, sine(1000.0, -50.0, &[(1, 0.0)]));
        run(&mut r.d, 0.2);
        let edit = end_sample(&r.d);
        p.edit(&mut r.c, sine(1000.0, -40.0, &[(2, 0.0)])).unwrap();
        p.edit(&mut r.c, sine(1000.0, -30.0, &[(0, 0.0)])).unwrap();
        let before = r.c.state();
        let e = p
            .edit(&mut r.c, sine(1000.0, -20.0, &[(1, 0.0)]))
            .unwrap_err();
        assert!(e.msg.contains("still taking"), "{e:?}");
        let after = r.c.state();
        assert_eq!(after.generator.generators, before.generator.generators);
        assert_eq!(after.measurements, before.measurements);
        run(&mut r.d, 0.3);
        assert!(firing(&mut r, p));
        // Room again: the same edit is taken.
        p.edit(&mut r.c, sine(1000.0, -20.0, &[(1, 0.0)])).unwrap();
        let again = end_sample(&r.d);
        run(&mut r.d, 0.3);
        r.c.ok(Command::RecStop);
        let ([out0, out1, out2], first) = recorded(r.rec.path(), "e");
        let (at, again) = (at_capture(edit, first), at_capture(again, first));
        only_fades(&out1[at..again], amp(-50.0));
        assert_eq!(peak(&out2), 0.0, "an output passed over never sounds");
        assert!((peak(&out0[again - 2400..again]) - amp(-30.0)).abs() < 0.001);
        only_fades(&out0[again..], amp(-30.0));
        only_starts(&out1[again..], 1000.0, amp(-20.0));
        shutdown_driving(r.h, Some(r.d));
    }
}

/// Two edits of the outputs, then one of the frequency alone, within one fade: the last
/// needs a new source as much as they do, and there is no room for it, so it is refused
/// before anything changes and the second still plays. Taken, it would be dropped unheard
/// after an `Ok`, and the generator would end silent.
#[test]
fn a_frequency_edit_with_no_room_is_refused_and_silences_nothing() {
    for by in BOTH {
        let mut r = start(&format!("edits-full-freq-{by:?}"));
        record(&mut r.c, "e");
        let p = fired(&mut r, by, sine(1000.0, -50.0, &[(1, 0.0)]));
        run(&mut r.d, 0.2);
        p.edit(&mut r.c, sine(1000.0, -40.0, &[(2, 0.0)])).unwrap();
        p.edit(&mut r.c, sine(1000.0, -30.0, &[(0, 0.0)])).unwrap();
        let before = r.c.state();
        let e = p
            .edit(&mut r.c, sine(2000.0, -30.0, &[(0, 0.0)]))
            .unwrap_err();
        assert!(e.msg.contains("still taking"), "{e:?}");
        let after = r.c.state();
        assert_eq!(after.generator.generators, before.generator.generators);
        assert_eq!(after.measurements, before.measurements);
        run(&mut r.d, 0.3);
        assert!(firing(&mut r, p));
        let again = end_sample(&r.d);
        // Room again: the same edit is taken.
        p.edit(&mut r.c, sine(2000.0, -30.0, &[(0, 0.0)])).unwrap();
        run(&mut r.d, 0.3);
        assert!(firing(&mut r, p));
        r.c.ok(Command::RecStop);
        let ([out0, _, _], first) = recorded(r.rec.path(), "e");
        let again = at_capture(again, first);
        assert!((peak(&out0[again - 2400..again]) - amp(-30.0)).abs() < 0.001);
        assert!((peak(&out0[out0.len() - 4800..]) - amp(-30.0)).abs() < 0.001);
        shutdown_driving(r.h, Some(r.d));
    }
}

/// The new sound's start lost after the old one was stopped: silence on every output, and
/// the state says it no longer fires.
#[test]
fn a_change_that_does_not_start_ends_silent_and_not_firing() {
    for by in BOTH {
        let mut r = start(&format!("edits-lost-{by:?}"));
        record(&mut r.c, "e");
        let p = fired(&mut r, by, sine(1000.0, -50.0, &[(1, 0.0)]));
        run(&mut r.d, 0.2);
        let edit = end_sample(&r.d);
        r.h.overtake_next_fire();
        p.edit(&mut r.c, sine(1000.0, -20.0, &[(2, 0.0)])).unwrap();
        run(&mut r.d, 0.3);
        // The daemon reads what the callback dropped on its next tick.
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        while firing(&mut r, p) {
            assert!(std::time::Instant::now() < deadline, "still said to fire");
            std::thread::sleep(Duration::from_millis(5));
        }
        assert!(r.c.state().generator.armed());
        r.c.ok(Command::RecStop);
        let ([out0, out1, out2], first) = recorded(r.rec.path(), "e");
        only_fades(&out1[at_capture(edit, first)..], amp(-50.0));
        assert_eq!(peak(&out0).max(peak(&out2)), 0.0);
        shutdown_driving(r.h, Some(r.d));
    }
}

/// Another client's edit of the outputs keeps the gate of the lease that fired: it ends when
/// that lease does, though the editor's own lives on.
#[test]
fn an_output_edit_by_another_client_keeps_the_firers_gate() {
    use super::gen_voices as v;
    let expiry = Duration::from_millis(600);
    let mut r = v::start("edits-gate", Some(expiry));
    let la = v::acquire(&mut r.a);
    let meas = v::with_stim(&mut r.a, "main", &v::noise(-30.0, 0));
    let key = GenKey::Meas { meas };
    r.a.arm_meas(la.token, meas);
    v::fire(&mut r.a, la, key).unwrap();
    let fired = std::time::Instant::now();
    let lb = v::acquire(&mut r.b);
    v::edit_stim(&mut r.b, meas, &v::noise(-26.0, 1)).unwrap();
    assert_eq!(v::state_of(&mut r.b, key), Some((true, true)));
    while v::state_of(&mut r.b, key) == Some((true, true)) {
        assert!(fired.elapsed() < expiry * 4, "the edit extended the gate");
        r.b.ok(Command::GenRefresh {
            lease_token: lb.token,
        });
        std::thread::sleep(Duration::from_millis(20));
    }
    assert!(
        fired.elapsed() >= expiry - Duration::from_millis(50),
        "cut short"
    );
    assert_eq!(v::state_of(&mut r.b, key), Some((true, false)));
    let (p0, p2) = r.peaks();
    assert_eq!((p0, p2), (f32::NEG_INFINITY, f32::NEG_INFINITY));
    r.shutdown();
}
