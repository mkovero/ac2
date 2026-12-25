//! `spl bands …`: the band meter of an SPL meter (`docs/design/band-leq.md`).

use ac2_client::expect_body;
use ac2_proto::model::{
    BAND_NOMINAL_HZ, BandCorrection, BandLeqConfig, BandLeqPreset, BandLevelSource,
    BandTransferBand, BandTransferSet, BandWindow, ImpulseCorrection, LeqWindow, MeasConfig,
    MeasKind, Measurement, PredictedWindow, SplBandLog, SplConfig, State, TonalCorrection,
    TransferOrigin, Weighting,
};
use ac2_proto::units::{Db, DbSpl, Hz, Seconds, WallNs};
use ac2_proto::{Command, ReplyBody};
use ac2_scene::band_leq;

use super::leq::{meter, spl_config};
use super::{connect, find_meas, state};
use crate::CliError;
use crate::args::{
    BandPresetArg, BandsCmd, BandsEstimate, BandsLog, BandsSet, BandsTransfer, Cli, ImpulseArg,
    LeqWatch, MeasRef, TonalArg,
};
use crate::output::Out;
use crate::watch;
use ac2_scene::unit_text::{BandSourceArg, BandWindowArg, LeqWindowArg, PredictedArg, TimeRef};

pub(crate) async fn run(cli: &Cli, cmd: &BandsCmd, out: &mut Out<'_>) -> Result<(), CliError> {
    match cmd {
        BandsCmd::Watch(w) => watch_cmd(cli, w, out).await,
        BandsCmd::Set(s) => set(cli, s, out).await,
        BandsCmd::Transfer(t) => transfer(cli, t, out).await,
        BandsCmd::Log(l) => log(cli, l, out).await,
        BandsCmd::Estimate(e) => estimate(cli, e, out).await,
    }
}

pub(crate) fn preset(p: BandPresetArg) -> BandLeqPreset {
    match p {
        BandPresetArg::Finland545Lf => BandLeqPreset::Finland545Lf,
        BandPresetArg::Finland545LivingRoom => BandLeqPreset::Finland545LivingRoom,
    }
}

/// The meter `r` names, with a band meter or not.
fn the_meter<'s>(st: &'s State, r: &crate::args::MeterRef) -> Result<&'s Measurement, CliError> {
    meter(st, r)?.ok_or_else(|| {
        CliError::Usage("no SPL meter on that input: make one with `ac2 meas new spl`".into())
    })
}

/// A band window's length and weighting as typed: Z unless `a:` or `c:`, since a band
/// limit is a level of the band itself.
fn window_of(w: &LeqWindowArg) -> (Seconds, Weighting) {
    (
        Seconds(f64::from(w.seconds)),
        w.weighting.unwrap_or(Weighting::Z),
    )
}

/// The windows of `c` that `w` names, one per band of it: each must be there.
fn find_windows(c: &BandLeqConfig, w: &BandWindowArg) -> Result<Vec<usize>, CliError> {
    let (d, wt) = window_of(&w.window);
    w.bands()
        .map(|b| {
            let hz = Hz(BAND_NOMINAL_HZ[b]);
            c.windows
                .iter()
                .position(|x| x.band == hz && x.duration == d && x.weighting == wt)
                .ok_or_else(|| {
                    let have: Vec<String> = c.windows.iter().map(arg_of).collect();
                    CliError::Usage(format!(
                        "no band window {}: the band windows are {}",
                        band_leq::band_window_name(hz.0, d.0, wt),
                        if have.is_empty() {
                            "none".to_owned()
                        } else {
                            have.join(", ")
                        }
                    ))
                })
        })
        .collect()
}

/// A window as `--windows` and `--limit` take it: `z:60min@63hz`.
fn arg_of(w: &BandWindow) -> String {
    let h = w.band.0;
    let band = if h >= 1000.0 {
        format!("{}khz", h / 1000.0)
    } else {
        format!("{h}hz")
    };
    let s = w.duration.0;
    let len = if s % 3600.0 == 0.0 {
        format!("{}h", s / 3600.0)
    } else if s % 60.0 == 0.0 {
        format!("{}min", s / 60.0)
    } else {
        format!("{s}s")
    };
    let wt = match w.weighting {
        Weighting::A => "a",
        Weighting::C => "c",
        Weighting::Z => "z",
    };
    format!("{wt}:{len}@{band}")
}

