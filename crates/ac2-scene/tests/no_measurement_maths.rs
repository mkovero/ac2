//! The scene layer words and places values; it works none out. ac2-core calculates and ac2d
//! runs it, so that every client reads one value. Linking ac2-core is caught by the app's
//! `no_dsp` test; this one reads the source for maths written here by hand.
//!
//! It looks for the forms such maths takes: a power or amplitude turned to or from dB, a
//! phase turned by 360°, a column compared with its neighbours, the highest or lowest of a
//! run of values, and functions named after a statistic. Each place that has one is listed in
//! [`ALLOWED`] with what it is, and the number found must be the number listed: a new one
//! fails, and so does one that went without its entry going too.
//!
//! What it cannot see: maths in another form (an average summed by hand in a loop, a
//! constant folded into a factor), a wrong use of a value the daemon sent, and a change
//! inside a place already listed. It is a tripwire for the usual ways in, not a proof.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Form {
    /// `10·log10`, `20·log10`, `10^(x/10)`, `10^(x/20)`.
    Decibel,
    /// Phase wrapped, unwrapped or rotated: 360 as a factor, a term or a modulus.
    Turn,
    /// A column read with the one before or after it: local extremes, slopes, vertices.
    Neighbour,
    /// The highest or lowest of a run of values (not of widths or pixels).
    Extreme,
    /// A function named after a statistic or a search of a curve.
    Named,
}
use Form::*;

/// The words in the name of a function that computes one of these.
const NAMES: [&str; 15] = [
    "average",
    "averages",
    "extremes",
    "interpolate",
    "interpolated",
    "mean",
    "means",
    "median",
    "peaks",
    "prominence",
    "quantile",
    "quantiles",
    "unwrap",
    "unwrapped",
    "vertex",
];
/// Endings that say a function of such a name returns words.
const WORDS: [&str; 3] = ["_text", "_name", "_table"];

