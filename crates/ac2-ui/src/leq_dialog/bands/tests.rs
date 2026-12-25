use super::*;

fn meter() -> BandFocus {
    BandFocus::Field(BandField::Meter)
}

fn at(row: usize, col: BandCol) -> BandFocus {
    BandFocus::Window { row, col }
}

fn names(s: &BandSection) -> Vec<String> {
    s.rows.iter().map(BandRow::name).collect()
}

#[test]
fn off_to_a_preset_then_edited() {
    let mut s = BandSection::new(None);
    assert_eq!(s.text(BandField::Meter), "off");
    assert_eq!(
        s.grid().len(),
        4,
        "off: the meter, the predicted window and the two corrections"
    );
    s.cycle(BandFocus::Field(BandField::Impulse), 1);
    assert_eq!(s.impulse, ImpulseCorrection::None);
    assert_eq!(s.config(), Ok(None));
    s.cycle(meter(), 2);
    assert_eq!(s.meter, BandMeter::Preset(BandLeqPreset::Finland545Lf));
    assert_eq!(
        s.text(BandField::Meter),
        "Finland STM 545/2015, low frequencies"
    );
    let note = s.note(BandField::Meter);
    assert!(
        note.starts_with("20–200 Hz LZeq 60 min, night 74 … 32 dB, day 5 dB higher"),
        "{note}"
    );
    assert!(note.contains("not legal advice"));
    // One row per band, each its own limit.
    assert_eq!(s.rows.len(), 11);
    let r = &s.rows[5];
    assert_eq!(
        BandCol::ALL.map(|c| r.cell(c)),
        ["63 Hz", "LZeq 60 min", "Z", "42", "5", "3"].map(String::from)
    );
    // The meter; the 11 windows; the predicted window; the corrections.
    let g = s.grid();
    assert_eq!(g.len(), 15);
    assert!(g[1..12].iter().all(|r| r.len() == 6));
    let c = s.config().expect("valid").expect("on");
    assert_eq!(c, BandLeqPreset::Finland545Lf.apply(None));
    // An edit: the preset's settings become the operator's.
    s.cycle(at(0, BandCol::Weighting), -1);
    assert_eq!(s.meter, BandMeter::On);
    assert_eq!(s.rows[0].cell(BandCol::Length), "LCeq 60 min");
    assert_eq!(
        s.transfer_text(),
        "no band transfer: limits judged at the mic as typed"
    );
    assert!(!s.transfer_hint().contains("bedroom"));
}

/// Plus from an empty, off meter: 20 Hz LZeq 60 min; + again the next band up of the
/// focused row's length and weighting; a band already a window of them is skipped.
#[test]
fn plus_adds_the_next_band() {
    let mut s = BandSection::new(None);
    let f = s.add_window(meter()).expect("room");
    assert_eq!(s.meter, BandMeter::On);
    assert_eq!(f, at(0, BandCol::Band));
    assert_eq!(names(&s), ["20 Hz band LZeq 60 min"]);
    assert_eq!(
        s.grid().len(),
        5,
        "the meter, the row, the predicted window, the corrections"
    );
    let f = s.add_window(f).expect("room");
    assert_eq!(f, at(1, BandCol::Band));
    assert_eq!(names(&s)[1], "25 Hz band LZeq 60 min");
    // 1 min on the first: + after it copies 1 min and takes 25 Hz (free at 1 min).
    for _ in 0..5 {
        s.cycle(at(0, BandCol::Length), -1);
    }
    assert_eq!(s.rows[0].cell(BandCol::Length), "LZeq 1 min");
    s.rows[0].margin = "2".into();
    let f = s.add_window(at(0, BandCol::Limit)).expect("room");
    assert_eq!(f, at(1, BandCol::Band));
    assert_eq!(
        names(&s),
        [
            "20 Hz band LZeq 1 min",
            "25 Hz band LZeq 1 min",
            "25 Hz band LZeq 60 min"
        ]
    );
    assert_eq!(s.rows[1].margin, "2", "the warn margin copied");
    // From the last 60 min row, 25 Hz is taken: 31.5 Hz.
    s.add_window(at(2, BandCol::Band)).expect("room");
    assert_eq!(names(&s)[3], "31.5 Hz band LZeq 60 min");
    *s.text_mut(at(0, BandCol::Limit)).expect("text") = "80".into();
    let c = s.config().expect("valid").expect("on");
    assert_eq!(c.windows.len(), 4);
    let w = c.windows[0].clone();
    assert_eq!(w.band, Hz(20.0));
    assert_eq!(w.duration, Seconds(60.0));
    assert_eq!(w.weighting, Weighting::Z);
    assert_eq!(w.limit, Some(DbSpl(80.0)));
    assert_eq!(w.day_offset, None);
    s.rows[0].day_offset = "5".into();
    let c = s.config().expect("valid").expect("on");
    assert_eq!(c.windows[0].day_offset, Some(Db(5.0)));
    s.rows[1].limit = "loud".into();
    assert_eq!(
        s.config(),
        Err("band window 2 (25 Hz band LZeq 1 min) limit: \"loud\": expected a number followed by a unit".into())
    );
    s.rows[1].limit.clear();
    // The same band twice over one length and weighting is refused.
    s.cycle(at(1, BandCol::Band), -1);
    assert!(
        s.config()
            .is_err_and(|e| e.contains("two band windows of the 20 Hz band")),
        "{:?}",
        s.config()
    );
    // − removes; the focus stays on the column.
    assert_eq!(s.remove_window(1, BandCol::Margin), at(1, BandCol::Margin));
    assert_eq!(s.rows.len(), 3);
    for _ in 0..3 {
        s.remove_window(0, BandCol::Band);
    }
    assert_eq!(s.remove_window(0, BandCol::Band), meter());
    assert!(s.rows.is_empty());
}

