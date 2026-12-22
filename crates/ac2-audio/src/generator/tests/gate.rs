//! Gates, trips, stop epochs and stale fires through the callback-side renderer, and the
//! handle's level guard.

use std::f64::consts::SQRT_2;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use super::*;
use crate::block::BlockFlags;
use crate::output::{OutputRenderer, OutputSource, OutputStamp, RendererConfig};

mod steps;

const RATE: u32 = 48_000;
const OUTS: usize = 3;
/// Frames of the 20 ms fade at 48 kHz.
const FADE: usize = 960;
const S1: Slot = Slot(1);

struct Rig {
    h: GeneratorHandle,
    r: OutputRenderer,
    at: u64,
}

fn rig() -> Rig {
    let (mut h, port) = generator(OUTS as u16).expect("outputs");
    h.set_ceiling_rms(1.0).expect("ceiling");
    h.set_routes(S0, &[Route::unity(0)]).expect("routes");
    h.set_routes(S1, &[Route::unity(1)]).expect("routes");
    let (r, _parts) = OutputRenderer::new(RendererConfig {
        source: OutputSource::Generator(port),
        output_channels: OUTS as u16,
        sample_rate: RATE,
        max_level: MaxLevel::from_peak_db(0.0).expect("level"),
        history: None,
        taps: crate::output::OutputTaps::none(),
    });
    Rig { h, r, at: 0 }
}

impl Rig {
    /// Renders `frames` frames in device-sized blocks of 256.
    fn run(&mut self, frames: usize) -> Vec<[f32; OUTS]> {
        self.run_in(frames, 256)
    }

    /// Renders `frames` frames in blocks of `block`.
    fn run_in(&mut self, frames: usize, block: usize) -> Vec<[f32; OUTS]> {
        let mut out = vec![[f32::NAN; OUTS]; frames];
        let mut done = 0;
        while done < frames {
            let n = (frames - done).min(block);
            let base = done;
            self.r.render(
                OutputStamp {
                    start_sample: self.at,
                    frames: n as u32,
                    flags: BlockFlags::NONE,
                    callback_ns: 0,
                    playback_ns: None,
                },
                OUTS,
                |f, c, v| out[base + f][c] = v,
            );
            self.at += n as u64;
            done += n;
        }
        out
    }

    fn queue(&mut self, slot: Slot, sine: Sine) -> Generation {
        let level = sine.level();
        self.h
            .set_source(slot, Box::new(sine), level)
            .expect("queue")
    }

    /// Queues `sine` on `slot` and fires it under a gate a minute ahead.
    fn play(&mut self, slot: Slot, sine: Sine) -> Generation {
        let g = self.queue(slot, sine);
        self.h.fire(slot, g, Some(later())).expect("fire");
        g
    }

    /// Queues `sine` and fires it the way the control side does right after a stop of
    /// `slot` the callback has not seen yet: source and fire carry the slot's next epoch,
    /// which [`land_stop`](Self::land_stop) then makes the one in force.
    fn queue_after_unseen_stop(&mut self, slot: Slot, sine: Sine) -> Generation {
        let ss = self.h.shared.slot(slot).expect("slot");
        let epoch = ss.epoch.load(Ordering::Acquire) + 1;
        let global = self.h.shared.epoch.load(Ordering::Acquire);
        ss.deadline_ns
            .store(self.h.shared.deadline_ns(Some(later())), Ordering::Release);
        let c = &mut self.h.slots[usize::from(slot.0)];
        c.generation += 1;
        let generation = c.generation;
        let queued = QueuedSource {
            source: Box::new(sine),
            generation,
            epoch,
            global,
        };
        assert!(c.sources.push(queued).is_ok(), "source ring");
        let fire = Fire {
            generation,
            epoch,
            global,
        };
        assert!(c.fires.push(fire).is_ok(), "fire ring");
        Generation(generation)
    }

