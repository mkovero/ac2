//! The spectrograph's colour map and a measurement's own colour are the measurement's: set
//! once, they stay through everything done to it after, in the flat view and in 3D, against
//! a real daemon.

use super::harness::{Cli, Driver, NAME, R};
use super::session::autosaving_daemon;
use ac2_client::{ClientConfig, Endpoints};
use ac2_proto::model::{
    Colormap, ColourFamily, MeasConfig, MeasKind, MeasScope, Measurement, PeakMode, RtaConfig,
    SessionRef, SpectrumConfig, SpectrumDisplay, SpectrumStyle, StreamConfig, TransferConfig,
};
use ac2_proto::units::MeasId;
use ac2_proto::{Command, ReplyBody};
use ac2_scene::primitives::{Scene, SkylineTier, Viewport};
use ac2_scene::theme::Theme;
use ac2_scene::view::SpectrumMode;
use ac2_ui::forms::FieldId;
use ac2_ui::keys::CommandId;
use ac2_ui::prefs::UiPrefs;
use ac2_ui::state::{AppState, Msg, Overlay, PaneKind};
use std::time::Instant;

const SIZE: Viewport = Viewport::new(1600.0, 900.0);

fn create(cli: &Cli, name: &str, kind: MeasKind) -> R<Measurement> {
    let ReplyBody::Measurement(m) = cli.call(Command::MeasCreate {
        config: MeasConfig {
            scope: MeasScope::Session,
            name: name.into(),
            kind,
            stimulus: None,
        },
    })?
    else {
        return Err("no measurement".into());
    };
    cli.call(Command::MeasStart { meas: m.id })?;
    Ok(m)
}

/// The colour map the focused pane's spectrograph is drawn in, once it draws one.
fn drawn(s: &AppState) -> Option<Colormap> {
    let now = ac2_ui::scenes::Now {
        instant: Instant::now(),
        wall: ac2_proto::units::WallNs(0),
    };
    let pane = s.layout.focus;
    let of = |scene: &Scene| {
        scene.layers.iter().find_map(|l| {
            let flat = l.heatmaps.first().map(|h| h.colormap);
            flat.or(l.skylines.first().map(|k| k.colormap))
        })
    };
    match s.layout.focused().modes.spectrum {
        SpectrumMode::Spectrum => None,
        SpectrumMode::Spectrograph => {
            of(&ac2_ui::scenes::spectrograph(s, pane, &Theme::dark(), SIZE, now).scene)
        }
        SpectrumMode::Spectrograph3d => {
            let mut k = ac2_ui::scenes::PaneSkylines::default();
            let tier = (SkylineTier::Full, false);
            let motion = (1.0, None);
            let theme = Theme::dark();
            of(
                &ac2_ui::scenes::spectrograph_3d(s, pane, &mut k, tier, motion, &theme, SIZE, now)
                    .scene,
            )
        }
    }
}

/// The app on `ep` with 3D, on what `prefs` left.
fn app(ep: &Endpoints, prefs: Option<UiPrefs>) -> R<Driver> {
    let mut d = Driver::connect(ClientConfig::new(ep.clone(), NAME), "local daemon")?;
    d.st.auto_tier = Some(SkylineTier::Full);
    if let Some(p) = prefs {
        d.st.set_prefs(p);
    }
    d.synced()?;
    Ok(d)
}

/// The focused pane in view `mode` (G).
fn view(d: &mut Driver, mode: SpectrumMode) -> R {
    for _ in 0..3 {
        if d.st.layout.focused().modes.spectrum == mode {
            return Ok(());
        }
        d.key("G");
    }
    Err(format!("no {mode:?} view").into())
}

type Kept = (Option<SpectrumDisplay>, Option<ColourFamily>);

fn kept(s: &AppState, m: MeasId) -> Kept {
    s.meas(m).map_or((None, None), |m| {
        (m.config.kind.display().copied(), m.colour)
    })
}

