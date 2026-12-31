use super::*;
use ac2_proto::model::{BandTransferBand, TransferOrigin};
use ac2_scene::unit_text::TimeRef;
use clap::Parser;

fn parse(args: &[&str]) -> BandsCmd {
    let argv: Vec<&str> = ["ac2", "spl", "bands"]
        .into_iter()
        .chain(args.iter().copied())
        .collect();
    match crate::Cli::try_parse_from(argv).map(|c| c.cmd) {
        Ok(crate::args::Cmd::Spl {
            cmd: crate::args::SplCmd::Bands { cmd },
        }) => cmd,
        other => panic!("{other:?}"),
    }
}

fn set_args(args: &[&str]) -> BandsSet {
    let mut a = vec!["set"];
    a.extend_from_slice(args);
    match parse(&a) {
        BandsCmd::Set(s) => s,
        other => panic!("{other:?}"),
    }
}

#[test]
fn a_preset_turns_the_meter_on_and_keeps_a_transfer() {
    let c = apply(None, &set_args(&["--preset", "finland-545-lf"]))
        .expect("test value")
        .expect("test value");
    assert_eq!(c, BandLeqPreset::Finland545Lf.apply(None));
    let measured = ac2_proto::samples::band_leq_config();
    let c = apply(
        Some(&measured),
        &set_args(&[
            "--preset",
            "finland-545-living-room",
            "--impulse",
            "10",
            "--tonal",
            "3",
        ]),
    )
    .expect("test value")
    .expect("test value");
    assert_eq!(c.transfer, measured.transfer);
    assert_eq!(
        c.predicted.as_ref().and_then(|p| p.night),
        Some(DbSpl(30.0))
    );
    assert_eq!(c.correction.db(), 13.0);
    // The correction alone: the rest carries on.
    let d = apply(Some(&c), &set_args(&["--impulse", "none"]))
        .expect("test value")
        .expect("test value");
    assert_eq!(d.correction.db(), 3.0);
    assert_eq!(d.windows, c.windows);
    assert_eq!(
        apply(Some(&c), &set_args(&["--off"])).expect("test value"),
        None
    );
    let text = describe(Some(&d));
    assert!(
        text.contains("band Leq 20–200 Hz · §13 correction +3 dB"),
        "{text}"
    );
    assert!(
        text.contains("  63 Hz band LZeq 60 min (z:1h@63hz): no limit · warn 3.0 dB"),
        "{text}"
    );
    assert!(text.contains("transfer from "), "{text}");
}

#[test]
fn windows_and_limits_are_set_like_leq_windows() {
    let lf = BandLeqPreset::Finland545Lf.apply(None);
    // Windows typed alone turn the meter on, Z unless weighted, one band each.
    let c = apply(None, &set_args(&["--windows", "60min@63hz,a:15min@1khz"]))
        .expect("test value")
        .expect("test value");
    assert_eq!(c.windows.len(), 2);
    assert_eq!(c.windows[0].band, Hz(63.0));
    assert_eq!(c.windows[0].weighting, Weighting::Z);
    assert_eq!(c.windows[0].duration, Seconds(3600.0));
    assert_eq!(c.windows[1].weighting, Weighting::A);
    assert_eq!(c.windows[1].band, Hz(1000.0));
    assert_eq!(c.predicted, None);
    // A range is one window per band; a window kept keeps its limit, a new one starts
    // without.
    let c = apply(
        Some(&lf),
        &set_args(&[
            "--windows",
            "c:5min@50hz..100hz,z:60min@50hz..63hz",
            "--limit",
            "c:5min@63hz=70db",
            "--limit",
            "z:60min@50hz=none",
            "--day-offset",
            "c:5min@50hz..100hz=3db",
            "--warn",
            "c:5min@50hz..100hz=2db",
            "--warn",
            "z:60min@50hz=1.5db",
        ]),
    )
    .expect("test value")
    .expect("test value");
    let names: Vec<String> = c.windows.iter().map(arg_of).collect();
    assert_eq!(
        names,
        [
            "c:5min@50hz",
            "c:5min@63hz",
            "c:5min@80hz",
            "c:5min@100hz",
            "z:1h@50hz",
            "z:1h@63hz"
        ]
    );
    assert_eq!(c.windows[5].limit, lf.windows[5].limit);
    assert_eq!(c.windows[5].day_offset, Some(Db(5.0)));
    assert_eq!(c.windows[4].limit, None);
    assert_eq!(c.windows[1].limit, Some(DbSpl(70.0)));
    assert_eq!(c.windows[0].limit, None);
    assert!(c.windows[..4].iter().all(|w| w.day_offset == Some(Db(3.0))));
    let margins: Vec<f64> = c.windows.iter().map(|w| w.warn_margin.0).collect();
    assert_eq!(margins, [2.0, 2.0, 2.0, 2.0, 1.5, 3.0], "each its own");
    let e = apply(Some(&c), &set_args(&["--warn", "z:60min@1khz=2db"])).expect_err("refused");
    assert!(
        e.to_string()
            .contains("no band window 1000 Hz band LZeq 60 min"),
        "{e}"
    );
    // `=none` makes a window's limit hold day and night.
    let d = apply(Some(&c), &set_args(&["--day-offset", "c:5min@63hz=none"]))
        .expect("test value")
        .expect("test value");
    assert_eq!(d.windows[1].day_offset, None);
    assert_eq!(d.windows[1].limit, Some(DbSpl(70.0)));
    let text = describe(Some(&d));
    assert!(
        text.contains("  63 Hz band LCeq 5 min (c:5min@63hz): 70.0 dB SPL · warn 2.0 dB"),
        "{text}"
    );
    assert!(
        text.contains(
            "  63 Hz band LZeq 60 min (z:1h@63hz): night 42.0 dB SPL, day 5.0 dB higher · warn 3.0 dB"
        ),
        "{text}"
    );
    assert!(
        !text.contains("bedroom") && !text.contains("dwelling"),
        "{text}"
    );
}

