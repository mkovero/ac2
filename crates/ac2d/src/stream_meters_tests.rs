use std::sync::Mutex;

use ac2_audio::BlockFlags;
use ac2_proto::model::{DeviceId, InputKind, InputSetup, Pair};

use ac2_proto::topic::Topic;
use ac2_proto::units::Rev;

use super::*;
use crate::jobs::pace_tests::Rig;
use crate::jobs::programme::{Captured, Declared};
use crate::remote::peer_levels::RemoteRows;

/// Every input in exactly one group, in order, the groups as even as the rule makes them.
fn assert_cover(g: &[Range<usize>], inputs: usize) {
    let mut at = 0;
    for r in g {
        assert_eq!(r.start, at, "{g:?}");
        at = r.end;
    }
    assert_eq!(at, inputs, "{g:?}");
}

#[test]
fn inputs_split_evenly_and_keep_neighbouring_pairs_together() {
    // 64 inputs on this kind of host: four workers of sixteen.
    let g = groups(64, worker_count(64, 12));
    assert_eq!(g, [0..16, 16..32, 32..48, 48..64]);
    // On four cores, three workers: even sizes, the last one shorter.
    assert_eq!(worker_count(64, 4), 3);
    let g = groups(64, 3);
    assert_eq!(g, [0..22, 22..44, 44..64]);
    // Few inputs still get two workers; two inputs are one pair, one group.
    assert_eq!(worker_count(8, 12), 2);
    assert_eq!(groups(8, 2), [0..4, 4..8]);
    assert_eq!(groups(4, 2), [0..2, 2..4]);
    assert_eq!(groups(2, 2), vec![0..2; 1]);
    assert_eq!(groups(1, 2), vec![0..1; 1]);
    // Two cores or one: still two workers, the scheduler shares the core.
    assert_eq!(worker_count(64, 1), 2);
    for n in [3, 5, 7, 10, 17, 33, 63, 64, 100] {
        for cores in [1, 2, 4, 8, 64] {
            let g = groups(n, worker_count(n, cores));
            assert_cover(&g, n);
            assert!(g.iter().all(|r| !r.is_empty()), "{n}: {g:?}");
            // Every group but the last starts on an even input: 1/2, 3/4, … stay together.
            assert!(g.iter().all(|r| r.start % 2 == 0), "{n}: {g:?}");
        }
    }
    assert_eq!(groups(0, 2), vec![0..0; 1]);
}

fn policy(inputs: Vec<InputSetup>, pairs: Vec<Pair>) -> SharedPolicy {
    let mut p = LevelsPolicy::default();
    p.declare(&inputs, &pairs);
    Arc::new(Mutex::new(p))
}

fn captured(n: usize) -> Captured {
    Captured {
        idx: (0..n).collect(),
        channels: (0..n).map(|c| c as u16).collect(),
        device: DeviceId("fake".into()),
        sample_rate: 48_000,
    }
}

/// `n` channels of sines, each its own frequency and level, the second of a pair a
/// phase-shifted copy of the first so the pair's correlation is neither 0 nor 1. Input 6
/// is a 100 Hz cosine at −6 dBFS, at its crest at every block start (480 samples, 10 ms):
/// a true-peak detector that met it without the samples before would read the step from
/// silence and its overshoot.
fn block(start: u64, frames: u32, n: usize) -> Block {
    let fs = 48_000.0;
    let mut data = Vec::with_capacity(frames as usize * n);
    for i in 0..frames {
        let t = (start + u64::from(i)) as f64 / fs;
        for c in 0..n {
            let f = 100.0 * (1 + c / 2) as f64;
            let amp = 0.5 / (1 + c / 2) as f64;
            let phase = match c {
                6 => std::f64::consts::FRAC_PI_2,
                c if c % 2 == 1 => 0.7,
                _ => 0.0,
            };
            let (f, amp) = if c == 6 { (100.0, 0.5) } else { (f, amp) };
            data.push((amp * (std::f64::consts::TAU * f * t + phase).sin()) as f32);
        }
    }
    Block::new(start, frames, n as u16, BlockFlags::NONE, 0, data)
}

