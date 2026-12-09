//! Hover text reads at a glance: one line of at most 80 characters, a list at most four
//! such lines. Every hover-producing function is called here with long typical inputs (a
//! long rig name, long keys), so a new string that grows past the rule fails here first.

use ac2_proto::frame::{AudioHealth, Busiest, DaemonHealth, LoadOwner, ThreadLoad};
use ac2_proto::model::{RecordingEnd, RecordingRun, RecordingStatus};
use ac2_proto::units::{ClientId, SampleIndex, Seconds, StreamEpoch, WallNs};

use crate::health::{HealthInputs, UiFrames, health_line};
use crate::network::{ChoiceFrom, choice_tip, network_tip};
use crate::pairing::{Half, Halves, Side, Unseen};
use crate::plate::{PlateHover, PlateKind};
use crate::spectrum::{BinWidth, density_unit_help, tone_unit_help};
use crate::stim_bar::{BarInputs, BarLink, Plays, StimKeys, StimState, bar};

const RIG: &str = "ac2 on ac2pi-0ab1c6";
const KEY: &str = "Ctrl+Shift+Esc";

fn check(what: &str, text: &str) {
    let lines: Vec<&str> = text.lines().collect();
    assert!(lines.len() <= 4, "{what}: {} lines\n{text}", lines.len());
    for l in lines {
        let n = l.chars().count();
        assert!(n <= 80, "{what}: {n} chars: {l}");
    }
}

fn recording(status: RecordingStatus) -> RecordingRun {
    RecordingRun {
        name: "take 12".into(),
        path: "/home/op/.local/share/ac2/recordings/take 12.wav".into(),
        inputs: vec![0, 1],
        sample_rate_hz: 96_000,
        stream_epoch: StreamEpoch(1),
        start_sample: SampleIndex(0),
        started_at: WallNs(0),
        started_by: ClientId("a".into()),
        frames: 96_000 * 600,
        bytes: 460_800_116,
        discontinuities: 3,
        remote_gaps: ac2_proto::model::RemoteGaps {
            spans: 2,
            frames: 960,
        },
        max_duration: Seconds(3600.0),
        max_bytes: Some(4_000_000_000),
        status,
    }
}

