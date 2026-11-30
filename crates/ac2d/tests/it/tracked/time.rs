//! Whether a run kept real time, so that its exact claims can be held to it. Two real-time
//! fake rigs on one host share its CPUs: a host that stalls their threads delivers frames
//! late and lets the joiner take them in batches, and with that changes what the count path
//! does (how often it moves its map, and by how much). Those counts are exact only on a host
//! that kept time; on one that did not, the run proves nothing about them, while the claims
//! that hold under any load still must.

use super::*;

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;

/// Set on a shared runner known to stall (CI's macOS and Windows hosts): a run there that did
/// not keep time skips its exact claims. Anywhere else such a run fails: the exact claims
/// must be tested somewhere.
const STALLING_HOST: &str = "AC2_STALLING_HOST";

/// How long the count path's ring runs dry before it moves its map (`DRY_AFTER`): a run of
/// late frames, none in time between them, from the first to one this long after it by the
/// joiner's clock. It moves otherwise only once frames land more than a link offset ahead
/// for as long, which a stall of this rig shorter than that never makes (or once they land
/// more than this ahead at all, a step of the source's index no test here makes). A
/// late run lasts a second of wall time when its frames do, or when the host stalls the
/// joiner between them: so where the frames late over the run and the host's stalls within
/// any second add up to less than this, no lateness moved the map. A handful of late frames
/// is ordinary on a busy host and leaves the counts alone; the arrival margin is no gate, as
/// a frame a few ms late on a host that kept the counts exact reads it below zero.
const DRY: Duration = Duration::from_secs(1);

/// The watch's sleep: short against the link offset, so a stall of the host shows as a late
/// wake.
const TICK: Duration = Duration::from_millis(5);

/// A late wake worth keeping: shorter ones are the scheduler's ordinary jitter.
const NOTED: Duration = Duration::from_millis(1);

/// What the daemon reports of a run's timekeeping, and the host's own stalls, watched from
/// its start.
pub(super) struct Kept {
    started: Instant,
    late_at_start: u64,
    stop: Arc<AtomicBool>,
    /// The watch's late wakes past [`NOTED`]: when it woke, and how late.
    stalls: Arc<Mutex<Vec<(Instant, Duration)>>>,
    watch: Option<JoinHandle<()>>,
}

impl Kept {
    /// Starts counting A's remote input 0's late frames and watching the host's late wakes.
    pub(super) fn start(p: &mut Pair) -> Self {
        let late_at_start = remote(&mut p.ca).inputs[0].late_frames;
        let stop = Arc::new(AtomicBool::new(false));
        let stalls = Arc::new(Mutex::new(Vec::new()));
        let watch = {
            let (stop, stalls) = (stop.clone(), stalls.clone());
            std::thread::spawn(move || {
                while !stop.load(Ordering::Relaxed) {
                    let t = Instant::now();
                    std::thread::sleep(TICK);
                    let late = t.elapsed().saturating_sub(TICK);
                    if late > NOTED {
                        stalls.lock().unwrap().push((Instant::now(), late));
                    }
                }
            })
        };
        Self {
            started: Instant::now(),
            late_at_start,
            stop,
            stalls,
            watch: Some(watch),
        }
    }

    /// The host's worst stall between `from` and `to`.
    pub(super) fn worst_stall(&self, from: Instant, to: Instant) -> Duration {
        self.stalls
            .lock()
            .unwrap()
            .iter()
            .filter(|(t, _)| (from..=to).contains(t))
            .map(|&(_, d)| d)
            .max()
            .unwrap_or_default()
    }

    /// The host's stalls within the second they add up most in.
    fn stalls_in_a_second(&self) -> Duration {
        let stalls = self.stalls.lock().unwrap();
        let mut worst = Duration::ZERO;
        for (k, &(t, _)) in stalls.iter().enumerate() {
            let sum = stalls[k..]
                .iter()
                .take_while(|&&(u, _)| u.duration_since(t) <= DRY)
                .map(|&(_, d)| d)
                .sum();
            worst = worst.max(sum);
        }
        worst
    }

    /// The input's frames late since the watch started.
    pub(super) fn late(&self, c: &mut Client) -> u64 {
        remote(c).inputs[0].late_frames - self.late_at_start
    }

    /// Ends the watch. Whether the run kept time for the count path's exact counts: its late
    /// frames' audio and the host's stalls within any second less than [`DRY`]. Where it did
    /// not, the exact claims are skipped with
    /// what the run showed on a host [`STALLING_HOST`] names as one that stalls; anywhere
    /// else the run fails, as those claims must be tested somewhere.
    pub(super) fn exact(mut self, c: &mut Client) -> bool {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(w) = self.watch.take() {
            w.join().unwrap();
        }
        let st = remote(c);
        let late = st.inputs[0].late_frames - self.late_at_start;
        let stall = self.worst_stall(self.started, Instant::now());
        let stalls = self.stalls_in_a_second();
        let late_s = Duration::from_secs_f64((late * u64::from(BLOCK)) as f64 / f64::from(FS));
        let what = format!(
            "{late} frames late, the host's stalls within a second {stalls:?} (worst \
             {stall:?}), the arrival margin {:?}",
            st.inputs[0].arrival_margin
        );
        if late_s + stalls < DRY {
            eprintln!("kept time ({what}): the exact claims hold");
            return true;
        }
        assert!(
            std::env::var_os(STALLING_HOST).is_some_and(|v| v == "1"),
            "the host did not keep time ({what}): the exact claims cannot be tested here, and \
             {STALLING_HOST} does not name it as a host that stalls"
        );
        eprintln!("the host did not keep time ({what}): the exact claims skipped");
        false
    }
}
