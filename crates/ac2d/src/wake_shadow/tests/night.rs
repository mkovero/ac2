//! The offline script's fixtures (`tools/experiments/wake_shadow/fixtures`): two simulated
//! hosts on one audio clock, their rows as the journal would show them. The script's
//! `--selftest` judges these files, so a change to the rows fails here until the fixtures
//! are written again and the script reads them:
//!
//! ```text
//! cargo test -p ac2d wake_shadow_night_fixtures_write -- --ignored
//! python3 tools/experiments/wake_shadow/night.py --selftest
//! ```

use std::path::PathBuf;

use super::*;

fn fixtures() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../tools/experiments/wake_shadow/fixtures")
}

/// The rows the script is given, each behind a journal-like prefix. The second rows of
/// event windows are left out, which the script never reads, and the hourly rows, whose
/// cost figures are timed.
fn text(s: &Sim, prefix: &str) -> String {
    let mut out = String::new();
    for (kind, row) in s.all() {
        if matches!(kind, Row::Notice | Row::Break | Row::Minute | Row::Seconds) {
            out.push_str(prefix);
            out.push_str(&row);
            out.push('\n');
        }
    }
    out
}

const RUN_S: f64 = 2_400.0;

/// Host A: its crystal 10 ppm fast of the audio clock; its stamps stand 100 µs later every
/// other 30 s, a latency level its wakes do not share; the stream is opened again at
/// 1230 s, which cuts that minute short.
fn host_a() -> String {
    let mut s = Sim::new(1024);
    s.ppm = 10.0;
    let level = |t: f64| {
        let late = (t / 30.0) as u64 % 2 == 1;
        (0.0, if late { 100_000.0 } else { 0.0 })
    };
    s.run(1_230.0, level);
    s.reopen(3.0);
    s.run(RUN_S, level);
    s.stop();
    text(&s, "sim-a ac2d[100]: ")
}

/// Host B: its crystal 3 ppm slow, its rate moving by 0.2 ppm across the run (a bend
/// one line per run could not take out, one per 10 minutes can); its wall clock 0.3 s
/// ahead of host A's; its stream opened 7 s of audio later and broken before its first
/// line froze, so its rows are on line 2.
fn host_b() -> String {
    let mut s = Sim::new(1024);
    s.ppm = -3.0;
    s.curve = 0.2 / RUN_S;
    s.wall_shift = 300_000_000;
    s.k = (7.0 * f64::from(RATE) / 1024.0) as u64;
    s.run(30.0, steady);
    s.skip(100);
    s.run(RUN_S, steady);
    s.stop();
    text(&s, "sim-b ac2d[200]: ")
}

fn hosts() -> [(&'static str, String); 2] {
    [("host_a.txt", host_a()), ("host_b.txt", host_b())]
}

#[test]
fn wake_shadow_night_fixtures_are_the_simulation_rows() {
    for (name, rows) in hosts() {
        let path = fixtures().join(name);
        let file =
            std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
        let first = file
            .lines()
            .zip(rows.lines())
            .position(|(f, r)| f != r)
            .map_or_else(
                || {
                    format!(
                        "{} lines against {}",
                        file.lines().count(),
                        rows.lines().count()
                    )
                },
                |k| format!("line {}", k + 1),
            );
        assert!(
            file == rows,
            "{name} differs from the simulation at {first}: write the fixtures again (see this \
             module's doc) and check the night script against them"
        );
    }
}

#[test]
#[ignore = "writes the committed fixtures"]
fn wake_shadow_night_fixtures_write() {
    let dir = fixtures();
    std::fs::create_dir_all(&dir).expect("the fixtures folder");
    for (name, rows) in hosts() {
        std::fs::write(dir.join(name), rows).expect("a fixture");
    }
}
