//! The scroll simulated as the app runs it: frames of audio arriving on their own clock,
//! a pass every 1/60 s placing the rows where the time axis stands then. A row's place is
//! continuous on the floor: its absolute bucket number back from the front row's
//! ([`DrawnRows::newest_id`]) plus the front row's [`DrawnRows::phase`].

use super::*;
use crate::scroll_clock::ScrollClock;
use crate::trace::TraceKey;
use ac2_proto::units::MeasId;
use std::time::{Duration, Instant};

const PASS_S: f64 = 1.0 / 60.0;
/// 65536-point spectrum frames at 96 kHz: a hop of 9216 samples, 2.88 slots.
const HOP_S: f64 = 9216.0 / 96_000.0;

/// How frames reach the app.
#[derive(Clone, Copy, Debug)]
enum Arrival {
    /// Evenly, `± s` at random.
    Jitter(f64),
    /// As `Jitter`, then taken at the first pass after it.
    OnPasses(f64),
}

/// Deterministic noise in [-1, 1].
fn noise(i: u64) -> f64 {
    f64::from(mix32(i as u32 ^ 0x9e37_79b9)) / f64::from(u32::MAX) * 2.0 - 1.0
}

struct Sim {
    hop_s: f64,
    arrival: Arrival,
    /// A frame this much late on top of the jitter: (index, s).
    late: Option<(u64, f64)>,
}

/// Audio time of the first frame, s: an hour into a session.
const AUDIO0: f64 = 3600.0123;
const SECONDS: f64 = 60.0;

/// Per pass: the axis's audio time, s; the front row's place on the continuous row axis,
/// the main's and the mirror's; the flat view's axis, slots.
#[derive(Debug, Default)]
struct Trace {
    /// When each pass ran, s.
    t: Vec<f64>,
    pos: Vec<f64>,
    rows: Vec<f64>,
    mirror_rows: Vec<f64>,
    flat: Vec<f64>,
    row_s: f64,
}

impl Sim {
    fn arrival_s(&self, i: u64) -> f64 {
        let late = self.late.filter(|l| l.0 == i).map_or(0.0, |l| l.1);
        let t = 0.040 + i as f64 * self.hop_s + late;
        match self.arrival {
            Arrival::Jitter(j) => t + j * noise(i),
            Arrival::OnPasses(j) => ((t + j * noise(i)) / PASS_S).ceil() * PASS_S,
        }
    }

    /// Runs the app's scroll at the tightest spacing of the full tier over 30 s (5 slots a
    /// row); with `mirror_shift`, a second measurement on the stream whose frames end
    /// that much later is drawn mirrored.
    fn run(&self, mirror_shift: Option<f64>) -> Trace {
        let g = log_bins();
        let t0 = Instant::now();
        let at = |s: f64| t0 + Duration::from_secs_f64(s);
        let (mut feed, mut mfeed) = (Feed::new(&g), Feed::new(&g));
        let (mut h, mut mh) = (SpectrographHistory::new(30), SpectrographHistory::new(30));
        let (mut sk, mut msk) = (Skyline::default(), Skyline::default());
        let mut clock = ScrollClock::default();
        let mut tr = Trace::default();
        let (mut i, mut mi) = (0u64, 0u64);
        let tier = (SkylineTier::Full, SpikeSpacing::Tightest);
        for p in 1..(SECONDS / PASS_S) as u64 {
            let now = p as f64 * PASS_S;
            while self.arrival_s(i) <= now {
                let audio = AUDIO0 + i as f64 * self.hop_s;
                feed.push_at(&mut h, (audio * 1e9) as u64, -20.0);
                clock.observe(at(self.arrival_s(i)), audio);
                i += 1;
            }
            if let Some(shift) = mirror_shift {
                while self.arrival_s(mi) + shift <= now {
                    let audio = AUDIO0 + mi as f64 * self.hop_s + shift;
                    mfeed.push_at(&mut mh, (audio * 1e9) as u64, -20.0);
                    mi += 1;
                }
            }
            let Some(pos) = clock.position_s(at(now)) else {
                continue;
            };
            let lead = h.lead_slots(Some(pos));
            sk.update(&h, full_range(), tier.0, tier.1);
            let d = sk.drawn(lead);
            tr.row_s = sk.row_s();
            tr.t.push(now);
            tr.pos.push(pos);
            tr.rows.push(f64::from(d.newest_id) + f64::from(d.phase));
            tr.flat
                .push(h.newest_slot().expect("frames") as f64 + 1.0 + lead);
            if mirror_shift.is_some() {
                msk.update(&mh, full_range(), tier.0, tier.1);
                let m = Mirror3dInput {
                    key: TraceKey::Live(MeasId(2)),
                    history: &mh,
                    skyline: &msk,
                    name: "R".into(),
                    offset_db: 0.0,
                };
                // As the scene asks it: on the first channel's axis.
                let r = m
                    .rows(full_range(), h.axis_s(lead))
                    .map_or(f64::NAN, |r| f64::from(r.newest_id) + f64::from(r.phase));
                tr.mirror_rows.push(r);
            }
        }
        tr
    }
}

