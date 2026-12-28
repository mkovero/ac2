//! Tests of the Settings view.

use super::*;
use ac2_proto::GenMaxLevelArgs;
use ac2_proto::model::Generator;
use ac2_proto::model::{ClientRole, GenAudit};
use ac2_proto::units::Dbfs;
use ac2_scene::rig::RAISE_WHILE_LIVE;
use ac2_scene::theme::ThemeName;
use ac2_scene::view::{
    CoherencePlacement, DistortionUnit, LeqLayout, LeqStyle, SpectrumMode, SweepMode,
};

fn generator(max_level: f64) -> Generator {
    Generator {
        bin_lock: Vec::new(),
        rev: ac2_proto::units::Rev(0),
        leases: Vec::new(),
        generators: Vec::new(),
        detecting: false,
        limited: 0,
        max_level: Dbfs(max_level),
        max_level_not_stored: None,
        max_level_by: None,
        last_action: None::<GenAudit>,
    }
}

#[test]
fn pages_step_and_wrap() {
    assert_eq!(Page::AudioIo.step(1), Page::Calibration);
    assert_eq!(Page::AudioIo.step(-1), Page::Rig);
    assert_eq!(Page::Connection.step(1), Page::Rig);
    assert_eq!(Page::Rig.step(1), Page::AudioIo);
    for p in Page::ALL {
        assert!(!p.title().is_empty() && !p.keys().is_empty());
        match p.whose() {
            Some(w) => assert!(w.contains(THIS_APP) || w.contains(THE_RIG)),
            None => assert_eq!(p, Page::Connection),
        }
    }
}

#[test]
fn lowering_goes_out_at_once_a_raise_is_typed_twice() {
    let args = |to, confirm: Option<f64>| {
        Some(GenMaxLevelArgs {
            max_level: Dbfs(to),
            confirm: confirm.map(Dbfs),
        })
    };
    let g = generator(-40.0);
    let mut e = MaxLevelEdit {
        text: "-50".into(),
        ..MaxLevelEdit::default()
    };
    assert_eq!(e.enter(Some(&g), true), args(-50.0, None));
    assert!(e.text.is_empty());

    // Above full scale there is nothing.
    e.type_text("0.1");
    assert_eq!(e.enter(Some(&g), false), None);
    assert_eq!(
        e.error.as_deref(),
        Some("\"0.1\": level must be within -150…0")
    );

    // A raise: refused while live, else asked for again; another level is not it.
    e.text = "-20 dBFS".into();
    assert_eq!(e.enter(Some(&g), true), None);
    assert_eq!(e.error.as_deref(), Some(RAISE_WHILE_LIVE));
    assert_eq!(e.enter(Some(&g), false), None);
    let c = e.confirm.clone().expect("set");
    assert_eq!((c.from, c.to), (Dbfs(-40.0), Dbfs(-20.0)));
    assert_eq!(
        e.enter(Some(&g), false),
        None,
        "an empty Enter confirms nothing"
    );
    assert!(
        e.error
            .as_deref()
            .expect("set")
            .starts_with("type the new level again")
    );
    e.type_text("-2");
    assert_eq!(e.enter(Some(&g), false), None);
    assert!(
        e.error
            .as_deref()
            .expect("set")
            .starts_with("−2.0 dBFS is not −20.0 dBFS")
    );
    e.type_text("0");
    // Something started playing meanwhile: still refused.
    assert_eq!(e.enter(Some(&g), true), None);
    assert_eq!(e.error.as_deref(), Some(RAISE_WHILE_LIVE));
    assert_eq!(e.enter(Some(&g), false), args(-20.0, Some(-20.0)));
    assert!(e.confirm.is_none());

    e.type_text("loud");
    assert_eq!(e.enter(Some(&g), false), None);
    assert!(
        e.error
            .as_deref()
            .expect("set")
            .contains("expected a number followed by a unit")
    );
}

