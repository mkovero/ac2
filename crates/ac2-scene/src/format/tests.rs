use super::*;

#[test]
fn bin_widths_read_as_their_bins() {
    // The stages' bins at 48 kHz: the deepest (standard and long LF window), and the
    // shallower ones above each crossover.
    assert_eq!(bin_width(48_000.0 / 196_608.0), "0.24 Hz");
    assert_eq!(bin_width(48_000.0 / 98_304.0), "0.49 Hz");
    assert_eq!(bin_width(48_000.0 / 49_152.0), "1 Hz");
    assert_eq!(bin_width(12_000.0 / 4096.0), "2.9 Hz");
    assert_eq!(bin_width(24_000.0 / 4096.0), "5.9 Hz");
    assert_eq!(bin_width(48_000.0 / 4096.0), "12 Hz");
    assert_eq!(bin_width(f64::NAN), NO_VALUE);
}

#[test]
fn transfer_resolutions() {
    use ac2_proto::model::{Resolution, TransferResolution};
    let said: Vec<String> = TransferResolution::ALL
        .into_iter()
        .map(transfer_resolution)
        .collect();
    assert_eq!(
        said,
        ["1/12 oct", "1/24 oct", "1/48 oct", "1/96 oct", "bins"]
    );
    assert_eq!(
        transfer_resolution(Resolution::NinetySixth.into()),
        resolution(Resolution::NinetySixth)
    );
}

#[test]
fn fft_readouts() {
    assert_eq!(fft_len(65_536), "65536 pt");
    use ac2_proto::model::SpecResolution;
    assert_eq!(
        spec_resolution(SpecResolution::Fixed { fft_len: 4096 }),
        "4096 pt"
    );
    assert_eq!(spec_resolution(SpecResolution::MULTI), "multi-res 1/48 oct");
    // 48 kHz, 256-sample periods: a 65 536-point window steps by the 768-sample frame
    // multiple at or past n/8; a 1024-point one shows a spectrum every frame.
    assert_eq!(
        fft_resolution(65_536, 48_000, 256),
        "0.73 Hz bins · 1365 ms window · 5.7 updates/s"
    );
    assert_eq!(
        fft_resolution(1024, 48_000, 256),
        "46.9 Hz bins · 21.3 ms window · 62 updates/s, 30 rows/s"
    );
    assert_eq!(
        fft_resolution(16_384, 48_000, 256),
        "2.93 Hz bins · 341 ms window · 21 updates/s"
    );
    assert_eq!(fft_resolution(4096, 0, 256), "—");
}

#[test]
fn ir_readouts() {
    assert_eq!(amplitude_readout(0.5), "+0.500 FS");
    assert_eq!(amplitude_readout(-0.012_34), "−0.0123 FS");
    assert_eq!(amplitude_readout(12.345), "+12.3 FS");
    assert_eq!(amplitude_readout(0.0), "0 FS");
    assert_eq!(amplitude_readout(f64::NAN), "—");
    // 48 kHz: 0.0208 ms a sample, two decimals; 0.1 ms, one; 1 ms, none.
    assert_eq!(ir_time(1.25, 1.0 / 48.0), "1.25 ms");
    assert_eq!(ir_time(-0.229, 1.0 / 48.0), "−0.23 ms");
    assert_eq!(ir_time(1.26, 0.1), "1.3 ms");
    assert_eq!(ir_time(120.4, 1.0), "120 ms");
    assert_eq!(ir_time(1.25, 0.0), "1.250 ms");
}

#[test]
fn minus_and_zero() {
    assert_eq!(fixed(-3.25, 1), "−3.2");
    assert_eq!(fixed(-0.04, 1), "0.0");
    assert_eq!(signed(0.04, 1), "0.0");
    assert_eq!(signed(3.0, 1), "+3.0");
    assert_eq!(signed(-3.0, 1), "−3.0");
    assert_eq!(fixed(f64::NAN, 1), "—");
    assert_eq!(signed(f64::INFINITY, 1), "—");
}

#[test]
fn a_trace_says_its_delay_as_a_measurement_does() {
    assert_eq!(trace_delay(0.0), None);
    assert_eq!(
        trace_delay(0.000_3).as_deref(),
        Some("delay +0.30 ms from arrival")
    );
    // One sample at 48 kHz still reads as a delay.
    assert_eq!(
        trace_delay(1.0 / 48_000.0).as_deref(),
        Some("delay +0.021 ms from arrival")
    );
    assert_eq!(
        trace_delay(-0.000_126).as_deref(),
        Some("delay −0.126 ms from arrival")
    );
    assert_eq!(
        trace_delay_toast("1083 94cm", 0.000_1, 0.000_3),
        "1083 94cm: delay +0.1 ms → +0.30 ms from arrival"
    );
    assert_eq!(
        trace_delay_toast("1083 94cm", -0.000_1, 0.0),
        "1083 94cm: delay −0.1 ms → at arrival"
    );
}