/// The band meter configuration `s` asks for, from the meter's `cur` (`None`: off). A
/// preset keeps the corrections and a measured transfer; turning on needs a preset or
/// windows.
pub(crate) fn apply(
    cur: Option<&BandLeqConfig>,
    s: &BandsSet,
) -> Result<Option<BandLeqConfig>, CliError> {
    if s.off {
        return Ok(None);
    }
    let mut c = match (s.preset, cur) {
        (Some(p), cur) => preset(p).apply(cur),
        (None, Some(c)) => c.clone(),
        (None, None)
            if s.windows.is_some() || matches!(s.predicted, Some(PredictedArg(Some(_)))) =>
        {
            BandLeqConfig {
                windows: Vec::new(),
                predicted: None,
                correction: BandCorrection::default(),
                transfer: None,
            }
        }
        (None, None) => {
            return Err(CliError::Usage(
                "the band meter is off: turn it on with --windows z:60min@63hz or --preset \
                 finland-545-lf"
                    .into(),
            ));
        }
    };
    if let Some(ws) = &s.windows {
        // One window per band; a window kept (same band, length and weighting) keeps its
        // limit and margin.
        let mut windows: Vec<BandWindow> = Vec::new();
        for w in ws {
            let (d, wt) = window_of(&w.window);
            for b in w.bands() {
                let new = BandWindow {
                    duration: d,
                    ..BandWindow::minutes(Hz(BAND_NOMINAL_HZ[b]), 0, wt)
                };
                if windows.iter().any(|x| x.same_as(&new)) {
                    return Err(CliError::Usage(format!(
                        "{} twice in --windows: each band window once",
                        arg_of(&new)
                    )));
                }
                windows.push(
                    c.windows
                        .iter()
                        .find(|x| x.same_as(&new))
                        .cloned()
                        .unwrap_or(new),
                );
            }
        }
        c.windows = windows;
    }
    for o in &s.day_offsets {
        for i in find_windows(&c, &o.window)? {
            c.windows[i].day_offset = o.offset;
        }
    }
    for l in &s.limits {
        for i in find_windows(&c, &l.window)? {
            c.windows[i].limit = l.limit;
        }
    }
    for w in &s.warn {
        for i in find_windows(&c, &w.window)? {
            c.windows[i].warn_margin = w.margin;
        }
    }
    set_predicted(&mut c, s)?;
    // A preset sets no correction: one typed now stays, else the meter's carries on.
    let keep = cur.map(|c| c.correction).unwrap_or_default();
    c.correction = BandCorrection {
        impulse: match s.impulse {
            Some(ImpulseArg::None) => ImpulseCorrection::None,
            Some(ImpulseArg::Plus5) => ImpulseCorrection::Plus5,
            Some(ImpulseArg::Plus10) => ImpulseCorrection::Plus10,
            None => keep.impulse,
        },
        tonal: match s.tonal {
            Some(TonalArg::None) => TonalCorrection::None,
            Some(TonalArg::Plus3) => TonalCorrection::Plus3,
            Some(TonalArg::Plus6) => TonalCorrection::Plus6,
            None => keep.tonal,
        },
    };
    c.check().map_err(CliError::Usage)?;
    Ok(Some(c))
}