    /// The second half of a stop of `slot`: its epoch moves.
    fn land_stop(&self, slot: Slot) {
        let ss = self.h.shared.slot(slot).expect("slot");
        ss.epoch.fetch_add(1, Ordering::AcqRel);
    }

    /// The first half of a stop of `slot`: its gate closes (deadline 0), its epoch not
    /// yet moved.
    fn close_gate(&self, slot: Slot) {
        let ss = self.h.shared.slot(slot).expect("slot");
        ss.deadline_ns.store(0, Ordering::Release);
    }

    fn epoch(&self, slot: Slot) -> u64 {
        let ss = self.h.shared.slot(slot).expect("slot");
        ss.epoch.load(Ordering::Acquire)
    }

    /// Takes `slot`'s retired ring away from the handle, so the callback's side fills up.
    fn stall_retired(&mut self, slot: Slot) -> rtrb::Consumer<Box<dyn SignalSource>> {
        let (_, dummy) = rtrb::RingBuffer::new(1);
        std::mem::replace(&mut self.h.slots[usize::from(slot.0)].retired, dummy)
    }

    fn unstall_retired(&mut self, slot: Slot, ring: rtrb::Consumer<Box<dyn SignalSource>>) {
        self.h.slots[usize::from(slot.0)].retired = ring;
    }

    /// With `slot`'s retired ring stalled: one source installed, then as many swaps as the
    /// ring holds, so it is full. None is fired; returns the installed generation.
    fn fill_retired(&mut self, slot: Slot) -> Generation {
        let mut g = self.queue(slot, Sine::new(300.0, RATE, 0.05));
        self.run(256);
        for _ in 0..RETIRED_QUEUE {
            g = self.queue(slot, Sine::new(300.0, RATE, 0.05));
            self.run(256);
        }
        g
    }
}

fn later() -> Instant {
    Instant::now() + Duration::from_secs(60)
}

fn peak(xs: impl Iterator<Item = f32>) -> f32 {
    xs.fold(0.0, |m, v| m.max(v.abs()))
}

fn ch(out: &[[f32; OUTS]], c: usize) -> impl Iterator<Item = f32> + '_ {
    out.iter().map(move |f| f[c])
}

#[test]
fn gate_expiry_with_a_fire_pending_plays_nothing() {
    let mut r = rig();
    let g = r.queue(S0, Sine::new(1000.0, RATE, 0.05));
    r.h.fire(S0, g, Some(Instant::now())).expect("fire");
    let out = r.run(4800);
    assert!(out.iter().flatten().all(|&v| v == 0.0));
    assert_eq!(r.h.state(S0), OutputState::Silent);
    assert_eq!(r.h.take_dropped(S0), Some(g), "reported");
    assert!(!r.h.take_tripped(S0), "never sounded, so no trip");
}

#[test]
fn a_tripped_slot_stays_silent_through_a_refresh_and_plays_only_on_a_fresh_generation() {
    let mut r = rig();
    let g1 = r.play(S0, Sine::new(1000.0, RATE, 0.05));
    let out = r.run(2048);
    assert!(peak(ch(&out[FADE..], 0)) > 0.049);
    // The deadline passes on its own.
    r.h.refresh(S0, Instant::now());
    let out = r.run(FADE + 256);
    assert!(peak(ch(&out[..48], 0)) > 0.04, "a fade, no cut");
    assert!(ch(&out[FADE..], 0).all(|v| v == 0.0));
    assert_eq!(r.h.state(S0), OutputState::Silent);
    assert!(r.h.take_tripped(S0), "the control side learns of it");
    assert!(!r.h.take_tripped(S0), "once");

    r.h.refresh(S0, later());
    assert!(r.run(2048).iter().flatten().all(|&v| v == 0.0), "refresh");
    r.h.fire(S0, g1, Some(later())).expect("fire");
    assert!(r.run(2048).iter().flatten().all(|&v| v == 0.0), "old fire");
    assert_eq!(r.h.take_dropped(S0), Some(g1));
    assert_eq!(r.h.collect_retired(), 1, "the tripped source came back");

    let g2 = r.play(S0, Sine::new(500.0, RATE, 0.05));
    let out = r.run(2048);
    assert!(
        peak(ch(&out[FADE..], 0)) > 0.049,
        "a fresh generation plays"
    );
    assert_eq!(r.h.take_dropped(S0), None);
    assert!(g2 > g1);
}