#[test]
fn a_measurement_has_one_delay_and_its_offset_from_the_arrival() {
    assert_eq!(arrival_offset(0.000_02), "+0.02 ms");
    assert_eq!(arrival_offset(-0.000_002), "−0.002 ms");
    assert_eq!(from_arrival(0.0), None);
    // A float residue of the arithmetic is no offset.
    assert_eq!(from_arrival(1e-12), None);
    assert_eq!(from_arrival(-1e-12), None);
    assert_eq!(from_arrival(f64::NAN), None);
    assert_eq!(
        from_arrival(0.000_02).as_deref(),
        Some("+0.02 ms from arrival")
    );
    // A tenth of a sample at 96 kHz still shows.
    assert_eq!(
        from_arrival(0.1 / 96_000.0).as_deref(),
        Some("+0.001 ms from arrival")
    );
    assert_eq!(
        meas_delay(0.000_94, 0.000_02),
        "delay 0.94 ms (+0.02 ms from arrival)"
    );
    assert_eq!(
        meas_delay(0.012_5, -0.001),
        "delay 12.50 ms (−1.00 ms from arrival)"
    );
    assert_eq!(meas_delay(0.000_94, 0.0), "delay 0.94 ms");
    assert_eq!(
        delay_step_toast("TF 2", DelayStep::Seconds(0.000_1), 0.000_94, 0.000_02),
        "TF 2: delay +0.1 ms → 0.94 ms (+0.02 ms from arrival)"
    );
    assert_eq!(
        delay_step_toast("TF 2", DelayStep::Samples(-1.0), 0.012_5, 0.0),
        "TF 2: delay −1 sample → 12.50 ms"
    );
    assert_eq!(
        delay_step_toast(
            "TF 2",
            DelayStep::Samples(0.1),
            0.0125 + 0.1 / 48_000.0,
            0.1 / 48_000.0
        ),
        "TF 2: delay +0.1 sample → 12.502 ms (+0.002 ms from arrival)"
    );
    assert_eq!(
        typed_delay_toast("TF 2", 0.000_94, 0.000_02),
        "TF 2: delay 0.94 ms (+0.02 ms from arrival)"
    );
    assert_eq!(
        typed_delay_toast("TF 2", 0.012_5, -0.001),
        "TF 2: delay 12.50 ms (−1.00 ms from arrival)"
    );
    assert_eq!(
        typed_delay_toast("TF 2", 0.000_94, 1e-12),
        "TF 2: delay 0.94 ms"
    );
}

#[test]
fn delay_steps_and_readout() {
    assert_eq!(sample_step(1.0), "+1 sample");
    assert_eq!(sample_step(-1.0), "−1 sample");
    assert_eq!(sample_step(0.1), "+0.1 sample");
    assert_eq!(sample_step(-0.1), "−0.1 sample");
    assert_eq!(sample_step(2.0), "+2 samples");
    assert_eq!(sample_step(-0.25), "−0.25 sample");
    assert_eq!(sample_step(f64::NAN), "—");
    assert_eq!(delay(0.012_502_083), "12.502 ms");
    assert_eq!(delay(0.0125), "12.50 ms");
    assert_eq!(delay(-0.000_002_083), "−0.002 ms");
    assert_eq!(delay(0.0), "0.00 ms");
    assert_eq!(delay_entry_ms(0.0125), "12.5");
    assert_eq!(delay_entry_ms(600.1 / 48_000.0), "12.50208");
    assert_eq!(delay_entry_ms(0.0), "0");
}

#[test]
fn freq_ticks() {
    let got: Vec<String> = [
        20.0, 31.5, 50.0, 100.0, 500.0, 1000.0, 1050.0, 2000.0, 12500.0, 20000.0, 999.0, 1001.0,
    ]
    .iter()
    .map(|&f| freq_tick(f))
    .collect();
    assert_eq!(
        got,
        [
            "20", "31.5", "50", "100", "500", "1k", "1.05k", "2k", "12.5k", "20k", "999", "1.001k"
        ]
    );
}

