//! A fresh data connection: when the subscriptions it asked for are read, and what the
//! daemon's latest slots served it.
//!
//! No single keepalive tells either. The daemon sends a connection one as soon as it knows
//! the connection, which can be before it has read the subscriptions that came with it, and
//! in one pass of its I/O thread the keepalives waiting go out before the slots are served.
//! A connection that has not asked for `ka` is otherwise sent one only after a second of
//! nothing, so two keepalives of consecutive `seq` (a keepalive period apart) say its `ka`
//! subscription, and every one asked for before it, was read; the next one after them went
//! out in a later pass than that read, after the slots it served.

use super::*;

/// The frames a fresh subscriber to `prefixes` is served from the daemon's slots, for a
/// check that something is absent: what came before three keepalives in a row.
pub fn late_frames(h: &Handle, prefixes: &[&[u8]]) -> Vec<Frame> {
    late_frames_until(h, prefixes, |_| true)
}

/// As [`late_frames`], read on until `done` also holds of what came: slot frames a window
/// too small for all of them splits into rounds can come after the keepalives.
pub fn late_frames_until(
    h: &Handle,
    prefixes: &[&[u8]],
    done: impl Fn(&[Frame]) -> bool,
) -> Vec<Frame> {
    let mut p = prefixes.to_vec();
    p.push(b"ka");
    let late = Sub::connect(h.context(), h.data_endpoint(), &p);
    let mut got = Vec::new();
    let served = late.kas_in_a_row(3, Duration::from_secs(10), done(&[]), |f| {
        got.push(f);
        done(&got)
    });
    assert!(served, "the slots never held what was waited for: {got:?}");
    got
}

impl Sub {
    /// Waits until the subscriptions this connection asked for, `ka` the last of them,
    /// have been read by the daemon.
    pub fn subscribed(&self, timeout: Duration) {
        let ka = Subscription::parse_prefix(b"ka").unwrap();
        assert_eq!(
            self.subs.borrow().last(),
            Some(&ka),
            "only a `ka` subscribed last tells when the others were read"
        );
        assert!(
            self.kas_in_a_row(2, timeout, true, |_| true),
            "no keepalives in a row: the subscriptions were never read"
        );
    }

    /// Reads until `n` keepalives of consecutive `seq` have come and `seen`, handed every
    /// other frame, has last said `true` (`ready` before it is handed any); `false` past
    /// `timeout`.
    fn kas_in_a_row(
        &self,
        n: u64,
        timeout: Duration,
        ready: bool,
        mut seen: impl FnMut(Frame) -> bool,
    ) -> bool {
        let deadline = Instant::now() + timeout;
        let mut last: Option<u64> = None;
        let mut run = 0;
        let mut ok = ready;
        loop {
            let left = deadline.saturating_duration_since(Instant::now());
            let Some(f) = self.frame(left, |_| true) else {
                return false;
            };
            if matches!(f.data, FrameData::Ka(_)) {
                let seq = f.stamp.seq;
                run = if last.is_some_and(|l| seq == l + 1) {
                    run + 1
                } else {
                    1
                };
                last = Some(seq);
            } else {
                ok = seen(f);
            }
            if run >= n && ok {
                return true;
            }
        }
    }
}