/// The predicted window as `s` sets it: its length, or none, then its limits and margin.
fn set_predicted(c: &mut BandLeqConfig, s: &BandsSet) -> Result<(), CliError> {
    match s.predicted {
        None => {}
        Some(PredictedArg(None)) => c.predicted = None,
        Some(PredictedArg(Some(seconds))) => {
            let duration = Seconds(f64::from(seconds));
            match &mut c.predicted {
                Some(p) => p.duration = duration,
                p => {
                    *p = Some(PredictedWindow {
                        duration,
                        day: None,
                        night: None,
                        warn_margin: Db(LeqWindow::DEFAULT_WARN_MARGIN_DB),
                        cue: None,
                    });
                }
            }
        }
    }
    if s.predicted_day.is_none() && s.predicted_night.is_none() && s.predicted_warn.is_none() {
        return Ok(());
    }
    let Some(p) = &mut c.predicted else {
        return Err(CliError::Usage(
            "no predicted window to set a limit or margin of: add --predicted 60min".into(),
        ));
    };
    if let Some(l) = s.predicted_day {
        p.day = l.0;
    }
    if let Some(l) = s.predicted_night {
        p.night = l.0;
    }
    if let Some(m) = s.predicted_warn {
        p.warn_margin = m.0;
    }
    Ok(())
}

/// The band meter in words: its bands and correction, each window with its limits, the
/// predicted window, the preset it matches, the transfer.
fn describe(c: Option<&BandLeqConfig>) -> String {
    let Some(c) = c else {
        return "band meter off".to_owned();
    };
    let shown = c.shown();
    let mut lines = vec![format!(
        "band Leq {} · §13 correction {} dB",
        band_leq::bands_text(&shown),
        c.correction.db()
    )];
    for w in &c.windows {
        let limit = match (w.limit, w.day_offset) {
            (Some(l), Some(o)) => format!("night {} dB, day {} dB higher", l.0, o.0),
            (Some(l), None) => format!("{} dB", l.0),
            (None, _) => "no limit".to_owned(),
        };
        lines.push(format!(
            "  {} ({}): {limit} · warn {} dB",
            band_leq::band_window_name(w.band.0, w.duration.0, w.weighting),
            arg_of(w),
            w.warn_margin.0
        ));
    }
    if c.windows.is_empty() {
        lines.push("  no band windows".to_owned());
    }
    lines.push(match &c.predicted {
        Some(p) => format!(
            "  {} · warn {} dB",
            band_leq::predicted_summary(p),
            p.warn_margin.0
        ),
        None => "  no predicted LAeq".to_owned(),
    });
    let preset = BandLeqPreset::ALL.into_iter().find(|p| {
        let pc = p.apply(Some(c));
        pc.windows == c.windows && pc.predicted == c.predicted
    });
    if let Some(p) = preset {
        lines.push(band_leq::preset_summary(p));
        lines.push(band_leq::preset_source(p));
    }
    lines.push(band_leq::transfer_summary(c.transfer.as_ref(), &shown));
    lines.join("\n")
}

async fn set(cli: &Cli, s: &BandsSet, out: &mut Out<'_>) -> Result<(), CliError> {
    let c = connect(cli, false).await?;
    let st = state(&c).await?;
    let m = the_meter(&st, &s.meter)?;
    let cfg = spl_config(m)?;
    let bands = apply(cfg.bands.as_deref(), s)?;
    let r = c
        .call(Command::MeasUpdate {
            meas: m.id,
            base: m.edit_rev,
            config: MeasConfig {
                scope: m.config.scope,
                name: m.config.name.clone(),
                kind: MeasKind::Spl {
                    config: SplConfig {
                        bands: bands.clone().map(Box::new),
                        ..cfg.clone()
                    },
                },
                stimulus: m.config.stimulus.clone(),
            },
        })
        .await?;
    let m = expect_body!("meas.update", r, ReplyBody::Measurement(m) => m)?;
    out.emit(&m, || {
        format!("{}: {}", m.config.name, describe(bands.as_ref()))
    })?;
    Ok(())
}

async fn watch_cmd(cli: &Cli, w: &LeqWatch, out: &mut Out<'_>) -> Result<(), CliError> {
    let c = connect(cli, true).await?;
    let s = state(&c).await?;
    let m = the_meter(&s, &w.meter)?;
    if spl_config(m)?.bands.is_none() {
        return Err(CliError::Usage(format!(
            "{} has no band meter: turn it on with `ac2 spl bands set --preset finland-545-lf`",
            m.config.name
        )));
    }
    if !m.running {
        c.call(Command::MeasStart { meas: m.id }).await?;
    }
    let until = w
        .duration
        .map(|t| std::time::Instant::now() + std::time::Duration::from_secs_f64(t.0.0.max(0.0)));
    watch::bands(&c, m.id, until, out).await
}