#[test]
fn set_refuses_what_cannot_run() {
    let e = apply(None, &set_args(&["--impulse", "5"])).expect_err("refused");
    assert!(e.to_string().contains("--windows z:60min@63hz"), "{e}");
    let lf = BandLeqPreset::Finland545Lf.apply(None);
    let e = apply(Some(&lf), &set_args(&["--limit", "a:60min@63hz=40db"])).expect_err("refused");
    assert!(
        e.to_string().starts_with(
            "no band window 63 Hz band LAeq 60 min: the band windows are z:1h@20hz, \
             z:1h@25hz,"
        ),
        "{e}"
    );
    // A range reaching past the windows names the missing one.
    let e = apply(
        Some(&lf),
        &set_args(&["--limit", "z:60min@160hz..250hz=40db"]),
    )
    .expect_err("refused");
    assert!(
        e.to_string()
            .starts_with("no band window 250 Hz band LZeq 60 min"),
        "{e}"
    );
    let e = apply(
        None,
        &set_args(&["--windows", "z:60min@20hz..200hz,z:1h@63hz"]),
    )
    .expect_err("refused");
    assert!(
        e.to_string()
            .contains("z:1h@63hz twice in --windows: each band window once"),
        "{e}"
    );
    let all = "z:1min@20hz..10khz,z:5min@20hz..10khz,z:10min@20hz..10khz";
    let e = apply(None, &set_args(&["--windows", all])).expect_err("refused");
    assert!(e.to_string().contains("at most 64 band windows"), "{e}");
    let argv = ["ac2", "spl", "bands", "set", "--off", "--impulse", "5"];
    assert!(crate::Cli::try_parse_from(argv).is_err());
    assert!(crate::Cli::try_parse_from(["ac2", "spl", "bands", "set"]).is_err());
    assert!(crate::Cli::try_parse_from(["ac2", "spl", "bands", "set", "--impulse", "7"]).is_err());
    let argv = ["ac2", "spl", "bands", "set", "--windows", "z:60min"];
    assert!(
        crate::Cli::try_parse_from(argv).is_err(),
        "a window names its band"
    );
}

