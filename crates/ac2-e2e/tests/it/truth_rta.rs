//! Display truth of a stored RTA: the weighting in its bands is named on the pane, in the
//! list and in its file, and bands of different weightings are never combined.

use super::harness::{Cli, Driver, NAME, R};
use ac2_e2e::{Setup, sim_daemon_with};
use ac2_proto::model::{
    AverageMethod, BandFraction, DelayReference, ExportFormat, GeneratorSettings, ImportFormat,
    ImportRole, MathConfig, MathDomain, MathExpr, MathOp, MeasConfig, MeasKind, MeasScope, Operand,
    RtaConfig, SessionRef, Signal, TraceKind, TraceMeta, TraceOwner, Weighting,
};
use ac2_proto::units::{Dbfs, Hz, MeasId, Seconds, TraceId};
use ac2_proto::{Command, ReplyBody};
use ac2_scene::primitives::Viewport;
use ac2_scene::spectrum::SpectrumScene;
use ac2_scene::theme::Theme;
use ac2_ui::state::{AppState, PaneId};
use std::time::Instant;

fn scene(s: &AppState, p: PaneId) -> SpectrumScene {
    let now = ac2_ui::scenes::Now {
        instant: Instant::now(),
        wall: ac2_proto::units::WallNs(0),
    };
    let size = Viewport::new(1600.0, 900.0);
    ac2_ui::scenes::spectrum(s, p, &Theme::dark(), size, now)
}

fn rta(weighting: Weighting) -> MeasConfig {
    let mut config = RtaConfig::on_input(1, BandFraction::Third);
    config.weighting = weighting;
    session("PA", MeasKind::Rta { config })
}

fn session(name: &str, kind: MeasKind) -> MeasConfig {
    MeasConfig {
        scope: MeasScope::Session,
        name: name.into(),
        kind,
        stimulus: None,
    }
}

fn weighting(t: &TraceMeta) -> Option<Weighting> {
    match t.kind {
        TraceKind::Rta { weighting, .. } => weighting,
        k => panic!("{k:?}"),
    }
}

/// The rig measuring one RTA of pink noise, its pane focused.
struct Bench {
    cli: Cli,
    d: Driver,
    pane: PaneId,
    meas: MeasId,
}

impl Bench {
    fn capture(&mut self, name: &str) -> R<TraceMeta> {
        let c = Command::TraceCapture {
            meas: self.meas,
            name: name.into(),
            slot: None,
        };
        match self.cli.call(c)? {
            ReplyBody::Trace(t) => Ok(t),
            r => Err(format!("{r:?}").into()),
        }
    }

    /// The live curve settled in `w`: its caption on the pane says so, and no band is still
    /// filling.
    fn weighted(&mut self, w: &str) -> R {
        let p = self.pane;
        let caption = format!("1/3 oct · {w}");
        self.d.until(w, |s| {
            let s = scene(s, p);
            s.caption.contains(&caption) && s.unresolved.is_empty()
        })
    }

    /// A running math trace of `expr`, shown alone on the pane.
    fn math(&mut self, name: &str, expr: MathExpr) -> R {
        let owner = TraceOwner::Meas { meas: self.meas };
        let config = MathConfig::of(owner, MathDomain::Rta, expr);
        let config = session(name, MeasKind::Math { config });
        let ReplyBody::Measurement(m) = self.cli.call(Command::MeasCreate { config })? else {
            return Err("no measurement".into());
        };
        self.cli.call(Command::MeasStart { meas: m.id })?;
        self.d.until(name, |s| s.meas(m.id).is_some())?;
        self.d.drop_meas(self.pane, m.id);
        Ok(())
    }

    fn average(&self, of: [TraceId; 2]) -> R<ReplyBody> {
        self.cli.call(Command::TraceAverage {
            traces: of.to_vec(),
            method: AverageMethod::Power,
            reference: DelayReference::Fixed {
                delay: Seconds(0.0),
            },
            name: "average".into(),
        })
    }
}

