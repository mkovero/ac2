use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use tokio::sync::Semaphore;

use super::*;

// The worker tests run on paused time in one thread: the clock moves only once every task
// is idle, so a sleep in a test returns only after the worker has taken every want sent and
// every fetch has run as far as it can. On real time a loaded machine lets a fetch end and
// the worker start the next want before it has read a want sent earlier, and a pause that
// was meant to outlast a step can be outlasted by the step instead.

/// Waits until `cond` holds, for at most 10 s.
async fn until(what: &str, cond: impl Fn() -> bool) {
    let end = Instant::now() + Duration::from_secs(10);
    while !cond() {
        assert!(Instant::now() < end, "never: {what}");
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
}

/// Returns once the worker and every fetch are idle: the wants sent so far are queued or
/// started.
async fn settle() {
    tokio::time::sleep(Duration::from_millis(1)).await;
}

/// A session opening on many stored traces: never more than the window in flight, and
/// every one arrives.
#[tokio::test(start_paused = true)]
async fn many_traces_are_fetched_a_window_at_a_time() {
    let now = Arc::new(AtomicUsize::new(0));
    let most = Arc::new(AtomicUsize::new(0));
    let done = Arc::new(Mutex::new(Vec::new()));
    let (tx, rx) = mpsc::unbounded_channel();
    let worker = tokio::spawn(fetch_worker(
        rx,
        {
            let (now, most, done) = (now.clone(), most.clone(), done.clone());
            move |id, ()| {
                let (now, most, done) = (now.clone(), most.clone(), done.clone());
                async move {
                    let n = now.fetch_add(1, Ordering::SeqCst) + 1;
                    most.fetch_max(n, Ordering::SeqCst);
                    tokio::time::sleep(Duration::from_millis(5)).await;
                    now.fetch_sub(1, Ordering::SeqCst);
                    done.lock().unwrap().push(id);
                    Outcome::Settled
                }
            }
        },
        RETRY_PAUSE,
    ));
    for i in 0..40 {
        tx.send(Want::Fetch(TraceId(i), ())).unwrap();
    }
    until("all 40 fetched", || done.lock().unwrap().len() == 40).await;
    assert_eq!(most.load(Ordering::SeqCst), FETCH_WINDOW);
    let mut got = done.lock().unwrap().clone();
    got.sort_unstable_by_key(|t| t.0);
    assert_eq!(got, (0..40).map(TraceId).collect::<Vec<_>>());
    drop(tx);
    worker.await.unwrap();
}

/// A fetch that got no answer is asked again after the pause and its curve arrives; a
/// refusal is not asked again.
#[tokio::test(start_paused = true)]
async fn a_fetch_without_an_answer_is_tried_again_and_a_refusal_is_not() {
    let tries: Arc<Mutex<HashMap<TraceId, usize>>> = Arc::default();
    let arrived = Arc::new(Mutex::new(Vec::new()));
    let (tx, rx) = mpsc::unbounded_channel();
    let worker = tokio::spawn(fetch_worker(
        rx,
        {
            let (tries, arrived) = (tries.clone(), arrived.clone());
            move |id: TraceId, ()| {
                let (tries, arrived) = (tries.clone(), arrived.clone());
                async move {
                    let n = {
                        let mut t = tries.lock().unwrap();
                        let n = t.entry(id).or_insert(0);
                        *n += 1;
                        *n
                    };
                    // Trace 0 is refused; the others time out once, then arrive.
                    if id.0 == 0 {
                        return Outcome::Settled;
                    }
                    if n == 1 {
                        return Outcome::Failed;
                    }
                    arrived.lock().unwrap().push(id);
                    Outcome::Settled
                }
            }
        },
        Duration::from_millis(30),
    ));
    for i in 0..6 {
        tx.send(Want::Fetch(TraceId(i), ())).unwrap();
    }
    until("every curve after its retry", || {
        arrived.lock().unwrap().len() == 5
    })
    .await;
    tokio::time::sleep(Duration::from_millis(150)).await;
    let t = tries.lock().unwrap().clone();
    assert_eq!(t[&TraceId(0)], 1, "{t:?}");
    for i in 1..6 {
        assert_eq!(t[&TraceId(i)], 2, "{t:?}");
    }
    drop(tx);
    worker.await.unwrap();
}

/// A trace gone from the session is not tried again, however its fetch failed.
#[tokio::test(start_paused = true)]
async fn a_trace_gone_is_not_tried_again() {
    let tries = Arc::new(AtomicUsize::new(0));
    let (tx, rx) = mpsc::unbounded_channel();
    let worker = tokio::spawn(fetch_worker(
        rx,
        {
            let tries = tries.clone();
            move |_, ()| {
                tries.fetch_add(1, Ordering::SeqCst);
                async { Outcome::Failed }
            }
        },
        Duration::from_millis(50),
    ));
    tx.send(Want::Fetch(TraceId(1), ())).unwrap();
    until("the first try", || tries.load(Ordering::SeqCst) == 1).await;
    tx.send(Want::Gone(TraceId(1))).unwrap();
    tokio::time::sleep(Duration::from_millis(250)).await;
    assert_eq!(tries.load(Ordering::SeqCst), 1);
    drop(tx);
    worker.await.unwrap();
}

/// A newer want replaces one not started yet, and a trace in flight is not fetched again
/// until that fetch ends (its newest data lands last).
#[tokio::test(start_paused = true)]
async fn a_newer_want_replaces_a_waiting_one() {
    let gate = Arc::new(Semaphore::new(0));
    let seen = Arc::new(Mutex::new(Vec::new()));
    let (tx, rx) = mpsc::unbounded_channel();
    let worker = tokio::spawn(fetch_worker(
        rx,
        {
            let (gate, seen) = (gate.clone(), seen.clone());
            move |id: TraceId, job: u32| {
                let (gate, seen) = (gate.clone(), seen.clone());
                async move {
                    seen.lock().unwrap().push((id.0, job, "start"));
                    gate.acquire().await.unwrap().forget();
                    seen.lock().unwrap().push((id.0, job, "end"));
                    Outcome::Settled
                }
            }
        },
        RETRY_PAUSE,
    ));
    for i in 0..FETCH_WINDOW as u32 + 1 {
        tx.send(Want::Fetch(TraceId(i), 1)).unwrap();
    }
    until("the window full", || {
        seen.lock().unwrap().len() == FETCH_WINDOW
    })
    .await;
    let last = FETCH_WINDOW as u32;
    tx.send(Want::Fetch(TraceId(last), 2)).unwrap();
    tx.send(Want::Fetch(TraceId(0), 2)).unwrap();
    // Both wants queued before any slot frees: otherwise the worker may start trace 4's
    // older want in the first free slot.
    settle().await;
    gate.add_permits(100);
    let ends = || seen.lock().unwrap().iter().filter(|s| s.2 == "end").count();
    until("all ended", || ends() >= FETCH_WINDOW + 2).await;
    settle().await;
    let s = seen.lock().unwrap().clone();
    assert_eq!(ends(), FETCH_WINDOW + 2, "{s:?}");
    assert!(!s.contains(&(last, 1, "start")), "{s:?}");
    assert!(s.contains(&(last, 2, "end")), "{s:?}");
    let first_end = s.iter().position(|x| *x == (0, 1, "end")).unwrap();
    let second_start = s.iter().position(|x| *x == (0, 2, "start")).unwrap();
    assert!(first_end < second_start, "{s:?}");
    drop(tx);
    worker.await.unwrap();
}

/// The session's end stops its fetches in flight before the worker returns.
#[tokio::test(start_paused = true)]
async fn the_session_end_stops_fetches_in_flight() {
    struct Dropped(Arc<AtomicBool>);
    impl Drop for Dropped {
        fn drop(&mut self) {
            self.0.store(true, Ordering::SeqCst);
        }
    }
    let started = Arc::new(AtomicUsize::new(0));
    let dropped = Arc::new(AtomicBool::new(false));
    let (tx, rx) = mpsc::unbounded_channel();
    let worker = tokio::spawn(fetch_worker(
        rx,
        {
            let (started, dropped) = (started.clone(), dropped.clone());
            move |_, ()| {
                started.fetch_add(1, Ordering::SeqCst);
                let guard = Dropped(dropped.clone());
                async move {
                    let _guard = guard;
                    std::future::pending::<()>().await;
                    Outcome::Settled
                }
            }
        },
        RETRY_PAUSE,
    ));
    tx.send(Want::Fetch(TraceId(1), ())).unwrap();
    until("in flight", || started.load(Ordering::SeqCst) == 1).await;
    drop(tx);
    tokio::time::timeout(Duration::from_secs(2), worker)
        .await
        .unwrap()
        .unwrap();
    assert!(dropped.load(Ordering::SeqCst));
}

/// Each failure of the same want doubles the pause, up to the cap; a newer want for the
/// trace starts at once and its first retry waits the base pause again.
#[tokio::test(start_paused = true)]
async fn the_retry_pause_doubles_up_to_the_cap_and_a_new_want_starts_fresh() {
    let starts: Arc<Mutex<Vec<(Instant, u32)>>> = Arc::default();
    let (tx, rx) = mpsc::unbounded_channel();
    let worker = tokio::spawn(fetch_worker(
        rx,
        {
            let starts = starts.clone();
            move |_, job: u32| {
                starts.lock().unwrap().push((Instant::now(), job));
                async { Outcome::Failed }
            }
        },
        RETRY_PAUSE,
    ));
    let count = |job| starts.lock().unwrap().iter().filter(|s| s.1 == job).count();
    tx.send(Want::Fetch(TraceId(1), 1)).unwrap();
    while count(1) < 8 {
        tokio::time::sleep(Duration::from_secs(1)).await;
    }
    let asked = Instant::now();
    tx.send(Want::Fetch(TraceId(1), 2)).unwrap();
    while count(2) < 2 {
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    let s = starts.lock().unwrap().clone();
    let gaps: Vec<u64> = s[..8]
        .windows(2)
        .map(|w| (w[1].0 - w[0].0).as_secs())
        .collect();
    assert_eq!(gaps, [3, 6, 12, 24, 48, 60, 60]);
    assert!(RETRY_PAUSE_MAX == Duration::from_secs(60));
    let fresh: Vec<_> = s.iter().filter(|x| x.1 == 2).map(|x| x.0).collect();
    assert!(fresh[0] - asked < Duration::from_millis(200), "{s:?}");
    assert_eq!(fresh[1] - fresh[0], RETRY_PAUSE);
    drop(tx);
    worker.await.unwrap();
}

/// A trace shown another way (a refetch) goes ahead of the backlog of first fetches.
#[tokio::test(start_paused = true)]
async fn a_refetch_goes_ahead_of_the_backlog() {
    let gate = Arc::new(Semaphore::new(0));
    let starts = Arc::new(Mutex::new(Vec::new()));
    let (tx, rx) = mpsc::unbounded_channel();
    let worker = tokio::spawn(fetch_worker(
        rx,
        {
            let (gate, starts) = (gate.clone(), starts.clone());
            move |id: TraceId, ()| {
                let (gate, starts) = (gate.clone(), starts.clone());
                async move {
                    starts.lock().unwrap().push(id.0);
                    gate.acquire().await.unwrap().forget();
                    Outcome::Settled
                }
            }
        },
        RETRY_PAUSE,
    ));
    for i in 0..FETCH_WINDOW as u32 + 5 {
        tx.send(Want::Fetch(TraceId(i), ())).unwrap();
    }
    until("the window full", || {
        starts.lock().unwrap().len() == FETCH_WINDOW
    })
    .await;
    tx.send(Want::Refetch(TraceId(50), ())).unwrap();
    // The worker queues it before a slot frees.
    settle().await;
    gate.add_permits(1);
    until("one more started", || {
        starts.lock().unwrap().len() > FETCH_WINDOW
    })
    .await;
    settle().await;
    let s = starts.lock().unwrap().clone();
    assert_eq!(s.len(), FETCH_WINDOW + 1, "{s:?}");
    assert_eq!(s[FETCH_WINDOW], 50, "{s:?}");
    gate.add_permits(100);
    drop(tx);
    worker.await.unwrap();
}

/// A fetch for one want of a trace: (trace, job, "start" | "end"), and the job's outcome
/// from `fails` (jobs listed there fail).
type Seen = Arc<Mutex<Vec<(u32, u32, &'static str)>>>;

fn failing(
    seen: &Seen,
    gate: &Arc<Semaphore>,
    fails: &'static [u32],
) -> impl Fn(TraceId, u32) -> std::pin::Pin<Box<dyn Future<Output = Outcome> + Send>> + use<> {
    let (seen, gate) = (seen.clone(), gate.clone());
    move |id, job| {
        let (seen, gate) = (seen.clone(), gate.clone());
        Box::pin(async move {
            seen.lock().unwrap().push((id.0, job, "start"));
            gate.acquire().await.unwrap().forget();
            seen.lock().unwrap().push((id.0, job, "end"));
            if fails.contains(&job) {
                Outcome::Failed
            } else {
                Outcome::Settled
            }
        })
    }
}

/// A trace gone and wanted again while its old fetch is in flight: the old fetch's failure
/// neither requeues it nor runs over the new want, which starts once the old one ended.
#[tokio::test(start_paused = true)]
async fn an_old_failure_after_gone_and_wanted_again_is_not_retried() {
    let seen: Seen = Arc::default();
    let gate = Arc::new(Semaphore::new(0));
    let (tx, rx) = mpsc::unbounded_channel();
    let worker = tokio::spawn(fetch_worker(
        rx,
        failing(&seen, &gate, &[1]),
        Duration::from_millis(20),
    ));
    tx.send(Want::Fetch(TraceId(1), 1)).unwrap();
    until("in flight", || seen.lock().unwrap().len() == 1).await;
    tx.send(Want::Gone(TraceId(1))).unwrap();
    tx.send(Want::Fetch(TraceId(1), 2)).unwrap();
    settle().await;
    gate.add_permits(100);
    until("the new want done", || {
        seen.lock().unwrap().contains(&(1, 2, "end"))
    })
    .await;
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert_eq!(
        *seen.lock().unwrap(),
        [
            (1, 1, "start"),
            (1, 1, "end"),
            (1, 2, "start"),
            (1, 2, "end")
        ]
    );
    drop(tx);
    worker.await.unwrap();
}

/// A newer want while a retry's pause runs replaces the retry: exactly one fetch starts.
#[tokio::test(start_paused = true)]
async fn a_newer_want_during_a_retry_pause_starts_one_fetch() {
    let seen: Seen = Arc::default();
    let gate = Arc::new(Semaphore::new(100));
    let (tx, rx) = mpsc::unbounded_channel();
    let worker = tokio::spawn(fetch_worker(
        rx,
        failing(&seen, &gate, &[1]),
        Duration::from_millis(200),
    ));
    tx.send(Want::Fetch(TraceId(1), 1)).unwrap();
    until("the first try failed", || seen.lock().unwrap().len() == 2).await;
    tokio::time::sleep(Duration::from_millis(30)).await;
    tx.send(Want::Fetch(TraceId(1), 2)).unwrap();
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert_eq!(
        *seen.lock().unwrap(),
        [
            (1, 1, "start"),
            (1, 1, "end"),
            (1, 2, "start"),
            (1, 2, "end")
        ]
    );
    drop(tx);
    worker.await.unwrap();
}

/// Which failures are asked again: only those that got no answer.
#[test]
fn only_a_fetch_without_an_answer_is_asked_again() {
    use ac2_proto::{CtrlError, ErrorCode, ProtoError};
    use ac2_zmq::Error as Zmq;
    let refused = |code| {
        ClientError::Daemon(ProtoError {
            code,
            msg: String::new(),
            detail: None,
        })
    };
    let failed = [
        ClientError::Timeout {
            op: "trace.get",
            attempts: 3,
            asked: ac2_client::Asked::Read,
        },
        ClientError::Silent {
            op: "trace.get",
            silent: Duration::from_secs(3),
        },
        ClientError::NoKeepalives {
            op: "trace.get",
            waited: Duration::from_secs(3),
        },
        ClientError::Restarted { op: "trace.get" },
        ClientError::DataRefused { limit: 8 },
        ClientError::Zmq(Zmq::WouldBlock),
        ClientError::Zmq(Zmq::HostUnreachable),
        ClientError::Zmq(Zmq::Zmq {
            errno: 104,
            message: "connection reset".into(),
        }),
    ];
    let settled = [
        refused(ErrorCode::NotFound),
        refused(ErrorCode::Unsupported),
        refused(ErrorCode::Internal),
        refused(ErrorCode::TooLarge),
        ClientError::VersionMismatch {
            daemon: 1,
            client: 2,
        },
        ClientError::Encode(CtrlError::TooLarge { bytes: 1, id: None }),
        ClientError::UnexpectedReply {
            op: "trace.get",
            got: "ack",
        },
        ClientError::GridMismatch { asked: 1, got: 2 },
        ClientError::Closed,
        ClientError::Zmq(Zmq::ContextTerminated),
        ClientError::Zmq(Zmq::InvalidArgument("x")),
        ClientError::NotPaired {
            host: "h".into(),
            missing: "m".into(),
        },
        ClientError::Keys("k".into()),
        ClientError::Snapshot("s".into()),
        ClientError::Io {
            path: "p".into(),
            source: std::io::Error::other("io"),
        },
        ClientError::NotAuthorized {
            fingerprint: "f".into(),
            key: "k".into(),
        },
        ClientError::Invalid("i".into()),
        ClientError::TooLarge {
            op: "trace.get",
            bytes: 1,
        },
    ];
    for e in &failed {
        assert_eq!(outcome(e), Outcome::Failed, "{e}");
    }
    for e in &settled {
        assert_eq!(outcome(e), Outcome::Settled, "{e}");
    }
}

/// A curve comes again when it is served another way or a pane marks peaks it came without,
/// each time with the peaks now marked; peaks nobody marks any more fetch nothing.
#[test]
fn a_curve_is_fetched_again_for_peaks_it_came_without() {
    let mut meta = {
        let mut t = ac2_proto::samples::state().traces;
        t.retain(|t| t.kind == TraceKind::Transfer);
        t.remove(0)
    };
    let (tx, mut rx) = mpsc::unbounded_channel();
    let mut c = Curves::new(tx, &TracePeaksWanted::new());
    let mut said = || match rx.try_recv() {
        Ok(Want::Fetch(_, CurveJob::Trace(_, p))) => Some((false, p)),
        Ok(Want::Refetch(_, CurveJob::Trace(_, p))) => Some((true, p)),
        Ok(w) => panic!("{w:?}"),
        Err(_) => None,
    };
    c.follow(std::slice::from_ref(&meta)).unwrap();
    assert_eq!(said(), Some((false, vec![])));
    let wanted = |m: &[Option<f32>]| [(meta.id, m.to_vec())].into_iter().collect();
    let (one, two) = (wanted(&[Some(0.5)]), wanted(&[Some(0.6), None]));
    c.want_peaks(&one).unwrap();
    assert_eq!(said(), Some((true, vec![Some(0.5)])));
    c.want_peaks(&one).unwrap();
    c.want_peaks(&TracePeaksWanted::new()).unwrap();
    c.want_peaks(&one).unwrap();
    assert_eq!(said(), None, "held");
    c.want_peaks(&two).unwrap();
    assert_eq!(said(), Some((true, vec![Some(0.6), None])));
    meta.edit.smoothing = match meta.edit.smoothing {
        Some(_) => None,
        None => Some(Smoothing {
            fraction: ac2_proto::model::SmoothingFraction::Sixth,
            mode: ac2_proto::model::SmoothingMode::Magnitude,
        }),
    };
    c.follow(std::slice::from_ref(&meta)).unwrap();
    assert_eq!(said(), Some((true, vec![Some(0.6), None])));
    // A crosstalk input's curve is in the data alone; its count in the metadata moves.
    meta.crosstalk_mic_rev += 1;
    c.follow(std::slice::from_ref(&meta)).unwrap();
    assert_eq!(said(), Some((true, vec![Some(0.6), None])));
    c.follow(std::slice::from_ref(&meta)).unwrap();
    assert_eq!(said(), None);
    // A session's worker gone is said, not swallowed.
    drop(rx);
    assert!(c.want_peaks(&one).is_err());
}
