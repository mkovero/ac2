//! Command-line grammar: what parses, into what, and what is refused (never a panic).

use ac2_cli::Cli;
use ac2_cli::args::*;
use ac2_proto::units::{Dbfs, Hz, Seconds};
use ac2_scene::unit_text::*;
use clap::Parser;
use proptest::prelude::*;

mod cal;
mod capture;
mod r#gen;
mod help;
mod kinds;
mod levels;
mod meas_stim;
mod runs;
mod sim;

fn parse(args: &[&str]) -> Result<Cli, clap::Error> {
    Cli::try_parse_from(std::iter::once("ac2").chain(args.iter().copied()))
}

fn ok(args: &[&str]) -> Cli {
    match parse(args) {
        Ok(c) => c,
        Err(e) => panic!("{args:?}: {e}"),
    }
}

#[test]
fn session_grammar() {
    let c = ok(&["session", "save-as", "friday", "--force"]);
    assert!(matches!(
        c.cmd,
        Cmd::Session { cmd: SessionCmd::SaveAs { ref session, force: true } } if session == "friday"
    ));
    assert!(matches!(
        ok(&["session", "save"]).cmd,
        Cmd::Session {
            cmd: SessionCmd::Save
        }
    ));
    assert!(
        parse(&["session", "save", "friday"]).is_err(),
        "save as is save-as"
    );
    assert!(matches!(
        ok(&["session", "load", "/media/S/fri.ac2session", "--discard"]).cmd,
        Cmd::Session {
            cmd: SessionCmd::Load { discard: true, .. }
        }
    ));
    assert!(matches!(
        ok(&["session", "new"]).cmd,
        Cmd::Session {
            cmd: SessionCmd::New { discard: false }
        }
    ));
    assert!(matches!(
        ok(&["session", "recover"]).cmd,
        Cmd::Session {
            cmd: SessionCmd::Recover
        }
    ));
    let c = ok(&["session", "export", "/media/S", "--session", "friday"]);
    assert!(matches!(
        c.cmd,
        Cmd::Session { cmd: SessionCmd::Export { ref file, session: Some(ref s) } }
            if file == std::path::Path::new("/media/S") && s == "friday"
    ));
    let c = ok(&[
        "session",
        "import",
        "fri.ac2session",
        "--name",
        "fri",
        "--force",
    ]);
    assert!(matches!(
        c.cmd,
        Cmd::Session {
            cmd: SessionCmd::Import {
                name: Some(_),
                force: true,
                ..
            }
        }
    ));
    assert!(matches!(
        ok(&["session", "salvage", "old"]).cmd,
        Cmd::Session {
            cmd: SessionCmd::Salvage { .. }
        }
    ));
}

#[test]
fn recording_grammar() {
    let c = ok(&[
        "rec",
        "start",
        "--in",
        "1,2",
        "--max",
        "10min",
        "--max-size",
        "2GB",
        "--name",
        "show",
    ]);
    let Cmd::Rec {
        cmd: RecCmd::Start(a),
    } = c.cmd
    else {
        panic!("not rec start");
    };
    assert_eq!(
        a.inputs,
        Some(InputChannels(vec![
            InputChannel::Local(0),
            InputChannel::Local(1)
        ]))
    );
    assert_eq!(a.max, Time(Seconds(600.0)));
    assert_eq!(a.max_size, Some(ByteSize(2_000_000_000)));
    assert_eq!(a.name.as_deref(), Some("show"));
    assert!(
        parse(&["rec", "start"]).is_err(),
        "the time limit is required"
    );
    assert_eq!("1.5GiB".parse::<ByteSize>(), Ok(ByteSize(1_610_612_736)));
    assert_eq!("1h".parse::<Time>(), Ok(Time(Seconds(3600.0))));
    assert!("2".parse::<ByteSize>().is_err(), "a size needs its unit");
    assert!("25h".parse::<Time>().is_err(), "a day at most");
    for sub in ["stop", "status", "list"] {
        ok(&["rec", sub]);
    }
    let Cmd::Rec {
        cmd: RecCmd::Import(a),
    } = ok(&[
        "rec",
        "import",
        "ZOOM0001.WAV",
        "--name",
        "bedroom",
        "--dir",
        "/tmp/r",
    ])
    .cmd
    else {
        panic!("not rec import");
    };
    assert_eq!(a.file, std::path::PathBuf::from("ZOOM0001.WAV"));
    assert_eq!(a.name.as_deref(), Some("bedroom"));
    assert_eq!(a.dir, Some(std::path::PathBuf::from("/tmp/r")));
    assert!(parse(&["rec", "import"]).is_err(), "the file is required");
    assert!(matches!(
        ok(&["stream", "replay", "show", "--fast"]).cmd,
        Cmd::Stream { cmd: StreamCmd::Replay { ref recording, fast: true } } if recording == "show"
    ));
}