/// Every display setting of a spectrum and its own colour, set with the keys on the
/// spectrograph `mode` shows.
fn set_all(d: &mut Driver, m: MeasId, mode: SpectrumMode) -> R<Kept> {
    view(d, SpectrumMode::Spectrum)?;
    d.key("B");
    d.key("P");
    d.key("Shift+B");
    d.key("Shift+C");
    view(d, mode)?;
    d.key("Shift+C");
    d.until("the display settings", |s| {
        let (Some(k), Some(_)) = kept(s, m) else {
            return false;
        };
        let was = SpectrumDisplay::default();
        k.style != SpectrumStyle::default()
            && k.peak != PeakMode::Off
            && k.spectrograph_span_s != was.spectrograph_span_s
            && k.spectrograph_colours != was.spectrograph_colours
    })?;
    d.synced()?;
    Ok(kept(&d.st, m))
}

/// `m` still has `want`, and its pane is drawn in it once the row is chosen again.
fn still(d: &mut Driver, m: MeasId, mode: SpectrumMode, want: Kept, what: &str) -> R {
    d.synced()?;
    assert_eq!(kept(&d.st, m), want, "{mode:?}: {what}");
    d.send(Msg::SelectMeas(m));
    d.until(&format!("{what}: its pane"), |s| {
        s.kind_meas(PaneKind::Spectrum).map(|x| x.id) == Some(m)
            && s.layout.focus_kind() == PaneKind::Spectrum
    })?;
    view(d, mode)?;
    let map = want.0.map(|k| k.spectrograph_colours);
    d.until(&format!("{what}: a spectrograph"), |s| drawn(s).is_some())?;
    assert_eq!(drawn(&d.st), map, "{mode:?}: drawn after {what}");
    Ok(())
}

/// The open dialog's field `id` moved one option on, and Enter.
fn edit(d: &mut Driver, m: MeasId, id: FieldId) -> R {
    d.send(Msg::SelectMeas(m));
    d.send(Msg::Command(CommandId::EditMeas));
    let Overlay::Form(f) = &mut d.st.overlay else {
        return Err("no edit dialog".into());
    };
    let i = f
        .fields
        .iter()
        .position(|x| x.id == id)
        .ok_or("the field")?;
    f.focus_field(i);
    d.key("Right");
    d.key("Enter");
    d.synced()?;
    assert_eq!(d.st.overlay, Overlay::None);
    Ok(())
}

fn stream() -> StreamConfig {
    super::cross_rig::stream(vec![0, 1], Vec::new())
}

