use super::*;

const MS: Duration = Duration::from_millis(1);

fn close(a: Duration, b: Duration) -> bool {
    a.abs_diff(b) < Duration::from_micros(1)
}

#[test]
fn busy_time_adds_up_and_the_peak_is_the_worst_pass_against_its_budget() {
    let t = test_now();
    let m = PassMeter::default();
    m.pass(t, t + 2 * MS, Some(10 * MS));
    m.pass(t + 10 * MS, t + 16 * MS, Some(20 * MS));
    m.pass(t + 30 * MS, t + 35 * MS, None);
    let (busy, peak) = m.take(t + 130 * MS).expect("passes ran");
    assert!(close(busy, 13 * MS), "{busy:?}");
    assert_eq!(peak, Some(0.3), "6 of 20 ms is worse than 2 of 10");
    let share = busy_share(busy, 130 * MS).expect("a span");
    assert!((share - 0.1).abs() < 1e-6, "{share}");
    assert_eq!(
        m.take(t + 140 * MS),
        None,
        "a take starts again; no pass since"
    );
}

#[test]
fn a_pass_with_a_budget_that_took_nothing_is_a_zero_peak_not_none() {
    let t = test_now();
    let m = PassMeter::default();
    m.pass(t, t, Some(10 * MS));
    assert_eq!(m.take(t).map(|r| r.1), Some(Some(0.0)));
    m.pass(t, t + MS, Some(Duration::ZERO));
    assert_eq!(
        m.take(t + MS).map(|r| r.1),
        Some(None),
        "no budget, no share"
    );
}

#[test]
fn a_pass_longer_than_its_budget_peaks_past_one_but_its_share_does_not() {
    let t = test_now();
    let m = PassMeter::default();
    m.pass(t, t + 30 * MS, Some(20 * MS));
    assert_eq!(m.take(t + 30 * MS).expect("a pass").1, Some(1.5));
    assert_eq!(busy_share(30 * MS, Duration::ZERO), None);
    assert_eq!(busy_share(30 * MS + 3 * MS / 1000, 30 * MS), Some(1.0));
}

#[test]
fn a_long_pass_is_busy_in_every_window_it_spans() {
    // A 2.5 s pass begun just after a read, read at 1 s and 2 s, ended at 2.5 s.
    let t = test_now();
    let m = PassMeter::default();
    m.begin(t);
    let s = Duration::from_secs(1);
    let w1 = m.take(t + s).expect("a pass under way");
    let w2 = m.take(t + 2 * s).expect("still under way");
    m.end(t, t + 2 * s + s / 2, Some(10 * MS));
    let w3 = m.take(t + 3 * s).expect("ended in this window");
    assert!(close(w1.0, s) && close(w2.0, s), "{w1:?} {w2:?}");
    assert!(
        close(w3.0, s / 2),
        "only what followed the last read: {w3:?}"
    );
    assert_eq!((w1.1, w2.1), (None, None), "no peak until it ends");
    assert_eq!(
        w3.1,
        Some(250.0),
        "its peak is the whole pass against its budget"
    );
    let shares = [w1.0, w2.0, w3.0].map(|b| busy_share(b, s).expect("a span"));
    assert!(shares.iter().all(|&x| x <= 1.0), "{shares:?}");
}

#[test]
fn a_pass_straddling_a_read_is_split_at_the_read() {
    let t = test_now();
    let m = PassMeter::default();
    m.pass(t, t + 4 * MS, None);
    m.begin(t + 8 * MS);
    let first = m.take(t + 10 * MS).expect("passes");
    m.end(t + 8 * MS, t + 15 * MS, None);
    let second = m.take(t + 20 * MS).expect("the pass ended");
    assert!(
        close(first.0, 6 * MS),
        "4 ms whole + 2 ms to the read: {first:?}"
    );
    assert!(
        close(second.0, 5 * MS),
        "the 5 ms after the read: {second:?}"
    );
}

#[test]
fn a_thread_that_ran_no_pass_reads_none() {
    let t = test_now();
    let m = PassMeter::default();
    assert_eq!(m.take(t), None);
    let l = FanoutLoad::new(t);
    let r = l.read(t + MS);
    assert_eq!((r.fanout, r.jobs, r.queue), (None, None, None));
    let q = Arc::new(Queue::default());
    l.watch(&q);
    let r = l.read(t + 2 * MS);
    assert_eq!(r.jobs, None, "a job that ran no pass");
    assert_eq!(r.queue, None, "no hand-off recorded a fill");
}

#[test]
fn a_pass_left_under_way_ends_when_its_thread_leaves() {
    let t = test_now();
    let m = PassMeter::default();
    {
        let _end = m.ends_on_exit();
        m.begin(t);
    }
    assert!(m.take(Instant::now()).is_some(), "the pass that ran");
    assert_eq!(m.take(Instant::now()), None, "and nothing after it");
    {
        let _end = m.ends_on_exit();
        m.pass(t, t + MS, None);
    }
    assert!(m.take(Instant::now()).is_some());
    assert_eq!(
        m.take(Instant::now()),
        None,
        "an ended pass is not ended again"
    );
}