#[test]
fn plan_examples_parse() {
    // PLAN §7, as written.
    let c = ok(&["gen", "pink", "--out", "1,2", "--level", "-20dbfs"]);
    let Cmd::Gen {
        cmd: GenCmd::Pink(o),
    } = c.cmd
    else {
        panic!("not gen pink");
    };
    assert_eq!(o.outputs, Channels(vec![0, 1]));
    assert_eq!(o.level, LevelDbfs(Dbfs(-20.0)));
    assert!(o.for_.is_none() && !o.until_stopped);
    let c = ok(&[
        "gen", "pink", "--out", "1", "--level", "-20dbfs", "--for", "500ms",
    ]);
    let Cmd::Gen {
        cmd: GenCmd::Pink(o),
    } = c.cmd
    else {
        panic!("not gen pink");
    };
    assert_eq!(o.for_, Some(Time(Seconds(0.5))));
    ok(&[
        "gen",
        "sine",
        "--freq",
        "1khz",
        "--out",
        "1",
        "--level",
        "-20dbfs",
        "--until-stopped",
    ]);

    assert!(matches!(
        ok(&["gen", "stop"]).cmd,
        Cmd::Gen { cmd: GenCmd::Stop { ref meas } } if meas.is_empty()
    ));

    let c = ok(&[
        "meas", "new", "tf", "--ref", "1", "--meas", "2", "--name", "main-l",
    ]);
    let Cmd::Meas {
        cmd: MeasCmd::New(n),
    } = c.cmd
    else {
        panic!("not meas new");
    };
    let MeasNewCmd::Tf(n) = n else {
        panic!("not tf: {n:?}");
    };
    assert_eq!(n.reference, Some(InputChannel::Local(0)));
    assert_eq!(
        n.measurement,
        Some(InputChannels(vec![InputChannel::Local(1)]))
    );

    // An output opened as a source is typed by its output, on this rig or another.
    let tf = |reference: &str, meas: &str| {
        let c = ok(&[
            "meas", "new", "tf", "--name", "m", "--ref", reference, "--meas", meas,
        ]);
        match c.cmd {
            Cmd::Meas {
                cmd: MeasCmd::New(MeasNewCmd::Tf(n)),
            } => (n.reference, n.measurement),
            other => panic!("not tf: {other:?}"),
        }
    };
    let pupu_out6 = InputChannel::Remote {
        rig: "pupu".into(),
        channel: ac2_proto::model::OUT_BASE + 5,
    };
    assert_eq!(tf("out6", "1").0, Some(InputChannel::Output(5)));
    assert_eq!(tf("pupu:out6", "1").0, Some(pupu_out6.clone()));
    assert_eq!(
        tf("pupu out 6", "out6").1,
        Some(InputChannels(vec![InputChannel::Output(5)]))
    );
    assert_eq!(tf("1", "pupu:out6").1, Some(InputChannels(vec![pupu_out6])));
    assert!(
        parse(&[
            "meas", "new", "tf", "--name", "m", "--ref", "out0", "--meas", "1"
        ])
        .is_err()
    );

    let c = ok(&["delay", "find", "main-l", "--insert"]);
    assert!(matches!(
        c.cmd,
        Cmd::Delay { cmd: DelayCmd::Find { meas: MeasRef(ref n), band: BandArg::Auto, observation: None, insert: Some(PickArg::First) } } if n == "main-l"
    ));
    let c = ok(&["delay", "find", "3", "--insert", "strongest"]);
    assert!(matches!(
        c.cmd,
        Cmd::Delay {
            cmd: DelayCmd::Find {
                meas: MeasRef(ref n),
                insert: Some(PickArg::Strongest),
                ..
            }
        } if n == "3"
    ));
    let c = ok(&[
        "delay",
        "find",
        "sub-l",
        "--band",
        "sub",
        "--observation",
        "8s",
        "--insert",
        "2",
    ]);
    assert!(matches!(
        c.cmd,
        Cmd::Delay {
            cmd: DelayCmd::Find {
                band: BandArg::Sub,
                observation: Some(Time(Seconds(t))),
                insert: Some(PickArg::Ranked(2)),
                ..
            }
        } if t == 8.0
    ));

    let c = ok(&["spl", "watch", "--input", "3", "--weight", "a", "--json"]);
    assert!(c.json);
    assert!(matches!(
        c.cmd,
        Cmd::Spl {
            cmd: SplCmd::Watch(SplWatch {
                input: Some(InputChannel::Local(2)),
                weight: WeightArg::A,
                ..
            })
        }
    ));

    let c = ok(&["cal", "spl", "--channel", "3", "--ref", "94db"]);
    let Cmd::Cal {
        cmd: CalCmd::Spl(a),
    } = c.cmd
    else {
        panic!("not cal spl");
    };
    assert_eq!(a.reference.0.0, 94.0);
    assert_eq!(a.freq, Freq(Hz(1000.0)));
    assert_eq!(a.mic, None);

    let c = ok(&["cal", "electrical", "--channel", "2", "--volts", "15.03mv"]);
    let Cmd::Cal {
        cmd: CalCmd::Electrical(a),
    } = c.cmd
    else {
        panic!("not cal electrical");
    };
    assert_eq!(a.volts.0.0, 0.01503);
    assert_eq!(a.freq, Freq(Hz(1000.0)));
    assert_eq!(a.method, ElectricalMethodArg::Inline);
    assert_eq!(a.sensitivity, None);
    assert_eq!(a.mic_impedance, None);
    assert_eq!(a.input_impedance, None);
    assert!(!a.replace_acoustic);
    // The loading is both impedances or neither.
    let c = ok(&[
        "cal",
        "electrical",
        "--channel",
        "2",
        "--volts",
        "15.03mv",
        "--mic-impedance",
        "330ohm",
        "--input-impedance",
        "2kΩ",
    ]);
    let Cmd::Cal {
        cmd: CalCmd::Electrical(a),
    } = c.cmd
    else {
        panic!("not cal electrical");
    };
    assert_eq!(a.mic_impedance.map(|z| z.0.0), Some(330.0));
    assert_eq!(a.input_impedance.map(|z| z.0.0), Some(2000.0));
    for one in [
        ["--mic-impedance", "330ohm"],
        ["--input-impedance", "2kohm"],
    ] {
        let mut v = vec!["cal", "electrical", "--channel", "2", "--volts", "15mv"];
        v.extend(one);
        assert!(parse(&v).is_err(), "{one:?}");
    }
    // Every value carries its unit: a bare voltage is refused.
    assert!(parse(&["cal", "electrical", "--channel", "2", "--volts", "0.015"]).is_err());
    assert!(parse(&["cal", "electrical", "--channel", "2"]).is_err());

    ok(&["trace", "capture", "main-l", "--name", "l-pre-eq"]);
    let c = ok(&["trace", "export", "l-pre-eq", "--csv", "out.csv"]);
    assert!(matches!(
        c.cmd,
        Cmd::Trace {
            cmd: TraceCmd::Export { .. }
        }
    ));

    let c = ok(&["--remote", "foh-rig.local", "status"]);
    assert_eq!(c.remote.map(|r| r.host), Some("foh-rig.local".to_owned()));
    let c = ok(&["status", "--remote", "10.0.0.2:5000", "--json"]);
    assert_eq!(c.remote.map(|r| r.port), Some(5000));
}

