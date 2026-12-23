//! The control side acting between two reads of one block start: at every step, a valid
//! fire plays and no fire passes a gate that is not its own and open.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use super::*;
use crate::output::step::{self, Step};

const BLOCK: usize = 256;
/// Level of the constant test signals: +DC for the first source, -DC for the one after it,
/// so the sign of a sample names the source that made it.
const DC: f32 = 0.5;

/// A constant: what comes out is the fade envelope itself.
struct Constant(f32);

impl SignalSource for Constant {
    fn fill(&mut self, out: &mut [f32]) {
        out.fill(self.0);
    }

    fn sweeps(&self) -> bool {
        false
    }
}

fn queue(h: &mut GeneratorHandle, value: f32) -> Generation {
    let level = SourceLevel::fixed(f64::from(DC), 1.0);
    h.set_source(S0, Box::new(Constant(value)), level)
        .expect("queue")
}

fn play(h: &mut GeneratorHandle, value: f32) -> Generation {
    let g = queue(h, value);
    h.fire(S0, g, Some(later())).expect("fire");
    g
}

/// Slot 0 on output 0, its handle shared with the injected action.
struct Bench {
    h: Rc<RefCell<GeneratorHandle>>,
    r: OutputRenderer,
    shared: Arc<OutputShared>,
    at: u64,
    last: [f32; OUTS],
    /// A sample may jump to zero: a cut is under test.
    cuts: bool,
}

/// Runs `act` once, at the `nth` time (from 0) the renderer reaches `at`; the flag says
/// whether it did.
fn inject(
    h: &Rc<RefCell<GeneratorHandle>>,
    (at, mut nth): (Step, usize),
    act: impl FnOnce(&mut GeneratorHandle) + 'static,
) -> Rc<Cell<bool>> {
    let h = Rc::clone(h);
    let mut act = Some(act);
    let ran = Rc::new(Cell::new(false));
    let done = Rc::clone(&ran);
    step::set(move |s| {
        if s != at {
            return;
        }
        if nth > 0 {
            nth -= 1;
        } else if let Some(act) = act.take() {
            act(&mut h.borrow_mut());
            done.set(true);
        }
    });
    ran
}

impl Bench {
    fn new() -> Self {
        let Rig { h, r, at } = rig();
        let shared = Arc::clone(&h.shared);
        Self {
            h: Rc::new(RefCell::new(h)),
            r,
            shared,
            at,
            last: [0.0; OUTS],
            cuts: false,
        }
    }

    /// With +DC installed and not fired, its gate never opened.
    fn armed() -> (Self, Generation) {
        let mut b = Self::new();
        let g = queue(&mut b.h.borrow_mut(), DC);
        b.blocks(1);
        (b, g)
    }

    /// Renders `n` blocks. No sample may be further from the one before than a fade's step:
    /// nothing starts, stops or changes source with a cut.
    fn blocks(&mut self, n: usize) -> Vec<[f32; OUTS]> {
        let mut out = vec![[f32::NAN; OUTS]; n * BLOCK];
        for block in out.chunks_mut(BLOCK) {
            let stamp = OutputStamp {
                start_sample: self.at,
                frames: BLOCK as u32,
                flags: BlockFlags::NONE,
                callback_ns: 0,
                playback_ns: None,
            };
            self.r.render(stamp, OUTS, |f, c, v| block[f][c] = v);
            self.at += BLOCK as u64;
            for f in block.iter() {
                for (v, last) in f.iter().zip(&mut self.last) {
                    let smooth = (v - *last).abs() <= DC / FADE as f32 * 1.01;
                    assert!(smooth || (self.cuts && *v == 0.0), "a cut");
                    *last = *v;
                }
            }
        }
        out
    }

    /// Renders one block in which `act` runs once, at `at`.
    fn block_with(
        &mut self,
        at: Step,
        act: impl FnOnce(&mut GeneratorHandle) + 'static,
    ) -> Vec<[f32; OUTS]> {
        let ran = inject(&self.h, (at, 0), act);
        let out = self.blocks(1);
        step::clear();
        assert!(ran.get(), "{at:?} was never reached");
        out
    }