#[test]
fn a_fire_is_dropped_by_its_own_stop_only() {
    let mut r = rig();
    r.play(S1, Sine::new(500.0, RATE, 0.05));
    r.run(2048);
    // Slot 1 stops while slot 0's fire is on its way.
    r.play(S0, Sine::new(1000.0, RATE, 0.05));
    r.h.stop(S1);
    let out = r.run(4096);
    assert!(peak(ch(&out[FADE..], 0)) > 0.049, "slot 0 plays");
    assert!(ch(&out[FADE..], 1).all(|v| v == 0.0), "slot 1 stopped");
    assert_eq!(r.h.take_dropped(S0), None);

    // A fire its own slot's stop overtook never starts, nor does one under a stop-all.
    let g = r.queue(S1, Sine::new(250.0, RATE, 0.05));
    r.h.fire(S1, g, Some(later())).expect("fire");
    r.h.stop(S1);
    assert!(ch(&r.run(4096), 1).all(|v| v == 0.0));
    assert_eq!(r.h.take_dropped(S1), Some(g));
    let g = r.queue(S1, Sine::new(250.0, RATE, 0.05));
    r.h.fire(S1, g, Some(later())).expect("fire");
    r.h.stop_all();
    assert!(r.run(4096)[FADE..].iter().flatten().all(|&v| v == 0.0));
    assert_eq!(r.h.take_dropped(S1), Some(g));
}

#[test]
fn a_stale_generation_drops_the_fire_and_reports_it() {
    let mut r = rig();
    let g1 = r.queue(S0, Sine::new(1000.0, RATE, 0.05));
    r.run(256);
    r.queue(S0, Sine::new(500.0, RATE, 0.05));
    r.run(256);
    r.h.fire(S0, g1, Some(later())).expect("fire");
    assert!(r.run(4096).iter().flatten().all(|&v| v == 0.0));
    assert_eq!(r.h.take_dropped(S0), Some(g1));
    assert_eq!(
        r.h.fire(S0, Generation(9), None),
        Err(SlotError::UnknownGeneration(Generation(9)))
    );
}

#[test]
fn a_source_that_never_arrives_drops_its_fire_after_100_ms() {
    let mut r = rig();
    let ring = r.stall_retired(S0);
    let g = r.fill_retired(S0);
    r.h.fire(S0, g, Some(later())).expect("fire");
    r.run(2048);
    // The swap cannot hand the old source back, so the new one never arrives.
    let g_next = r.queue(S0, Sine::new(500.0, RATE, 0.05));
    r.h.fire(S0, g_next, Some(later())).expect("fire");
    r.run(4096);
    assert_eq!(r.h.take_dropped(S0), None, "still within 100 ms");
    let out = r.run(1024);
    assert_eq!(r.h.take_dropped(S0), Some(g_next));
    assert!(out.iter().flatten().all(|&v| v == 0.0), "nothing sounds");
    r.unstall_retired(S0, ring);
}

#[test]
fn a_stop_with_the_retired_ring_full_is_retried() {
    let mut r = rig();
    let ring = r.stall_retired(S0);
    let g = r.fill_retired(S0);
    r.h.fire(S0, g, Some(later())).expect("fire");
    let out = r.run(2048);
    assert!(peak(ch(&out[FADE..], 0)) > 0.049);
    r.h.stop(S0);
    let out = r.run(FADE + 2048);
    assert!(ch(&out[FADE..], 0).all(|v| v == 0.0), "silent, source kept");
    assert_eq!(r.h.state(S0), OutputState::Silent);
    r.unstall_retired(S0, ring);
    assert_eq!(r.h.collect_retired(), RETIRED_QUEUE, "the swaps");
    assert!(r.run(256).iter().flatten().all(|&v| v == 0.0));
    assert_eq!(r.h.collect_retired(), 1, "the stopped source, on the retry");
    r.h.fire(S0, g, Some(later())).expect("fire");
    assert!(
        r.run(2048).iter().flatten().all(|&v| v == 0.0),
        "never resumes"
    );
}