#[test]
fn other_commands_parse() {
    ok(&["devices"]);
    ok(&["daemon", "start"]);
    ok(&["daemon", "stop"]);
    ok(&["daemon", "status", "--json"]);
    let c = ok(&[
        "stream",
        "open",
        "--backend",
        "fake",
        "--in",
        "1-4",
        "--rate",
        "48khz",
        "--buffer",
        "256samples",
        "--loopback-out",
        "2",
        "--loopback-in",
        "1",
    ]);
    let Cmd::Stream {
        cmd: StreamCmd::Open(o),
    } = c.cmd
    else {
        panic!("not stream open");
    };
    assert_eq!(o.backend, BackendArg::Fake);
    assert_eq!(o.inputs, Channels(vec![0, 1, 2, 3]));
    assert_eq!(o.buffer, Some(SampleCount(256)));
    assert_eq!((o.device, o.out_device), (None, None));
    let c = ok(&[
        "stream",
        "open",
        "--backend",
        "coreaudio",
        "--device",
        "USB mic",
        "--out-device",
        "{0.0.0.00000000}.{out}",
        "--in",
        "1",
    ]);
    let Cmd::Stream {
        cmd: StreamCmd::Open(o),
    } = c.cmd
    else {
        panic!("not stream open");
    };
    assert_eq!(o.device.as_deref(), Some("USB mic"));
    assert_eq!(o.out_device.as_deref(), Some("{0.0.0.00000000}.{out}"));
    ok(&["stream", "close"]);
    ok(&[
        "gen", "sine", "--freq", "1khz", "--out", "1", "--level", "-30dbfs",
    ]);
    ok(&[
        "gen",
        "sine",
        "--freq",
        "1khz",
        "--as-typed",
        "--out",
        "1",
        "--level",
        "-30dbfs",
    ]);
    ok(&[
        "gen",
        "periodic-pink",
        "--period",
        "65536samples",
        "--out",
        "1",
        "--level=-25dBFS",
        "--hp",
        "30hz",
        "--lp",
        "18khz",
        "--slope",
        "12",
    ]);
    ok(&["meas", "list", "--watch"]);
    ok(&["meas", "start", "main-l"]);
    ok(&["meas", "stop", "2"]);
    ok(&["meas", "rm", "main-l"]);
    let c = ok(&["delay", "set", "main-l", "-1.5ms"]);
    assert!(matches!(
        c.cmd,
        Cmd::Delay { cmd: DelayCmd::Set { delay: DelayAmount::Time(Seconds(t)), .. } } if (t + 0.0015).abs() < 1e-12
    ));
    ok(&["delay", "set", "main-l", "4.3m", "--temp", "-5c"]);
    ok(&["delay", "set", "main-l", "600samples"]);
    ok(&["delay", "insert", "main-l", "--pick", "2"]);
    let c = ok(&["delay", "find", "main-l", "--band", "80hz-1.2khz"]);
    assert!(matches!(
        c.cmd,
        Cmd::Delay {
            cmd: DelayCmd::Find {
                band: BandArg::Custom(Freq(Hz(lo)), Freq(Hz(hi))),
                ..
            }
        } if lo == 80.0 && hi == 1200.0
    ));
    let c = ok(&[
        "meas",
        "new",
        "tf",
        "--ref",
        "1",
        "--meas",
        "2",
        "--name",
        "s",
        "--fast-lf",
    ]);
    assert!(matches!(
        c.cmd,
        Cmd::Meas { cmd: MeasCmd::New(MeasNewCmd::Tf(ref n)) } if n.fast_lf == Some(Time(Seconds(1.0)))
    ));
    ok(&["delay", "track", "main-l", "on"]);
    ok(&["spl", "watch", "--meas", "foh"]);
    ok(&[
        "spl",
        "cal",
        "--channel",
        "1",
        "--ref",
        "114dbspl",
        "--freq",
        "1khz",
    ]);
    ok(&["timing", "--watch"]);
    ok(&["state", "dump"]);
    ok(&["trace", "list", "--json"]);
    ok(&["trace", "target", "flat"]);
    ok(&["trace", "target", "flat", "--meas", "Main L"]);
    ok(&[
        "trace", "target", "--meas", "2", "loudness", "--to", "95phon",
    ]);
    ok(&[
        "trace",
        "import",
        "house.txt",
        "--target",
        "--meas",
        "Main L",
    ]);
    ok(&[
        "trace",
        "target",
        "tilt",
        "--slope",
        "-0.5dB/oct",
        "--pivot",
        "2kHz",
    ]);
    ok(&[
        "trace", "target", "loudness", "--from", "70phon", "--to", "90phon",
    ]);
    ok(&["auth", "pair", "rig.local", "--server-key", "x"]);
    ok(&["auth", "show"]);
    ok(&["--timeout", "300ms", "devices"]);
}

