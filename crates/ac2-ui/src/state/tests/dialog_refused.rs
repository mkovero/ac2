//! Every dialog the daemon can refuse, new and edit: it is open again with everything typed
//! and the reason, nothing else was asked, and nothing of it is remembered.

use super::*;
use crate::conn::MeasRefusal;
use crate::forms::{FieldId, Form, Value};

/// No wildcard in what makes them ([`dialog_rows::dialogs`]). A Programme pane is the app's
/// own: the daemon refuses only the levels it sends for the rig.
const KINDS: [FormKind; 11] = [
    FormKind::Transfer,
    FormKind::Spectrum,
    FormKind::Rta,
    FormKind::Spl,
    FormKind::Sweep,
    FormKind::Dynamics,
    FormKind::LevelSteps,
    FormKind::Math,
    FormKind::IrImport,
    FormKind::TargetTilt,
    FormKind::TargetLoudness,
];

/// Each dialog, new and edit, filled in so it can be sent, with a name typed.
fn typed() -> Vec<Form> {
    let mut all: Vec<Form> = KINDS.into_iter().flat_map(dialog_rows::dialogs).collect();
    for f in &mut all {
        f.set_text(FieldId::Level, "-41.5, -33");
        f.set_text(FieldId::Pilot, "-43.5");
        f.set_text(FieldId::Bursts, "-21.5");
        f.set_text(FieldId::Durations, "1ms, 100ms");
        f.set_text(FieldId::Name, "typed by hand");
        if f.channel(FieldId::Reference).is_none() {
            f.set_channel(FieldId::Reference, 0);
        }
    }
    let kinds: std::collections::HashSet<String> =
        all.iter().map(|f| format!("{:?}", f.kind)).collect();
    assert_eq!(kinds.len(), KINDS.len() + 7, "the edits too: {kinds:?}");
    all
}

fn bench() -> T {
    let mut t = T::new();
    t.remirror(|s| {
        let c = &mut s.stream.open.as_mut().expect("open").config;
        c.input_channels = (0..4).collect();
        c.output_channels = 4;
    });
    t
}

/// Enter on `f`: the one request it sends, the dialog closed.
fn sent(t: &mut T, f: &Form) -> Request {
    t.st.overlay = Overlay::Form(Box::new(f.clone()));
    let mut r = t.key("Enter");
    assert_eq!(t.st.overlay, Overlay::None, "{:?}", f.kind);
    assert_eq!(r.len(), 1, "{:?}: {r:?}", f.kind);
    r.remove(0)
}

/// The connection's answer to `r` when the daemon refuses it.
fn refuse(t: &mut T, r: &Request, how: MeasRefusal) {
    let what = crate::conn::request_name(r);
    let meas = match r {
        Request::Call { cmd, .. } => crate::conn::meas_edit_target(cmd),
        _ => None,
    };
    let link = t.st.rig.meas_edits.link();
    t.conn(match (meas, how) {
        (Some(meas), how) => ConnEvent::MeasEdited {
            meas,
            what,
            link,
            result: Err(how),
        },
        (None, MeasRefusal::Failed(e)) => ConnEvent::Reply {
            what,
            result: Err(e),
        },
        (None, how) => panic!("{what}: {how:?}"),
    });
}

fn back(t: &T, f: &Form, why: &str) {
    let mut want = f.clone();
    want.error = Some(why.to_owned());
    match &t.st.overlay {
        Overlay::Form(now) => assert_eq!(**now, want, "{:?}", f.kind),
        o => panic!("{:?}: {o:?}, {}", f.kind, t.last_toast()),
    }
    assert_eq!(t.st.rig.stimulus.phase, StimPhase::Idle);
    assert!(t.st.prefs.dialogs.is_empty(), "{:?} remembered", f.kind);
}

#[test]
fn a_refused_dialog_is_open_again_as_typed() {
    for f in typed() {
        let mut t = bench();
        let r = sent(&mut t, &f);
        refuse(&mut t, &r, MeasRefusal::Failed("invalid: not so".into()));
        back(&t, &f, "not so");
        // And again from there, as often as it is refused.
        let r = t.key("Enter");
        assert_eq!(r.len(), 1, "{:?}: {r:?}", f.kind);
        refuse(&mut t, &r[0], MeasRefusal::Failed("invalid: nor so".into()));
        back(&t, &f, "nor so");
    }
}

/// An edit made on a configuration changed since: the same, Enter sends it on the newer one.
#[test]
fn an_edit_refused_as_stale_is_open_again_as_typed() {
    let mut n = 0;
    for f in typed() {
        let mut t = bench();
        let r = sent(&mut t, &f);
        if !matches!(
            r,
            Request::Call {
                cmd: Command::MeasUpdate { .. },
                ..
            }
        ) {
            continue;
        }
        n += 1;
        refuse(&mut t, &r, MeasRefusal::Stale("conflict: changed".into()));
        back(&t, &f, ac2_scene::osc::CHANGED_ELSEWHERE_ENTER);
    }
    assert!(n >= 7, "{n}");
}

