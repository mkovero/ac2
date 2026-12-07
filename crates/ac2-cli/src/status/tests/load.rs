//! The AUDIO section's load and lost rows.

use super::*;

#[test]
fn the_load_is_named_under_the_audio_and_overload_is_trouble() {
    use ac2_proto::frame::{AudioHealth, Busiest, DaemonHealth, LoadOwner, ThreadLoad};
    let st = lone(vec![0]);
    let health_with =
        |share: f64, xruns: u64, lost_blocks: u64, dropped_blocks: u64, late_handoffs: u64| {
            DaemonHealth {
                host: "pupu".into(),
                cpu: Some(0.2),
                audio: Some(AudioHealth {
                    load: Some(0.12),
                    peak: Some(0.3),
                    xruns,
                    fanout: Some(ThreadLoad {
                        load: share,
                        peak: Some(0.95),
                    }),
                    jobs: None,
                    queue: None,
                    busiest: Some(Busiest {
                        owner: LoadOwner::Fanout,
                        share,
                    }),
                    lost_blocks,
                    dropped_blocks,
                    late_handoffs,
                }),
            }
        };
    let health = |share: f64, lost_blocks: u64, dropped_blocks: u64| {
        health_with(share, 2, lost_blocks, dropped_blocks, 0)
    };
    let page = |d: &DaemonHealth| {
        text(&Input {
            welcome: &welcome("pupu"),
            stream: &st.stream,
            state: &st,
            build: Build::Same,
            now: NOW,
            offset_s: &utc,
            verbose: false,
            health: Some(d),
        })
    };
    let rows = |t: &str| -> Vec<String> {
        t.lines()
            .skip_while(|l| !l.trim_start().starts_with("load") && !l.contains(" load "))
            .take(3)
            .map(str::to_owned)
            .collect()
    };
    let quiet = page(&health_with(0.4, 0, 0, 0, 0));
    let r = rows(&quiet);
    assert!(
        r[0].contains("load") && r[0].ends_with("DSP 40 % fan-out"),
        "{quiet}"
    );
    assert!(!r[0].starts_with('!'), "{quiet}");
    assert!(
        r[1].trim() == "% mean/peak: callback 12/30 · fan-out 40/95",
        "{quiet}"
    );
    assert!(
        r[2].contains("lost ")
            && r[2].ends_with("0 xruns · 0 blocks lost · 0 late hand-offs since audio opened"),
        "{quiet}"
    );
    assert!(!r[2].starts_with('!'), "{quiet}");
    // Late hand-offs alone lose no audio: listed, not trouble.
    let late = page(&health_with(0.4, 0, 0, 0, 37));
    let r = rows(&late);
    assert!(
        !r[2].starts_with('!')
            && r[2].ends_with("0 xruns · 0 blocks lost · 37 late hand-offs since audio opened"),
        "{late}"
    );
    // An xrun lost audio at the device: trouble.
    let xrun = page(&health_with(0.4, 2, 0, 0, 37));
    let r = rows(&xrun);
    assert!(
        r[2].starts_with('!')
            && r[2].ends_with("2 xruns · 0 blocks lost · 37 late hand-offs since audio opened"),
        "{xrun}"
    );
    let loaded = page(&health(0.82, 12, 0));
    let r = rows(&loaded);
    assert!(
        r[0].starts_with('!') && r[0].ends_with("DSP 82 % fan-out"),
        "{loaded}"
    );
    assert!(
        r[2].starts_with('!') && r[2].contains("12 blocks lost"),
        "{loaded}"
    );
    // Blocks dropped at capture count as lost, and the row says how many they were.
    let dropped = page(&health(0.4, 12, 5));
    let r = rows(&dropped);
    assert!(
        r[2].starts_with('!')
            && r[2].ends_with(
                "2 xruns · 17 blocks lost (5 at capture) · 0 late hand-offs since audio opened"
            ),
        "{dropped}"
    );
}