#[test]
fn refusals() {
    let bad: &[&[&str]] = &[
        // The generator never runs without a typed level.
        &["gen", "pink", "--out", "1,2"],
        &["gen", "pink", "--out", "1,2", "--level", "-20"],
        &["gen", "pink", "--out", "1,2", "--level", "-20db"],
        &["gen", "pink", "--out", "1,2", "--level", "6dbfs"],
        &["gen", "pink", "--level", "-20dbfs"],
        &["gen", "pink", "--out", "0", "--level", "-20dbfs"],
        &["gen", "sine", "--out", "1", "--level", "-20dbfs"],
        // A fixed length and holding until stopped exclude each other; a length has a unit.
        &[
            "gen",
            "pink",
            "--out",
            "1",
            "--level",
            "-20dbfs",
            "--for",
            "10s",
            "--until-stopped",
        ],
        &[
            "gen", "pink", "--out", "1", "--level", "-20dbfs", "--for", "10",
        ],
        // The bin lock is a sine's; the daemon resolves it, no measurement is named.
        &[
            "gen",
            "pink",
            "--as-typed",
            "--out",
            "1",
            "--level",
            "-20dbfs",
        ],
        &[
            "gen", "sine", "--freq", "1khz", "--lock", "fft", "--out", "1", "--level", "-20dbfs",
        ],
        &[
            "gen", "sine", "--freq", "1000", "--out", "1", "--level", "-20dbfs",
        ],
        // A slope and a loudness level name their units; a shelf corner needs a shelf.
        &["trace", "target", "tilt", "--slope", "-1"],
        &["trace", "target", "loudness", "--to", "100db"],
        &["trace", "target", "tilt", "--shelf-corner", "80hz"],
        // Stream backend is never implied.
        &["stream", "open", "--in", "1,2"],
        &["stream", "open", "--backend", "alsa", "--in", "1"],
        &[
            "stream",
            "open",
            "--backend",
            "fake",
            "--in",
            "1",
            "--loopback-out",
            "2",
        ],
        &["meas", "new", "fft", "--name", "x"],
        &[
            "meas", "new", "tf", "--ref", "0", "--meas", "1", "--name", "x",
        ],
        &["delay", "set", "main-l", "12"],
        &["delay", "track", "main-l", "maybe"],
        &["delay", "find", "x", "--insert", "best"],
        &["delay", "find", "x", "--insert", "0"],
        &["delay", "find", "x", "--insert", "4"],
        &["delay", "find", "x", "--band", "treble"],
        &["delay", "find", "x", "--band", "800hz-80hz"],
        &["delay", "find", "x", "--band", "80-800"],
        &["delay", "find", "x", "--observation", "8"],
        &["cal", "spl", "--channel", "3", "--ref", "94"],
        &["cal", "curve", "import", "--channel", "3"],
        &["cal", "use", "3"],
        &["cal", "curve", "rename", "--mic", "M30", "0°"],
        &["cal", "rm", "--mic", "M30"],
        &["cal", "rm", "--channel", "3", "--sensitivity", "--curve"],
        &["stream", "inputs", "--mic", "M30"],
        &["stream", "inputs", "--mic", "0=M30"],
        &["stream", "inputs", "--curve", "3="],
        &["cal", "use", "3", ""],
        &["spl", "watch"],
        &["spl", "watch", "--meas", "a", "--input", "1"],
        &["--timeout", "fast", "devices"],
        &["--remote", "fe80::1", "status"],
        &["status", "--ctrl-endpoint", "tcp://x:1"],
        &["frobnicate"],
    ];
    for args in bad {
        assert!(parse(args).is_err(), "{args:?} parsed");
    }
}