/// A measurement made and removed again as it did not start: nothing was made, the dialog is
/// back. One left behind, or a start nobody knows of, is not made twice.
#[test]
fn a_measurement_that_does_not_start_brings_its_dialog_back() {
    let mut n = 0;
    for f in typed() {
        for (said, returns) in [
            ("not created: no audio I/O", true),
            ("created but not started: no audio I/O", false),
        ] {
            let mut t = bench();
            let Request::CreateMeas { config } = sent(&mut t, &f) else {
                continue;
            };
            if !config.kind.is_job() {
                continue;
            }
            n += 1;
            let m = meas(50, &config.name, config.kind.clone());
            t.conn(ConnEvent::MeasCreated(Box::new(m)));
            assert!(t.st.prefs.dialogs.is_empty(), "not before it starts");
            t.conn(ConnEvent::Reply {
                what: config.name.clone(),
                result: Err(said.into()),
            });
            if returns {
                back(&t, &f, "no audio I/O");
            } else {
                assert_eq!(t.st.overlay, Overlay::None);
                assert!(t.last_toast().contains(said), "{}", t.last_toast());
            }
        }
    }
    assert!(n > 0);
}

/// A creation or an edit no answer came to may have been done: said, and the dialog stays
/// closed, so that Enter does not make it twice and Esc still stops what plays.
#[test]
fn a_dialog_not_answered_stays_closed() {
    for f in typed() {
        let mut t = bench();
        let r = sent(&mut t, &f);
        let what = crate::conn::words::not_confirmed(&crate::conn::request_name(&r));
        let result = "daemon did not answer".to_owned();
        let meas = match &r {
            Request::Call { cmd, .. } => crate::conn::meas_edit_target(cmd),
            _ => None,
        };
        t.conn(match meas {
            Some(meas) => ConnEvent::MeasEdited {
                meas,
                what,
                link: t.st.rig.meas_edits.link(),
                result: Err(MeasRefusal::Failed(result)),
            },
            None => ConnEvent::Reply {
                what,
                result: Err(result),
            },
        });
        assert_eq!(t.st.overlay, Overlay::None, "{:?}", f.kind);
        assert!(t.last_toast().contains("did not answer"));
    }
}

/// The SPL / Leq page's Apply refused: open again with its edits and the reason.
#[test]
fn a_refused_leq_page_is_open_again_as_typed() {
    let mut t = T::new();
    t.conn(mirror(with_spl()));
    let r = t.st.apply(Msg::SelectMeas(MeasId(4)), &t.keys.clone());
    t.ack(&r);
    t.type_key("Shift+L", "L");
    t.key("ArrowDown");
    t.key("Insert");
    let rows = t.st.overlay.leq().expect("the page").rows.clone();
    let r = t.key("Enter");
    assert_eq!(t.st.overlay, Overlay::None);
    let apply = r
        .iter()
        .find(|r| {
            matches!(
                r,
                Request::Call {
                    cmd: Command::MeasUpdate { .. },
                    ..
                }
            )
        })
        .expect("the Apply");
    refuse(&mut t, apply, MeasRefusal::Failed("invalid: not so".into()));
    let d = t.st.overlay.leq().expect("the page again");
    assert_eq!(d.error.as_deref(), Some("not so"));
    assert_eq!(d.notice, None);
    assert_eq!(d.rows, rows);
}

/// Lengths an older version remembered from a refused try, too short for their carrier, do
/// not come back; at a carrier that plays them they do. The shortest is the daemon's own.
#[test]
fn remembered_lengths_too_short_for_their_carrier_are_left_out() {
    let shortest = f64::from(ac2_core::dynamics::MIN_BURST_PERIODS);
    let open_on = |carrier: f64, durations: &[f64]| {
        let mut t = bench();
        let mut f = dialog_rows::dialogs(FormKind::Dynamics).remove(0);
        f.set_text(FieldId::Pilot, "-40");
        f.set_text(FieldId::Bursts, "-20");
        f.set_channel(FieldId::Reference, 0);
        let Request::CreateMeas { mut config } = sent(&mut t, &f) else {
            panic!();
        };
        if let MeasKind::Dynamics { config: c } = &mut config.kind {
            c.carrier = Hz(carrier);
            c.durations = durations.iter().map(|d| Seconds(*d)).collect();
        }
        let made = t.st.used_now(&config.kind);
        t.st.note_last_used(made);
        t.st.open_dynamics_dialog(&t.keys.clone(), &mut Vec::new());
        let Overlay::Form(f) = &t.st.overlay else {
            panic!("{:?}", t.st.overlay);
        };
        assert!(matches!(
            f.fields
                .iter()
                .find(|x| x.id == FieldId::Durations)
                .map(|x| &x.value),
            Some(Value::Text(_))
        ));
        f.text(FieldId::Durations).to_owned()
    };
    assert_eq!(open_on(1000.0, &[0.001, 0.003, 0.01]), "3ms, 10ms");
    assert_eq!(open_on(4000.0, &[0.001, 0.003]), "1ms, 3ms");
    assert_eq!(open_on(1000.0, &[shortest / 1000.0]), "3ms");
    assert!(open_on(1000.0, &[0.001]).starts_with("3ms, 10ms"));
}