/// The parts of a split, read and put together, read exactly as one meter over every
/// input: the inputs, the pairs (each across the two groups) and the loudness sources in
/// the stream's order with the same dates, the goniometer pairs, a reset naming a pair's
/// far side, a pair declared mid-stream across the groups, and a reset of everything.
#[test]
fn split_meters_read_as_one() {
    let n = 8;
    let line = |channel| InputSetup {
        channel,
        kind: InputKind::Line,
        pair: None,
    };
    let pair = |left, right| Pair {
        left,
        right,
        name: None,
    };
    let inputs: Vec<InputSetup> = (0..8).map(line).collect();
    // Both pairs span the two groups, one each way, and are declared against the groups'
    // order: the frame keeps the declaration's order, not the workers'.
    let p = policy(inputs.clone(), vec![pair(5, 0), pair(3, 4)]);
    let opened = 1_000;
    let part = |own| {
        Programme::part(
            captured(n),
            Declared::Stream,
            Arc::clone(&p),
            1,
            own,
            opened,
        )
    };
    let mut whole = part(0..n);
    let g = groups(n, 2);
    assert_eq!(g, [0..4, 4..8]);
    let mut parts: Vec<Programme> = g.into_iter().map(part).collect();
    let mut start = 0;
    let mut run = |whole: &mut Programme, parts: &mut [Programme], blocks: u32| {
        for _ in 0..blocks {
            let b = block(start, 480, n);
            whole.push(&b);
            parts.iter_mut().for_each(|m| m.push(&b));
            start += 480;
        }
    };
    let compare = |whole: &mut Programme, parts: &mut [Programme]| {
        let snapshot = p.lock().expect("policy").clone();
        let a = whole.take(true);
        let b =
            Readings::merge(parts.iter_mut().map(|m| m.take_with(&snapshot, true))).expect("parts");
        assert_eq!(a.ballistic, b.ballistic);
        assert_eq!(a.ppm, b.ppm);
        assert_eq!(a.true_peak, b.true_peak);
        assert_eq!(a.max, b.max);
        assert_eq!(a.overs, b.overs);
        assert_eq!(a.reads, b.reads);
        assert_eq!(a.faces, b.faces);
        assert_eq!(a.pairs, b.pairs);
        assert_eq!(a.pair_levels, b.pair_levels);
        assert_eq!(a.sources, b.sources);
        assert_eq!(a.loudness, b.loudness);
        // The goniometers pick their points at random positions of their own; the pairs,
        // their order and their gain are the meter's.
        let gonio = |r: &Readings| {
            r.gonio
                .as_ref()
                .expect("gonio asked for")
                .pairs
                .iter()
                .map(|g| (g.left, g.right, g.gain_dbfs, g.points.len()))
                .collect::<Vec<_>>()
        };
        assert_eq!(gonio(&a), gonio(&b));
        a
    };
    // Two seconds: the loudness windows fill.
    run(&mut whole, &mut parts, 200);
    let a = compare(&mut whole, &mut parts);
    assert_eq!(a.ppm.len(), n);
    assert_eq!(a.pairs.len(), 2);
    assert_eq!((a.pairs[0].left, a.pairs[1].left), (5, 3));
    assert_eq!(a.gonio.map(|g| g.pairs.len()), Some(2));
    // Pairs first, then the unpaired inputs: 1, 2, 6 and 7.
    assert_eq!(a.sources.len(), 6);
    assert!(a.loudness.iter().all(|l| l.momentary.0.is_finite()));
    // Input 4 is the far side of 3/4, metered for that pair by the other group's worker.
    p.lock().expect("policy").reset(vec![4]);
    run(&mut whole, &mut parts, 10);
    compare(&mut whole, &mut parts);
    // A pair declared mid-stream across the groups: its far side's true peak carries on
    // from the samples before, as that input's own detector does.
    p.lock()
        .expect("policy")
        .declare(&inputs, &[pair(5, 0), pair(3, 4), pair(2, 6)]);
    run(&mut whole, &mut parts, 1);
    let a = compare(&mut whole, &mut parts);
    assert_eq!(a.pairs.len(), 3);
    run(&mut whole, &mut parts, 1);
    // The first block the new pair's far side was metered on: its max true peak is the
    // cosine's crest, not the overshoot of a step from silence.
    let a = compare(&mut whole, &mut parts);
    assert!(
        (a.loudness[2].max_true_peak.0 + 6.02).abs() < 0.05,
        "{:?}",
        a.loudness
    );
    run(&mut whole, &mut parts, 10);
    compare(&mut whole, &mut parts);
    // A pair declared, then every source reset, before the next frame: all of them,
    // the new pair too and whichever worker meters each, are dated by the reset.
    {
        let mut p = p.lock().expect("policy");
        let pairs = [pair(5, 0), pair(3, 4), pair(2, 6), pair(1, 7)];
        p.declare(&inputs, &pairs);
        p.reset(Vec::new());
    }
    run(&mut whole, &mut parts, 10);
    let a = compare(&mut whole, &mut parts);
    let since = a.sources[0].since;
    assert!(
        a.sources.iter().all(|s| s.since == since),
        "{:?}",
        a.sources
    );
    assert!(since.0 > opened);
}