/// Unix ns of `t`, given now (Unix ns); local times in this host's time zone.
fn resolve(t: &TimeRef, now_ns: u64) -> Result<u64, CliError> {
    use chrono::TimeZone;
    let at = |d: (i32, u32, u32), sec: u32| {
        chrono::NaiveDate::from_ymd_opt(d.0, d.1, d.2)
            .and_then(|d| d.and_hms_opt(sec / 3600, (sec % 3600) / 60, sec % 60))
    };
    let ns = |ts: i64| u64::try_from(ts).map(|t| t * 1_000_000_000).ok();
    let out = match *t {
        TimeRef::Now => Some(now_ns),
        TimeRef::Ago(s) => Some(now_ns.saturating_sub((s * 1e9).round() as u64)),
        TimeRef::Utc { date, seconds } => {
            at(date, seconds).and_then(|t| ns(t.and_utc().timestamp()))
        }
        TimeRef::Local { date, seconds } => {
            let date = date.unwrap_or_else(|| {
                let today = chrono::Local
                    .timestamp_nanos(i64::try_from(now_ns).unwrap_or(i64::MAX))
                    .date_naive();
                use chrono::Datelike;
                (today.year(), today.month(), today.day())
            });
            at(date, seconds)
                .and_then(|t| chrono::Local.from_local_datetime(&t).earliest())
                .and_then(|t| ns(t.timestamp()))
        }
    };
    out.ok_or_else(|| CliError::Usage(format!("{t:?}: not a time this host can place")))
}

/// The protocol source for `a`: a file read and parsed here, a span resolved against this
/// host's clock and the daemon's meters.
pub(crate) fn source(
    st: &State,
    a: &BandSourceArg,
    now_ns: u64,
) -> Result<BandLevelSource, CliError> {
    match a {
        BandSourceArg::File(p) => levels_file(p),
        BandSourceArg::Span { meter, from, until } => {
            let m = find_meas(st, &MeasRef(meter.clone()))?;
            let (from, until) = (resolve(from, now_ns)?, resolve(until, now_ns)?);
            if until <= from {
                return Err(CliError::Usage(format!(
                    "{meter}: the span ends before it starts"
                )));
            }
            Ok(BandLevelSource::Log {
                meas: m.id,
                from: WallNs(from),
                until: WallNs(until),
            })
        }
    }
}

/// Typed levels from a file of `<Hz> <dB>` lines.
fn levels_file(p: &std::path::Path) -> Result<BandLevelSource, CliError> {
    let text =
        std::fs::read_to_string(p).map_err(|e| CliError::Usage(format!("{}: {e}", p.display())))?;
    let levels = ac2_traces::band_levels::parse(&text)
        .map_err(|e| CliError::Usage(format!("{}: {e}", p.display())))?;
    Ok(BandLevelSource::Levels {
        levels: levels.iter().map(|l| l.map(DbSpl)).collect(),
    })
}

async fn transfer(cli: &Cli, t: &BandsTransfer, out: &mut Out<'_>) -> Result<(), CliError> {
    let c = connect(cli, false).await?;
    let st = state(&c).await?;
    let m = the_meter(&st, &t.meter)?;
    if spl_config(m)?.bands.is_none() {
        return Err(CliError::Usage(format!(
            "{} has no band meter: turn it on first (`ac2 spl bands set --preset finland-545-lf`)",
            m.config.name
        )));
    }
    let now = watch::now_wall().0;
    let foh = source(&st, &t.foh, now)?;
    let at_place = source(&st, &t.at_place, now)?;
    let background = t
        .background
        .as_ref()
        .map(|b| source(&st, b, now))
        .transpose()?;
    let r = c
        .call(Command::SplBandTransfer {
            meas: m.id,
            foh,
            at_place,
            background,
            place: t.place.clone(),
        })
        .await?;
    let m = expect_body!("spl.band_transfer", r, ReplyBody::Measurement(m) => m)?;
    let (set, shown) = match &m.config.kind {
        MeasKind::Spl {
            config: SplConfig { bands: Some(b), .. },
        } => (b.transfer.clone(), b.shown()),
        _ => (None, Vec::new()),
    };
    out.emit(&m, || transfer_text(&m.config.name, set.as_ref(), &shown))?;
    Ok(())
}

