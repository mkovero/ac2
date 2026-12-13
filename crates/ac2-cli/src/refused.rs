//! Bounded waits for frames that outlast the daemon's refusal of the data connection.
//!
//! The daemon refuses a key's connection past its live ones and weighs the same connection
//! again each time it states its window (every few seconds while it hears nothing), so a
//! refused wait can still be served before its deadline: it waits on, and only a deadline
//! that passes while refused says so, instead of the generic "no frame".

use std::time::{Duration, Instant};

use ac2_client::{ClientError, Latest};

use crate::CliError;

/// The daemon's standing refusal seen by one bounded wait.
#[derive(Debug, Default)]
pub(crate) struct Refusal(Option<ClientError>);

impl Refusal {
    /// A drain's result: `Some` when it read, `None` while the connection is refused (wait
    /// on); any other failure ends the wait.
    pub(crate) fn take<T>(&mut self, r: Result<T, ClientError>) -> Result<Option<T>, CliError> {
        match r {
            Ok(v) => {
                self.0 = None;
                Ok(Some(v))
            }
            Err(e) if worth_waiting_out(&e) => {
                self.0 = Some(e);
                Ok(None)
            }
            Err(e) => Err(e.into()),
        }
    }

    /// The deadline passed with nothing found: the refusal if it still stands, else
    /// `otherwise`.
    pub(crate) fn or(self, otherwise: CliError) -> CliError {
        self.0.map_or(otherwise, CliError::from)
    }

    /// The refusal standing, if any.
    pub(crate) fn standing(self) -> Option<CliError> {
        self.0.map(CliError::from)
    }
}

/// A live view's stance on the refusal. Before anything was served it ends the view at
/// once: there is nothing to show, and a script must not hang on a connection the daemon
/// said it will not serve. Once served, a refusal is silence (frames stop, the last ones
/// stay shown) and ends the view as silence does, after `dead_after` of it unbroken.
#[derive(Debug)]
pub(crate) struct LiveRefusal {
    served: bool,
    since: Option<Instant>,
    dead_after: Duration,
}

impl LiveRefusal {
    pub(crate) fn new(dead_after: Duration) -> Self {
        Self {
            served: false,
            since: None,
            dead_after,
        }
    }

    /// A drain's result at `now`: `Some` to show, `None` to keep the last view.
    pub(crate) fn take(
        &mut self,
        r: Result<Latest, ClientError>,
        now: Instant,
    ) -> Result<Option<Latest>, CliError> {
        match r {
            Ok(l) => {
                self.served |= l.read > 0 || !l.frames.is_empty();
                self.since = None;
                Ok(Some(l))
            }
            Err(e) if worth_waiting_out(&e) && self.served => {
                let since = *self.since.get_or_insert(now);
                if now.duration_since(since) >= self.dead_after {
                    return Err(e.into());
                }
                Ok(None)
            }
            Err(e) => Err(e.into()),
        }
    }
}

/// Whether a failed drain may still pass later on the same connection.
fn worth_waiting_out(e: &ClientError) -> bool {
    matches!(e, ClientError::DataRefused { .. })
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    fn refused() -> Result<u32, ClientError> {
        Err(ClientError::DataRefused { limit: 8 })
    }

    /// Refused, a wait goes on; served later, the refusal is over; a deadline that passes
    /// while refused says so, and any other failure ends the wait at once.
    #[test]
    fn a_refusal_is_waited_out_and_named_at_the_deadline() {
        let mut r = Refusal::default();
        assert!(matches!(r.take(refused()), Ok(None)));
        assert!(matches!(r.take(Ok(3)), Ok(Some(3))));
        let fallback = || CliError::Usage("no frame".into());
        assert_eq!(r.or(fallback()).to_string(), "no frame");

        let mut r = Refusal::default();
        assert!(matches!(r.take(Ok(1)), Ok(Some(1))));
        assert!(matches!(r.take(refused()), Ok(None)));
        let e = r.or(fallback());
        assert!(
            matches!(e, CliError::Client(ClientError::DataRefused { limit: 8 })),
            "{e}"
        );

        let mut r = Refusal::default();
        assert!(matches!(
            r.take::<u32>(Err(ClientError::Closed)),
            Err(CliError::Client(ClientError::Closed))
        ));
        assert!(r.standing().is_none());
    }

    /// Refused before anything was served, a live view ends at once; once served, only
    /// refusal lasting `dead_after` unbroken ends it.
    #[test]
    fn a_live_view_ends_on_refusal_at_once_only_before_it_was_served() {
        let t0 = Instant::now();
        let after = Duration::from_secs(10);
        let refused = || Err(ClientError::DataRefused { limit: 8 });
        let served = || {
            Ok(Latest {
                read: 1,
                ..Latest::default()
            })
        };

        let mut v = LiveRefusal::new(after);
        assert!(matches!(v.take(Ok(Latest::default()), t0), Ok(Some(_))));
        let e = v.take(refused(), t0).unwrap_err();
        assert!(
            matches!(e, CliError::Client(ClientError::DataRefused { limit: 8 })),
            "{e}"
        );

        let mut v = LiveRefusal::new(after);
        assert!(matches!(v.take(served(), t0), Ok(Some(_))));
        assert!(matches!(v.take(refused(), t0), Ok(None)));
        assert!(matches!(v.take(refused(), t0 + after / 2), Ok(None)));
        assert!(matches!(
            v.take(Ok(Latest::default()), t0 + after / 2),
            Ok(Some(_))
        ));
        assert!(matches!(v.take(refused(), t0 + after), Ok(None)));
        assert!(matches!(
            v.take(refused(), t0 + after * 2),
            Err(CliError::Client(_))
        ));
        assert!(matches!(
            v.take(Err(ClientError::Closed), t0),
            Err(CliError::Client(ClientError::Closed))
        ));
    }
}
