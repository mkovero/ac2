//! Another rig's inputs on this rig: what its mic hears reads here at the level and at the
//! time it was there, and an arrival between two of its inputs is that rig's own.

use super::cross_rig::{device, net_endpoints, rig, stream};
use super::harness::{R, scene_texts};
use super::truth_leq::{cursor_reads, line, passes, wall};
use super::truth_rig::{Rig, now, number, pink, sine};
use ac2_proto::model::{
    DelayPick, FinderBand, LeqWindow, MeasKind, REMOTE_BASE, RemoteInput, RigPeer, SplConfig,
    TimeWeighting, TransferConfig, Weighting,
};
use ac2_proto::units::{Db, Seconds};
use ac2_proto::{Command, DelayFindArgs, DelayInsertArgs};
use ac2_scene::primitives::Viewport;
use ac2_scene::theme::Theme;
use ac2_ui::keys::CommandId;
use ac2_ui::state::{Msg, StripMsg};
use ac2_zmq::KeyPair;
use std::time::Duration;

const SIZE: Viewport = Viewport::new(1280.0, 900.0);
const TOLERANCE_DB: f64 = 0.1;
/// Half the voltage.
const HALF_DB: f64 = -6.0206;
/// How near a strip of whole seconds places a step (0.09 s), and the generator's way out.
const TOLERANCE_S: f64 = 0.12;
/// The loop return and the mic of the other rig, as this one's inputs.
const THEIR_LOOP: u16 = REMOTE_BASE;
const THEIR_MIC: u16 = REMOTE_BASE + 1;

/// Kettu with its loop return and its mic (half the voltage, 240 samples later), pupu taking
/// both.
struct Pair {
    pupu: Rig,
    kettu: Rig,
    _dir: tempfile::TempDir,
}

fn pair() -> R<Pair> {
    let dir = tempfile::tempdir()?;
    let app = KeyPair::generate()?;
    let keys = [KeyPair::generate()?, KeyPair::generate()?];
    let kettu = rig(dir.path(), "kettu", device(0.0)?, &app, &keys[0])?;
    let pupu = rig(dir.path(), "pupu", device(0.0)?, &app, &keys[1])?;
    let ctrl = net_endpoints(&kettu).0;
    let kettu = Rig::on(kettu, stream(vec![0, 1], Vec::new()))?;
    let theirs = kettu.cli.client().welcome().rig_id;
    let pupu = Rig::on(pupu, stream(vec![0], Vec::new()))?;
    kettu.cli.call(Command::AuthAdmitRig {
        key: keys[1].public.to_z85(),
        rig_id: pupu.cli.client().welcome().rig_id,
        name: "pupu".into(),
    })?;
    pupu.cli.call(Command::RigPair {
        peer: RigPeer {
            rig: theirs,
            name: "kettu".into(),
            ctrl,
            key: keys[0].public.to_z85(),
            shared_clock: false,
        },
    })?;
    let remote = [0, 1].map(|channel| RemoteInput {
        slot: channel,
        rig: theirs,
        rig_name: "kettu".into(),
        channel,
    });
    pupu.cli.call(Command::StreamOpen {
        config: stream(vec![0, THEIR_LOOP, THEIR_MIC], remote.to_vec()),
    })?;
    Ok(Pair {
        pupu,
        kettu,
        _dir: dir,
    })
}

/// The Inputs list's reading of `channel`, as written.
fn row(rig: &Rig, channel: u16) -> Option<String> {
    let rows = rig.d.st.stream_inputs();
    let r = rows.into_iter().find(|r| r.channel == channel)?;
    Some(r.reading.text)
}

/// The loop return at `level` dBFS, the mic at half the voltage.
fn rows_read(rig: &Rig, level: f64) -> R {
    for (channel, want) in [(THEIR_LOOP, level), (THEIR_MIC, level + HALF_DB)] {
        let text = row(rig, channel).ok_or("no row")?;
        let v = number(&text).ok_or_else(|| text.clone())?;
        assert!(
            (v - want).abs() <= TOLERANCE_DB,
            "{channel}: {text}, is {want:.2}"
        );
    }
    Ok(())
}

/// What the tone at `level` dBFS is at the mic: kettu's calibration says −20 is 94.
fn spl(level: f64) -> f64 {
    level + 114.0
}