/// One reading of a single input, its PPM column `ppm`.
fn readings(ppm: f32) -> Readings {
    let p = policy(Vec::new(), Vec::new());
    let mut m = Programme::new(captured(1), Declared::Stream, p, 0);
    let mut r = m.take(false);
    r.ppm[0] = ppm;
    r
}

/// Answers coming in any order make frames in cut order, each of the parts cut with it.
#[test]
fn a_frame_goes_out_whole_and_in_order() {
    let mut a: Assembly<&str> = Assembly::new(2);
    let s0 = a.cut("first");
    let s1 = a.cut("second");
    let answer = |a: &mut Assembly<&str>, seq: u64, worker: usize| {
        a.answer(Part {
            seq,
            worker,
            readings: readings((seq * 10 + worker as u64) as f32),
        });
    };
    answer(&mut a, s1, 1);
    answer(&mut a, s0, 1);
    assert!(
        a.ready().is_none(),
        "worker 0 has not answered the first frame"
    );
    answer(&mut a, s1, 0);
    assert!(a.ready().is_none(), "the second frame waits for the first");
    answer(&mut a, s0, 0);
    let (h, r) = a.ready().expect("first frame");
    assert_eq!((h, r.ppm), ("first", vec![0.0, 1.0]));
    let (h, r) = a.ready().expect("second frame");
    assert_eq!((h, r.ppm), ("second", vec![10.0, 11.0]));
    assert!(a.ready().is_none());
    // An answer to a frame already gone is ignored.
    answer(&mut a, s0, 0);
    assert!(a.pending.is_empty());
}

/// A worker that has more queued than the bound loses the batch, counted; it still gets
/// the cut, so the frame waiting on it goes out.
#[test]
fn a_worker_behind_loses_batches_counted_and_still_answers() {
    let load = FanoutLoad::new(crate::load::test_now());
    let (tx_a, rx_a) = std::sync::mpsc::channel();
    let (tx_b, rx_b) = std::sync::mpsc::channel();
    let feeds = [
        Feed {
            tx: tx_a,
            queue: Arc::new(Queue::default()),
        },
        Feed {
            tx: tx_b,
            queue: Arc::new(Queue::default()),
        },
    ];
    let limit = 1000;
    // Worker b is behind: 900 frames queued, a batch of 256 would pass the bound.
    feeds[1].queue.frames.store(900, Ordering::SeqCst);
    let batch: Batch = Arc::new(vec![block(0, 128, 2), block(128, 128, 2)]);
    let cut = Cut {
        seq: 7,
        gonio: false,
        policy: Arc::new(LevelsPolicy::default()),
    };
    deliver(&feeds, Some(&batch), 256, Some(&cut), limit, &load, true);
    assert_eq!(load.lost_blocks.load(Ordering::Relaxed), 2);
    let a = rx_a.try_recv().expect("worker a fed");
    assert!(a.batch.is_some());
    assert_eq!(a.cut.map(|c| c.seq), Some(7));
    assert_eq!(feeds[0].queue.frames.load(Ordering::SeqCst), 256);
    let b = rx_b.try_recv().expect("worker b still gets the cut");
    assert!(b.batch.is_none());
    assert_eq!(b.cut.map(|c| c.seq), Some(7));
    assert_eq!(feeds[1].queue.frames.load(Ordering::SeqCst), 900);
    // Without a cut, a worker without room gets nothing at all.
    deliver(&feeds, Some(&batch), 256, None, limit, &load, true);
    assert_eq!(load.lost_blocks.load(Ordering::Relaxed), 4);
    assert!(rx_b.try_recv().is_err());
    assert!(rx_a.try_recv().is_ok());
    let r = load.read(crate::load::test_now());
    assert_eq!(r.queue, Some(1.0), "the fullest queue is full");
}