#[test]
fn a_restart_edit_starts_the_new_source_at_phase_zero_with_a_fade() {
    let mut r = rig();
    r.play(S0, Sine::new(1000.0, RATE, 0.05));
    r.run(2048);
    let g = r.queue(S0, Sine::new(250.0, RATE, 0.04));
    r.h.fire(S0, g, Some(later())).expect("fire");
    // The old source fades out over 960 frames; the swap is taken at the next block.
    let a = r.run(1024);
    assert!(peak(ch(&a[..48], 0)) > 0.04, "no hard cut");
    assert!(ch(&a[FADE..], 0).all(|v| v == 0.0));
    let b = r.run(2048);
    let mut fresh = vec![0.0f32; 2048];
    Sine::new(250.0, RATE, 0.04).fill(&mut fresh);
    for (k, (got, x)) in ch(&b, 0).zip(&fresh).enumerate() {
        let env = (k + 1).min(FADE) as f32 / FADE as f32;
        assert!(
            (got - x * env).abs() < 1e-6,
            "frame {k}: {got} vs {}",
            x * env
        );
    }
}

#[test]
fn one_slots_gate_expiring_leaves_the_others_playing() {
    let mut r = rig();
    r.play(S0, Sine::new(1000.0, RATE, 0.05));
    r.play(S1, Sine::new(500.0, RATE, 0.05));
    r.run(2048);
    r.h.refresh(S1, Instant::now());
    let out = r.run(4096);
    assert!(ch(&out[FADE..], 1).all(|v| v == 0.0), "slot 1 expired");
    assert!(peak(ch(&out[..48], 1)) > 0.04, "with a fade");
    let p0 = peak(ch(&out[3000..], 0));
    assert!((p0 - 0.05).abs() < 0.0005, "slot 0 plays on: {p0}");
    assert_eq!(r.h.state(S0), OutputState::Active);
    assert!(r.h.take_tripped(S1));
    assert!(!r.h.take_tripped(S0));
}

/// Records what the handle let through.
#[derive(Default)]
struct Sink {
    calls: AtomicU64,
    rms_bits: AtomicU64,
}

impl LevelSink for Sink {
    fn set_rms(&self, rms: f64) {
        self.calls.fetch_add(1, Ordering::Relaxed);
        self.rms_bits.store(rms.to_bits(), Ordering::Relaxed);
    }
}