/// The level sent is the one shown, to 0.1 dB, for a lowering and a raise alike.
#[test]
fn a_level_finer_than_shown_is_sent_as_shown() {
    let g = generator(-40.0);
    let mut e = MaxLevelEdit {
        text: "-50.04".into(),
        ..MaxLevelEdit::default()
    };
    let sent = e.enter(Some(&g), false).expect("sent");
    assert_eq!(sent.max_level, Dbfs(-50.0));
    e.type_text("-6.04");
    assert_eq!(e.enter(Some(&g), false), None);
    assert_eq!(e.confirm.as_ref().map(|c| c.to), Some(Dbfs(-6.0)));
    e.type_text("-6.04");
    let sent = e.enter(Some(&g), false).expect("sent");
    assert_eq!(
        (sent.max_level, sent.confirm),
        (Dbfs(-6.0), Some(Dbfs(-6.0)))
    );
}

#[test]
fn display_and_recording_texts() {
    assert_eq!(step_theme(ThemeName::Dark, 1), ThemeName::Light);
    assert_eq!(step_theme(ThemeName::Dark, -1), ThemeName::HighContrast);
    assert_eq!(step_hold(None, 1), Some(250));
    assert_eq!(step_hold(None, -1), None);
    let views = PaneViews {
        spectrum: SpectrumMode::Spectrograph,
        sweep: SweepMode::Room,
        leq: LeqLayout {
            style: LeqStyle::Tiles,
            history: false,
        },
        distortion_unit: DistortionUnit::Percent,
        coherence: CoherencePlacement::OverlayOnMagnitude,
    };
    let switches = DisplaySwitches {
        key_hints: false,
        warning_toasts: false,
        resolution_marker: false,
        range_band: false,
        sim_hints: false,
        bar_ease: false,
        shared_scale: false,
        level_follow: true,
        spec_ease: false,
        quality_3d: ac2_scene::spectrograph_3d::Quality::Auto,
        spike_count: ac2_scene::spectrograph_3d::SpikeCount::Normal,
        spike_at: None,
        invert_drag_3d: true,
        auto_tier: Some(ac2_scene::primitives::SkylineTier::Lite),
        plate_background: ac2_scene::plate::PlateBackground::Solid,
    };
    let rows = display_rows(
        ThemeName::Light,
        switches,
        Some(500),
        ac2_scene::gonio::Cooling::new(0.4, 2.0),
        views,
        6.0,
        ac2_scene::advice::AdviceSettings::default(),
    );
    let texts: Vec<&str> = rows.iter().map(|(_, v)| v.as_str()).collect();
    assert_eq!(
        texts,
        vec![
            "light",
            "hidden",
            "off: warnings and Leq limit alarms go only to the notification log",
            "0.50 s",
            "0.4 s: a goniometer point fades out that long after it lands",
            "×2: a goniometer point lands that many times as bright",
            "tiles",
            "hidden",
            "jump to each new reading",
            "each pane on its own",
            "the spectrograph",
            "jumps to each new frame",
            "by the GPU (lite here)",
            "normal",
            "on: in 3D, drag down to look from higher",
            "the room parameters",
            "% of fundamental",
            "over the magnitude",
            "off",
            "off",
            "off",
            "solid: the plot's background, opaque",
            "stands out by 6 dB",
            "each pane's as last left · Enter resets them to the defaults",
            "the content: a spectrum's automatic range moves with it (a fit re-arms it)",
            "on: a notice suggests lowering or raising the stimulus (never changes it)",
            "reference peak within 3 dB of full scale",
            "coherence under γ² 0.70",
            "measurement input under −70.0 dBFS RMS",
        ]
    );
    // A GPU without the 3D view: the line says so, whatever is set.
    for q in ac2_scene::spectrograph_3d::Quality::ALL {
        assert_eq!(quality_3d_text(q, None), "unavailable on this GPU");
    }
    let rows = recording_rows(60, None, None);
    assert_eq!(rows[0].1, "the record toggle stops by itself after 60 min");
    assert_eq!(rows[1].1, "none");
    assert_eq!(rows[2].1, "asking the daemon…");
    let s = ac2_proto::samples::server_info();
    assert_eq!(
        recording_rows(60, Some(2_000_000_000), Some(&s))[2].1,
        "/home/fohtech/.local/share/ac2/recordings (ac2d --recordings)"
    );
    let mut r = RecordingPage {
        text: "90 min".into(),
        ..RecordingPage::default()
    };
    assert_eq!(r.enter(), Some(RecordingSet::Minutes(90)));
    r.text = "0".into();
    assert_eq!(r.enter(), None);
    assert_eq!(r.error.as_deref(), Some("type whole minutes, 1 … 480"));
    r.move_focus(1);
    for bad in ["", "2", "10kB", "lots"] {
        r.text = bad.into();
        assert_eq!(r.enter(), None, "{bad}");
        assert_eq!(
            r.error.as_deref(),
            Some("type a size of at least 1.0 MB with its unit (e.g. 2GB), or none")
        );
    }
    r.text = "2 GB".into();
    assert_eq!(r.enter(), Some(RecordingSet::Bytes(Some(2_000_000_000))));
    r.text = "None".into();
    assert_eq!(r.enter(), Some(RecordingSet::Bytes(None)));
}

