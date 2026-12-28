use super::*;

#[test]
fn stats_match_a_per_channel_scan() {
    let data: Vec<f32> = (0..300)
        .map(|i| ((i * 37 % 101) as f32 - 50.0) / 51.0)
        .collect();
    let b = Block::new(0, 100, 3, BlockFlags::NONE, 0, data.clone());
    for ch in 0..3 {
        let (s, p) = data
            .iter()
            .skip(ch)
            .step_by(3)
            .fold((0.0f64, 0.0f32), |(s, p), v| {
                (s + f64::from(*v) * f64::from(*v), p.max(v.abs()))
            });
        assert_eq!(b.stats[ch], ChanStats { sum_sq: s, peak: p });
    }
}

#[test]
fn handoff_follows_the_faster_of_publish_and_meter_rates_but_not_below_a_block() {
    let ms = |d: Duration| (d.as_secs_f64() * 1000.0 * 10.0).round() / 10.0;
    assert_eq!(ms(handoff_period(60, None)), 16.7);
    assert_eq!(ms(handoff_period(30, None)), 16.7);
    assert_eq!(ms(handoff_period(120, None)), 8.3);
    let long_block = Duration::from_secs_f64(2048.0 / 48_000.0);
    assert_eq!(handoff_period(60, Some(long_block)), long_block);
}

#[test]
fn a_stream_is_stopped_after_twenty_periods_but_never_under_a_second_nor_when_stepped() {
    let p = |frames: u32| Some(Duration::from_secs_f64(f64::from(frames) / 48_000.0));
    assert_eq!(
        stall_after(Delivery::Device, p(128)),
        Some(Duration::from_secs(1))
    );
    assert_eq!(
        stall_after(Delivery::Device, None),
        Some(Duration::from_secs(1))
    );
    let long = stall_after(Delivery::Device, p(8192)).unwrap_or_default();
    assert!((long.as_secs_f64() - 20.0 * 8192.0 / 48_000.0).abs() < 1e-6);
    assert_eq!(stall_after(Delivery::Stepped, p(128)), None);
}

#[test]
fn older_blocks_of_a_hand_off_are_stamped_earlier_by_the_audio_after_them() {
    let mut batch: Vec<Block> = (0..3)
        .map(|i| {
            Block::new(
                i * 480,
                480,
                1,
                BlockFlags::NONE,
                1_000_000_000,
                vec![0.0; 480],
            )
        })
        .collect();
    stamp_arrivals(&mut batch, 48_000.0);
    let walls: Vec<u64> = batch.iter().map(|b| b.wall_ns).collect();
    assert_eq!(walls, [980_000_000, 990_000_000, 1_000_000_000]);
}

#[test]
fn a_job_with_no_room_loses_the_batch_and_it_is_counted() {
    let (tx, rx) = std::sync::mpsc::channel();
    let queue = Arc::new(Queue::default());
    let feed = JobFeed {
        tx,
        queue: Arc::clone(&queue),
        thread: std::thread::current(),
        per_period: None,
    };
    let mut jobs = BTreeMap::from([(1u64, feed)]);
    let load = FanoutLoad::new(Instant::now());
    load.watch(&queue);
    let batch: Batch = Arc::new(
        (0..4)
            .map(|i| Block::new(i * 480, 480, 1, BlockFlags::NONE, 0, vec![0.0; 480]))
            .collect(),
    );
    // The job has a quarter of its bound queued: the batch fits, and the fill is read.
    let limit = 96_000u64;
    queue.frames.store(limit / 4, Ordering::SeqCst);
    deliver(&mut jobs, &batch, 1920, limit, &load, true);
    assert!(rx.try_recv().is_ok(), "handed on");
    let r = load.read(Instant::now());
    assert_eq!(r.lost_blocks, 0);
    let fill = r.queue.expect("a job");
    assert!(
        (fill - (24_000.0 + 1920.0) / 96_000.0).abs() < 1e-6,
        "{fill}"
    );
    // Its queue is full: the batch's four blocks are lost to it, and counted.
    queue.frames.store(limit, Ordering::SeqCst);
    deliver(&mut jobs, &batch, 1920, limit, &load, true);
    assert!(rx.try_recv().is_err(), "nothing handed on");
    let r = load.read(Instant::now());
    assert_eq!(r.lost_blocks, 4);
    assert_eq!(r.queue, Some(1.0), "a job losing blocks is a full queue");
    assert_eq!(jobs.len(), 1, "the job stays attached and sees the gap");
    // A replay's queues wait for room: their fill is no share of load.
    queue.frames.store(limit / 2, Ordering::SeqCst);
    deliver(&mut jobs, &batch, 1920, limit, &load, false);
    assert_eq!(load.read(Instant::now()).queue, None);
}

