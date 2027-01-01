//! Programme that pauses under a running transfer measurement: what the pane says of the
//! curve through the pause and after it.

use super::harness::{Driver, NAME, R, measure_from_empty};
use ac2_audio::fake::{FakeBackend, FakeConfig, FakeFault};
use ac2_e2e::{Setup, sim_daemon_with};
use ac2_scene::theme::Theme;
use ac2_ui::state::AppState;
use std::sync::Arc;
use std::time::{Duration, Instant};

const FS: u64 = 48_000;
/// The programme sounds for the rest of every [`EVERY_S`].
const PAUSE_S: u64 = 9;
const EVERY_S: u64 = 24;

/// The transfer pane's legend, and its cursor's rows at 40 Hz and 10 kHz.
fn read(s: &AppState) -> (Vec<String>, [Option<String>; 2]) {
    let pane = crate::common::pane(s, ac2_ui::state::PaneKind::Transfer);
    let t = ac2_ui::scenes::transfer(
        s,
        pane,
        &Theme::dark(),
        ac2_scene::primitives::Viewport::new(1200.0, 600.0),
        ac2_ui::scenes::Now {
            instant: Instant::now(),
            wall: ac2_proto::units::WallNs(0),
        },
    );
    let at = |hz| {
        let view = ac2_scene::view::PhaseView::Wrapped;
        ac2_scene::readout::cursor_readout(&t.traces, hz, view, &t.x_axis.mapping)?.rows[0]
            .stale
            .clone()
    };
    let legend = t.legend.iter().map(|e| e.text.clone()).collect();
    (legend, [at(40.0), at(10_000.0)])
}

/// The pause keeps the curve and says how old all of it is, ticking; once the programme
/// plays again the highs are new at once and only the lows are said to be old; then nothing
/// is. A capture in the pause is taken and its row and curve keep the age it had.
#[test]
fn slow_a_pause_marks_the_part_that_is_old() -> R {
    let rig = ac2d::fake_rig()?;
    let faults = (1..60)
        .map(|i| FakeFault::MuteOutput {
            at_output_sample: i * EVERY_S * FS,
            frames: (PAUSE_S * FS) as u32,
        })
        .collect();
    let rig = Arc::new(FakeBackend::new(FakeConfig {
        faults,
        ..rig.config().clone()
    })?);
    let daemon = sim_daemon_with(Setup::Empty, |c| {
        c.backends = vec![rig];
    })?;
    let mut d = Driver::connect(daemon.client_config(NAME), &daemon.describe())?;
    d.keep_transfers_on_stop();
    measure_from_empty(&mut d)?;
    d.fire()?;
    let long = Duration::from_secs(EVERY_S * 2);
    let old = |s: &AppState| read(s).0[0].contains("STALE");
    // From a full average with nothing old in it.
    let meas = d.st.selected_meas().ok_or("measurement")?.id;
    d.renewed(meas)?;
    d.until_within(long, "a curve of now", |s| !old(s))?;

    // The stages took their last blocks a hop apart, so they pass the bound one by one.
    d.until_within(long, "the pause said of all of it", |s| {
        old(s) && read(s).0[0].ends_with(" s")
    })?;
    let (legend, rows) = read(&d.st);
    // All of it, without a place, as a late curve says it; the cursor says it too.
    let age = legend[0].split(" · ").last().ok_or("a tag")?.to_owned();
    assert!(
        age.starts_with("STALE ") && age.ends_with(" s"),
        "{legend:?}"
    );
    assert!(rows.iter().all(Option::is_some), "{rows:?}");
    // It counts on.
    d.until("the age moving", |s| {
        let l = &read(s).0[0];
        l.contains("STALE") && !l.ends_with(&age)
    })?;
    d.key("Ctrl+2");
    d.until("the capture", |s| crate::common::slots(s)[1].is_some())?;
    let kept = crate::common::slots(&d.st)[1].cloned().ok_or("slot 2")?;
    let said = kept
        .stale
        .as_deref()
        .and_then(ac2_scene::stale::captured_text)
        .ok_or("the capture's mark")?;
    assert!(
        said.starts_with("stale ") && said.ends_with(" s at capture"),
        "{said}"
    );
    d.until("the capture's curve", |s| {
        read(s).0.iter().any(|l| l.ends_with(&said))
    })?;

    // Playing again: the highs are new, the lows still old.
    d.until_within(long, "only the lows old", |s| {
        let (legend, [low, high]) = read(s);
        low.is_some() && high.is_none() && legend[0].contains(" s below ")
    })?;
    d.until_within(long, "all of it new", |s| !old(s))?;
    // The capture's age stands.
    assert!(read(&d.st).0.iter().any(|l| l.ends_with(&said)));
    drop(d);
    daemon.shutdown();
    Ok(())
}