#[test]
fn every_band_and_the_cap() {
    let mut s = BandSection::new(None);
    let mut f = s.add_window(meter()).expect("room");
    for _ in 1..BAND_COUNT {
        f = s.add_window(f).expect("room");
    }
    assert_eq!(s.rows.len(), BAND_COUNT);
    assert_eq!(
        s.add_window(f),
        Err("all 28 bands are LZeq 60 min windows already".into())
    );
    s.cycle(at(0, BandCol::Weighting), -1);
    while s.rows.len() < BandLeqConfig::MAX_WINDOWS {
        let n = s.rows.len();
        s.rows.push(BandRow {
            seconds: LENGTHS[n % LENGTHS.len()],
            ..s.rows[n % BAND_COUNT].clone()
        });
    }
    assert!(
        s.add_window(meter())
            .is_err_and(|e| e == "at most 64 band windows per meter")
    );
}

/// "+ range…": a row from … to, Add makes one window per band not yet a window.
#[test]
fn a_range_adds_single_bands() {
    let mut s = BandSection::new(None);
    s.add_window(meter()).expect("room");
    s.add_window(at(0, BandCol::Band)).expect("room");
    let f = s.open_range(at(1, BandCol::Band));
    assert_eq!(f, BandFocus::Range(RangeCol::From));
    assert_eq!(s.grid()[1], RangeCol::ALL.map(BandFocus::Range).to_vec());
    let r = s.range.expect("open");
    assert_eq!(
        RangeCol::ALL.map(|c| r.cell(c)),
        ["20 Hz", "200 Hz", "LZeq 60 min", "Z"].map(String::from)
    );
    assert_eq!(r.summary(&s.rows), "adds 9 windows, 20–200 Hz LZeq 60 min");
    // To below from: from follows.
    s.cycle(BandFocus::Range(RangeCol::To), -12);
    let r = s.range.expect("open");
    assert_eq!((r.from, r.to), (0, 0));
    assert_eq!(
        s.add_range(),
        Err("every band 20 Hz LZeq 60 min is a window already".into())
    );
    s.cycle(BandFocus::Range(RangeCol::To), 5);
    let f = s.add_range().expect("room");
    assert_eq!(f, at(2, BandCol::Band));
    assert_eq!(s.range, None, "closed");
    assert_eq!(
        names(&s)[2..],
        [
            "31.5 Hz band LZeq 60 min",
            "40 Hz band LZeq 60 min",
            "50 Hz band LZeq 60 min",
            "63 Hz band LZeq 60 min"
        ]
    );
    // Another length: every band anew.
    s.open_range(at(0, BandCol::Band));
    s.cycle(BandFocus::Range(RangeCol::Length), -5);
    s.cycle(BandFocus::Range(RangeCol::To), -9);
    s.add_range().expect("room");
    assert_eq!(
        names(&s)[6..],
        ["20 Hz band LZeq 1 min", "25 Hz band LZeq 1 min"]
    );
    s.config().expect("valid");
    s.open_range(meter());
    assert_eq!(s.close_range(), at(0, BandCol::Band));
    assert_eq!(s.range, None);
}

