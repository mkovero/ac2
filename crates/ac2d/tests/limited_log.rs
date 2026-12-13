//! Samples the output path limits are counted on the generator state and said in the
//! daemon log with how many. Its own binary: it installs the process's global log
//! subscriber to read what the daemon logs, which only one test of a process can do.
#![allow(clippy::unwrap_used)]

#[path = "it/common/mod.rs"]
mod common;

use std::io::Write;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use ac2_proto::Command;
use ac2_proto::model::{GeneratorSettings, Signal};
use ac2_proto::units::{Dbfs, Hz};
use ac2d::Daemon;

use common::*;

#[derive(Clone, Default)]
struct Log(Arc<Mutex<Vec<u8>>>);

impl Write for Log {
    fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
        self.0.lock().unwrap().extend_from_slice(b);
        Ok(b.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

impl Log {
    fn lines_with(&self, needle: &str) -> Vec<String> {
        String::from_utf8_lossy(&self.0.lock().unwrap())
            .lines()
            .filter(|l| l.contains(needle))
            .map(str::to_owned)
            .collect()
    }
}

#[test]
fn limited_samples_are_counted_and_logged() {
    let log = Log::default();
    let w = log.clone();
    tracing_subscriber::fmt()
        .with_writer(move || w.clone())
        .with_ansi(false)
        .with_env_filter("warn")
        .init();
    let mut cfg = config(realtime_rig(), inproc("limited-log"));
    cfg.lease_expiry = Duration::from_secs(60);
    // The count is read at the keepalive's pace.
    cfg.keepalive = Duration::from_millis(100);
    let h = Daemon::start(cfg).unwrap();
    let mut c = Client::connect(h.context(), h.ctrl_endpoint());
    c.ok(Command::StreamOpen {
        config: stream(true),
    });
    let tok = c.acquire();
    h.clamp_next_fire();
    c.arm_fire(
        tok,
        GeneratorSettings {
            signal: Signal::Sine {
                freq: Hz(1000.0),
                on_bin: false,
            },
            level: Dbfs(-20.0),
            band: None,
            outputs: vec![0],
        },
    );
    let end = Instant::now() + Duration::from_secs(10);
    let lines = loop {
        let l = log.lines_with("the output path limited");
        if (!l.is_empty() && c.state().generator.limited > 0) || Instant::now() > end {
            break l;
        }
        std::thread::sleep(Duration::from_millis(50));
    };
    let limited = c.state().generator.limited;
    assert!(limited > 0, "counted");
    assert!(
        lines.iter().any(|l| l.contains("since the stream opened")),
        "{lines:?}"
    );
    h.shutdown();
}