/// Calibrated on its own rig, stepped down, up and down: the list, the meter and its history
/// here say how loud it was there, and when.
#[test]
fn slow_another_rigs_mic_reads_its_level_when_it_was() -> R {
    let mut p = pair()?;
    let theme = Theme::dark();
    let lease = p.kettu.cli.lease(sine(1000.0, -20.0))?;
    p.pupu.wait(Duration::from_millis(2500));
    rows_read(&p.pupu, -20.0)?;
    p.kettu.calibrate_mic(1, spl(-20.0))?;
    let mut config = SplConfig::on_input(THEIR_MIC, Weighting::A, TimeWeighting::Fast);
    config.leq.windows = vec![LeqWindow {
        duration: Seconds(1.0),
        weighting: Weighting::A,
        limit: None,
        warn_margin: Db(3.0),
        cue: None,
    }];
    let id = p
        .pupu
        .measure("Their FOH", MeasKind::Spl { config }, true)?;
    let pane = p.pupu.show(id);
    if !p.pupu.d.st.pane_modes(pane).leq.history {
        p.pupu.d.send(Msg::Command(CommandId::SplLeqHistory));
    }
    p.pupu.wait(Duration::from_millis(4000));
    let mut steps = Vec::new();
    for level in [-40.0, -20.0, -40.0] {
        let from = wall()?;
        p.kettu.cli.block_on(lease.settings(sine(1000.0, level)))?;
        steps.push((f64::midpoint(from, wall()?), level));
        p.pupu.wait(Duration::from_millis(4000));
        rows_read(&p.pupu, level)?;
        let d = &p.pupu.d;
        let s = ac2_ui::scenes::spl(&d.st, pane, &d.keys, &theme, SIZE, now());
        let texts = scene_texts(&s.ok_or("no meter")?.scene);
        let i = texts.iter().position(|t| t == "LAF · dB SPL · held 0.5 s");
        let laf = i.and_then(|i| number(&texts[i - 1])).ok_or("no level")?;
        assert!(
            (laf - spl(level)).abs() <= TOLERANCE_DB,
            "{level} dBFS: {texts:?}"
        );
    }

    let s = ac2_ui::scenes::leq(&p.pupu.d.st, pane, &theme, SIZE, now());
    let drawn = line(&s.and_then(|s| s.history).ok_or("no strip")?)?;
    let mut was = spl(-20.0);
    for (t, level) in &steps {
        let at = passes(&drawn, (was, spl(*level)), t - 1.0)?;
        assert!(
            (at - t).abs() <= TOLERANCE_S,
            "to {level} dBFS: drawn {:+.3} s from it",
            at - t
        );
        was = spl(*level);
    }
    let loud = steps[1].0 + 2.0;
    p.pupu.d.send(Msg::LeqStrip(pane, StripMsg::Cursor(loud)));
    let s = ac2_ui::scenes::leq(&p.pupu.d.st, pane, &theme, SIZE, now());
    cursor_reads("Leq", s.and_then(|s| s.strip_readout), loud, spl(-20.0))
}

/// Pink noise on kettu alone: the path between its two inputs, measured on pupu.
#[test]
fn slow_an_arrival_on_another_rig_is_that_rigs_own() -> R {
    let mut p = pair()?;
    let _lease = p.kettu.cli.lease(pink())?;
    let config = TransferConfig::with_inputs(THEIR_LOOP, THEIR_MIC);
    let id = p
        .pupu
        .measure("Their path", MeasKind::Transfer { config }, true)?;
    let pane = p.pupu.show(id);
    p.pupu.wait(Duration::from_millis(5000));
    p.pupu.cli.call(Command::DelayFind(DelayFindArgs {
        meas: id,
        band: FinderBand::Full,
        observation: None,
    }))?;
    p.pupu.cli.call(Command::DelayInsert(DelayInsertArgs {
        meas: id,
        pick: DelayPick::FirstArrival,
    }))?;
    p.pupu.wait(Duration::from_millis(5000));
    for hz in [200.0, 1000.0, 5000.0] {
        p.pupu.d.st.view.cursor_hz = Some(hz);
        let s = ac2_ui::scenes::transfer(&p.pupu.d.st, pane, &Theme::dark(), SIZE, now());
        // 240 samples at 48 kHz.
        let delay = s.delay.as_deref().unwrap_or_default();
        assert!(delay.contains(" 5.00 ms"), "{delay}");
        let row = &s.cursor.as_ref().ok_or("no cursor")?.rows[0];
        let level = number(&row.magnitude).ok_or("no level")?;
        let phase = number(&row.phase).ok_or("no phase")?;
        assert!(
            (level - HALF_DB).abs() <= TOLERANCE_DB && phase.abs() <= 1.0,
            "{hz} Hz: {} {}",
            row.magnitude,
            row.phase
        );
    }
    Ok(())
}