/// A worker meters its batches, answers each cut with the readings since the last, and
/// ends when its feed is dropped.
#[test]
fn a_worker_answers_each_cut() {
    let load = FanoutLoad::new(crate::load::test_now());
    let (answers, rx) = std::sync::mpsc::channel();
    let (_sleeper, waker) = ac2_audio::timer::sleeper().expect("sleeper");
    let p = policy(Vec::new(), Vec::new());
    let parts = vec![
        Programme::part(captured(2), Declared::Stream, Arc::clone(&p), 0, 0..2, 0),
        Programme::part(captured(2), Declared::Stream, Arc::clone(&p), 0, 2..2, 0),
    ];
    let w = start(parts, Arc::clone(&p), &answers, &waker, 48_000, &load).expect("workers");
    let snapshot = Arc::new(p.lock().expect("policy").clone());
    let batch: Batch = Arc::new(vec![block(0, 480, 2)]);
    let cut = Cut {
        seq: 0,
        gonio: false,
        policy: snapshot,
    };
    deliver(&w.feeds, Some(&batch), 480, Some(&cut), 48_000, &load, true);
    let mut got: Vec<Part> = (0..2)
        .map(|_| rx.recv_timeout(Duration::from_secs(5)).expect("answer"))
        .collect();
    got.sort_by_key(|p| p.worker);
    assert_eq!(got[0].readings.ppm.len(), 2);
    assert!(
        got[0].readings.true_peak[0] > -7.0,
        "{:?}",
        got[0].readings.true_peak
    );
    assert!(got[1].readings.ppm.is_empty());
    drop(answers);
    drop(w);
    assert_eq!(
        rx.recv_timeout(Duration::from_secs(5)).map(|p| p.seq),
        Err(std::sync::mpsc::RecvTimeoutError::Disconnected)
    );
}

/// A worker whose thread ended is found at the next hand-off that sends to it.
#[test]
fn a_worker_gone_is_found() {
    let load = FanoutLoad::new(crate::load::test_now());
    let (tx_a, _rx_a) = std::sync::mpsc::channel();
    let (tx_b, rx_b) = std::sync::mpsc::channel();
    let feeds = [
        Feed {
            tx: tx_a,
            queue: Arc::new(Queue::default()),
        },
        Feed {
            tx: tx_b,
            queue: Arc::new(Queue::default()),
        },
    ];
    let batch: Batch = Arc::new(vec![block(0, 128, 2)]);
    assert_eq!(
        deliver(&feeds, Some(&batch), 128, None, 48_000, &load, true),
        None
    );
    drop(rx_b);
    assert_eq!(
        deliver(&feeds, Some(&batch), 128, None, 48_000, &load, true),
        Some(1)
    );
}

/// Stream meters over four inputs on two hand-built feeds, emitting on `rig`'s emitter;
/// the workers' ends of the feeds come back with them.
fn stream_meters(rig: &Rig) -> (StreamMeters, Vec<Receiver<MeterMsg>>) {
    for t in [Topic::StreamLevels, Topic::SourceLevels, Topic::StreamGonio] {
        rig.subscribe(t);
    }
    let (feeds, rxs): (Vec<Feed>, Vec<_>) = (0..2)
        .map(|_| {
            let (tx, rx) = std::sync::mpsc::channel();
            let queue = Arc::new(Queue::default());
            (Feed { tx, queue }, rx)
        })
        .unzip();
    let policy = policy(Vec::new(), Vec::new());
    (StreamMeters::new(levels(), Workers { feeds, policy }), rxs)
}

/// A stream's levels over four inputs, nothing remote.
fn levels() -> StreamLevels {
    let remote = RemoteRows {
        inputs: Vec::new(),
        peers: Arc::default(),
    };
    StreamLevels::new(&[0, 1, 2, 3], remote, 48_000, Rev(1), Duration::ZERO)
}

/// Each worker's readings of frame `seq`, the inputs split as [`groups`] splits four.
fn parts(seq: u64) -> Vec<Part> {
    let p = policy(Vec::new(), Vec::new());
    groups(4, 2)
        .into_iter()
        .enumerate()
        .map(|(worker, own)| {
            let mut m = Programme::part(captured(4), Declared::Stream, Arc::clone(&p), 0, own, 0);
            Part {
                seq,
                worker,
                readings: m.take(false),
            }
        })
        .collect()
}

/// Levels frames the rig's I/O end got since the last call.
fn levels_frames(rig: &Rig) -> usize {
    rig.frames()
        .iter()
        .filter(|f| {
            matches!(
                f.data.topic(),
                Topic::StreamLevels | Topic::SourceLevels | Topic::StreamGonio
            )
        })
        .count()
}