#[test]
fn connection_lines_authorize_and_revoke() {
    let s = ac2_proto::samples::server_info();
    let mut p = ConnectionPage {
        server: Some(Ok(s.clone())),
        ..ConnectionPage::default()
    };
    let lines = p.lines();
    assert_eq!(lines[0], ConnLine::ConnectOther);
    assert_eq!(lines[1], ConnLine::StartLocal);
    assert_eq!(lines[2], ConnLine::StopOnQuit);
    assert_eq!(lines[3], ConnLine::Reconnect);
    // The rig's own daemon on this computer: its network is switched here.
    assert_eq!(lines[4], ConnLine::Network);
    assert_eq!(lines[5], ConnLine::Interface);
    assert_eq!(lines[6], ConnLine::Port);
    assert_eq!(lines[7], ConnLine::Authorized("laptop".into()));
    assert_eq!(lines[8], ConnLine::Authorized("phone".into()));
    // The admitted rig is no client: it is under the paired rigs.
    assert_eq!(lines[9], ConnLine::AddKey);
    assert!(matches!(&lines[10], ConnLine::Refused(RefusedId::Key(_))));
    assert_eq!(
        lines[11],
        ConnLine::Refused(RefusedId::Keyless {
            address: "192.168.1.41".into()
        })
    );
    assert_eq!(p.enter(), Some(ConnAction::ConnectOther));
    p.focus = crate::focus_line::LineFocus::on(ConnLine::Reconnect);
    assert_eq!(p.enter(), Some(ConnAction::Reconnect));
    assert_eq!(p.toggle(1), None);

    // The two ac2d rows toggle, from Enter or the arrows.
    p.focus = crate::focus_line::LineFocus::on(ConnLine::StartLocal);
    assert_eq!(p.enter(), Some(ConnAction::ToggleStartLocal));
    assert_eq!(p.toggle(1), Some(ConnAction::ToggleStartLocal));
    p.focus = crate::focus_line::LineFocus::on(ConnLine::StopOnQuit);
    assert_eq!(p.enter(), Some(ConnAction::ToggleStopOnQuit));

    // Revoking takes two presses.
    p.focus = crate::focus_line::LineFocus::on(ConnLine::Authorized("laptop".into()));
    assert_eq!(p.delete(), None);
    assert!(
        p.notice
            .as_deref()
            .expect("set")
            .starts_with("Delete again revokes laptop")
    );
    assert_eq!(p.delete(), Some(ConnAction::Revoke("laptop".into())));

    // Its role changes on the second ←/→, its key kept.
    assert_eq!(p.toggle(1), None);
    assert!(
        p.notice
            .as_deref()
            .expect("set")
            .starts_with("←/→ again makes laptop a viewer")
    );
    assert!(matches!(
        p.toggle(-1),
        Some(ConnAction::Authorize {
            role: ClientRole::Viewer,
            ..
        })
    ));

    // A refused key: a name, then Enter authorizes it.
    p.focus = crate::focus_line::LineFocus::on(lines[10].clone());
    assert!(p.start_authorize());
    p.type_text("tablet");
    assert_eq!(p.enter(), None);
    assert!(p.error.is_some(), "a name without a role is not enough");
    p.type_text(" viewer");
    let key = "D:)Q[IlAW!ahhC2ac:9*A}h:p?([4%wOTJ%JR%cs".to_owned();
    assert_eq!(
        p.enter(),
        Some(ConnAction::Authorize {
            name: "tablet".into(),
            key,
            role: ClientRole::Viewer,
        })
    );
    // A peer without CURVE has nothing to authorize.
    p.focus = crate::focus_line::LineFocus::on(lines[11].clone());
    assert!(!p.start_authorize());

    // By hand: name and key.
    p.focus = crate::focus_line::LineFocus::on(ConnLine::AddKey);
    assert_eq!(p.enter(), None);
    p.type_text("phone");
    assert_eq!(p.enter(), None);
    assert!(p.error.is_some(), "a name alone is not enough");
    p.type_text(" KEY40");
    assert_eq!(p.enter(), None);
    p.type_text(" operator");
    assert_eq!(
        p.enter(),
        Some(ConnAction::Authorize {
            name: "phone".into(),
            key: "KEY40".into(),
            role: ClientRole::Operator,
        })
    );
    assert_eq!(
        conn_line_text(&ConnLine::Authorized("laptop".into()), Some(&s)),
        "laptop · operator · fingerprint SHA256:b2aa 0c3d 9e41 7f60"
    );
}