#[test]
fn set_level_and_set_source_refuse_a_level_over_the_rms_ceiling() {
    let (mut h, _port) = generator(2).expect("outputs");
    let sink = Arc::new(Sink::default());
    let src = || Box::new(Sine::new(1000.0, RATE, 0.1));
    assert_eq!(h.set_ceiling_rms(f64::NAN), Err(LevelRefused::NotFinite));
    h.set_ceiling_rms(0.1).expect("ceiling");
    match h.set_source(
        S0,
        src(),
        SourceLevel::controlled(0.2, SQRT_2, sink.clone()),
    ) {
        Err(SourceError::Level(LevelRefused::AboveCeiling { rms, ceiling_rms }, _)) => {
            assert_eq!((rms, ceiling_rms), (0.2, 0.1));
        }
        other => panic!("{other:?}"),
    }
    h.set_source(
        S0,
        src(),
        SourceLevel::controlled(0.05, SQRT_2, sink.clone()),
    )
    .expect("within the ceiling");
    assert!(matches!(
        h.set_level(S0, 0.2),
        Err(SlotError::Level(LevelRefused::AboveCeiling { .. }))
    ));
    assert!(matches!(
        h.set_level(S0, f64::NAN),
        Err(SlotError::Level(LevelRefused::NotFinite))
    ));
    assert_eq!(
        sink.calls.load(Ordering::Relaxed),
        0,
        "nothing refused reached it"
    );
    h.set_level(S0, 0.08).expect("within");
    assert_eq!(sink.calls.load(Ordering::Relaxed), 1);
    assert_eq!(f64::from_bits(sink.rms_bits.load(Ordering::Relaxed)), 0.08);

    // Peaks past full scale, with the ceiling out of the way.
    h.set_ceiling_rms(1.0).expect("ceiling");
    assert!(matches!(
        h.set_level(S0, 0.75),
        Err(SlotError::Level(LevelRefused::WouldClip { .. }))
    ));
    assert!(matches!(
        h.set_source(S0, src(), SourceLevel::fixed(0.2, 6.0)),
        Err(SourceError::Level(LevelRefused::WouldClip { .. }, _))
    ));
    // A source with no level control takes no level.
    h.set_source(S1, src(), SourceLevel::fixed(0.07, SQRT_2))
        .expect("fixed");
    assert_eq!(
        h.set_level(S1, 0.05),
        Err(SlotError::Level(LevelRefused::NoControl))
    );
    assert_eq!(sink.calls.load(Ordering::Relaxed), 1);
}

#[test]
fn a_stop_of_a_sounding_slot_is_neither_a_trip_nor_a_drop() {
    let mut r = rig();
    r.play(S0, Sine::new(1000.0, RATE, 0.05));
    r.run(2048);
    r.h.stop(S0);
    let out = r.run(FADE + 256);
    assert!(peak(ch(&out[..48], 0)) > 0.04, "a fade, no cut");
    assert!(ch(&out[FADE..], 0).all(|v| v == 0.0));
    assert!(!r.h.take_tripped(S0));
    assert_eq!(r.h.take_dropped(S0), None);
}

#[test]
fn a_block_between_the_halves_of_a_stop_silences_and_leaves_the_epoch_to_the_stop() {
    let mut r = rig();
    r.play(S0, Sine::new(1000.0, RATE, 0.05));
    r.run(2048);
    let before = r.epoch(S0);
    r.close_gate(S0);
    let out = r.run(FADE + 256);
    assert!(peak(ch(&out[..48], 0)) > 0.04, "a fade, no cut");
    assert!(ch(&out[FADE..], 0).all(|v| v == 0.0), "silent");
    assert_eq!(r.epoch(S0), before, "the callback moved no epoch");
    assert!(!r.h.take_tripped(S0), "the stop is no trip");

    // The stop lands; a fresh source fired after it plays.
    r.land_stop(S0);
    r.play(S0, Sine::new(500.0, RATE, 0.05));
    let out = r.run(2048 + FADE);
    assert!(
        peak(ch(&out[2 * FADE..], 0)) > 0.049,
        "the fresh source plays"
    );
    assert_eq!(r.h.take_dropped(S0), None);
    assert!(!r.h.take_tripped(S0));
}

#[test]
fn a_fire_issued_after_a_stop_the_block_has_not_seen_waits_for_it() {
    let mut r = rig();
    r.play(S0, Sine::new(1000.0, RATE, 0.05));
    r.run(2048);
    let g = r.queue_after_unseen_stop(S0, Sine::new(500.0, RATE, 0.05));
    r.run(256);
    assert_eq!(r.h.take_dropped(S0), None, "newer epochs wait");
    r.land_stop(S0);
    let out = r.run(FADE + 4096);
    assert!(
        peak(ch(&out[3 * FADE..], 0)) > 0.049,
        "the new source plays"
    );
    assert_eq!(r.h.take_dropped(S0), None);
    assert_eq!(r.h.state(S0), OutputState::Active);
    assert!(g > Generation(1));

    // Installed while its own epoch is still ahead of the block's: current, not retired.
    let mut r = rig();
    r.queue_after_unseen_stop(S0, Sine::new(500.0, RATE, 0.05));
    r.run(256);
    assert_eq!(r.h.collect_retired(), 0, "kept");
    r.land_stop(S0);
    let out = r.run(2048);
    assert!(
        peak(ch(&out[FADE..], 0)) > 0.049,
        "plays once the stop lands"
    );
    assert_eq!(r.h.take_dropped(S0), None);
}

