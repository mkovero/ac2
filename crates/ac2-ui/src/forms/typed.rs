//! Values as a text field holds them, typed back in: every digit the value has, so a dialog
//! that shows what a measurement was made with makes the same again. A minus is ASCII.

use ac2_proto::units::{Dbfs, Hz, Seconds};
use ac2_scene::unit_text::{Freq, LevelDbfs, Time, UnitText, in_field};

/// `v` with the decimals it has, at least `least` and at most six (below that is the
/// rounding of a value computed from its text). Empty for one that is no number.
fn digits(v: f64, least: usize) -> String {
    if !v.is_finite() {
        return String::new();
    }
    let mut s = format!("{v:.6}");
    let point = s.len() - 6;
    while s.len() > point + least && s.ends_with('0') {
        s.pop();
    }
    if s.ends_with('.') {
        s.pop();
    }
    s
}

/// `text` when it reads back as `v`, else every digit of `v` with its `unit`: a value finer
/// than the text is not changed by an edit of something else.
fn exact<T: UnitText>(text: String, v: f64, unit: &str, read: impl Fn(T) -> f64) -> String {
    let same = |r: T| read(r) == v;
    if !v.is_finite() || in_field(&text, unit.trim()).is_ok_and(same) {
        text
    } else {
        format!("{v}{unit}")
    }
}

/// `-40.0`, `-12.35`. A level converted from another unit is off its text by the rounding of
/// the conversion: the text is what it is.
pub(super) fn level(l: Dbfs) -> String {
    let text = digits(l.0, 1);
    let same = |r: LevelDbfs| (r.0.0 - l.0).abs() < 1e-9;
    if !l.0.is_finite() || in_field(&text, "dbfs").is_ok_and(same) {
        text
    } else {
        l.0.to_string()
    }
}

/// `-40.0, -30.0`.
pub(super) fn levels(l: &[Dbfs]) -> String {
    l.iter().map(|l| level(*l)).collect::<Vec<_>>().join(", ")
}

/// `997.5 Hz`, `1 kHz`, `19.997 kHz`.
pub(super) fn freq(f: Hz) -> String {
    let text = if f.0 < 1e3 {
        format!("{} Hz", digits(f.0, 0))
    } else {
        format!("{} kHz", digits(f.0 / 1e3, 0))
    };
    exact(text, f.0, " Hz", |r: Freq| r.0.0)
}

/// `100, 997.5`: hertz, comma-separated.
pub(super) fn hertz(f: &[Hz]) -> String {
    f.iter()
        .map(|f| {
            let text = digits(f.0, 0);
            if text.parse() == Ok(f.0) || !f.0.is_finite() {
                text
            } else {
                f.0.to_string()
            }
        })
        .collect::<Vec<_>>()
        .join(", ")
}

/// `1.5ms`, `30s`.
pub(super) fn time(t: Seconds) -> String {
    let text = if t.0 < 1.0 {
        format!("{}ms", digits(t.0 * 1e3, 0))
    } else {
        format!("{}s", digits(t.0, 0))
    };
    exact(text, t.0, "s", |r: Time| r.0.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What a field shows reads back as the value it was.
    #[test]
    fn a_value_reads_back_as_itself() {
        for (v, text) in [(-40.0, "-40.0"), (-12.35, "-12.35"), (0.0, "0.0")] {
            assert_eq!(level(Dbfs(v)), text);
            assert_eq!(in_field::<LevelDbfs>(text, "dbfs").expect("level").0.0, v);
        }
        for (v, text) in [
            (997.5, "997.5 Hz"),
            (20.0, "20 Hz"),
            (1000.0, "1 kHz"),
            (19_997.0, "19.997 kHz"),
        ] {
            assert_eq!(freq(Hz(v)), text);
            let read = in_field::<Freq>(text, "hz").expect("freq").0.0;
            assert!((read - v).abs() < 1e-6, "{read}");
        }
        assert_eq!(hertz(&[Hz(100.0), Hz(997.5)]), "100, 997.5");
        for (v, text) in [
            (0.0015, "1.5ms"),
            (0.0007, "0.7ms"),
            (0.3, "300ms"),
            (2.5, "2.5s"),
            (30.0, "30s"),
        ] {
            assert_eq!(time(Seconds(v)), text);
            let read = in_field::<Time>(text, "s").expect("time").0.0;
            assert!((read - v).abs() < 1e-9, "{read}");
        }
    }

    /// One finer than that is shown with every digit it has, and one that is only a rounding
    /// off its text as the text.
    #[test]
    fn a_fine_value_keeps_its_digits() {
        assert_eq!(freq(Hz(1234.5678)), "1234.5678 Hz");
        assert_eq!(hertz(&[Hz(997.123_456_78)]), "997.12345678");
        assert_eq!(time(Seconds(1.234_567_89)), "1.23456789s");
        assert_eq!(level(Dbfs(-40.123_456_7)), "-40.1234567");
        assert_eq!(level(Dbfs(-17.8 + 4e-15)), "-17.8");
        for v in [1234.5, 1001.1, 4321.7, 12_345.6, 0.1 + 0.2] {
            let read = in_field::<Freq>(&freq(Hz(v)), "hz").expect("freq").0.0;
            assert_eq!(read, v, "{}", freq(Hz(v)));
            let read = in_field::<Time>(&time(Seconds(v / 1e4)), "s").expect("time");
            assert_eq!(read.0.0, v / 1e4, "{}", time(Seconds(v / 1e4)));
        }
    }
}