#[test]
fn a_stopped_fanout_reads_no_pass() {
    use ac2_audio::{DuplexRequest, FakeBackend, FakeConfig, MaxLevel};
    let backend = FakeBackend::new(FakeConfig::default()).expect("fake");
    let req = DuplexRequest::new(vec![0], 1, MaxLevel::from_peak_db(-6.0).expect("level"));
    let (stream, _drive) = backend.open_manual(req).expect("open");
    let (to_control, _control) = std::sync::mpsc::channel();
    let f = Fanout::spawn(stream, StreamEpoch(1), to_control, 60, false, None).expect("fan-out");
    let load = Arc::clone(&f.load);
    std::thread::sleep(Duration::from_millis(50));
    // The stop is a message: its pass begins and the thread leaves without the loop's end.
    f.stop();
    assert!(load.read(Instant::now()).fanout.is_some(), "it ran");
    std::thread::sleep(Duration::from_millis(20));
    assert_eq!(
        load.read(Instant::now()).fanout,
        None,
        "no pass after the stop"
    );
}

/// Runs one input's meters over `(level dBFS, seconds)` steps from silence, `frames` a
/// block; after each block `f` gets the seconds into the last step (below 0 before it),
/// the τ = 1 s and τ = 0.2 s levels and whether the reading counts as settled.
fn meter_run(rate: f64, frames: u32, steps: &[(f64, f64)], mut f: impl FnMut(f64, f64, f64, bool)) {
    let meters = InputMeters::new(1, rate as u32);
    let mut ms = [(0.0, 0.0)];
    let mut block = Block::new(
        0,
        frames,
        1,
        BlockFlags::NONE,
        0,
        vec![0.0; frames as usize],
    );
    let last: f64 = steps[..steps.len() - 1].iter().map(|s| s.1).sum();
    for &(level, seconds) in steps {
        block.stats[0].sum_sq = ac2_core::leq::mean_square(level) * f64::from(frames);
        for _ in 0..(seconds * rate / f64::from(frames)).round() as u64 {
            update_input_meters(&meters, &mut ms, &block, rate);
            block.start_sample += u64::from(frames);
            f(
                block.start_sample as f64 / rate - last,
                ac2_core::spectrum::power_dbfs(ms[0].0),
                ac2_core::spectrum::power_dbfs(ms[0].1),
                meters.settled(0, rate),
            );
        }
    }
}

const TONE: f64 = -20.0;