fn arb_token() -> impl Strategy<Value = String> {
    prop_oneof![
        any::<String>(),
        "[-+]?[0-9]{0,6}(\\.[0-9]{0,4})?(e[-+]?[0-9]{1,3})?[a-zA-Zµ°]{0,7}",
        "[0-9,\\- ]{0,12}",
    ]
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(2000))]

    #[test]
    fn unit_parsers_never_panic(s in arb_token()) {
        let _ = s.parse::<Freq>();
        let _ = s.parse::<LevelDbfs>();
        let _ = s.parse::<Gain>();
        let _ = s.parse::<SplLevel>();
        let _ = s.parse::<Time>();
        let _ = s.parse::<ByteSize>();
        let _ = s.parse::<SampleCount>();
        let _ = s.parse::<Distance>();
        let _ = s.parse::<Celsius>();
        let _ = s.parse::<DelayAmount>();
        let _ = s.parse::<Channel>();
        let _ = s.parse::<Channels>();
        let _ = s.parse::<MeasRef>();
        let _ = s.parse::<PickArg>();
        let _ = s.parse::<ac2_client::RemoteAddr>();
    }

    #[test]
    fn cli_never_panics(args in proptest::collection::vec(arb_token(), 0..6)) {
        let _ = Cli::try_parse_from(std::iter::once("ac2".to_owned()).chain(args));
    }

    #[test]
    fn freq_roundtrip(hz in 0.001f64..1e6) {
        let f: Freq = format!("{hz}hz").parse().map_err(|e: UnitError| TestCaseError::fail(e.0))?;
        prop_assert_eq!(f.0.0, hz);
        let k: Freq = format!("{}khz", hz / 1e3).parse().map_err(|e: UnitError| TestCaseError::fail(e.0))?;
        prop_assert!((k.0.0 - hz).abs() <= hz * 1e-12);
    }

    #[test]
    fn level_roundtrip(db in -150f64..=0.0) {
        let l: LevelDbfs = format!("{db}dbfs").parse().map_err(|e: UnitError| TestCaseError::fail(e.0))?;
        prop_assert_eq!(l.0.0, db);
        let bare = format!("{db}");
        prop_assert!(bare.parse::<LevelDbfs>().is_err());
    }

    #[test]
    fn time_roundtrip(ms in 0f64..10_000.0) {
        let t: Time = format!("{ms}ms").parse().map_err(|e: UnitError| TestCaseError::fail(e.0))?;
        prop_assert!((t.0.0 - ms * 1e-3).abs() < 1e-15);
        let d: DelayAmount = format!("-{}ms", ms.min(9_999.0)).parse().map_err(|e: UnitError| TestCaseError::fail(e.0))?;
        prop_assert!(matches!(d, DelayAmount::Time(_)));
    }

    #[test]
    fn channels_roundtrip(ch in proptest::collection::btree_set(1u16..=256, 1..10)) {
        let text = ch.iter().map(u16::to_string).collect::<Vec<_>>().join(",");
        let parsed: Channels = text.parse().map_err(|e: UnitError| TestCaseError::fail(e.0))?;
        prop_assert_eq!(channels_text(&parsed.0), text);
    }
}