#[test]
fn transfer_sources_parse() {
    let BandsCmd::Transfer(t) = parse(&[
        "transfer",
        "--foh",
        "FOH SPL@21:00..21:00:30",
        "--place-levels",
        "flat4.txt",
        "--place",
        "flat 4",
        "--background",
        "Bedroom@-2min..now",
    ]) else {
        panic!("transfer");
    };
    assert_eq!(
        t.foh,
        BandSourceArg::Span {
            meter: "FOH SPL".into(),
            from: TimeRef::Local {
                date: None,
                seconds: 21 * 3600
            },
            until: TimeRef::Local {
                date: None,
                seconds: 21 * 3600 + 30
            },
        }
    );
    assert_eq!(t.at_place, BandSourceArg::File("flat4.txt".into()));
    assert_eq!(t.place, "flat 4");
    assert_eq!(
        t.background,
        Some(BandSourceArg::Span {
            meter: "Bedroom".into(),
            from: TimeRef::Ago(120.0),
            until: TimeRef::Now,
        })
    );
    let utc: TimeRef = "2026-10-08T21:00:30Z".parse().expect("test value");
    assert_eq!(
        resolve(&utc, 0).expect("test value"),
        1_791_493_230 * 1_000_000_000
    );
    assert_eq!(
        resolve(&TimeRef::Ago(30.0), 100_000_000_000).expect("test value"),
        70_000_000_000
    );
    for bad in ["25:00", "2026-13-01T00:00", "-5", "21:00Z", "1"] {
        assert!(bad.parse::<TimeRef>().is_err(), "{bad}");
    }
    assert!("x@1..2".parse::<BandSourceArg>().is_err());
    assert!("@now..now".parse::<BandSourceArg>().is_err());
}

#[test]
fn log_parses_and_reads() {
    let BandsCmd::Log(l) = parse(&["log", "--meas", "FOH SPL", "--from", "21:00"]) else {
        panic!("log");
    };
    assert_eq!(l.until, TimeRef::Now);
    assert_eq!(l.step, None);
    assert_eq!(
        l.from,
        TimeRef::Local {
            date: None,
            seconds: 21 * 3600
        }
    );
    let BandsCmd::Log(l) = parse(&["log", "--from", "-2min", "--until", "-1min", "--step", "10"])
    else {
        panic!("log");
    };
    assert_eq!(
        (l.from, l.until, l.step),
        (TimeRef::Ago(120.0), TimeRef::Ago(60.0), Some(10))
    );
    let argv = ["ac2", "spl", "bands", "log"];
    assert!(
        crate::Cli::try_parse_from(argv).is_err(),
        "--from is needed"
    );

    let mut l = ac2_proto::samples::replies()
        .into_iter()
        .find_map(|r| match r {
            Ok(ReplyBody::SplBandLog(l)) => Some(*l),
            _ => None,
        })
        .expect("a sample");
    l.until = WallNs(l.from.0 + 30_000_000_000);
    let t = log_text("FOH SPL", &l, |_| 3 * 3600);
    let mut lines = t.lines();
    assert_eq!(
        lines.next(),
        Some("FOH SPL band log 22:20:00–22:20:30 · 0:30: 30 of 30 s logged")
    );
    assert_eq!(lines.next(), Some("  average, dB SPL:"));
    assert_eq!(lines.next(), Some("       20 Hz  70.8"));
    assert!(t.contains("\n       63 Hz  80.0\n"), "{t}");
    assert!(t.contains("\n    10000 Hz  —\n"), "{t}");
    assert!(
        t.ends_with("dB SPL: 71.2 — — — — 80.5 — — — — — — — — — — — — — — — — — — — — — —"),
        "{t}"
    );
    // Without a sensitivity the rows are digital levels, signed as everywhere.
    for r in &mut l.rows {
        r.sensitivity = None;
        for v in r.levels.iter_mut().flatten() {
            *v -= 100.0;
        }
    }
    let t = log_text("FOH SPL", &l, |_| 3 * 3600);
    assert!(t.contains("dBFS: −28.8 — — — — −19.5 —"), "{t}");
}