#[test]
fn freq_readouts() {
    let cases = [
        (5.0, "5.00 Hz"),
        (20.0, "20.0 Hz"),
        (63.0957, "63.1 Hz"),
        (125.0, "125 Hz"),
        (999.6, "1.00 kHz"),
        (1000.0, "1.00 kHz"),
        (1059.25, "1.06 kHz"),
        (12_500.0, "12.5 kHz"),
        (20_000.0, "20.0 kHz"),
        (0.0, "—"),
    ];
    for (f, want) in cases {
        assert_eq!(freq_readout(f), want, "{f}");
    }
}

#[test]
fn readouts() {
    assert_eq!(db_readout(-3.249), "−3.2 dB");
    assert_eq!(db_readout(0.0), "0.0 dB");
    assert_eq!(db_readout(f64::NAN), "—");
    // A measured ratio has a floor: no digits at or under it, and none invented for a gap.
    assert_eq!(ratio_readout(-3.249), "−3.2 dB");
    assert_eq!(ratio_readout(-199.9), "−199.9 dB");
    assert_eq!(ratio_readout(-200.0), "< −200.0 dB");
    assert_eq!(ratio_readout(-312.4), "< −200.0 dB");
    assert_eq!(ratio_readout(f64::NAN), "—");
    assert_eq!(ratio_readout(f64::NEG_INFINITY), "—");
    assert_eq!(phase_readout(44.6), "+45°");
    assert_eq!(phase_readout(-170.2), "−170°");
    assert_eq!(phase_readout(-0.4), "0°");
    assert_eq!(coherence_readout(0.934), "0.93");
    assert_eq!(ms(0.012_345, 2), "12.35 ms");
    assert_eq!(ms(-0.0015, 2), "−1.50 ms");
    assert_eq!(level(94.04), "94.0");
    assert_eq!(celsius(20.0), "20 °C");
    assert_eq!(celsius(22.5), "22.5 °C");
    assert_eq!(celsius(-5.0), "−5 °C");
}

/// The text stays the same up to the predicted change and differs just after it, over
/// every format band.
#[test]
fn age_changes_when_predicted() {
    let mut s = 0.0;
    while s < 3.0 * 86_400.0 {
        let d = age_changes_in(s);
        assert!(d > 0.0, "{s}");
        assert_eq!(age(s + d - 1e-6), age(s), "{s} + {d}");
        assert_ne!(age(s + d + 1e-6), age(s), "{s} + {d}");
        s += if s < 70.0 { 0.037 } else { 97.3 };
    }
    assert_eq!(age_changes_in(f64::INFINITY), f64::INFINITY);
    assert_eq!(age_step(4.0), 0.1);
    assert_eq!(age_step(30.0), 1.0);
    assert_eq!(age_step(600.0), 60.0);
    assert!((age_changes_in(-0.5) - 0.5).abs() < 1e-12);
}

#[test]
fn ages() {
    let cases = [
        (0.0, "0.0 s"),
        (1.04, "1.0 s"),
        (9.94, "9.9 s"),
        (9.96, "10 s"),
        (59.4, "59 s"),
        (61.0, "1 min"),
        (3599.0, "59 min"),
        (7300.0, "2 h"),
        (200_000.0, "2 d"),
        (-1.0, "—"),
    ];
    for (s, want) in cases {
        assert_eq!(age(s), want, "{s}");
    }
    assert_eq!(ago(30.0), "just now");
    assert_eq!(ago(300.0), "5 min ago");
    assert_eq!(ago(3.0 * 3600.0 + 59.0), "3 h ago");
    assert_eq!(ago(2.5 * 86_400.0), "2 d ago");
    assert_eq!(duration(12.0), "12.0 s");
    assert_eq!(duration(83.9), "1 min 23 s");
    assert_eq!(duration(2.0 * 3600.0 + 5.0 * 60.0 + 30.0), "2 h 05 min");
}

#[test]
fn small_times() {
    assert_eq!(small_time(0.0), "0.0 µs");
    assert_eq!(small_time(0.4e-6), "0.4 µs");
    assert_eq!(small_time(9.94e-6), "9.9 µs");
    assert_eq!(small_time(9.96e-6), "10 µs");
    assert_eq!(small_time(104e-6), "104 µs");
    assert_eq!(small_time(-104e-6), "104 µs");
    assert_eq!(small_time(999.4e-6), "999 µs");
    assert_eq!(small_time(999.6e-6), "1.0 ms");
    assert_eq!(small_time(1.2e-3), "1.2 ms");
    assert_eq!(small_time(999.94e-3), "999.9 ms");
    assert_eq!(small_time(999.96e-3), "1.0 s");
    assert_eq!(small_time(2.5), "2.5 s");
    assert_eq!(small_time(f64::NAN), NO_VALUE);
    assert_eq!(small_time(f64::NEG_INFINITY), NO_VALUE);
}