#[test]
fn osc_and_rig_grammar() {
    use ac2_proto::model::{OscArg, PeakQuantity, Weighting};
    let c = ok(&["osc", "target", "192.168.1.50:9000"]);
    assert!(matches!(
        c.cmd,
        Cmd::Osc { cmd: OscCmd::Target { addr: OscTargetArg(Some(a)) } } if a.port() == 9000
    ));
    assert!(matches!(
        ok(&["osc", "target", "off"]).cmd,
        Cmd::Osc {
            cmd: OscCmd::Target {
                addr: OscTargetArg(None)
            }
        }
    ));
    assert!(
        parse(&["osc", "target", "lights.local:9000"]).is_err(),
        "no names"
    );
    assert!(parse(&["osc", "target", "192.168.1.50"]).is_err(), "a port");

    let Cmd::Osc {
        cmd: OscCmd::Test { path, args },
    } = ok(&[
        "osc",
        "test",
        "/light/red",
        "i:1",
        "f:2",
        "s:a:b",
        "-3",
        "0.5",
        "1e3",
        "red",
    ])
    .cmd
    else {
        panic!("osc test");
    };
    assert_eq!(path.0.as_str(), "/light/red");
    let args: Vec<OscArg> = args.into_iter().map(|a| a.0).collect();
    assert_eq!(
        args,
        [
            OscArg::Int(1),
            OscArg::Float(2.0),
            OscArg::Str("a:b".into()),
            OscArg::Int(-3),
            OscArg::Float(0.5),
            OscArg::Float(1000.0),
            OscArg::Str("red".into()),
        ]
    );
    assert!(parse(&["osc", "test", "light"]).is_err(), "a leading slash");
    assert!(parse(&["osc", "test", "/a b"]).is_err(), "no space");
    assert!(parse(&["osc", "test", "/a", "i:x"]).is_err());
    assert!(parse(&["osc", "test", "/a", "i:1.5"]).is_err());
    assert!(
        parse(&["osc", "test", "/a", "99999999999"]).is_err(),
        "32-bit"
    );
    assert!(parse(&["osc", "test", "/a", "f:inf"]).is_err(), "finite");

    let cue = |args: &[&str]| match ok(args).cmd {
        Cmd::Cue(a) => a,
        other => panic!("{other:?}"),
    };
    let a = cue(&[
        "cue",
        "Stage",
        "window:c:15min",
        "--over",
        "/light/red i:1",
        "--ok",
        "off",
        "--append-level",
    ]);
    assert_eq!(a.meas.0, "Stage");
    assert_eq!(
        a.subject,
        CueSubjectArg::Window(LeqWindowArg {
            weighting: Some(Weighting::C),
            seconds: 900
        })
    );
    let over = a
        .over
        .expect("--over")
        .message(a.append_level)
        .expect("a message");
    assert_eq!(over.path.as_str(), "/light/red");
    assert_eq!(over.args, [OscArg::Int(1)]);
    assert!(over.append_level);
    assert_eq!(a.ok, Some(CueMsgArg(None)));
    assert!(a.near.is_none() && a.fault.is_none() && !a.clear);

    assert_eq!(cue(&["cue", "1", "meter"]).subject, CueSubjectArg::Meter);
    assert_eq!(
        cue(&["cue", "1", "window:2"]).subject,
        CueSubjectArg::WindowIndex(2)
    );
    assert_eq!(
        cue(&["cue", "1", "peak:lafmax"]).subject,
        CueSubjectArg::Peak(PeakQuantity::LafMax)
    );
    assert_eq!(
        cue(&["cue", "1", "predicted"]).subject,
        CueSubjectArg::Predicted
    );
    let CueSubjectArg::Band { band, window } = cue(&["cue", "1", "band:63hz:60min"]).subject else {
        panic!("band");
    };
    assert_eq!(BAND_NOMINAL_HZ_63, ac2_proto::model::BAND_NOMINAL_HZ[band]);
    assert_eq!(window.weighting, Some(Weighting::Z), "Z unless given");
    assert_eq!(window.seconds, 3600);
    let CueSubjectArg::Band { window, .. } = cue(&["cue", "1", "band:63hz:a:15min"]).subject else {
        panic!("band");
    };
    assert_eq!(window.weighting, Some(Weighting::A));
    assert!(cue(&["cue", "1", "meter", "--clear"]).clear);
    for bad in [
        &["cue", "1", "window:0"][..],
        &["cue", "1", "peak:lzpeak"],
        &["cue", "1", "band:64hz:60min"],
        &["cue", "1", "band:63hz"],
        &["cue", "1", "everything"],
        &["cue", "1", "meter", "--ok", "light"],
        &["cue", "1", "meter", "--ok", ""],
        &["cue", "1", "meter", "--clear", "--ok", "/x"],
        &["cue", "1", "meter", "--clear", "--over-dmx", "1=1"],
        &["cue", "1", "meter", "--over-dmx", ""],
        &["cue", "1", "meter", "--over-dmx", "0=1"],
        &["cue", "1", "meter", "--over-dmx", "513=1"],
        &["cue", "1", "meter", "--over-dmx", "1=256"],
        &["cue", "1", "meter", "--over-dmx", "1=2 1=3"],
        &["osc", "cue", "1", "meter"],
    ] {
        assert!(parse(bad).is_err(), "{bad:?}");
    }
    let a = cue(&[
        "cue",
        "1",
        "meter",
        "--over-dmx",
        "12=255 13=0,14=40",
        "--ok-dmx",
        "off",
    ]);
    let over = a.over_dmx.expect("--over-dmx").0;
    assert_eq!(ac2_proto::model::dmx_list_text(&over), "12=255 13=0 14=40");
    assert_eq!(a.ok_dmx, Some(DmxListArg(vec![])));
    assert!(a.near_dmx.is_none() && a.fault_dmx.is_none() && a.over.is_none());

    assert!(matches!(
        ok(&["meas", "scope", "Stage", "rig"]).cmd,
        Cmd::Meas {
            cmd: MeasCmd::Scope {
                scope: ScopeArg::Rig,
                ..
            }
        }
    ));
    assert!(parse(&["meas", "scope", "Stage", "global"]).is_err());
    assert!(matches!(
        ok(&["rig", "monitor-at-start", "on"]).cmd,
        Cmd::Rig {
            cmd: RigCmd::MonitorAtStart { on: OnOffArg::On }
        }
    ));
    assert!(matches!(
        ok(&["rig", "resume-stream-at-start", "off"]).cmd,
        Cmd::Rig {
            cmd: RigCmd::ResumeStreamAtStart { on: OnOffArg::Off }
        }
    ));
    assert!(matches!(
        ok(&["rig", "status"]).cmd,
        Cmd::Rig {
            cmd: RigCmd::Status
        }
    ));
}

