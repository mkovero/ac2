//! What a display column says of the generator's tone in it, over many frames: it is never
//! drawn more than 1 dB under what was measured, and a lone tone keeps its name.

use ac2_audio::BlockFlags;
use ac2_proto::model::{
    Resolution, SmoothingFraction, SpecAveraging, SpecLevel, SpecResolution, Window,
};
use ac2_proto::units::{MeasId, Rev};

use super::*;

const FS: u32 = 48_000;
const BLOCK: u32 = 256;
const WINDOWS: [Window; 3] = [Window::Hann, Window::BlackmanHarris4, Window::FlatTop];

/// Uniform in 0..1.
fn uniform(mut seed: u64) -> impl FnMut() -> f64 {
    move || {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        (seed >> 11) as f64 / (1u64 << 53) as f64
    }
}

/// White noise of RMS 1.
fn noise() -> impl FnMut() -> f64 {
    let mut uniform = uniform(0x0AC2_1222);
    move || (uniform() - 0.5) * 12f64.sqrt()
}

fn amp(dbfs: f64) -> f64 {
    10f64.powf(dbfs / 20.0)
}

fn sine(hz: f64, n: f64) -> f64 {
    (std::f64::consts::TAU * (hz * n / f64::from(FS)).fract()).sin()
}

const FIXED: SpecResolution = SpecResolution::Fixed { fft_len: 65_536 };

/// A tone of the sine in one displayed frame.
#[derive(Debug, Clone, Copy)]
struct Shown {
    order: u32,
    /// The frame does not say its column measured higher.
    named: bool,
    /// The level read for it; NaN where the sine is said not to be read.
    read: f64,
    /// Its column's unsmoothed level, found here from the bins and columns themselves.
    measured: f64,
    /// Its column as drawn.
    drawn: f64,
}

fn config(resolution: SpecResolution, window: Window) -> WireConfig {
    WireConfig {
        input: 0,
        resolution,
        window,
        averaging: SpecAveraging::Off,
        smoothing: None,
        level: SpecLevel::Tone,
        display: Default::default(),
    }
}

/// The display column of `hz`, and its measured level: the highest bin of one FFT; of a
/// multi-resolution spectrum the higher of its column and the longest FFT's bins in it.
/// `None` before that FFT's first spectrum and above the grid.
fn measured(s: &Spectrum, hz: f64) -> Option<(usize, f64)> {
    let finest = s.engine.finest().average()?;
    let (c, p) = match &s.engine {
        Engine::Fixed(e) => {
            let c = tones::bin_column(&e.edges, hz)?;
            let p = column_max(&e.power, &e.first_bin).nth(c).expect("a level");
            (c, p)
        }
        Engine::Multi(e) => {
            let c = tones::log_column(&e.grid, hz)?;
            let (lo, hi) = e.grid.edges(c);
            let longest = e.analyzer.longest();
            let bin = longest.config().fs / longest.config().n as f64;
            let mut p = e.power[c];
            for (k, (f, g)) in finest
                .folded()
                .iter()
                .zip(e.analyzer.longest_gain())
                .enumerate()
            {
                if (lo..hi).contains(&(k as f64 * bin)) {
                    p = p.max(f * g * longest.tone_power_factor());
                }
            }
            (c, p)
        }
    };
    Some((c, 10.0 * p.log10()))
}