fn colours_stay(rta: bool, mode: SpectrumMode) -> R {
    let dir = tempfile::tempdir()?;
    let (mut handle, mut ep) = autosaving_daemon(dir.path())?;
    let mut cli = Cli::connect(&ep)?;
    cli.call(Command::StreamOpen { config: stream() })?;
    let kind = if rta {
        MeasKind::Rta {
            config: RtaConfig::on_input(1, ac2_proto::model::BandFraction::Third),
        }
    } else {
        MeasKind::Spectrum {
            config: SpectrumConfig::on_input(1),
        }
    };
    let m = create(&cli, "Desk", kind)?.id;
    let other = MeasKind::Spectrum {
        config: SpectrumConfig::on_input(0),
    };
    let other = create(&cli, "Other", other)?.id;
    let tf = MeasKind::Transfer {
        config: TransferConfig::with_inputs(0, 1),
    };
    let tf = create(&cli, "Main", tf)?.id;
    let mut d = app(&ep, None)?;
    d.until("the measurements", |s| s.meas(tf).is_some())?;
    d.send(Msg::SelectMeas(m));
    let want = set_all(&mut d, m, mode)?;
    still(&mut d, m, mode, want, "setting it")?;

    view(&mut d, SpectrumMode::Spectrum)?;
    still(&mut d, m, mode, want, "the view changed and back")?;

    d.key("Shift+B");
    d.key("P");
    d.synced()?;
    let now = kept(&d.st, m);
    assert_eq!(now.1, want.1);
    assert_eq!(
        now.0.map(|k| k.spectrograph_colours),
        want.0.map(|k| k.spectrograph_colours)
    );
    let mut want = now;
    still(&mut d, m, mode, want, "other display settings")?;

    d.key("Ctrl+2");
    d.key("Up");
    d.synced()?;
    still(&mut d, m, mode, want, "keys on the pane")?;

    let was = d.st.meas(m).ok_or("Desk")?.config.clone();
    edit(
        &mut d,
        m,
        if rta {
            FieldId::Fraction
        } else {
            FieldId::Smoothing
        },
    )?;
    d.until("the dialog's setting", |s| {
        s.meas(m).is_some_and(|m| m.config != was)
    })?;
    still(&mut d, m, mode, want, "its dialog")?;
    edit(&mut d, m, FieldId::Colour)?;
    d.until("the dialog's colour", |s| kept(s, m).1 != want.1)?;
    want.1 = kept(&d.st, m).1;
    still(&mut d, m, mode, want, "its colour by the dialog")?;

    let pane = d.st.layout.focus;
    d.drop_meas(pane, tf);
    d.until("the pane a transfer's", |s| {
        s.layout.kind(pane) == PaneKind::Transfer
    })?;
    d.drop_meas(pane, m);
    still(&mut d, m, mode, want, "a transfer in the pane and back")?;

    let pane = d.st.layout.focus;
    d.drop_meas(pane, other);
    d.drop_meas(pane, m);
    still(
        &mut d,
        m,
        mode,
        want,
        "another spectrum in the pane and back",
    )?;

    d.send(Msg::SelectMeas(other));
    d.synced()?;
    still(&mut d, m, mode, want, "another row and back")?;

    d.key("N");
    d.key("Q");
    d.synced()?;
    still(&mut d, m, mode, want, "a pane split and closed")?;

    cli.call(Command::StreamClose)?;
    d.until("no stream", |s| s.open_stream().is_none())?;
    cli.call(Command::StreamOpen { config: stream() })?;
    d.until("the stream again", |s| s.open_stream().is_some())?;
    cli.call(Command::MeasStart { meas: m })?;
    still(&mut d, m, mode, want, "the audio reopened")?;

    let prefs = d.st.prefs.clone();
    drop(d);
    let mut d = app(&ep, Some(prefs))?;
    still(&mut d, m, mode, want, "the app restarted")?;

    let session = || SessionRef::Name {
        name: "colours".into(),
    };
    cli.call(Command::FileSave {
        session: session(),
        overwrite: true,
    })?;
    cli.call(Command::FileNew { discard: true })?;
    d.until("an empty session", |s| s.measurements().is_empty())?;
    cli.call(Command::FileLoad {
        session: session(),
        discard: true,
    })?;
    d.until("the session loaded", |s| s.meas(m).is_some())?;
    if d.st.open_stream().is_none() {
        cli.call(Command::StreamOpen { config: stream() })?;
    }
    cli.call(Command::MeasStart { meas: m })?;
    still(&mut d, m, mode, want, "the session saved and loaded")?;

    d.until("autosaved", |s| {
        s.daemon().is_some_and(|x| {
            x.autosave.state == ac2_proto::model::AutosaveState::Saved
                && x.autosave.saved_at.is_some()
        })
    })?;
    let prefs = d.st.prefs.clone();
    drop(d);
    drop(cli);
    handle.shutdown();
    (handle, ep) = autosaving_daemon(dir.path())?;
    cli = Cli::connect(&ep)?;
    if cli.state().is_some_and(|s| s.stream.open.is_none()) {
        cli.call(Command::StreamOpen { config: stream() })?;
    }
    cli.call(Command::MeasStart { meas: m })?;
    let mut d = app(&ep, Some(prefs))?;
    still(&mut d, m, mode, want, "the daemon restarted")?;
    drop(d);
    drop(cli);
    handle.shutdown();
    Ok(())
}

#[test]
fn a_spectrums_colours_stay_on_the_flat_spectrograph() -> R {
    colours_stay(false, SpectrumMode::Spectrograph)
}

#[test]
fn slow_a_spectrums_colours_stay_on_the_3d_spectrograph() -> R {
    colours_stay(false, SpectrumMode::Spectrograph3d)
}

#[test]
fn an_rtas_colours_stay_on_the_3d_spectrograph() -> R {
    colours_stay(true, SpectrumMode::Spectrograph3d)
}