const BAND_NOMINAL_HZ_63: f64 = 63.0;

#[test]
fn artnet_grammar() {
    let target = |args: &[&str]| match ok(args).cmd {
        Cmd::Artnet {
            cmd: ArtnetCmd::Target { addr, universe },
        } => (addr.0, universe.map(|u| u.0.get())),
        other => panic!("{other:?}"),
    };
    let (a, u) = target(&["artnet", "target", "2.255.255.255", "0.0.1"]);
    assert_eq!(a, Some("2.255.255.255:6454".parse().expect("test value")));
    assert_eq!(u, Some(1));
    let (a, u) = target(&["artnet", "target", "192.168.1.40:7000", "17"]);
    assert_eq!(a.map(|a| a.port()), Some(7000));
    assert_eq!(u, Some(17));
    assert_eq!(
        target(&["artnet", "target", "1.2.3.4", "1.0.0"]).1,
        Some(256)
    );
    assert_eq!(
        target(&["artnet", "target", "1.2.3.4", "32767"]).1,
        Some(32767)
    );
    assert_eq!(target(&["artnet", "target", "off"]), (None, None));
    for bad in [
        &["artnet", "target", "1.2.3.4", "32768"][..],
        &["artnet", "target", "1.2.3.4", "128.0.0"],
        &["artnet", "target", "1.2.3.4", "0.16.0"],
        &["artnet", "target", "1.2.3.4", "0.0.16"],
        &["artnet", "target", "1.2.3.4", "0.1"],
        &["artnet", "target", "[::1]:6454", "1"],
        &["artnet", "target", "node.local", "1"],
        &["artnet", "test"],
        &["artnet", "test", "0=1"],
        &["artnet", "test", "12"],
        &["artnet", "test", "12=300"],
        &["artnet", "fade", "-1"],
        &["artnet", "fade", "61"],
        &["artnet", "fade", "nan"],
        &["artnet", "fade", "2min"],
    ] {
        assert!(parse(bad).is_err(), "{bad:?}");
    }
    let Cmd::Artnet {
        cmd: ArtnetCmd::Test { channels },
    } = ok(&["artnet", "test", "12=255", "13=40"]).cmd
    else {
        panic!("artnet test");
    };
    assert_eq!(ac2_proto::model::dmx_list_text(&channels), "12=255 13=40");
    let fade = |args: &[&str]| match ok(args).cmd {
        Cmd::Artnet {
            cmd: ArtnetCmd::Fade { seconds },
        } => seconds.0.seconds(),
        other => panic!("{other:?}"),
    };
    assert_eq!(fade(&["artnet", "fade", "1.5"]), 1.5);
    assert_eq!(fade(&["artnet", "fade", "0"]), 0.0);
    assert_eq!(fade(&["artnet", "fade", "500ms"]), 0.5);
    assert_eq!(fade(&["artnet", "fade", "60s"]), 60.0);
}

