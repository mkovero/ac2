use super::*;
use ac2_proto::units::Seconds;

fn t(s: u64) -> WallNs {
    WallNs(1_790_000_000 * NS + s * NS)
}

fn step() -> TransferStep {
    TransferStep::new(
        vec![
            (MeasId(1), "FOH SPL".into()),
            (MeasId(2), "Flat 4 SPL".into()),
        ],
        "receiving room",
        (0..ac2_proto::model::LF_BAND_COUNT).collect(),
        None,
    )
    .expect("a meter")
}

#[test]
fn spans_mark_in_order_and_name_their_sources() {
    let mut s = step();
    assert!(s.next_step().starts_with("Play a steady test signal"));
    assert_eq!(s.toggle(t(0)), Ok(None));
    assert!(s.next_step().starts_with("Marking the FOH span"));
    assert!(s.toggle(t(0)).is_err(), "less than a second");
    let a = s.toggle(t(60)).expect("stops").expect("an ask");
    assert_eq!(
        a,
        Ask {
            meas: MeasId(1),
            from: t(0),
            until: t(60)
        }
    );
    assert_eq!(s.at, StepRow::Span(SpanRole::Place), "on to the place");
    assert!(s.next_step().starts_with("Move the mic to receiving room"));
    // The place named: every line says it.
    s.move_focus(-1);
    s.move_focus(-1);
    assert_eq!(s.at, StepRow::Place);
    s.type_text("x");
    assert_eq!(s.place, "receiving roomx");
    s.place.clear();
    s.type_text("flat 4");
    s.move_focus(1);
    s.move_focus(1);
    assert_eq!(s.at, StepRow::Span(SpanRole::Place));
    assert!(s.next_step().starts_with("Move the mic to flat 4 and"));
    // The place from the last two minutes; Enter still wants the place first.
    assert_eq!(
        s.sources(),
        Err("mark the flat 4 span first (same test signal and level, mic in flat 4)".into())
    );
    let b = s.last_minutes(2, t(300)).expect("marked").expect("an ask");
    assert_eq!((b.from, b.until), (t(180), t(300)));
    assert_eq!(s.at, StepRow::Span(SpanRole::Background));
    let (foh, at_place, background) = s.sources().expect("sources");
    assert_eq!(
        foh,
        BandLevelSource::Log {
            meas: MeasId(1),
            from: t(0),
            until: t(60)
        }
    );
    assert!(matches!(at_place, BandLevelSource::Log { from, .. } if from == t(180)));
    assert_eq!(background, None);
    // The background on the second meter.
    s.step(1);
    assert_eq!(s.span(SpanRole::Background).meter, "Flat 4 SPL");
    s.toggle(t(400)).expect("starts");
    assert!(s.sources().is_err(), "still running");
    s.move_focus(-2);
    assert!(s.toggle(t(410)).is_err(), "one span at a time");
    s.step(1);
    assert!(s.error.is_some(), "FOH stays the meter's own");
    s.move_focus(2);
    let c = s.toggle(t(460)).expect("stops").expect("an ask");
    assert_eq!(c.meas, MeasId(2));
    assert!(s.sources().expect("sources").2.is_some());
    assert_eq!(
        s.next_step(),
        "Enter computes the band transfer and stores it in FOH SPL."
    );
    // An answer for the span as it is lands; one for an older span does not.
    let reply = |avg: u32| SplBandLog {
        meas: c.meas,
        from: c.from,
        until: c.until,
        step: None,
        average: BandLogAverage {
            seconds: avg,
            measured: Seconds(f64::from(avg)),
            uncalibrated: 0,
            levels: None,
        },
        rows: Vec::new(),
    };
    s.answered(c, Ok(reply(60)));
    assert_eq!(
        s.span(SpanRole::Background).average.map(|a| a.seconds),
        Some(60)
    );
    s.answered(Ask { until: t(999), ..c }, Ok(reply(1)));
    assert_eq!(
        s.span(SpanRole::Background).average.map(|a| a.seconds),
        Some(60)
    );
    s.answered(a, Err("gone".into()));
    assert_eq!(s.span(SpanRole::Foh).error.as_deref(), Some("gone"));
    s.move_focus(-2);
    s.clear();
    assert_eq!(s.span(SpanRole::Foh).state, SpanState::Unmarked);
    assert!(s.sources().is_err());
}

/// The attenuations typed instead of measured: → on the first row, a number per band, an
/// empty band left out, a refused one named by its band; the estimate opens again as typed.
#[test]
fn an_attenuation_is_typed_per_band() {
    use ac2_proto::units::Db;
    let mut s = step();
    s.move_focus(-9);
    assert_eq!(s.at, StepRow::Method);
    s.step(1);
    assert!(s.estimated);
    assert!(
        s.next_step()
            .starts_with("Type how much quieter receiving room is")
    );
    let e = s.estimate(t(0)).expect_err("nothing typed");
    assert!(e.starts_with("no attenuation typed"), "{e}");
    s.move_focus(2);
    assert_eq!(s.at, StepRow::Band(0));
    assert!(s.typing() && s.selected);
    s.type_text("2");
    s.type_text("0");
    s.move_focus(1);
    s.type_text("-3");
    let e = s.estimate(t(0)).expect_err("negative");
    assert!(
        e.starts_with("25 Hz: attenuation -3 dB; receiving room is not louder than FOH"),
        "{e}"
    );
    s.clear();
    // → a column over: seven bands up, selected: typing replaces.
    s.step(1);
    assert_eq!(s.at, StepRow::Band(1 + BANDS_DOWN));
    s.type_text("thick");
    let e = s.estimate(t(0)).expect_err("no number");
    assert!(e.starts_with("125 Hz: "), "{e}");
    s.focus_on(StepRow::Band(8));
    s.type_text("30.5 dB");
    let set = s.estimate(t(7)).expect("an estimate");
    assert_eq!(
        (set.origin, set.measured_at),
        (TransferOrigin::Estimated, t(7))
    );
    let of = |a| BandTransferBand::Unchecked { attenuation: Db(a) };
    assert_eq!(set.bands[0], of(20.0));
    assert_eq!(set.bands[1], BandTransferBand::Missing);
    assert_eq!(set.bands[8], of(30.5));

    let again = TransferStep::new(
        vec![(MeasId(1), "FOH SPL".into())],
        "flat 4",
        vec![0],
        Some(&set),
    )
    .expect("a meter");
    assert!(again.estimated);
    assert_eq!(
        again.at,
        StepRow::Method,
        "the T that opened it types nothing"
    );
    assert_eq!(
        (again.typed[0].as_str(), again.typed[8].as_str()),
        ("20", "30.5")
    );
    assert_eq!(again.typed[1], "");
}