#[test]
fn a_transfer_and_cli_settings_are_kept() {
    let measured = ac2_proto::samples::band_leq_config();
    let s = BandSection::new(Some(&measured));
    assert_eq!(s.meter, BandMeter::On);
    let c = s.config().expect("valid").expect("on");
    assert_eq!(c, measured);
    assert_eq!(s.rows[11].name(), "1000 Hz band LAeq 15 min");
    assert_eq!(s.transfer_bands().len(), 12);
    assert!(
        s.transfer_text()
            .starts_with("transfer from flat 4 bedroom, 20–200 Hz, 1000 Hz: "),
        "{}",
        s.transfer_text()
    );
    let mut s = BandSection::new(Some(&measured));
    s.cycle(meter(), 1);
    assert_eq!(s.meter, BandMeter::Preset(BandLeqPreset::Finland545Lf));
    let c = s.config().expect("valid").expect("on");
    assert_eq!(c.transfer, measured.transfer, "a preset keeps the transfer");
    assert_eq!(c.correction, measured.correction);
    s.cycle(meter(), -5);
    assert_eq!(s.config(), Ok(None));
}

/// The predicted window's row: off until turned on, then its length and its day and night
/// limits; a preset fills it, an edit of it makes the settings the operator's, and every
/// refusal names it.
#[test]
fn the_predicted_window_is_set_on_its_row() {
    use ac2_proto::model::PredictedWindow;
    let p = BandFocus::Predicted;
    let mut s = BandSection::new(None);
    s.cycle(p(PredictedCol::On), 1);
    assert_eq!(
        s.predicted_text(PredictedCol::On),
        "—",
        "off with the meter"
    );
    assert!(!s.has_predicted());
    s.add_window(meter()).expect("room");
    assert_eq!(s.predicted_text(PredictedCol::On), "off");
    assert_eq!(s.config().expect("valid").expect("on").predicted, None);
    s.cycle(p(PredictedCol::On), 1);
    assert_eq!(
        s.grid()[2],
        PredictedCol::ALL.map(BandFocus::Predicted).to_vec()
    );
    s.cycle(p(PredictedCol::Length), -2);
    assert_eq!(s.predicted_text(PredictedCol::Length), "LAeq 15 min");
    *s.text_mut(p(PredictedCol::Day)).expect("text") = "40".into();
    *s.text_mut(p(PredictedCol::Night)).expect("text") = "30.5 dB".into();
    *s.text_mut(p(PredictedCol::Margin)).expect("text") = "2".into();
    let want = PredictedWindow {
        duration: Seconds(900.0),
        day: Some(DbSpl(40.0)),
        night: Some(DbSpl(30.5)),
        warn_margin: Db(2.0),
        cue: None,
    };
    let c = s.config().expect("valid").expect("on");
    assert_eq!(c.predicted, Some(want));
    // The same window opens as it was set.
    assert_eq!(
        BandSection::new(Some(&c)).config(),
        Ok(Some(c.clone())),
        "round trip"
    );
    for (col, text, why) in [
        (
            PredictedCol::Day,
            "quiet",
            "predicted LAeq day limit: \"quiet\"",
        ),
        (
            PredictedCol::Night,
            "-5",
            "predicted LAeq night limit: a limit is 0 … 150 dB SPL (empty for none)",
        ),
        (
            PredictedCol::Margin,
            "30",
            "predicted LAeq: the warn margin is 0 … 20 dB",
        ),
    ] {
        let mut s = s.clone();
        *s.text_mut(p(col)).expect("text") = text.into();
        let e = s.config().expect_err("refused");
        assert!(e.starts_with(why), "{e}");
    }
    // Off and on again: as it was set.
    s.cycle(p(PredictedCol::On), -1);
    assert_eq!(s.config().expect("valid").expect("on").predicted, None);
    s.cycle(p(PredictedCol::On), 1);
    assert_eq!(s.config(), Ok(Some(c)));
    // A preset sets its own; an edit of it makes the settings the operator's.
    s.cycle(meter(), 1);
    assert_eq!(s.meter, BandMeter::Preset(BandLeqPreset::Finland545Lf));
    assert_eq!(
        PredictedCol::ALL.map(|c| s.predicted_text(c)),
        ["on", "LAeq 60 min", "", "25", "3"].map(String::from)
    );
    s.text_mut(p(PredictedCol::Night)).expect("text").push('0');
    assert_eq!(s.meter, BandMeter::On);
}