#[test]
fn a_span_writes_a_levels_file_and_a_guess_is_an_estimate() {
    let mut l = ac2_proto::samples::replies()
        .into_iter()
        .find_map(|r| match r {
            Ok(ReplyBody::SplBandLog(l)) => Some(*l),
            _ => None,
        })
        .expect("a sample");
    let text = levels_file_text("Bedroom", &l, |_| 3 * 3600).expect("levels");
    assert!(
        text.starts_with("# Bedroom band log 22:20:00–22:20:30 · 0:30, "),
        "{text}"
    );
    let back = ac2_traces::band_levels::parse(&text).expect("parse");
    assert_eq!(back[0], Some(70.75));
    assert_eq!(back[5], Some(80.0));
    assert_eq!(back[1], None);
    l.average.levels = None;
    l.average.uncalibrated = 30;
    let e = levels_file_text("Bedroom", &l, |_| 0).expect_err("uncalibrated");
    assert!(e.to_string().contains("no dB SPL average to write"), "{e}");

    let BandsCmd::Estimate(e) = parse(&["estimate", "--attenuation", "guess.txt"]) else {
        panic!("estimate");
    };
    assert_eq!(e.attenuation, std::path::PathBuf::from("guess.txt"));
    assert_eq!(e.place, BandTransferSet::DEFAULT_PLACE);
    let mut typed = [None; ac2_proto::model::BAND_COUNT];
    typed[5] = Some(25.0);
    let set = BandTransferSet::estimated(&typed, WallNs(1), "flat 4").expect("set");
    assert_eq!(set.place, "flat 4");
    assert_eq!(set.origin, TransferOrigin::Estimated);
    assert_eq!(
        set.bands[5],
        BandTransferBand::Unchecked {
            attenuation: Db(25.0)
        }
    );
    assert_eq!(set.bands[0], BandTransferBand::Missing);
    typed[6] = Some(-3.0);
    let e = BandTransferSet::estimated(&typed, WallNs(1), "flat 4").expect_err("negative");
    assert!(
        e.starts_with("80 Hz: attenuation -3 dB; flat 4 is not louder"),
        "{e}"
    );
    assert!(BandTransferSet::estimated(&typed, WallNs(1), "").is_err());
    let none = [None; ac2_proto::model::BAND_COUNT];
    let e = BandTransferSet::estimated(&none, WallNs(1), "flat 4").expect_err("nothing");
    assert!(
        e.starts_with("no attenuation typed: how much quieter flat 4 is"),
        "{e}"
    );
}

#[test]
fn a_levels_file_becomes_typed_levels() {
    let dir = tempfile::tempdir().expect("test value");
    let p = dir.path().join("place.txt");
    std::fs::write(&p, "# flat 4\n63 41.5\n100 38\n").expect("test value");
    let BandLevelSource::Levels { levels } = levels_file(&p).expect("test value") else {
        panic!("levels");
    };
    assert_eq!(levels.len(), ac2_proto::model::BAND_COUNT);
    assert_eq!(levels[5], Some(DbSpl(41.5)));
    assert_eq!(levels[7], Some(DbSpl(38.0)));
    assert_eq!(levels[0], None);
    std::fs::write(&p, "63 loud\n").expect("test value");
    assert!(levels_file(&p).is_err());
}

/// The predicted window without a preset: its length, day and night limits and margin set,
/// changed one by one, and turned off.
#[test]
fn the_predicted_window_is_set_alone() {
    let set = |cur: Option<&BandLeqConfig>, args: &[&str]| apply(cur, &set_args(args));
    let c = set(None, &["--predicted", "15min", "--predicted-night", "25db"])
        .expect("test value")
        .expect("on");
    assert!(c.windows.is_empty());
    let p = c.predicted.as_ref().expect("a predicted window");
    assert_eq!(p.duration, Seconds(900.0));
    assert_eq!((p.day, p.night), (None, Some(DbSpl(25.0))));
    assert_eq!(p.warn_margin, Db(3.0));
    let text = describe(Some(&c));
    assert!(
        text.contains("  predicted LAeq 15 min night ≤ 25.0 dB SPL · warn 3.0 dB"),
        "{text}"
    );
    // Another length keeps the limits; `none` removes one.
    let c = set(
        Some(&c),
        &[
            "--predicted",
            "1h",
            "--predicted-day",
            "35db",
            "--predicted-warn",
            "2db",
        ],
    )
    .expect("test value")
    .expect("on");
    let p = c.predicted.as_ref().expect("a predicted window");
    assert_eq!(p.duration, Seconds(3600.0));
    assert_eq!((p.day, p.night), (Some(DbSpl(35.0)), Some(DbSpl(25.0))));
    assert_eq!(p.warn_margin, Db(2.0));
    let c = set(Some(&c), &["--predicted-night", "none"])
        .expect("test value")
        .expect("on");
    assert_eq!(c.predicted.as_ref().and_then(|p| p.night), None);
    let c = set(Some(&c), &["--predicted", "none"])
        .expect("test value")
        .expect("on");
    assert_eq!(c.predicted, None);
    assert!(describe(Some(&c)).contains("  no predicted LAeq"));
    let e = set(Some(&c), &["--predicted-day", "35db"]).expect_err("refused");
    assert!(e.to_string().contains("add --predicted 60min"), "{e}");
}