    fn dropped(&self) -> Option<Generation> {
        self.h.borrow().take_dropped(S0)
    }
}

fn silent(out: &[[f32; OUTS]]) -> bool {
    out.iter().flatten().all(|&v| v == 0.0)
}

/// Every step at which a stop still keeps this block silent: one after the last read is
/// seen by the next block.
fn before_the_last_read(s: Step) -> bool {
    s != Step::StopsReread
}

/// Every step before a fire is judged by its gate and the stops: it is dropped and
/// reported for what happens up to here.
fn before_the_fire_is_judged(s: Step) -> bool {
    !matches!(
        s,
        Step::EpochsReread
            | Step::FiresTaken
            | Step::RoutesTaken
            | Step::AllRoutesTaken
            | Step::StopsReread
    )
}

/// Steps of a block that finds no fire for its source.
fn steps_without_a_fire() -> impl Iterator<Item = Step> {
    Step::ALL
        .into_iter()
        .filter(|s| !matches!(s, Step::FireSeen | Step::GateReread | Step::EpochsReread))
}

#[test]
fn a_fire_queued_at_any_step_of_a_block_plays() {
    for at in steps_without_a_fire() {
        // Of a source installed before, its gate still closed.
        let (mut b, g) = Bench::armed();
        b.block_with(at, move |h| h.fire(S0, g, Some(later())).expect("fire"));
        let out = b.blocks(6);
        assert_eq!(b.dropped(), None, "{at:?}: dropped");
        assert_eq!(out[6 * BLOCK - 1][0], DC, "{at:?}: does not play");

        // With its source, on a slot that never had one.
        let mut b = Bench::new();
        b.block_with(at, |h| {
            play(h, DC);
        });
        let out = b.blocks(6);
        assert_eq!(b.dropped(), None, "{at:?}: dropped with its source");
        assert_eq!(out[6 * BLOCK - 1][0], DC, "{at:?}: source does not play");
    }
}

#[test]
fn a_fresh_fire_after_a_trip_plays_at_any_step_and_trips_nothing() {
    for at in steps_without_a_fire() {
        let mut b = Bench::new();
        play(&mut b.h.borrow_mut(), DC);
        b.blocks(4);
        b.h.borrow().refresh(S0, Instant::now());
        b.blocks(5);
        assert!(b.h.borrow().take_tripped(S0));
        // The gate read by this block is the expired one, not a closed one.
        b.block_with(at, |h| {
            play(h, -DC);
        });
        let out = b.blocks(6);
        assert_eq!(b.dropped(), None, "{at:?}: dropped");
        assert!(!b.h.borrow().take_tripped(S0), "{at:?}: tripped");
        assert_eq!(out[6 * BLOCK - 1][0], -DC, "{at:?}: does not play");
    }
}

#[test]
fn a_fire_with_a_passed_deadline_never_plays_whatever_the_gate_was() {
    for at in steps_without_a_fire() {
        for was_open in [false, true] {
            let (mut b, g) = Bench::armed();
            if was_open {
                b.h.borrow().refresh(S0, later());
            }
            let out = b.block_with(at, move |h| {
                h.fire(S0, g, Some(Instant::now())).expect("fire");
            });
            assert!(silent(&out), "{at:?}, open before: {was_open}");
            assert!(silent(&b.blocks(6)), "{at:?}, open before: {was_open}");
            assert_eq!(b.dropped(), Some(g), "{at:?}: reported");
        }
    }
}

#[test]
fn a_fire_that_expires_while_the_callback_is_held_up_never_plays() {
    // The clock is read right after the epochs.
    let held_up = |s: &Step| before_the_fire_is_judged(*s) || *s == Step::EpochsReread;
    for at in Step::ALL.into_iter().filter(held_up) {
        let (mut b, g) = Bench::armed();
        let until = Instant::now() + Duration::from_millis(20);
        b.h.borrow_mut().fire(S0, g, Some(until)).expect("fire");
        let out = b.block_with(at, move |_| {
            while Instant::now() <= until {
                std::thread::sleep(Duration::from_millis(1));
            }
        });
        assert!(silent(&out), "{at:?}");
        assert!(silent(&b.blocks(6)), "{at:?}");
        assert_eq!(b.dropped(), Some(g), "{at:?}: reported");
    }
}