/// The local UTC offset (s) in force at `t`.
fn offset_s(t: WallNs) -> i32 {
    use chrono::{Local, Offset, TimeZone};
    Local
        .timestamp_nanos(i64::try_from(t.0).unwrap_or(i64::MAX))
        .offset()
        .fix()
        .local_minus_utc()
}

/// The text of a band log span: the meter and span, the coverage, each band's average,
/// then the rows asked for.
pub(crate) fn log_text(name: &str, l: &SplBandLog, offset_s: impl Fn(WallNs) -> i32) -> String {
    use ac2_scene::band_transfer as bt;
    let mut t = format!(
        "{name} band log {}: {}",
        bt::span_time_text(
            bt::SpanState::Marked {
                from: l.from,
                until: l.until
            },
            l.until,
            offset_s(l.from)
        ),
        bt::coverage_text(&l.average, l.from, l.until)
    );
    if let Some(levels) = &l.average.levels {
        t.push_str("\n  average, dB SPL:");
        for (hz, v) in BAND_NOMINAL_HZ.iter().zip(levels) {
            t.push_str(&format!(
                "\n  {:>7} Hz  {}",
                band_leq::band_label(*hz),
                v.map_or_else(|| "—".into(), |v| format!("{:.1}", v.0))
            ));
        }
    }
    for r in &l.rows {
        let unit = if r.sensitivity.is_some() {
            "dB SPL"
        } else {
            "dBFS"
        };
        let levels: Vec<String> = r
            .levels
            .iter()
            .map(|v| v.map_or_else(|| "—".into(), |v| format!("{v:.1}")))
            .collect();
        t.push_str(&format!(
            "\n  {} {:.2} s {unit}: {}",
            bt::time_of_day(r.start, offset_s(r.start)),
            r.measured.0,
            levels.join(" ")
        ));
    }
    t
}

async fn log(cli: &Cli, a: &BandsLog, out: &mut Out<'_>) -> Result<(), CliError> {
    let c = connect(cli, false).await?;
    let st = state(&c).await?;
    let m = the_meter(&st, &a.meter)?;
    let now = watch::now_wall().0;
    let (from, until) = (resolve(&a.from, now)?, resolve(&a.until, now)?);
    if until <= from {
        return Err(CliError::Usage("the span ends before it starts".into()));
    }
    let r = c
        .call(Command::SplBandLogGet(ac2_proto::SplBandLogGetArgs {
            meas: m.id,
            from: WallNs(from),
            until: WallNs(until),
            step: a.step,
        }))
        .await?;
    let l = expect_body!("spl.band_log_get", r, ReplyBody::SplBandLog(l) => l)?;
    if let Some(p) = &a.levels_out {
        let text = levels_file_text(&m.config.name, &l, offset_s)?;
        super::may_write(p, a.force)?;
        std::fs::write(p, text).map_err(CliError::Io)?;
    }
    out.emit(&l, || log_text(&m.config.name, &l, offset_s))?;
    Ok(())
}

/// A span's averages as a `<Hz> <dB>` file, under a comment naming the meter and span; an
/// error when the span has no dB SPL average.
pub(crate) fn levels_file_text(
    name: &str,
    l: &SplBandLog,
    offset_s: impl Fn(WallNs) -> i32,
) -> Result<String, CliError> {
    use ac2_scene::band_transfer as bt;
    let span = bt::span_time_text(
        bt::SpanState::Marked {
            from: l.from,
            until: l.until,
        },
        l.until,
        offset_s(l.from),
    );
    let Some(levels) = &l.average.levels else {
        return Err(CliError::Usage(format!(
            "{name} {span}: no dB SPL average to write ({})",
            bt::coverage_text(&l.average, l.from, l.until)
        )));
    };
    let levels = levels.map(|v| v.map(|v| v.0));
    Ok(ac2_traces::band_levels::format(
        &format!(
            "{name} band log {span}, {} UTC: energy average per band, dB SPL",
            ac2_proto::spl_log::utc_iso(l.from.0)
        ),
        &levels,
    ))
}

