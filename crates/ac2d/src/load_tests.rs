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
    let l = FanoutLoad::new(t, false);
    let r = l.read(t + MS);
    assert_eq!((r.fanout, r.jobs, r.queue), (None, None, None));
    let q = Arc::new(Queue::default());
    l.watch(&q);
    let r = l.read(t + 2 * MS);
    assert_eq!(r.jobs, None, "a job that ran no pass");
    assert_eq!(r.queue, Some(0.0), "an empty queue is a fill of nothing");
}

#[test]
fn an_overslept_or_slow_hand_off_is_late_and_its_budget_is_the_interval_it_scheduled() {
    let t = test_now();
    let l = FanoutLoad::new(t, false);
    let on_time = |woke, done, next| {
        l.passes.begin(t + woke * MS);
        l.hand_off(t + woke * MS, t, t + done * MS, t + next * MS);
    };
    // Woke on time, done in 2 of the 6 ms to the next hand-off.
    on_time(0, 2, 6);
    assert_eq!(l.late.load(Ordering::Relaxed), 0);
    // Slow: still busy when the next hand-off was due.
    on_time(0, 7, 6);
    assert_eq!(l.late.load(Ordering::Relaxed), 1);
    // Overslept 20 ms; the schedule starts again 5 ms after the wake.
    on_time(20, 21, 25);
    assert_eq!(l.late.load(Ordering::Relaxed), 2);
    let peak = l
        .read(t + 30 * MS)
        .fanout
        .expect("passes")
        .1
        .expect("a peak");
    assert!(
        (peak - 7.0 / 6.0).abs() < 1e-6,
        "the slow pass against 6 ms: {peak}"
    );
}

#[test]
fn the_busiest_job_and_the_fullest_queue_are_read_and_ended_jobs_dropped() {
    let t = test_now();
    let l = FanoutLoad::new(t, false);
    assert_eq!(l.read(t).jobs, None, "no job");
    assert_eq!(l.read(t).queue, None);
    let a = Arc::new(Queue::default());
    let b = Arc::new(Queue::default());
    l.watch(&a);
    l.watch(&b);
    a.busy.pass(t, t + 3 * MS, Some(4 * MS));
    b.busy.pass(t, t + 7 * MS, Some(20 * MS));
    l.queue_fill(0.25);
    l.queue_fill(0.5);
    l.lost_blocks.fetch_add(4, Ordering::Relaxed);
    let r = l.read(t + 10 * MS);
    let (busy, peak) = r.jobs.expect("jobs ran");
    assert!(close(busy, 7 * MS), "busiest job: {busy:?}");
    assert_eq!(peak, Some(0.75), "worst pass of any");
    assert_eq!(r.queue, Some(0.5));
    assert_eq!(r.lost_blocks, 4);
    let r = l.read(t + 20 * MS);
    assert_eq!(r.queue, Some(0.0), "the fill starts again; counts do not");
    assert_eq!(r.lost_blocks, 4);
    drop((a, b));
    assert_eq!(l.read(t + 30 * MS).jobs, None, "the jobs ended");
}

#[test]
fn a_replay_queue_is_back_pressure_not_load() {
    let t = test_now();
    let l = FanoutLoad::new(t, true);
    let q = Arc::new(Queue::default());
    l.watch(&q);
    l.queue_fill(1.0);
    assert_eq!(l.read(t + MS).queue, None);
}