#[test]
fn a_replacement_fire_survives_blocks_longer_than_the_fire_timeout() {
    const BLOCK: usize = 8192;
    let mut r = rig();
    r.play(S0, Sine::new(1000.0, RATE, 0.05));
    r.run_in(2 * BLOCK, BLOCK);
    let g = r.queue(S0, Sine::new(500.0, RATE, 0.04));
    r.h.fire(S0, g, Some(later())).expect("fire");
    // Block one fades the old source out; block two swaps and takes the fire.
    let out = r.run_in(3 * BLOCK, BLOCK);
    assert_eq!(r.h.take_dropped(S0), None, "not dropped");
    let p = peak(ch(&out[2 * BLOCK..], 0));
    assert!((p - 0.04).abs() < 0.0005, "the replacement plays: {p}");
}

#[test]
fn a_fresh_handle_admits_nothing_until_a_ceiling_is_set() {
    let (mut h, _port) = generator(1).expect("outputs");
    let src = Box::new(Sine::new(1000.0, RATE, 0.05));
    assert!(matches!(
        h.set_source(S0, src, SourceLevel::fixed(0.05 / SQRT_2, SQRT_2)),
        Err(SourceError::Level(LevelRefused::AboveCeiling { .. }, _))
    ));
    h.set_ceiling_rms(0.01).expect("ceiling");
    assert_eq!(h.set_ceiling_rms(-1.0), Err(LevelRefused::NotFinite));
    assert_eq!(
        h.set_ceiling_rms(f64::INFINITY),
        Err(LevelRefused::NotFinite)
    );
    assert_eq!(h.ceiling_rms(), 0.01, "a refused ceiling keeps the old one");
    let src = Box::new(Sine::new(1000.0, RATE, 0.05));
    assert!(matches!(
        h.set_source(S0, src, SourceLevel::fixed(0.05 / SQRT_2, SQRT_2)),
        Err(SourceError::Level(LevelRefused::AboveCeiling { ceiling_rms, .. }, _))
            if ceiling_rms == 0.01
    ));
}

#[test]
fn a_fire_is_refused_once_the_ceiling_came_down_under_its_source() {
    let mut r = rig();
    let g = r.queue(S0, Sine::new(1000.0, RATE, 0.05));
    r.h.set_ceiling_rms(0.01).expect("ceiling");
    assert!(matches!(
        r.h.fire(S0, g, Some(later())),
        Err(SlotError::Level(LevelRefused::AboveCeiling { .. }))
    ));
    assert!(r.run(2048).iter().flatten().all(|&v| v == 0.0));
    r.h.set_ceiling_rms(1.0).expect("ceiling");
    r.h.fire(S0, g, Some(later())).expect("fire");
    assert!(peak(ch(&r.run(2048)[FADE..], 0)) > 0.049);
}

#[test]
fn an_older_generations_fire_leaves_the_latest_sources_gate_alone() {
    let mut r = rig();
    let g1 = r.play(S0, Sine::new(1000.0, RATE, 0.05));
    r.run(2048);
    r.play(S0, Sine::new(500.0, RATE, 0.04));
    // A late fire of the replaced source, with a deadline already passed.
    r.h.fire(S0, g1, Some(Instant::now())).expect("fire");
    let out = r.run(4096);
    let p = peak(ch(&out[3 * FADE..], 0));
    assert!((p - 0.04).abs() < 0.0005, "the latest source plays: {p}");
    assert!(!r.h.take_tripped(S0), "its gate did not move");
    assert_eq!(r.h.state(S0), OutputState::Active);
}