/// This app's lines and the daemon's, each fact once.
#[test]
fn the_link_and_the_key_are_said_once() {
    let k = ClientKey {
        fingerprint: "1a2b-3c4d".into(),
        key: "Z85KEY".into(),
    };
    assert_eq!(
        app_lines("0.1.0+0123456789ab", Some(&k)),
        [
            "Version: ac2-ui 0.1.0+0123456789ab",
            "This app's key: fingerprint 1a2b-3c4d · Z85KEY (what a rig's operator \
             authorizes)",
        ]
    );
    assert_eq!(
        daemon_line("foh-rig", "connected", Some("laptop"), Some("ac2d 0.1")),
        "foh-rig · connected as laptop · ac2d 0.1"
    );
    // The name the daemon knew this app by says nothing while there is no link.
    assert_eq!(
        daemon_line("foh-rig", "timed out", Some("laptop"), None),
        "foh-rig · timed out"
    );
}

/// The app's own choices say their value on the row; the rest is one short hover line.
#[test]
fn the_ac2d_rows_say_their_value() {
    for (on, v) in [(true, "on"), (false, "off")] {
        assert_eq!(
            start_local_text(on).0,
            format!("Start ac2d when none is running: {v} (←→)")
        );
        assert_eq!(
            stop_on_quit_text(on, false).0,
            format!("Stop ac2d when the app quits: {v} (←→)")
        );
    }
    // Inside an AppImage there is no choice to step.
    let forced = stop_on_quit_text(false, true);
    assert_eq!(forced.0, "Stop ac2d when the app quits: always on");
    for tip in [
        start_local_text(false).1,
        stop_on_quit_text(true, false).1,
        forced.1,
    ] {
        let tip = tip.expect("a hover");
        assert!(tip.chars().count() <= 80 && !tip.contains('\n'), "{tip}");
    }
}

/// The Leq page's range key is written in the label style.
#[test]
fn page_keys_follow_the_label_style() {
    use crate::keys::LabelStyle;
    assert!(
        Page::Leq
            .keys_in(LabelStyle::Pc)
            .contains("Shift+Insert or + range…")
    );
    assert!(
        Page::Leq
            .keys_in(LabelStyle::Mac)
            .contains("⇧Insert or + range…")
    );
}

/// The ember decay steps by 0.1 s and stops at its range's ends.
#[test]
fn ember_decay_steps_within_its_range() {
    use ac2_scene::gonio::{EMBER_DECAY_DEFAULT_S, EMBER_DECAY_RANGE_S};
    let up = step_ember_decay(EMBER_DECAY_DEFAULT_S, 1);
    assert!((up - 0.5).abs() < 1e-6, "{up}");
    let down = step_ember_decay(EMBER_DECAY_DEFAULT_S, -1);
    assert!((down - 0.3).abs() < 1e-6, "{down}");
    assert_eq!(
        step_ember_decay(EMBER_DECAY_RANGE_S.1, 1),
        EMBER_DECAY_RANGE_S.1
    );
    assert_eq!(
        step_ember_decay(EMBER_DECAY_RANGE_S.0, -1),
        EMBER_DECAY_RANGE_S.0
    );
}

