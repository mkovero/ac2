//! A configured loopback that has returned nothing since the stream opened, in the words of
//! the status `clock` line. Not cabled or a wrong channel reads differently from a drift
//! still waiting for a stimulus: the stimulus plays and nothing comes back.

use ac2_proto::model::{LoopbackRoute, TimingState, TimingStatus};

/// The monitor's state while a sweep of this rig plays.
pub const SWEEPING: &str = "not measured while a sweep plays";

/// The `clock` line's drift text when the loopback has returned nothing since the stream
/// opened; `None` otherwise. The tracker is Lost only while a stimulus plays, and a new
/// stream starts without a lock, so Lost with no lock means nothing has ever come back.
pub fn returns_nothing(t: &TimingStatus, loopback: Option<LoopbackRoute>) -> Option<String> {
    let route = loopback?;
    (t.state == TimingState::Lost && t.last_lock.is_none()).then(|| {
        format!(
            "loopback returns nothing (out {} → in {}): drift not measured",
            route.output + 1,
            route.input + 1
        )
    })
}

#[cfg(test)]
mod tests {
    use ac2_proto::model::LastLock;
    use ac2_proto::units::{SampleIndex, Samples, WallNs};

    use super::*;

    const ROUTE: Option<LoopbackRoute> = Some(LoopbackRoute {
        output: 4,
        input: 6,
    });

    fn status(state: TimingState, locked: bool) -> TimingStatus {
        TimingStatus {
            epoch: 0,
            state,
            last_lock: locked.then_some(LastLock {
                epoch: 0,
                offset: Samples(37),
                at_sample: SampleIndex(0),
                at: WallNs(0),
            }),
            drift: None,
            internal_reference: false,
        }
    }

    #[test]
    fn a_loopback_that_never_returned_says_so() {
        assert_eq!(
            returns_nothing(&status(TimingState::Lost, false), ROUTE).as_deref(),
            Some("loopback returns nothing (out 5 → in 7): drift not measured")
        );
        assert_eq!(
            returns_nothing(&status(TimingState::Lost, true), ROUTE),
            None
        );
        assert_eq!(
            returns_nothing(&status(TimingState::NoStimulus, false), ROUTE),
            None
        );
        assert_eq!(
            returns_nothing(&status(TimingState::Acquiring, false), ROUTE),
            None
        );
        assert_eq!(
            returns_nothing(&status(TimingState::Lost, false), None),
            None
        );
    }
}