/// Where a form stands today, how often, and what it is there.
const ALLOWED: &[(&str, Form, usize, &str)] = &[
    // What the axes, the level range and the layout are made from.
    (
        "align.rs",
        Extreme,
        1,
        "the level range that frames the curves",
    ),
    (
        "band_leq/draw.rs",
        Extreme,
        2,
        "the level range that frames the bars",
    ),
    (
        "distortion.rs",
        Extreme,
        2,
        "the level ranges that frame the curves",
    ),
    (
        "distortion/level_steps.rs",
        Extreme,
        2,
        "the level range that frames the curves",
    ),
    (
        "dynamics/plots.rs",
        Extreme,
        2,
        "the time range that frames the runs",
    ),
    (
        "leq/columns.rs",
        Extreme,
        3,
        "the level range that frames the history",
    ),
    (
        "leq/history.rs",
        Extreme,
        1,
        "how much history the longest window needs",
    ),
    (
        "spectrograph_3d/camera.rs",
        Extreme,
        1,
        "the camera's distance",
    ),
    (
        "spectrograph_3d/pick.rs",
        Extreme,
        1,
        "the camera's depth range",
    ),
    (
        "view.rs",
        Extreme,
        1,
        "the level range that frames the curves",
    ),
    (
        "view/follow.rs",
        Extreme,
        3,
        "the level range that follows the signal",
    ),
    (
        "view/follow.rs",
        Named,
        3,
        "the level range that follows the signal",
    ),
    ("walk/controls.rs", Extreme, 1, "the widest button"),
    (
        "walk/plan_view.rs",
        Neighbour,
        1,
        "a colour between two stops",
    ),
    (
        "distortion.rs",
        Neighbour,
        2,
        "a bar's edges halfway to its neighbours",
    ),
    // Display edits of a curve, and its values in another unit.
    (
        "trace.rs",
        Turn,
        1,
        "the wrap of a phase the display rotated",
    ),
    (
        "trace/display.rs",
        Turn,
        2,
        "the daemon's turns laid on, the delay steps' rotation",
    ),
    ("tf/bins.rs", Turn, 1, "the delay steps' rotation"),
    (
        "readout.rs",
        Turn,
        1,
        "the difference of two phases, wrapped",
    ),
    ("between_rigs.rs", Turn, 1, "a time as degrees at 10 kHz"),
    ("cal.rs", Decibel, 1, "a sensitivity in dBV/Pa"),
    ("unit_text.rs", Decibel, 1, "a typed sensitivity in dBV/Pa"),
    (
        "distortion/reading.rs",
        Decibel,
        2,
        "a ratio in per cent, and back",
    ),
    (
        "gonio.rs",
        Decibel,
        1,
        "the log radius of the goniometer's picture",
    ),
    (
        "room/sim_marks.rs",
        Decibel,
        1,
        "a simulated reflection re the direct sound",
    ),
    // What the daemon sent, picked out or put side by side in words.
    (
        "across.rs",
        Extreme,
        1,
        "the smallest margin of those listed",
    ),
    ("align.rs", Neighbour, 1, "the ends of a range of columns"),
    (
        "dynamics.rs",
        Neighbour,
        1,
        "whether the step before moved too",
    ),
    ("plate/stack.rs", Named, 1, "places the peak list's plate"),
    (
        "spectrum/draw.rs",
        Named,
        1,
        "draws the marks the daemon chose",
    ),
    (
        "tf/extremes.rs",
        Named,
        1,
        "draws the marks the daemon chose",
    ),
    (
        "distortion/peaks.rs",
        Named,
        1,
        "draws the marks the daemon chose",
    ),
    (
        "stitch.rs",
        Neighbour,
        1,
        "names the windows on both sides of a seam",
    ),
    ("unit_text/input.rs", Neighbour, 4, "words of a typed line"),
    (
        "room/walk.rs",
        Named,
        1,
        "a cell of the mean the daemon sent",
    ),
    // Follows the pointer, the zoom or the shown span, so each view has its own.
    (
        "cursor_jump.rs",
        Neighbour,
        1,
        "the next peak in view from the cursor",
    ),
    (
        "cursor_jump.rs",
        Named,
        1,
        "the next peak in view from the cursor",
    ),
    (
        "spectrum/peaks.rs",
        Neighbour,
        5,
        "arrivals among the samples shown",
    ),
    (
        "spectrum/peaks.rs",
        Named,
        2,
        "arrivals among the samples shown",
    ),
    ("spectrum/line.rs", Named, 1, "a point of the drawn line"),
    (
        "spectrograph.rs",
        Decibel,
        2,
        "columns that share a row of pixels",
    ),
    (
        "spectrograph.rs",
        Extreme,
        2,
        "columns that share a row of pixels",
    ),
    // Measurement values still worked out here: to move to the daemon.
    ("ir.rs", Decibel, 1, "the impulse response re its peak"),
    ("ir.rs", Extreme, 1, "the impulse response's peak"),
    (
        "distortion/reading.rs",
        Extreme,
        1,
        "the bound over a run's samples",
    ),
    (
        "dynamics.rs",
        Extreme,
        2,
        "the largest difference between runs",
    ),
    ("dynamics.rs", Named, 1, "the median over a run's steps"),
];

fn sources(dir: &Path, out: &mut Vec<PathBuf>) {
    for e in std::fs::read_dir(dir).expect("the source folder") {
        let p = e.expect("an entry").path();
        let name = p.file_name().and_then(|n| n.to_str()).unwrap_or_default();
        if p.is_dir() {
            if name != "tests" {
                sources(&p, out);
            }
        } else if name.ends_with(".rs") && !name.contains("tests") {
            out.push(p);
        }
    }
}

/// `text` without comments and without the test module at its end.
fn code(text: &str) -> String {
    let mut out = String::new();
    let mut lines = text.lines().peekable();
    while let Some(l) = lines.next() {
        let next = lines.peek().map_or("", |n| n.trim_start());
        if l.trim() == "#[cfg(test)]" && next.contains("mod ") && next.ends_with('{') {
            break;
        }
        out.push_str(l.split("//").next().unwrap_or_default());
        out.push('\n');
    }
    out
}

/// Whether `s` has `[name-1]`, `[name+1]` or `.get(name+1)`.
fn reads_a_neighbour(s: &str) -> bool {
    s.contains(".windows(3)")
        || ["-1]", "+1]", "+1)"].iter().any(|end| {
            s.match_indices(end).any(|(at, _)| {
                let head = s[..at].trim_end_matches(|c: char| c.is_alphanumeric() || c == '_');
                let open = if end.ends_with(']') { "[" } else { ".get(" };
                head.len() < at && head.ends_with(open)
            })
        })
}