/// `spl bands estimate`: the operator's attenuation per band as an estimated transfer.
async fn estimate(cli: &Cli, e: &BandsEstimate, out: &mut Out<'_>) -> Result<(), CliError> {
    let text = std::fs::read_to_string(&e.attenuation)
        .map_err(|err| CliError::Usage(format!("{}: {err}", e.attenuation.display())))?;
    let typed = ac2_traces::band_levels::parse(&text)
        .map_err(|err| CliError::Usage(format!("{}: {err}", e.attenuation.display())))?;
    let set = estimated_set(&typed, watch::now_wall(), &e.place)
        .map_err(|err| CliError::Usage(format!("{}: {err}", e.attenuation.display())))?;
    let c = connect(cli, false).await?;
    let st = state(&c).await?;
    let m = the_meter(&st, &e.meter)?;
    let cfg = spl_config(m)?;
    let Some(bands) = cfg.bands.as_deref() else {
        return Err(CliError::Usage(format!(
            "{} has no band meter: turn it on first (`ac2 spl bands set --preset finland-545-lf`)",
            m.config.name
        )));
    };
    let bands = BandLeqConfig {
        transfer: Some(set.clone()),
        ..bands.clone()
    };
    let r = c
        .call(Command::MeasUpdate {
            meas: m.id,
            base: m.edit_rev,
            config: MeasConfig {
                scope: m.config.scope,
                name: m.config.name.clone(),
                kind: MeasKind::Spl {
                    config: SplConfig {
                        bands: Some(Box::new(bands.clone())),
                        ..cfg.clone()
                    },
                },
                stimulus: m.config.stimulus.clone(),
            },
        })
        .await?;
    let m = expect_body!("meas.update", r, ReplyBody::Measurement(m) => m)?;
    let shown = bands.shown();
    out.emit(&m, || transfer_text(&m.config.name, Some(&set), &shown))?;
    Ok(())
}

/// A meter's transfer: its summary, then each shown band.
fn transfer_text(name: &str, set: Option<&BandTransferSet>, shown: &[usize]) -> String {
    let mut text = format!("{name}: {}", band_leq::transfer_summary(set, shown));
    if let Some(set) = set {
        for &i in shown {
            text.push_str("\n  ");
            text.push_str(&band_leq::transfer_band_text(
                BAND_NOMINAL_HZ[i],
                &set.bands[i],
            ));
        }
    }
    text
}

/// Typed attenuations as an estimated transfer: each band unchecked at its attenuation, a
/// band without one missing (no limit at FOH).
pub(crate) fn estimated_set(
    typed: &[Option<f64>; ac2_proto::model::BAND_COUNT],
    now: WallNs,
    place: &str,
) -> Result<BandTransferSet, String> {
    BandTransferSet::check_place(place)?;
    if let Some((i, a)) = typed
        .iter()
        .enumerate()
        .find_map(|(i, a)| a.filter(|a| *a < 0.0).map(|a| (i, a)))
    {
        return Err(format!(
            "{} Hz: attenuation {a} dB; {place} is not louder than FOH (≥ 0 dB)",
            band_leq::band_label(BAND_NOMINAL_HZ[i])
        ));
    }
    Ok(BandTransferSet {
        place: place.to_owned(),
        measured_at: now,
        origin: TransferOrigin::Estimated,
        bands: typed.map(|a| match a {
            Some(a) => BandTransferBand::Unchecked { attenuation: Db(a) },
            None => BandTransferBand::Missing,
        }),
    })
}

#[cfg(test)]
mod tests;