/// Every tone of every frame of `seconds` of `signal` through a spectrum that reads a sine
/// at `hz` in it, each checked: drawn at its reading under its name or as measured without
/// it, never more than 1 dB under what was measured, live and captured.
fn frames(
    cfg: &WireConfig,
    hz: f64,
    seconds: f64,
    mut signal: impl FnMut(f64) -> f64,
) -> Vec<Shown> {
    let mut s = Spectrum::new(
        MeasId(1),
        cfg.clone(),
        FS,
        BLOCK,
        0,
        InputCal::none(),
        Rev(1),
    )
    .expect("spectrum");
    s.set_tone(ToneFeed::Sine(SineTone { hz, latency: 0 }));
    let capture_grid = capture_grid(cfg, FS);
    let mut out = Vec::new();
    let mut seen = s.generation;
    for b in 0..(seconds * f64::from(FS / BLOCK)) as u64 {
        let start = b * u64::from(BLOCK);
        let data = (start..start + u64::from(BLOCK))
            .map(|n| signal(n as f64) as f32)
            .collect();
        s.push(&Block::new(start, BLOCK, 1, BlockFlags::NONE, 1, data));
        if s.generation == seen || !s.fill_power() {
            continue;
        }
        seen = s.generation;
        let before: Vec<(usize, f64)> = (1..=HARMONIC_MAX_ORDER)
            .map(|k| hz * f64::from(k))
            .take_while(|f| *f < 0.49 * f64::from(FS))
            .map_while(|f| measured(&s, f))
            .collect();
        let Some(h) = s.harmonics() else { continue };
        let levels = s.live_levels(Some(&h));
        let capture = s.capture_levels();
        let kept = captured_tones(&s.meta(0, Some(h.clone()), None), cfg, &capture_grid);
        for l in tones::tone_lines(Some(&h), SpecLevel::Tone) {
            let Some(&(c, measured)) = before.get(l.order as usize - 1) else {
                continue;
            };
            let read = l.db.unwrap_or(f64::NAN);
            let shown = Shown {
                order: l.order,
                named: l.db.is_some() && l.louder.is_none(),
                read,
                measured,
                drawn: f64::from(levels[c]),
            };
            let at = format!("{cfg:?}, {hz} Hz, block {b}: {shown:?}");
            assert!(shown.drawn >= measured - 1.0 - 1e-4, "{at}");
            let want = if shown.named { read } else { measured };
            assert!((shown.drawn - want).abs() < 1e-4, "{at}");
            // Nor is a tone named that reads more than its column and the bin nearest it hold.
            let finest = s.engine.finest();
            let own = (l.hz * finest.config().n as f64 / finest.config().fs).round() as usize;
            let own = finest.average().expect("read").folded()[own] * finest.tone_power_factor();
            let held = measured.max(10.0 * own.log10());
            let most = held + conv::window(cfg.window).max_scalloping_loss_db() + 1.0;
            assert!(!shown.named || read <= most + 1e-6, "{at}: at most {most}");
            // A capture keeps every bin: the tone is drawn in the one nearest it.
            if let Some(t) = kept.iter().find(|t| u32::from(t.order) == l.order) {
                assert_eq!(t.level.is_some() && t.louder.is_none(), shown.named, "{at}");
                let own = match capture_grid {
                    GridDef::Linear { fs, n } => (l.hz * f64::from(n) / fs.0).round() as usize,
                    _ => c,
                };
                let own = f64::from(capture[own]);
                assert!(!shown.named || read >= own - 1.0 - 1e-4, "{at}: bin {own}");
                if !shown.named && !matches!(capture_grid, GridDef::Linear { .. }) {
                    assert!((own - measured).abs() < 1e-4, "{at}: captured {own}");
                }
            }
            out.push(shown);
        }
    }
    out
}

/// The generator's sine alone of `shown`.
fn fundamental(shown: Vec<Shown>) -> Vec<Shown> {
    shown.into_iter().filter(|s| s.order == 1).collect()
}