fn forms(text: &str) -> Vec<Form> {
    let code = code(text);
    let mut out = Vec::new();
    for st in code.split([';', '{', '}']) {
        let s: String = st.split_whitespace().collect();
        let has = |any: &[&str]| any.iter().any(|a| s.contains(a));
        // A factor of ten or twenty, not the end of a longer number.
        let factor = ["10.0*", "20.0*"].iter().any(|f| {
            s.match_indices(f)
                .any(|(i, _)| !s[..i].ends_with(|c: char| c.is_ascii_digit() || c == '.'))
        });
        if (s.contains(".log10()") && factor)
            || (has(&[
                "10f64.powf(",
                "10f32.powf(",
                "10_f64.powf(",
                "10.0_f64.powf(",
            ]) && has(&["/10.0", "/20.0"]))
        {
            out.push(Decibel);
        }
        if has(&["rem_euclid(360", "360.0*", "*360.0", "+360.0", "-360.0"]) {
            out.push(Turn);
        }
        if reads_a_neighbour(&s) {
            out.push(Neighbour);
        }
        if has(&["f64::max)", "f64::min)", "f32::max)", "f32::min)"])
            && !has(&["width", "rect", "measure(", "to_px"])
        {
            out.push(Extreme);
        }
        if let Some((_, name)) = st.rsplit_once("fn ") {
            let name: String = name
                .chars()
                .take_while(|c| c.is_alphanumeric() || *c == '_')
                .collect();
            if name.split('_').any(|w| NAMES.contains(&w))
                && !WORDS.iter().any(|w| name.ends_with(w))
            {
                out.push(Named);
            }
        }
    }
    out
}

#[test]
fn the_scene_works_out_no_measurement_values() {
    let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut files = Vec::new();
    sources(&src, &mut files);
    assert!(files.len() > 100, "{} files read", files.len());
    let mut found: BTreeMap<(String, Form), usize> = BTreeMap::new();
    for p in files {
        let name = p.strip_prefix(&src).expect("under src");
        let name = name.to_string_lossy().replace('\\', "/");
        for form in forms(&std::fs::read_to_string(&p).expect("a source file")) {
            *found.entry((name.clone(), form)).or_default() += 1;
        }
    }
    let mut wrong = Vec::new();
    for (file, form, n, what) in ALLOWED {
        let has = found.remove(&((*file).to_owned(), *form)).unwrap_or(0);
        if has != *n {
            wrong.push(format!("{file}: {form:?} {has} times, listed {n} ({what})"));
        }
    }
    wrong.extend(
        found
            .iter()
            .map(|((file, form), n)| format!("{file}: {form:?} {n} times, not listed")),
    );
    assert!(
        wrong.is_empty(),
        "measurement maths belongs in ac2-core, run by ac2d. If this is not that, list it in \
         ALLOWED with what it is:\n{}",
        wrong.join("\n")
    );
}

/// The forms are seen in code as it is written, over several lines and with other names, and
/// layout, comments and tests are not taken for them.
#[test]
fn the_forms_are_recognised() {
    let peak_finder = "for i in 1..n {\n    if v[i] > v[i - 1]\n        && v[i] > v[i + 1] {}\n}";
    assert_eq!(forms(peak_finder), [Neighbour]);
    let unwrap = "fn go() { let mut acc = 0.0; if d > 180.0 { acc -= 360.0 * k; } }";
    assert_eq!(forms(unwrap), [Turn]);
    let rms = "let l = 10.0\n    * (sum / n as f64)\n        .log10();";
    assert_eq!(forms(rms), [Decibel]);
    assert_eq!(forms("let p = 10f64.powf(l / 10.0);"), [Decibel]);
    assert_eq!(
        forms("let m = v.iter().fold(f64::NAN, f64::max);"),
        [Extreme]
    );
    assert_eq!(forms("fn curve_median(v: &[f64]) -> f64 {"), [Named]);
    for layout in [
        "let w = rows.iter().map(|r| text_width(r)).fold(0.0, f32::max);",
        "let d = (-v.log10()).floor();",
        "let x = 110.0 * v.log10();",
        "fn average_text(n: u32) -> String {",
        "fn op_meaning(o: Op) -> &str {",
        "// 10.0 * p.log10()",
        "#[cfg(test)]\nmod tests {\n    let x = v[i - 1];\n}",
    ] {
        assert_eq!(forms(layout), [], "{layout}");
    }
}