/// How far each pass's step departs from an even `step`, after the first second (the
/// clock's window still filling).
fn departures(xs: &[f64], step: f64) -> Vec<f64> {
    xs.windows(2)
        .skip(60)
        .map(|w| (w[1] - w[0] - step).abs())
        .collect()
}

fn worst(d: &[f64]) -> f64 {
    d.iter().copied().fold(0.0, f64::max)
}

/// The rows stand exactly where the axis puts them: their place on the floor is the axis's
/// audio time in rows, whatever slot the newest frame ended in. A 96 ms hop is 2.88 slots
/// (the newest slot steps 3, 3, 3, …, 2), which moves nothing; neither does a hop of whole
/// slots or one of a 60 Hz stream. So the motion is the clock's alone, the same in the flat
/// view, and even within 0.1 ms a pass under ±2.5 ms arrival jitter.
#[test]
fn the_rows_move_with_the_axis_whatever_the_hop() {
    for (hop, arrival, worst_ms) in [
        (HOP_S, Arrival::Jitter(0.0), 1e-6),
        (HOP_S, Arrival::Jitter(0.0025), 0.15),
        (HOP_S, Arrival::OnPasses(0.0025), 1.5),
        (1.0 / 60.0, Arrival::Jitter(0.001), 0.1),
        (0.1, Arrival::Jitter(0.001), 0.1),
    ] {
        let tr = Sim {
            hop_s: hop,
            arrival,
            late: None,
        }
        .run(None);
        let what = format!("hop {hop} s, {arrival:?}");
        // Rows against the axis: no slot or row rounding shows.
        let off: Vec<f64> = tr
            .pos
            .iter()
            .zip(&tr.rows)
            .map(|(p, r)| p / tr.row_s - r)
            .collect();
        let spread = worst(&off) - off.iter().copied().fold(f64::INFINITY, f64::min);
        assert!(spread < 1e-5, "{what}: rows {spread} off the axis");
        let slot_s = SpectrographHistory::new(30).slot_s();
        let flat: Vec<f64> = tr
            .pos
            .iter()
            .zip(&tr.flat)
            .map(|(p, f)| p / slot_s - f)
            .collect();
        let spread = worst(&flat) - flat.iter().copied().fold(f64::INFINITY, f64::min);
        assert!(spread < 1e-3, "{what}: flat {spread} slots off the axis");
        let w = worst(&departures(&tr.pos, PASS_S)) * 1e3;
        assert!(w < worst_ms, "{what}: a pass {w} ms off even");
    }
}

/// A frame 70 ms late: the axis waits at the most a frame on time could still be due (the
/// spread of recent arrivals and a hop), then goes on from the late frame. Those few passes
/// are the only uneven ones.
#[test]
fn only_a_late_frame_makes_the_axis_wait() {
    let sim = Sim {
        hop_s: HOP_S,
        arrival: Arrival::Jitter(0.001),
        late: Some((300, 0.070)),
    };
    let tr = sim.run(None);
    let late_at = sim.arrival_s(300);
    let d = departures(&tr.pos, PASS_S);
    for (n, x) in d.iter().enumerate() {
        // Departure n is the step into pass n + 61.
        let t = tr.t[n + 61];
        if *x > 1e-4 {
            assert!(
                (late_at - 0.08..=late_at + 0.02).contains(&t),
                "{x} s off at {t} s, the late frame at {late_at} s"
            );
        }
    }
}

/// A second measurement on the same stream, its frames half a hop after the first's: its
/// mirrored rows stand at the same audio time as the first's at every pass, so they move
/// with them and never jump a slot when a frame of either comes in.
#[test]
fn the_mirror_moves_with_the_first_channel() {
    let tr = Sim {
        hop_s: HOP_S,
        arrival: Arrival::Jitter(0.0025),
        late: None,
    }
    .run(Some(HOP_S / 2.0));
    let mut n = 0;
    for (k, (r, m)) in tr.rows.iter().zip(&tr.mirror_rows).enumerate() {
        // From the second frame on: the first alone leaves the axis waiting at its end.
        if m.is_nan() || tr.t[k] < 0.25 {
            continue;
        }
        n += 1;
        assert!(
            (r - m).abs() < 1e-5,
            "pass {k}: mirror at {m} rows, first at {r}"
        );
    }
    assert!(n > 3000, "{n} passes with a mirror");
}