/// `trials` random signals through random spectra, every frame checked by [`frames`]: the
/// generator's sine with harmonics, up to three other tones near it or near a harmonic, each
/// at any level, starting and stopping anywhere, in noise.
fn never_under_the_measured_level(seed: u64, trials: u32) {
    let mut u = uniform(seed);
    let mut within = move |lo: f64, hi: f64| lo + (hi - lo) * u();
    let (mut named, mut hidden) = (0, 0);
    for _ in 0..trials {
        let resolution = match within(0.0, 9.0) as u32 {
            0 => SpecResolution::Fixed { fft_len: 4096 },
            1 => SpecResolution::Fixed { fft_len: 8192 },
            2 => SpecResolution::Fixed { fft_len: 16_384 },
            3 => SpecResolution::Fixed { fft_len: 32_768 },
            4 => FIXED,
            5 => SpecResolution::Multi {
                grid: Resolution::Twelfth,
            },
            6 => SpecResolution::Multi {
                grid: Resolution::NinetySixth,
            },
            _ => SpecResolution::MULTI,
        };
        let mut cfg = config(resolution, WINDOWS[within(0.0, 3.0) as usize]);
        cfg.smoothing = [
            None,
            Some(SmoothingFraction::Sixth),
            Some(SmoothingFraction::Third),
        ][within(0.0, 3.0) as usize];
        cfg.averaging = match within(0.0, 3.0) as u32 {
            0 => SpecAveraging::Fifo { frames: 4 },
            _ => SpecAveraging::Off,
        };
        let seconds = 2.5;
        let hz = 25.0 * 2f64.powf(within(0.0, 9.6));
        let level = within(-70.0, -10.0);
        // Frequency, amplitude, on from, on until.
        let mut parts = Vec::new();
        let span = |within: &mut dyn FnMut(f64, f64) -> f64| match within(0.0, 3.0) as u32 {
            0 => (0.0, seconds),
            1 => (within(0.0, seconds), seconds),
            _ => {
                let from = within(0.0, seconds);
                (from, from + 0.01 * 100f64.powf(within(0.0, 1.0)))
            }
        };
        let (from, until) = match within(0.0, 2.0) as u32 {
            0 => (0.0, seconds),
            _ => span(&mut within),
        };
        for k in 1..=3 {
            let down = if k == 1 { 0.0 } else { within(20.0, 80.0) };
            parts.push((hz * f64::from(k), amp(level - down), from, until));
        }
        for _ in 0..within(0.0, 4.0) as u32 {
            let near = hz * f64::from(within(1.0, 4.0) as u32);
            let apart = 0.1 * 3000f64.powf(within(0.0, 1.0)) * within(-1.0, 1.0).signum();
            let (from, until) = span(&mut within);
            let a = amp((level + within(-20.0, 50.0)).min(-3.0));
            parts.push((near + apart, a, from, until));
        }
        parts.retain(|p| p.0 > 5.0 && p.0 < 23_000.0);
        let dbfs = within(-130.0, -40.0);
        let mut g = noise();
        let shown = frames(&cfg, hz, seconds, |n| {
            let t = n / f64::from(FS);
            let on = parts.iter().filter(|p| (p.2..p.3).contains(&t));
            on.map(|p| p.1 * sine(p.0, n)).sum::<f64>() + amp(dbfs) * g()
        });
        let of = shown.len();
        let n = shown.iter().filter(|s| s.named).count();
        named += n;
        hidden += of - n;
    }
    assert!(
        named > trials as usize && hidden > trials as usize,
        "{named} named, {hidden} as measured"
    );
    println!("{trials} signals: {named} tones named, {hidden} columns as measured");
}

#[test]
fn a_column_is_never_drawn_under_its_measured_level() {
    never_under_the_measured_level(0x0AC2_0001, 15);
}

#[test]
fn slow_a_column_is_never_drawn_under_its_measured_level() {
    never_under_the_measured_level(0x0AC2_0002, 200);
}

/// Across the range: on a bin of the longest FFT (1000.488 Hz), between two (57.8613 Hz),
/// and where one window is read alone or two are blended.
const TONES: [f64; 10] = [
    30.3, 57.8613, 100.0, 440.0, 1000.0, 1000.488, 1167.0, 3000.3, 9871.0, 19_990.0,
];

/// A tone at -20 dBFS alone in noise, `gain` its level over time, keeps its name, and so
/// the plate's level, in every frame.
fn lone(tones: &[f64], noises: &[f64], gain: impl Fn(f64) -> f64) {
    for (window, resolution) in WINDOWS
        .into_iter()
        .flat_map(|w| [(w, FIXED), (w, SpecResolution::MULTI)])
    {
        let (mut unnamed, mut of) = (0, 0);
        for (hz, dbfs) in tones
            .iter()
            .flat_map(|t| noises.iter().map(move |d| (*t, *d)))
        {
            let mut g = noise();
            let shown = fundamental(frames(&config(resolution, window), hz, 2.4, |n| {
                amp(-20.0) * gain(n / f64::from(FS)) * sine(hz, n) + amp(dbfs) * g()
            }));
            assert!(shown.len() > 3, "{} frames", shown.len());
            unnamed += shown.iter().filter(|s| !s.named).count();
            of += shown.len();
        }
        println!("{window:?}, {resolution:?}: {unnamed} of {of} frames unnamed");
        assert_eq!(unnamed, 0, "{window:?}, {resolution:?}: of {of} frames");
    }
}

/// Half a dB either way every two seconds: the short windows run ahead of the longest,
/// which the level is read from, by less than the margin.
fn moving(t: f64) -> f64 {
    amp(0.5 * (std::f64::consts::PI * t).sin())
}

#[test]
fn a_lone_tone_is_always_named() {
    lone(&[57.8613, 9871.0], &[-50.0], |_| 1.0);
    lone(&[57.8613, 9871.0], &[-60.0], moving);
}

#[test]
fn slow_a_steady_lone_tone_is_always_named() {
    lone(&TONES, &[-120.0, -80.0, -50.0], |_| 1.0);
}

#[test]
fn slow_a_lone_tone_moving_by_half_a_db_is_always_named() {
    lone(&TONES, &[-100.0, -60.0], moving);
}