/// A worker gone ends the meters once: the frames it owed never go out, nothing more is
/// cut or sent, and no queue is left for a replay to wait on.
#[test]
fn a_worker_gone_stops_the_meters_once() {
    let rig = Rig::new("meters-gone");
    let load = FanoutLoad::new(crate::load::test_now());
    let (mut m, rxs) = stream_meters(&rig);
    let queues: Vec<Arc<Queue>> = m.feeds.iter().map(|f| Arc::clone(&f.queue)).collect();
    let batch: Batch = Arc::new(vec![block(0, 480, 4)]);
    m.push(&batch[0]);
    m.hand_off(&rig.em, Some(&batch), 480, None, &load, 48_000, true);
    parts(0).into_iter().for_each(|p| m.answer(&rig.em, p));
    assert!(levels_frames(&rig) > 0, "a frame of both workers goes out");
    // Frame 1 is cut, then worker 1 ends before answering it.
    std::thread::sleep(crate::jobs::meters::meter_period());
    m.push(&batch[0]);
    m.hand_off(&rig.em, Some(&batch), 480, None, &load, 48_000, true);
    assert_eq!(m.assembly.pending.len(), 1);
    queues[1].gone.store(true, Ordering::Release);
    m.hand_off(&rig.em, Some(&batch), 480, None, &load, 48_000, true);
    assert_eq!(m.ended, Some(1));
    assert_eq!(m.queues().count(), 0);
    queues[0].gone.store(true, Ordering::Release);
    m.hand_off(&rig.em, Some(&batch), 480, None, &load, 48_000, true);
    assert_eq!(m.ended, Some(1), "ended once");
    // Its answers to frame 1, late: nothing goes out.
    parts(1).into_iter().for_each(|p| m.answer(&rig.em, p));
    assert_eq!(levels_frames(&rig), 0);
    // The workers' feeds are dropped: each gets what was sent before, then the end.
    for rx in rxs {
        assert_eq!(rx.try_iter().filter(|msg| msg.cut.is_some()).count(), 2);
        assert_eq!(
            rx.recv_timeout(Duration::from_secs(1))
                .map(|msg| msg.cut.is_some()),
            Err(std::sync::mpsc::RecvTimeoutError::Disconnected)
        );
    }
}

/// A worker gone while it is owed nothing (its queue full, every frame it may owe cut and
/// waiting) is found all the same.
#[test]
fn a_worker_gone_is_found_with_nothing_sent() {
    let rig = Rig::new("meters-gone-idle");
    let load = FanoutLoad::new(crate::load::test_now());
    let (mut m, rxs) = stream_meters(&rig);
    let limit = 48_000;
    for f in &m.feeds {
        f.queue.frames.store(limit, Ordering::Release);
    }
    let batch: Batch = Arc::new(vec![block(0, 480, 4)]);
    for _ in 0..MAX_PENDING {
        let mut l = levels();
        l.push(&batch[0]);
        let head = l.cut(&rig.em, None).expect("the first frame goes at once");
        m.assembly.cut(head);
    }
    m.hand_off(&rig.em, Some(&batch), 480, None, &load, limit, true);
    assert!(rxs.iter().all(|rx| rx.try_recv().is_err()), "nothing sent");
    assert_eq!(m.ended, None);
    m.feeds[0].queue.gone.store(true, Ordering::Release);
    m.hand_off(&rig.em, Some(&batch), 480, None, &load, limit, true);
    assert_eq!(m.ended, Some(0));
    assert_eq!(m.queues().count(), 0);
}

/// A worker's queue reads gone once its thread has ended.
#[test]
fn a_worker_ending_marks_its_queue_gone() {
    let load = FanoutLoad::new(crate::load::test_now());
    let (answers, _rx) = std::sync::mpsc::channel();
    let (_sleeper, waker) = ac2_audio::timer::sleeper().expect("sleeper");
    let p = policy(Vec::new(), Vec::new());
    let part = Programme::part(captured(2), Declared::Stream, Arc::clone(&p), 0, 0..2, 0);
    let w = start(vec![part], p, &answers, &waker, 48_000, &load).expect("workers");
    let queue = Arc::clone(&w.feeds[0].queue);
    assert!(!queue.gone.load(Ordering::Acquire));
    drop(w);
    let until = Instant::now() + Duration::from_secs(5);
    while !queue.gone.load(Ordering::Acquire) {
        assert!(Instant::now() < until, "the worker's queue never read gone");
        std::thread::sleep(Duration::from_millis(5));
    }
}