#[test]
fn a_read_waits_for_a_pass_being_ended_and_sees_it_whole() {
    // The end's claim made, its sums not yet added: the read must not take the window
    // without them.
    let t = test_now();
    let m = Arc::new(PassMeter::default());
    m.begin(t);
    let claimed = m.counted_to.load(Ordering::Relaxed) | ENDING;
    m.counted_to.store(claimed, Ordering::Relaxed);
    let reader = {
        let m = Arc::clone(&m);
        std::thread::spawn(move || m.take(t + 10 * MS))
    };
    std::thread::sleep(Duration::from_millis(20));
    assert!(!reader.is_finished(), "the read waits for the clear");
    m.busy_ns.fetch_add(4_000_000, Ordering::Relaxed);
    m.passes.fetch_add(1, Ordering::Relaxed);
    m.counted_to.store(IDLE, Ordering::Release);
    let (busy, _) = reader.join().expect("reader").expect("the pass");
    assert_eq!(busy, 4 * MS);
    assert_eq!(m.take(t + 20 * MS), None);
}

const P: Duration = Duration::from_millis(20);

fn hand_off_at(l: &FanoutLoad, t: Instant, woke: Duration, pass: Duration) {
    l.passes.begin(t + woke);
    l.hand_off(t + woke, t, t + woke + pass, P);
}

#[test]
fn a_wake_late_by_under_a_cadence_with_a_short_pass_is_not_late() {
    let t = test_now();
    let l = FanoutLoad::new(t);
    hand_off_at(&l, t, 11 * MS, MS / 5);
    hand_off_at(&l, t, 19 * MS, MS / 2);
    assert_eq!(l.late.load(Ordering::Relaxed), 0);
}

#[test]
fn a_wake_a_whole_cadence_late_or_a_pass_past_it_is_late() {
    let t = test_now();
    let l = FanoutLoad::new(t);
    hand_off_at(&l, t, P, MS / 10);
    assert_eq!(l.late.load(Ordering::Relaxed), 1, "overslept a cadence");
    hand_off_at(&l, t, Duration::ZERO, 21 * MS);
    assert_eq!(l.late.load(Ordering::Relaxed), 2, "a pass past the cadence");
    let peak = l.read(t + 30 * MS).fanout.expect("passes").1;
    assert_eq!(peak, Some(1.05), "its time against the cadence");
}

#[test]
fn a_hop_wake_just_before_its_target_is_judged_against_the_cadence() {
    // The hop moved the wake to 50 us before a block's end; the pass takes 300 us.
    let t = test_now();
    let l = FanoutLoad::new(t);
    let us = Duration::from_micros(1);
    let woke = t + 30 * us;
    l.passes.begin(woke);
    l.hand_off(woke, t, woke + 300 * us, P);
    assert_eq!(l.late.load(Ordering::Relaxed), 0);
    let peak = l.read(t + MS).fanout.expect("a pass").1.expect("a peak");
    assert!((peak - 0.015).abs() < 1e-9, "300 us of 20 ms: {peak}");
}

#[test]
fn the_busiest_job_and_the_fullest_queue_are_read_and_ended_jobs_dropped() {
    let t = test_now();
    let l = FanoutLoad::new(t);
    assert_eq!(l.read(t).jobs, None, "no job");
    assert_eq!(l.read(t).queue, None);
    let a = Arc::new(Queue::default());
    let b = Arc::new(Queue::default());
    l.watch(&a);
    l.watch(&b);
    a.busy.pass(t, t + 3 * MS, Some(4 * MS));
    b.busy.pass(t, t + 7 * MS, Some(20 * MS));
    l.queue_fill(0.0);
    l.queue_fill(0.5);
    l.queue_fill(0.25);
    l.lost_blocks.fetch_add(4, Ordering::Relaxed);
    let r = l.read(t + 10 * MS);
    let (busy, peak) = r.jobs.expect("jobs ran");
    assert!(close(busy, 7 * MS), "busiest job: {busy:?}");
    assert_eq!(peak, Some(0.75), "worst pass of any");
    assert_eq!(r.queue, Some(0.5));
    assert_eq!(r.lost_blocks, 4);
    l.queue_fill(0.0);
    let r = l.read(t + 20 * MS);
    assert_eq!(r.queue, Some(0.0), "the fill starts again; counts do not");
    assert_eq!(r.lost_blocks, 4);
    drop((a, b));
    assert_eq!(l.read(t + 30 * MS).jobs, None, "the jobs ended");
}

#[test]
fn time_counted_without_a_pass_in_the_window_is_kept() {
    let t = test_now();
    let m = PassMeter::default();
    m.busy_ns.fetch_add(3_000_000, Ordering::Relaxed);
    assert_eq!(m.take(t), Some((3 * MS, None)), "busy time alone");
    m.peak_ppm.fetch_max(500_001, Ordering::Relaxed);
    assert_eq!(m.take(t), Some((Duration::ZERO, Some(0.5))), "a peak alone");
    assert_eq!(m.take(t), None);
}

#[test]
fn a_mark_never_carries_the_ending_bit() {
    let far = test_now() + Duration::from_secs(u64::MAX / 1_000_000_000);
    assert_eq!(mark(far), ENDING - 1);
}