#[test]
fn every_hover_is_short() {
    let mut tips: Vec<(String, String)> = vec![
        ("stop".into(), crate::chrome::stop_tip(KEY)),
        ("keys".into(), crate::chrome::keys_tip(KEY)),
        ("rig menu".into(), crate::chrome::RIG_MENU_TIP.into()),
        ("level".into(), crate::stim_bar::LEVEL_TIP.into()),
        ("stop all".into(), crate::stimulus::stop_every_rig_tip(KEY)),
        ("meas row".into(), crate::meas_list::meas_row_tip(Some(KEY))),
        (
            "meas row, no key".into(),
            crate::meas_list::meas_row_tip(None),
        ),
        ("trace row".into(), crate::meas_list::TRACE_ROW_TIP.into()),
        ("edit".into(), crate::meas_list::edit_tip(Some(KEY))),
        ("replay".into(), crate::recording::REPLAY_DETAIL.into()),
        ("density".into(), density_unit_help()),
        ("multi-res".into(), tone_unit_help(BinWidth::MultiRes)),
        ("per bin".into(), tone_unit_help(BinWidth::Hz(1.4648))),
        ("network fixed".into(), crate::network::FIXED_TIP.into()),
        (
            "network embedded".into(),
            crate::network::EMBEDDED_TIP.into(),
        ),
        (
            "network no key".into(),
            crate::network::NO_KEY_STORE_TIP.into(),
        ),
        ("network peer".into(), crate::network::PEER_TIP.into()),
        (
            "inputs".into(),
            crate::programme::INPUTS_LOUDNESS_TIP.into(),
        ),
    ];
    for on in [false, true] {
        tips.push((format!("network {on}"), network_tip(on).into()));
    }
    for from in [
        ChoiceFrom::InForce,
        ChoiceFrom::Picked,
        ChoiceFrom::Kept,
        ChoiceFrom::Default,
    ] {
        tips.push((format!("{from:?}"), choice_tip(from).into()));
    }
    for kind in PlateKind::ALL {
        for grip in [false, true] {
            tips.push((
                format!("plate {kind:?}"),
                crate::plate::hint(PlateHover { kind, grip }),
            ));
        }
    }

    // A pairing at its fullest: a half that cannot be told, the clocks, the key.
    let unknown = Half::Unknown {
        side: Side::There,
        why: Unseen::NotHeld,
    };
    let h = Halves {
        here_lists: Half::Yes,
        there_admits: unknown,
        there_lists: unknown,
        here_admits: Half::No,
    };
    let clocks = "clocks agree (+0.12 ppm over 60 s) · from the rigs' level frames";
    tips.push((
        "pairing".into(),
        crate::pairing::tip(RIG, &h, Some(clocks), true),
    ));

    // The health meter with a remote daemon and every figure.
    let d = DaemonHealth {
        host: "ac2pi-0ab1c6".into(),
        cpu: Some(1.0),
        audio: Some(AudioHealth {
            load: Some(1.0),
            peak: Some(2.0),
            xruns: 12_345,
            fanout: Some(ThreadLoad {
                load: 1.0,
                peak: Some(3.5),
            }),
            jobs: Some(ThreadLoad {
                load: 1.0,
                peak: Some(12.0),
            }),
            queue: Some(1.0),
            busiest: Some(Busiest {
                owner: LoadOwner::Fanout,
                share: 1.0,
            }),
            lost_blocks: 123_456,
            dropped_blocks: 0,
            late_handoffs: 12_345,
        }),
    };
    let health = health_line(&HealthInputs {
        daemon: Some(&d),
        local_host: "ketunkolo",
        daemon_addr: Some("192.168.100.133"),
        local_cpu: Some(1.0),
        received_per_s: Some(1.8e6),
        frames: Some(UiFrames {
            fps: 144.0,
            longest_gap_s: 0.25,
            streaming: true,
            wanted_fps: 144.0,
        }),
        since_xrun_s: None,
        since_overload_s: Some(0.0),
        rate_unit: None,
        dsp_named: false,
    })
    .expect("figures");
    tips.push(("health".into(), health.detail));

    // A recording that lost audio, while it runs and once it ended badly.
    let name = |i: u16| ["FOH L measurement mic", "FOH R measurement mic"][usize::from(i)].into();
    for status in [
        RecordingStatus::Recording,
        RecordingStatus::Ended {
            reason: RecordingEnd::AudioStopped,
        },
        RecordingStatus::Ended {
            reason: RecordingEnd::Interrupted,
        },
    ] {
        let l = crate::recording::recording_label(&recording(status), name);
        tips.push(("recording".into(), l.detail));
    }

    // The stimulus bar, every state, at its narrowest too.
    let labels = [ac2_proto::model::OutputSetup {
        channel: 0,
        label: Some("Genelec L".into()),
    }];
    for (state, keys) in [
        (StimState::Off, StimKeys::Off),
        (StimState::Armed, StimKeys::Armed),
        (StimState::Firing, StimKeys::Playing),
        (StimState::Firing, StimKeys::None),
    ] {
        let b = bar(&BarInputs {
            link: BarLink::Ready,
            state,
            rig: Some(RIG),
            plays: Plays::Generator {
                signal: ac2_proto::model::Signal::Sine {
                    freq: ac2_proto::units::Hz(999.76),
                    on_bin: false,
                },
                band: None,
            },
            level: ac2_proto::units::Dbfs(-20.0),
            ceiling: Some(ac2_proto::units::Dbfs(-10.0)),
            outputs: &[0, 1],
            labels: &labels,
            rate_hz: Some(48_000),
            held_by: (keys == StimKeys::None).then_some("alice"),
            keys,
            next: Some((
                "Space arms: sine 999.76 Hz −20 dBFS → Genelec L, out 2",
                "Space arms",
            )),
            running_s: None,
            run: None,
            elsewhere: &[],
            stop_key: KEY,
            window: false,
            sweep_idle: false,
            plan: false,
            run_levels: false,
            lock: None,
            signal_key: "0",
            level_key: "L",
            source: crate::stim_bar::BarSource::Rig,
            typing: None,
        });
        let narrow = b.narrowed(crate::stim_bar::StimBar::STEPS - 1);
        for (part, tip) in [
            ("badge", &b.badge_tip),
            ("signal", &b.signal.tip),
            ("level", &b.level.tip),
            ("outputs", &narrow.outputs.tip),
            ("hint", &b.hint_tip),
            ("stop", &b.stop_tip),
        ] {
            tips.push((format!("stim bar {state:?} {part}"), tip.clone()));
        }
        if let Some((_, f)) = &b.second {
            tips.push((format!("stim bar {state:?} second"), f.tip.clone()));
        }
    }

    // A tracked rig's heading at the widest rate the servo resamples, under a long rig name.
    let clocks = ac2_proto::samples::state().clocks;
    let mut seen = ac2_proto::samples::remote_state().rigs;
    seen.retain(|r| r.clock.relation == ac2_proto::model::PeerRelation::Tracked);
    seen.truncate(1);
    seen[0].clock.tracking = Some(ac2_proto::model::Tracking {
        mode: ac2_proto::model::TrackingMode::Tracking {
            rate_ppm: -999.9,
            phase_sd: Seconds(30e-6),
        },
        reacquired: 0,
        spread: ac2_proto::model::StampSpread::Measured {
            spread: ac2_proto::units::Seconds(30e-6),
        },
        step_bound: None,
        lag: None,
    });
    let facts = |id, name, between| crate::clock_domain::RigClockFacts {
        id: Some(id),
        name,
        rate_hz: Some(96_000),
        clocks: &clocks,
        between,
        levels: None,
    };
    let d = crate::clock_domain::clock_domains(&[
        facts(ac2_proto::units::RigId(1), RIG, &seen[..]),
        facts(seen[0].rig, "ketunkolo", &[]),
    ]);
    let t = &d.rigs[1];
    assert_eq!(t.tag.as_deref(), Some("TRACKED −999.9 ppm"));
    tips.push((
        "tracked tag".into(),
        format!(
            "{}: {}",
            t.tag.as_deref().unwrap_or_default(),
            t.tip.as_deref().unwrap_or_default()
        ),
    ));

    // The files not read at start: long names, every cause, more than the hover holds.
    let long = "/home/op/.local/share/ac2/autosave/spl/12-1796315755586957516-front-of-house.csv";
    let file = |kind, cause, aside: Option<&str>| ac2_proto::model::DamagedFile {
        kind,
        cause,
        path: long.into(),
        set_aside_as: aside.map(|a| format!("{long}.{a}")),
        reason: "no max level read: this start began at −50.0 dBFS".into(),
        start_max_level: None,
        at: WallNs(0),
    };
    let other = ac2_proto::model::SetAsideCause::OtherVersion {
        found: 16,
        reads: 18,
    };
    let damaged = ac2_proto::model::SetAsideCause::Damaged;
    use ac2_proto::model::StateFile;
    let files = [
        file(StateFile::SplLog, other, Some("v16-1796315755")),
        file(StateFile::RigLogs, damaged, Some("damaged-1796315755")),
        file(StateFile::Autosave, other, None),
        file(StateFile::AuthorizedClients, damaged, None),
        file(StateFile::BandLog, other, Some("v16")),
    ];
    for n in 1..=files.len() {
        let t = crate::autosave::damage_text(&files[..n]).expect("text");
        check(&format!("{n} files not read"), &t.hover);
    }
    let off = ac2_proto::model::Autosave {
        state: ac2_proto::model::AutosaveState::OffThisRun {
            reason: "autosave folder not moved (--no-restore); move it, restart ac2d".into(),
        },
        saved_at: None,
        log_failures: Vec::new(),
        rig_logs_held: false,
    };
    let l = crate::autosave::autosave_label(&off, WallNs(0), Default::default()).expect("label");
    check("autosave off this run", &l.detail);

    for (what, text) in &tips {
        check(what, text);
    }
}