#[test]
fn sacn_grammar() {
    let target = |args: &[&str]| match ok(args).cmd {
        Cmd::Sacn {
            cmd:
                SacnCmd::Target {
                    dest,
                    universe,
                    via,
                    priority,
                },
        } => (
            dest,
            universe.map(|u| u.0.get()),
            via.map(|v| v.to_string()),
            priority.map(|p| p.0.get()),
        ),
        other => panic!("{other:?}"),
    };
    assert_eq!(
        target(&["sacn", "target", "192.168.1.40", "1"]),
        (
            SacnDestArg::Unicast("192.168.1.40".parse().expect("test value")),
            Some(1),
            None,
            None
        )
    );
    assert_eq!(
        target(&[
            "sacn",
            "target",
            "multicast",
            "63999",
            "--via",
            "10.0.0.4",
            "--priority",
            "200"
        ]),
        (
            SacnDestArg::Multicast,
            Some(63999),
            Some("10.0.0.4".into()),
            Some(200)
        )
    );
    assert_eq!(
        target(&["sacn", "target", "OFF"]),
        (SacnDestArg::Off, None, None, None)
    );
    for bad in [
        &["sacn", "target", "1.2.3.4", "0"][..],
        &["sacn", "target", "1.2.3.4", "64000"],
        &["sacn", "target", "1.2.3.4", "1", "--priority", "201"],
        &["sacn", "target", "1.2.3.4:5568", "1"],
        &["sacn", "target", "rx.local", "1"],
        &["sacn", "target", "multicast", "1", "--via", "eth0"],
    ] {
        assert!(parse(bad).is_err(), "{bad:?}");
    }
}