/// A thump, a pause, then the calibrator: every settled reading taken once the tone has
/// been on for longer than the meters need to notice a change (0.2 s) is the tone's level.
#[test]
fn a_settled_reading_is_the_level_of_the_tone_whatever_came_before_it() {
    let (mut worst, mut instant, mut slowest) = (0.0f64, 0.0f64, 0.0f64);
    for (rate, frames) in [(48_000.0, 1024), (96_000.0, 1024), (96_000.0, 4096)] {
        for loud in [-60.0, -30.0, -20.5, -19.5, -17.0, -10.0, 0.0] {
            for quiet in [
                -120.0, -60.0, -40.0, -30.0, -26.0, -24.0, -22.0, -20.11, -19.89,
            ] {
                for thump in [0.05, 0.5, 5.0] {
                    for pause in [0.0, 0.05, 0.1, 0.2, 0.3, 0.5, 0.7, 1.0, 1.5, 2.0, 3.0, 6.0] {
                        let steps = [(loud, thump), (quiet, pause), (TONE, 11.0)];
                        let mut first = f64::INFINITY;
                        meter_run(rate, frames, &steps, |t, slow, fast, settled| {
                            // A change shows only once the fast mean has moved by the
                            // tolerance: until then the level before it is what reads.
                            if t < 0.2 {
                                return;
                            }
                            let off = (slow - TONE).abs();
                            if (fast - slow).abs() <= METER_AGREE_DB {
                                instant = instant.max(off);
                            }
                            if settled {
                                worst = worst.max(off);
                                first = first.min(t);
                            }
                        });
                        slowest = slowest.max(first);
                    }
                }
            }
        }
    }
    println!(
        "worst {worst:.4} dB, by one instant's agreement {instant:.2} dB, last {slowest:.2} s"
    );
    assert!(worst <= 0.1, "{worst} dB");
    assert!(
        instant > 3.0,
        "the sweep holds no false crossing: {instant} dB"
    );
    assert!(slowest < 10.5, "{slowest} s");
}

#[test]
fn a_tone_in_silence_settles_within_six_seconds() {
    for (rate, frames) in [(48_000.0, 64), (48_000.0, 1024), (96_000.0, 256)] {
        let (mut agreed, mut settled) = (f64::INFINITY, f64::INFINITY);
        meter_run(
            rate,
            frames,
            &[(-120.0, 2.0), (TONE, 8.0)],
            |t, slow, fast, ok| {
                if t > 0.0 && (fast - slow).abs() <= METER_AGREE_DB {
                    agreed = agreed.min(t);
                }
                if t > 0.0 && ok {
                    settled = settled.min(t);
                }
            },
        );
        println!("{rate} Hz / {frames}: agreed after {agreed:.2} s, settled after {settled:.2} s");
        assert!(settled < 6.0, "{settled} s");
    }
}

#[test]
fn lost_audio_and_an_input_without_signal_leave_no_settled_reading() {
    let rate = 48_000.0;
    let meters = InputMeters::new(1, rate as u32);
    let mut ms = [(0.0, 0.0)];
    let mut feed = |level: f64, seconds: f64, first: BlockFlags| {
        let mut b = Block::new(0, 480, 1, first, 0, vec![0.0; 480]);
        b.stats[0].sum_sq = ac2_core::leq::mean_square(level) * 480.0;
        for _ in 0..(seconds * 100.0).round() as u64 {
            update_input_meters(&meters, &mut ms, &b, rate);
            b.flags = BlockFlags::NONE;
        }
        meters.settled(0, rate)
    };
    assert!(!feed(-85.0, 20.0, BlockFlags::NONE));
    assert!(feed(TONE, 8.0, BlockFlags::NONE));
    assert!(!feed(TONE, 0.9, BlockFlags::XRUN));
    assert!(feed(TONE, 0.2, BlockFlags::NONE));
}

/// The kept recording is the newest second of each channel in order, through the ring's end,
/// for blocks shorter and longer than it, and what there is before a second was captured.
#[test]
fn the_recording_is_the_newest_second_of_each_channel() {
    let sample = |ch: usize, i: usize| (i * 2 + ch) as f32;
    for frames in [30, 100, 250] {
        let mut r = Recent::new(2, 100);
        assert_eq!(r.of(0), Vec::<f64>::new());
        for n in 1..8 {
            let block: Vec<f32> = ((n - 1) * frames..n * frames)
                .flat_map(|i| [sample(0, i), sample(1, i)])
                .collect();
            r.push(&block);
            let end = n * frames;
            for ch in [0, 1] {
                let want: Vec<f64> = (end.saturating_sub(100)..end)
                    .map(|i| f64::from(sample(ch, i)))
                    .collect();
                assert_eq!(r.of(ch), want, "{frames} × {n}, channel {ch}");
            }
        }
    }
}