/// Another tone clear of the sine's lobe and louder than it by more than the window's
/// scallop and the margin takes the column in every frame, which never reads less than it:
/// the short windows, which do not part the two, beat between their sum and difference.
#[test]
fn a_louder_tone_takes_the_column_in_every_frame() {
    let bin = f64::from(FS) / 32_768.0;
    for (window, scallop) in [
        (Window::Hann, 1.43),
        (Window::BlackmanHarris4, 0.83),
        (Window::FlatTop, 0.01),
    ] {
        for (hz, apart) in [(2400.3, 6.3), (9871.0, 9.0)] {
            for over in [3.0, 6.0, 20.0] {
                let mut g = noise();
                let cfg = config(SpecResolution::MULTI, window);
                let shown = fundamental(frames(&cfg, hz, 1.4, |n| {
                    amp(-40.0) * sine(hz, n)
                        + amp(-40.0 + over) * sine(hz + apart * bin, n)
                        + 1e-5 * g()
                }));
                let at = format!("{window:?}, {hz} Hz, {over} dB over it {apart} bins up");
                assert!(shown.len() > 30, "{at}: {} frames", shown.len());
                let sum = 20.0 * (amp(-40.0) + amp(-40.0 + over)).log10();
                for s in shown {
                    let range = -40.0 + over - scallop - 0.1..=sum + 0.1;
                    assert!(!s.named && range.contains(&s.drawn), "{at}: {s:?}");
                }
            }
        }
    }
}

/// The lowest level drawn in the sine's column.
fn lowest(shown: &[Shown]) -> f64 {
    shown.iter().map(|s| s.drawn).fold(f64::INFINITY, f64::min)
}

/// Two louder tones, one either side of the sine and both in its column.
#[test]
fn a_tone_between_two_louder_ones_reads_no_less_than_they_do() {
    for (window, scallop) in [(Window::BlackmanHarris4, 0.83), (Window::FlatTop, 0.01)] {
        let cfg = config(SpecResolution::MULTI, window);
        let shown = fundamental(frames(&cfg, 9871.0, 3.0, |n| {
            amp(-40.0) * sine(9871.0, n)
                + amp(-20.0) * (sine(9871.0 - 13.2, n) + sine(9871.0 + 13.2, n))
        }));
        let low = lowest(&shown);
        println!("{window:?}: lowest {low:.2} of {} frames", shown.len());
        assert!(low > -20.0 - scallop - 0.05, "{window:?}: {low}");
    }
}

/// A louder tone in the column shows as soon as the short windows measure it, before the
/// longest does, and so does a burst the longest hardly sees.
#[test]
fn a_louder_tone_shows_from_its_first_frame() {
    for window in WINDOWS {
        for (what, until) in [("started", 3.0), ("a 50 ms burst", 1.55)] {
            let cfg = config(SpecResolution::MULTI, window);
            let shown = fundamental(frames(&cfg, 9871.0, 3.0, |n| {
                let on = (1.5..until).contains(&(n / f64::from(FS)));
                let other = if on { sine(9911.0, n) } else { 0.0 };
                amp(-40.0) * sine(9871.0, n) + amp(-20.0) * other
            }));
            let above = shown.iter().filter(|s| s.measured > s.read + 1.0).count();
            let highest = shown.iter().map(|s| s.drawn).fold(-200.0, f64::max);
            println!("{window:?}, {what}: {above} frames above, highest {highest:.2}");
            assert!(above > 0 && highest > -21.5, "{window:?}, {what}");
            for s in shown {
                assert!(!s.named || s.measured <= s.read + 1.0, "{window:?}: {s:?}");
            }
        }
    }
}

/// A tone 30 dB louder 2.7 bins of 65 536 points above the sine: at 994 Hz in the sine's own
/// column, at 1000 Hz (what [`frames`] checks alone) at the start of the next.
#[test]
fn a_louder_tone_in_the_lobe_is_never_drawn_lower() {
    for window in WINDOWS {
        for (hz, shared) in [(994.0, true), (1000.0, false)] {
            let shown = fundamental(frames(&config(FIXED, window), hz, 3.0, |n| {
                amp(-40.0) * sine(hz, n) + amp(-10.0) * sine(hz + 2.0, n)
            }));
            let low = lowest(&shown);
            println!("{window:?}, {hz} Hz: lowest {low:.2}, {:?}", shown.last());
            assert!(
                !shown.is_empty() && (!shared || low > -11.5),
                "{window:?}, {hz} Hz: {low}"
            );
        }
    }
}