/// The ember glow steps along its ladder, stops at the range's ends, and a stored value
/// between steps moves to the next step its way.
#[test]
fn ember_glow_steps_along_its_ladder() {
    use ac2_scene::gonio::{EMBER_GLOW_DEFAULT, EMBER_GLOW_RANGE};
    let mut g = EMBER_GLOW_RANGE.0;
    let mut up = vec![g];
    while step_ember_glow(g, 1) != g {
        g = step_ember_glow(g, 1);
        up.push(g);
    }
    assert_eq!(up, ember_glow_steps());
    assert_eq!(up, [0.5, 0.75, 1.0, 1.5, 2.0, 3.0, 4.0]);
    assert_eq!(step_ember_glow(EMBER_GLOW_RANGE.1, 1), EMBER_GLOW_RANGE.1);
    assert_eq!(step_ember_glow(EMBER_GLOW_RANGE.0, -1), EMBER_GLOW_RANGE.0);
    assert_eq!(step_ember_glow(EMBER_GLOW_DEFAULT, -1), 0.75);
    assert_eq!(step_ember_glow(2.5, 1), 3.0);
    assert_eq!(step_ember_glow(2.5, -1), 2.0);
    assert_eq!(step_ember_glow(2.5, 0), 2.5);
    assert_eq!(
        ember_glow_text(0.75),
        "×0.75: a goniometer point lands that many times as bright"
    );
    assert_eq!(
        ember_glow_text(1.0),
        "×1: a goniometer point lands that many times as bright"
    );
    assert_eq!(
        ember_glow_text(9.0),
        "×4: a goniometer point lands that many times as bright"
    );
}

/// The spike count's text names the reason a step draws no more spikes, case by case.
#[test]
fn the_spike_count_text_says_why_a_step_is_held_back() {
    use ac2_scene::primitives::SkylineTier::{Full, Lite};
    use ac2_scene::spectrograph_3d::{GridAt, SpikeCount as S};
    let place = |slots, rows| {
        Some(SpikePlaces {
            first: GridAt {
                slots,
                span_rows: Some(rows),
            },
            mirror: None,
        })
    };
    let cases = [
        (S::Normal, Some(Full), None, "normal"),
        (S::Half, Some(Full), None, "½"),
        (S::Quarter, Some(Full), None, "¼"),
        (S::X2, Some(Full), None, "2×, more GPU time"),
        (S::X16, None, None, "16×, more GPU time"),
        (S::X16, Some(Full), place(900, 957), "16×, more GPU time"),
        (
            S::X8,
            Some(Lite),
            None,
            "8×, drawn as 4×: the most lite quality draws",
        ),
        (
            S::X16,
            Some(Full),
            place(300, 300),
            "16×, drawn as 8× here, no finer in time or frequency",
        ),
        (
            S::X16,
            Some(Full),
            place(300, 957),
            "16×, more GPU time; finer in frequency only, a row is already one history slot",
        ),
        (
            S::X16,
            Some(Full),
            place(650, 957),
            "16×, more GPU time; finer in frequency only here",
        ),
        (
            S::X16,
            Some(Full),
            place(3600, 500),
            "16×, more GPU time; finer in time only, the columns are already the \
             spectrograph's own rows",
        ),
        (
            S::X8,
            Some(Full),
            place(3600, 200),
            "8×, more GPU time; finer in time only, the columns stay 4×'s: the span holds \
             fewer spectrograph rows than that",
        ),
    ];
    for (s, tier, at, text) in cases {
        assert_eq!(spike_count_text(s, tier, at), text, "{s:?} {tier:?} {at:?}");
    }
    // Halves held back differently are each named; alike, neither.
    let halves = |mirror_rows| {
        Some(SpikePlaces {
            first: GridAt {
                slots: 3600,
                span_rows: Some(957),
            },
            mirror: Some(GridAt {
                slots: 3600,
                span_rows: Some(mirror_rows),
            }),
        })
    };
    assert_eq!(
        spike_count_text(S::X16, Some(Full), halves(500)),
        "16×, more GPU time; first channel: finer in time and frequency; mirror: finer in time \
         only, the columns are already the spectrograph's own rows"
    );
    assert_eq!(
        spike_count_text(S::X16, Some(Full), halves(900)),
        "16×, more GPU time"
    );
}