/// A named action of the control side that ends a start.
type Ending = (&'static str, fn(&mut GeneratorHandle));

#[test]
fn a_stop_at_any_step_wins_over_the_fire_it_follows() {
    let stops: [Ending; 4] = [
        ("stop", |h| h.stop(S0)),
        ("cut", |h| h.cut(S0)),
        ("stop_all", |h| h.stop_all()),
        // A keepalive that comes after the stop opens the gate, not the slot.
        ("stop and refresh", |h| {
            h.stop(S0);
            h.refresh(S0, later());
        }),
    ];
    for (name, stop) in stops {
        for at in Step::ALL {
            if name == "cut" && !before_the_last_read(at) {
                // Then it ends what the block started with no fade, by contract.
                continue;
            }
            let mut b = Bench::new();
            let g = play(&mut b.h.borrow_mut(), DC);
            let out = b.block_with(at, stop);
            if before_the_last_read(at) {
                assert!(silent(&out), "{name} at {at:?}");
                assert!(silent(&b.blocks(6)), "{name} at {at:?}");
                // A fire already taken is ended by the stop, not dropped.
                let dropped = before_the_fire_is_judged(at).then_some(g);
                assert_eq!(b.dropped(), dropped, "{name} at {at:?}: reported");
            } else {
                // Seen by the next block, which fades the start of the fade-in back out.
                assert_eq!(b.dropped(), None, "{name} at {at:?}");
                b.blocks(1);
                assert!(silent(&b.blocks(6)), "{name} at {at:?}");
            }
            assert_eq!(b.h.borrow().state(S0), OutputState::Silent);
            assert!(!b.h.borrow().take_tripped(S0), "{name} at {at:?}");
        }
    }
}

#[test]
fn the_first_half_of_a_stop_closes_the_gate_at_any_step() {
    for at in Step::ALL {
        let mut b = Bench::new();
        play(&mut b.h.borrow_mut(), DC);
        let out = b.block_with(at, |h| {
            let ss = h.shared.slot(S0).expect("slot");
            ss.deadline_ns.store(0, Ordering::Release);
        });
        // Between the deadline and the epochs a gate read open is the one before the stop.
        if before_the_fire_is_judged(at) && at != Step::GateReread {
            assert!(silent(&out), "{at:?}");
        }
        b.blocks(1);
        assert!(silent(&b.blocks(6)), "{at:?}");
        assert!(!b.h.borrow().take_tripped(S0), "{at:?}");
    }
}

#[test]
fn a_shutdown_at_any_step_keeps_a_fire_silent() {
    // Read once each slot's routing is taken; one after that is seen by the next block.
    let seen = |s: &Step| !matches!(s, Step::AllRoutesTaken | Step::StopsReread);
    for at in Step::ALL.into_iter().filter(seen) {
        let mut b = Bench::new();
        play(&mut b.h.borrow_mut(), DC);
        let shared = Arc::clone(&b.shared);
        let out = b.block_with(at, move |_| shared.begin_shutdown());
        assert!(silent(&out), "{at:?}");
        assert!(silent(&b.blocks(6)), "{at:?}");
    }
}

#[test]
fn a_fire_never_plays_under_the_gate_of_a_start_after_a_stop() {
    let stops: [Ending; 2] = [("stop", |h| h.stop(S0)), ("stop_all", |h| h.stop_all())];
    for (name, stop) in stops {
        for at in Step::ALL {
            let mut b = Bench::new();
            play(&mut b.h.borrow_mut(), DC);
            let out = b.block_with(at, move |h| {
                stop(h);
                play(h, -DC);
            });
            if before_the_last_read(at) {
                assert!(silent(&out), "{name} at {at:?}: the stopped source plays");
            }
            let out = b.blocks(12);
            // One block of fade-in at most, and that fades out again in the next.
            assert!(ch(&out[BLOCK..], 0).all(|v| v <= 0.0), "{name} at {at:?}");
            assert_eq!(out[12 * BLOCK - 1][0], -DC, "{name} at {at:?}: new source");
        }
    }
}

#[test]
fn a_fire_never_plays_under_the_gate_of_the_source_that_replaced_its_own() {
    for at in Step::ALL {
        let mut b = Bench::new();
        let g = queue(&mut b.h.borrow_mut(), DC);
        b.h.borrow_mut()
            .fire(S0, g, Some(Instant::now()))
            .expect("fire");
        let out = b.block_with(at, |h| {
            play(h, -DC);
        });
        assert!(silent(&out), "{at:?}: the expired fire plays");
        let out = b.blocks(8);
        assert!(ch(&out, 0).all(|v| v <= 0.0), "{at:?}: later");
        assert_eq!(out[8 * BLOCK - 1][0], -DC, "{at:?}: the new source plays");
    }
}

#[test]
fn a_fire_never_starts_on_the_outputs_its_slot_left_before_it() {
    for at in steps_without_a_fire() {
        let (mut b, g) = Bench::armed();
        let mut out = b.block_with(at, move |h| {
            h.set_routes(S0, &[Route::unity(2)]).expect("routes");
            h.fire(S0, g, Some(later())).expect("fire");
        });
        out.extend(b.blocks(6));
        assert!(ch(&out, 0).all(|v| v == 0.0), "{at:?}: on the old output");
        assert_eq!(out[7 * BLOCK - 1][2], DC, "{at:?}: on the new one");
    }
}

#[test]
fn a_limit_set_before_the_fire_holds_from_its_first_sample() {
    let cap = MaxLevel::from_peak_db(-40.0).expect("level");
    for at in steps_without_a_fire() {
        let (mut b, g) = Bench::armed();
        let mut out = b.block_with(at, move |h| {
            h.set_max_level(cap);
            h.fire(S0, g, Some(later())).expect("fire");
        });
        out.extend(b.blocks(6));
        assert_eq!(peak(ch(&out, 0)), cap.linear(), "{at:?}");
    }
}

#[test]
fn a_block_takes_a_bounded_number_of_fires_however_fast_they_come() {
    let (mut b, g) = Bench::armed();
    b.h.borrow_mut().fire(S0, g, Some(later())).expect("fire");
    let seen = Rc::new(Cell::new(0));
    let (h, n) = (Rc::clone(&b.h), Rc::clone(&seen));
    step::set(move |s| {
        if s == Step::FireSeen {
            n.set(n.get() + 1);
            assert!(n.get() <= FIRE_QUEUE, "one more for each one taken");
            h.borrow_mut().fire(S0, g, Some(later())).expect("fire");
        }
    });
    b.blocks(1);
    step::clear();
    assert_eq!(seen.get(), FIRE_QUEUE);
    let out = b.blocks(6);
    assert_eq!(out[6 * BLOCK - 1][0], DC, "plays on");
    assert_eq!(b.dropped(), None);
}

#[test]
fn a_stopped_source_never_starts_on_outputs_routed_after_the_stop() {
    let stops: [Ending; 3] = [
        ("stop", |h| h.stop(S0)),
        ("stop_all", |h| h.stop_all()),
        ("cut", |h| h.cut(S0)),
    ];
    for (name, stop) in stops {
        for at in Step::ALL {
            if name == "cut" && !before_the_last_read(at) {
                // Then it ends what the block started with no fade, by contract.
                continue;
            }
            let mut b = Bench::new();
            play(&mut b.h.borrow_mut(), DC);
            let mut out = b.block_with(at, move |h| {
                stop(h);
                h.set_routes(S0, &[Route::unity(2)]).expect("routes");
            });
            if before_the_last_read(at) {
                assert!(silent(&out), "{name} at {at:?}");
            }
            out.extend(b.blocks(6));
            assert!(
                ch(&out, 2).all(|v| v == 0.0),
                "{name} at {at:?}: new output"
            );
            assert!(silent(&out[2 * BLOCK..]), "{name} at {at:?}: later");
        }
    }
}

#[test]
fn a_sounding_slot_stopped_and_routed_away_fades_out_where_it_was() {
    let stops: [Ending; 2] = [("stop", |h| h.stop(S0)), ("stop_all", |h| h.stop_all())];
    for (name, stop) in stops {
        for at in steps_without_a_fire() {
            let mut b = Bench::new();
            play(&mut b.h.borrow_mut(), DC);
            b.blocks(6);
            assert_eq!(b.last[0], DC);
            let mut out = b.block_with(at, move |h| {
                stop(h);
                h.set_routes(S0, &[Route::unity(2)]).expect("routes");
            });
            out.extend(b.blocks(6));
            // The whole fade, its last sample the zero it ends on.
            let full = if before_the_last_read(at) { 0 } else { BLOCK };
            let sounds = ch(&out, 0).filter(|v| *v != 0.0).count();
            assert_eq!(sounds, full + FADE - 1, "{name} at {at:?}");
            assert!(
                ch(&out, 2).all(|v| v == 0.0),
                "{name} at {at:?}: new output"
            );
        }
    }
}

/// Slot 0 plays +DC from output 0, slot 1 -DC from output 1.
fn play_both(h: &mut GeneratorHandle) {
    play(h, DC);
    let level = SourceLevel::fixed(f64::from(DC), 1.0);
    let g = h
        .set_source(S1, Box::new(Constant(-DC)), level)
        .expect("queue");
    h.fire(S1, g, Some(later())).expect("fire");
}

/// The two slots hand each other their outputs: slot 0 gets its one in the second pass.
fn swap_outputs(h: &mut GeneratorHandle) {
    h.set_routes(S1, &[]).expect("release");
    h.set_routes(S0, &[Route::unity(1)]).expect("routes");
    h.set_routes(S1, &[Route::unity(0)]).expect("routes");
}

/// Every step of a block, in every slot.
fn steps_of_every_slot() -> impl Iterator<Item = (Step, usize)> {
    Step::ALL
        .into_iter()
        .flat_map(|s| (0..OUTS).map(move |nth| (s, nth)))
}

#[test]
fn slots_stopped_and_swapping_outputs_never_start_on_each_others() {
    let stops: [Ending; 2] = [
        ("stop", |h| {
            h.stop(S0);
            h.stop(S1);
        }),
        ("stop_all", |h| h.stop_all()),
    ];
    for (name, stop) in stops {
        for at in steps_of_every_slot() {
            let mut b = Bench::new();
            play_both(&mut b.h.borrow_mut());
            let ran = inject(&b.h, at, move |h| {
                stop(h);
                swap_outputs(h);
            });
            let mut out = b.blocks(1);
            step::clear();
            if !ran.get() {
                continue;
            }
            if before_the_last_read(at.0) {
                assert!(silent(&out), "{name} at {at:?}");
            }
            out.extend(b.blocks(6));
            assert!(
                ch(&out, 0).all(|v| v >= 0.0),
                "{name} at {at:?}: slot 1 on 0"
            );
            assert!(
                ch(&out, 1).all(|v| v <= 0.0),
                "{name} at {at:?}: slot 0 on 1"
            );
            assert!(silent(&out[2 * BLOCK..]), "{name} at {at:?}: later");
        }
    }
}

#[test]
fn a_stop_in_a_block_that_swaps_outputs_wins_for_its_own_slot_only() {
    for (slot, sign) in [(S0, 1.0), (S1, -1.0)] {
        for at in steps_of_every_slot() {
            let mut b = Bench::new();
            {
                let mut h = b.h.borrow_mut();
                play_both(&mut h);
                swap_outputs(&mut h);
            }
            let ran = inject(&b.h, at, move |h| h.stop(slot));
            let mut out = b.blocks(1);
            step::clear();
            if !ran.get() {
                continue;
            }
            // The slots read their stops in order.
            if before_the_last_read(at.0) || at.1 < usize::from(slot.0) {
                assert!(
                    out.iter().flatten().all(|v| v * sign <= 0.0),
                    "{slot:?} at {at:?}: the stopped source plays"
                );
            }
            out.extend(b.blocks(6));
            let last = out[7 * BLOCK - 1];
            let expected = if slot == S0 { [-DC, 0.0] } else { [0.0, DC] };
            assert_eq!(
                last[..2],
                expected,
                "{slot:?} at {at:?}: the other plays on"
            );
        }
    }
}

#[test]
fn what_is_fired_after_a_cut_plays_uncut_at_any_step() {
    for at in steps_without_a_fire() {
        let (mut b, _) = Bench::armed();
        let mut out = b.block_with(at, |h| {
            h.cut(S0);
            play(h, -DC);
        });
        out.extend(b.blocks(6));
        assert_eq!(b.dropped(), None, "{at:?}: dropped");
        assert_eq!(out[7 * BLOCK - 1][0], -DC, "{at:?}: does not play");
        // `blocks` saw no jump: the fade-in ran once, and nothing ended it.
        let rising = ch(&out, 0).filter(|v| *v != 0.0 && *v != -DC).count();
        assert_eq!(rising, FADE - 1, "{at:?}: one whole fade-in");
    }
}

#[test]
fn a_cut_ends_the_fire_before_it_and_not_the_one_after_it() {
    for at in Step::ALL {
        if !before_the_last_read(at) {
            // Then it ends what the block started with no fade, by contract.
            continue;
        }
        let mut b = Bench::new();
        play(&mut b.h.borrow_mut(), DC);
        let mut out = b.block_with(at, |h| {
            h.cut(S0);
            h.set_routes(S0, &[Route::unity(2)]).expect("routes");
            play(h, -DC);
        });
        out.extend(b.blocks(6));
        assert!(
            out.iter().flatten().all(|v| *v <= 0.0),
            "{at:?}: the cut source"
        );
        assert!(ch(&out, 0).all(|v| v == 0.0), "{at:?}: on the old output");
        assert_eq!(out[7 * BLOCK - 1][2], -DC, "{at:?}: does not play");
    }
}

#[test]
fn a_cut_of_a_sounding_slot_is_taken_by_the_next_block_at_the_latest() {
    for at in steps_without_a_fire() {
        let mut b = Bench::new();
        play(&mut b.h.borrow_mut(), DC);
        b.blocks(6);
        b.cuts = true;
        let out = b.block_with(at, |h| {
            h.cut(S0);
            h.set_routes(S0, &[Route::unity(2)]).expect("routes");
            play(h, -DC);
        });
        if matches!(at, Step::GlobalRead | Step::ClockRead | Step::EpochRead) {
            assert!(ch(&out, 0).all(|v| v == 0.0), "{at:?}: this block is cut");
        }
        assert!(ch(&out, 2).all(|v| v <= 0.0), "{at:?}: on the new output");
        let mut out = b.blocks(1);
        b.cuts = false;
        out.extend(b.blocks(6));
        assert!(ch(&out, 0).all(|v| v == 0.0), "{at:?}: later");
        assert!(ch(&out, 2).all(|v| v <= 0.0), "{at:?}: later, new output");
        assert_eq!(out[7 * BLOCK - 1][2], -DC, "{at:?}: the new source plays");
    }
}

#[test]
fn a_block_between_the_steps_of_a_cut_starts_nothing() {
    for halves in 1..=2 {
        let mut b = Bench::new();
        play(&mut b.h.borrow_mut(), DC);
        {
            let h = b.h.borrow();
            let ss = h.shared.slot(S0).expect("slot");
            ss.deadline_ns.store(0, Ordering::Release);
            if halves == 2 {
                ss.cut.store(true, Ordering::Release);
            }
        }
        assert!(silent(&b.blocks(6)), "{halves}");
    }
}

#[test]
fn a_cut_sets_its_flag_before_its_epoch() {
    // The other way round, a block between the two halves starts what is fired next, and
    // the flag then ends it.
    let b = Bench::new();
    let shared = Arc::clone(&b.shared);
    let seen = Rc::new(Cell::new(None));
    let halfway = Rc::clone(&seen);
    step::set(move |s| {
        if s == Step::CutHalfway {
            let ss = shared.slot(S0).expect("slot");
            let epoch = ss.epoch.load(Ordering::Acquire);
            halfway.set(Some((ss.cut.load(Ordering::Acquire), epoch)));
        }
    });
    b.h.borrow().cut(S0);
    step::clear();
    assert_eq!(seen.get(), Some((true, 0)));
}
