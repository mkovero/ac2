use std::sync::atomic::AtomicUsize;

use super::*;
use ac2_proto::{decode_request, encode_reply};

/// A daemon stand-in on a ROUTER: answers `hello`, counts every `grid.get` and answers it
/// after `delay` with `answer(n)` for the n-th one (from 0); everything else goes unanswered.
struct Daemon {
    grid_gets: Arc<AtomicUsize>,
    stop: Arc<AtomicUsize>,
    thread: Option<std::thread::JoinHandle<()>>,
    _dir: tempfile::TempDir,
    _ctx: Context,
    cfg: Option<ClientConfig>,
}

impl Drop for Daemon {
    fn drop(&mut self) {
        self.stop.store(1, Ordering::Relaxed);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

fn daemon(
    delay: Duration,
    answer: impl Fn(usize) -> Result<ReplyBody, ProtoError> + Send + 'static,
) -> Daemon {
    use std::os::unix::fs::PermissionsExt;
    let t = tempfile::tempdir().unwrap();
    let dir = t.path().join("run");
    std::fs::create_dir(&dir).unwrap();
    std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700)).unwrap();
    let eps = crate::Endpoints::local_in(&dir);
    let ctx = Context::new().unwrap();
    let router = ctx.socket(SocketType::Router).unwrap();
    router.bind(&eps.ctrl).unwrap();
    let data = ctx.socket(SocketType::Router).unwrap();
    data.bind(&eps.data).unwrap();
    let grid_gets = Arc::new(AtomicUsize::new(0));
    let stop = Arc::new(AtomicUsize::new(0));
    let thread = std::thread::spawn({
        let grid_gets = grid_gets.clone();
        let stop = stop.clone();
        move || {
            let _data = data;
            while stop.load(Ordering::Relaxed) == 0 {
                let Some(m) = router.recv_timeout(Duration::from_millis(20)).unwrap() else {
                    continue;
                };
                let f = m.frames();
                let req = decode_request(&f[f.len() - 1]).unwrap();
                let result = match req.cmd {
                    Command::Hello { .. } => match ac2_proto::samples::replies().remove(1) {
                        Ok(w @ ReplyBody::Welcome(_)) => Ok(w),
                        other => panic!("sample is not a welcome: {other:?}"),
                    },
                    Command::GridGet { .. } => {
                        let n = grid_gets.fetch_add(1, Ordering::SeqCst);
                        std::thread::sleep(delay);
                        answer(n)
                    }
                    _ => continue,
                };
                let reply = Reply::new(req.id, result);
                router
                    .send(&[f[0].clone(), encode_reply(&reply).unwrap()])
                    .unwrap();
            }
        }
    });
    let mut cfg = ClientConfig::new(eps, "grid test");
    cfg.context = Some(ctx.clone());
    Daemon {
        grid_gets,
        stop,
        thread: Some(thread),
        _dir: t,
        _ctx: ctx,
        cfg: Some(cfg),
    }
}

fn grid() -> GridDef {
    ac2_proto::samples::log_grid()
}

/// Many callers asking for one grid at once (a session's stored traces sharing it) cost the
/// daemon one `grid.get`, and every caller gets the grid.
#[tokio::test(flavor = "multi_thread")]
async fn concurrent_calls_for_one_grid_send_one_request() {
    let mut d = daemon(Duration::from_millis(200), |_| {
        Ok(ReplyBody::Grid(ac2_proto::samples::log_grid()))
    });
    let c = Client::connect(d.cfg.take().unwrap()).await.unwrap();
    let id = grid().id();
    let calls: Vec<_> = (0..12)
        .map(|_| {
            let c = c.clone();
            tokio::spawn(async move { c.grid(id).await })
        })
        .collect();
    for call in calls {
        assert_eq!(*call.await.unwrap().unwrap(), grid());
    }
    assert_eq!(d.grid_gets.load(Ordering::SeqCst), 1);
    assert!(c.grid_cached(id));
    // Cached: asking again sends nothing.
    c.grid(id).await.unwrap();
    assert_eq!(d.grid_gets.load(Ordering::SeqCst), 1);
}

/// A failed `grid.get` is not remembered: the next call asks the daemon again.
#[tokio::test(flavor = "multi_thread")]
async fn a_failed_grid_fetch_is_asked_again() {
    let mut d = daemon(Duration::ZERO, |n| {
        if n == 0 {
            Err(ProtoError {
                code: ErrorCode::Internal,
                msg: "not now".into(),
                detail: None,
            })
        } else {
            Ok(ReplyBody::Grid(ac2_proto::samples::log_grid()))
        }
    });
    let c = Client::connect(d.cfg.take().unwrap()).await.unwrap();
    let id = grid().id();
    assert!(c.grid(id).await.is_err());
    assert!(!c.grid_cached(id));
    assert_eq!(*c.grid(id).await.unwrap(), grid());
    assert_eq!(d.grid_gets.load(Ordering::SeqCst), 2);
}