#[test]
fn a_stored_rta_keeps_and_names_its_weighting() -> R {
    let daemon = sim_daemon_with(Setup::Empty, |_| {})?;
    let cli = Cli::connect(daemon.endpoints())?;
    cli.call(Command::StreamOpen {
        config: ac2_ui::sim::demo_stream(),
    })?;
    let _lease = cli.sounding_lease(GeneratorSettings {
        signal: Signal::Pink,
        level: Dbfs(-20.0),
        band: None,
        outputs: vec![0],
    })?;
    cli.call(Command::MeasCreate {
        config: rta(Weighting::A),
    })?;
    let mut d = Driver::connect(daemon.client_config(NAME), &daemon.describe())?;
    d.synced()?;
    d.until("the RTA", |s| s.measurements().len() == 1)?;
    let meas = d.st.measurements()[0].id;
    cli.call(Command::MeasStart { meas })?;
    d.key("Alt+2");
    let pane = d.st.layout.focus;
    d.drop_meas(pane, meas);
    let mut b = Bench { cli, d, pane, meas };

    // Captured A-weighted, then the measurement goes back to Z: beside each other on the
    // pane, each row says which it is.
    b.weighted("A-weighted")?;
    let a = b.capture("kept A")?;
    let a2 = b.capture("kept A 2")?;
    assert_eq!(weighting(&a), Some(Weighting::A));
    let base = b.d.st.measurements()[0].edit_rev;
    b.cli.call(Command::MeasUpdate {
        meas,
        base,
        config: rta(Weighting::Z),
    })?;
    b.weighted("Z (unweighted)")?;
    let z = b.capture("kept Z")?;
    assert_eq!(weighting(&z), Some(Weighting::Z));
    b.d.until("the captures drawn", |s| scene(s, pane).legend.len() == 4)?;
    for l in scene(&b.d.st, pane).legend {
        let want = if l.name.contains(" A") {
            "A-weighted"
        } else {
            "Z (unweighted)"
        };
        assert!(l.tags.iter().any(|t| t == want), "{}", l.text);
    }
    let rows = b.d.st.trace_rows();
    let row = rows.iter().find(|r| r.id == a.id).ok_or("no row")?;
    assert!(row.describe.contains("A-weighted"), "{}", row.describe);

    // Its file says it, and says it again when read; one written without the line reads as
    // not recorded, on the pane too.
    let read = |b: &Bench, name: &str, text: &str| {
        b.cli.block_on(ac2_client::sessions::import_trace(
            b.cli.client(),
            name.into(),
            text.as_bytes(),
            ImportFormat::Ac2Csv,
            ImportRole::Trace,
            None,
            TraceOwner::Imported,
        ))
    };
    let (_, file) = b.cli.block_on(ac2_client::sessions::export_trace(
        b.cli.client(),
        a.id,
        ExportFormat::Ac2Csv,
    ))?;
    let text = String::from_utf8(file)?;
    assert!(text.contains("\n# weighting: A\n"), "{text}");
    assert_eq!(weighting(&read(&b, "a.csv", &text)?), Some(Weighting::A));
    let old = text.replace("# weighting: A\n", "");
    let old = read(&b, "old.csv", &old)?;
    assert_eq!(weighting(&old), None);
    b.d.until("the import listed", |s| {
        s.trace_rows()
            .iter()
            .any(|r| r.id == old.id && r.describe.contains("weighting not recorded"))
    })?;

    // Bands of one weighting average to bands of it; of two, or of one not recorded, to
    // nothing.
    let ReplyBody::Trace(avg) = b.average([a.id, a2.id])? else {
        return Err("no average".into());
    };
    assert_eq!(weighting(&avg), Some(Weighting::A));
    for other in [z.id, old.id] {
        let e = b.average([a.id, other]).err().ok_or("averaged")?;
        assert!(e.to_string().contains("weighting"), "{e}");
    }
    b.math(
        "mean A",
        MathExpr::Average {
            of: [a.id, a2.id].map(|trace| Operand::Trace { trace }).to_vec(),
            method: AverageMethod::Power,
        },
    )?;
    b.d.until("the average's caption", |s| {
        let c = scene(s, pane).caption;
        c.contains("power avg") && c.contains("A-weighted")
    })?;
    b.math(
        "Z less A",
        MathExpr::Binary {
            a: Operand::Meas { meas },
            op: MathOp::Subtract,
            b: Operand::Trace { trace: a.id },
        },
    )?;
    b.d.until("the refusal", |s| {
        scene(s, pane).banners.iter().any(|b| {
            b.text == "NO RESULT · 1 OF 2 OPERANDS"
                && (b.detail.as_deref())
                    .is_some_and(|d| d.contains("another level scale, weighting"))
        })
    })?;
    Ok(())
}

/// A capture of the thirds from 25 Hz up, the bands every RTA from 20 Hz once had: a session
/// saved with it loads, and it is drawn and read beside a live RTA that has the 20 Hz band.
#[test]
fn a_stored_rta_without_the_20_hz_band_loads_and_draws() -> R {
    let daemon = sim_daemon_with(Setup::Empty, |_| {})?;
    let cli = Cli::connect(daemon.endpoints())?;
    let open = || Command::StreamOpen {
        config: ac2_ui::sim::demo_stream(),
    };
    cli.call(open())?;
    let from = |hz: f64| {
        let mut config = RtaConfig::on_input(1, BandFraction::Third);
        config.f_lo = Hz(hz);
        session("PA", MeasKind::Rta { config })
    };
    let config = from(25.0);
    cli.call(Command::MeasCreate { config })?;
    let mut d = Driver::connect(daemon.client_config(NAME), &daemon.describe())?;
    d.synced()?;
    d.until("the RTA", |s| s.measurements().len() == 1)?;
    let meas = d.st.measurements()[0].id;
    cli.call(Command::MeasStart { meas })?;
    d.key("Alt+2");
    let pane = d.st.layout.focus;
    d.drop_meas(pane, meas);
    let filled = |s: &AppState, curves: usize| {
        let s = scene(s, pane);
        s.legend.len() == curves && s.unresolved.is_empty()
    };
    d.until("its bands", |s| filled(s, 1))?;
    let mut b = Bench { cli, d, pane, meas };
    let old = b.capture("old")?;

    let at = || SessionRef::Name { name: "old".into() };
    b.cli.call(Command::FileSave {
        session: at(),
        overwrite: true,
    })?;
    b.cli.call(Command::FileNew { discard: true })?;
    b.d.until("an empty session", |s| s.measurements().is_empty())?;
    b.cli.call(Command::FileLoad {
        session: at(),
        discard: true,
    })?;
    b.d.until("the trace loaded", |s| {
        s.trace_rows().iter().any(|r| r.id == old.id)
    })?;
    if b.d.st.open_stream().is_none() {
        b.cli.call(open())?;
    }
    let base = b.d.st.meas(meas).ok_or("no RTA")?.edit_rev;
    let config = from(RtaConfig::DEFAULT_F_LO_HZ);
    b.cli.call(Command::MeasUpdate { meas, base, config })?;
    b.cli.call(Command::MeasStart { meas })?;
    b.d.until("both drawn", |s| filled(s, 2))?;

    b.d.st.view.cursor_hz = Some(1000.0);
    let rows = scene(&b.d.st, pane).cursor.ok_or("no cursor")?.rows;
    assert_eq!(rows.len(), 2, "{rows:?}");
    for (name, text) in rows {
        assert!(text.ends_with("(band)"), "{name} {text}");
    }
    Ok(())
}
