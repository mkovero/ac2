//! The setup and calibration of a stream channel, whoever owns the input. A channel of this
//! rig's device reads this rig's tables; a remote input reads what its own rig declares and
//! applies, because that rig calibrated it on its own device with its own mic, and this
//! rig's tables (keyed by this rig's device) can never speak for it.

use super::input_use::undeclared_kind;
use super::{CurveUse, state_input_use};
use crate::model::{
    CalEntry, CalStatus, InputKind, InputSetup, MeterFace, RemoteAudio, RemoteInput,
    RemoteInputStatus, State, remote_slot,
};
use crate::units::DbSpl;

/// Whose input a stream channel is.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum InputOwner<'a> {
    /// This rig's device.
    ThisRig,
    /// Another rig's input in the open stream.
    Remote {
        /// The stream's entry for it.
        input: &'a RemoteInput,
        /// What this rig's daemon reports of it; `None` before the daemon lists it.
        status: Option<&'a RemoteInputStatus>,
    },
    /// A remote stream channel the open stream does not carry (no stream, or the slot is
    /// not in it): nobody's setup applies.
    NotInStream,
}

/// The setup and calibration of one stream channel, from its owner.
#[derive(Debug, Clone, PartialEq)]
pub struct StreamInput<'a> {
    /// Stream channel.
    pub channel: u16,
    /// Whose input it is.
    pub owner: InputOwner<'a>,
    /// Its setup row as its owner declares it (a remote row carries its rig's channel
    /// number); `None`: not declared (for a remote input, also: its rig not heard yet).
    pub setup: Option<&'a InputSetup>,
    /// The calibration its owner applies.
    pub status: CalStatus,
    /// The sensitivity calibration its owner applies.
    pub calibration: Option<&'a CalEntry>,
    /// The mic curve. A remote rig says only which curve it applies, not why none does, so
    /// a remote mic without one reads [`CurveUse::NotApplied`].
    pub curve: CurveUse<'a>,
    /// What its meters read in.
    pub face: MeterFace,
}

impl<'a> StreamInput<'a> {
    /// What is on it. This rig's undeclared input is [`super::default_kind`] (a measurement
    /// on it reads dBFS as an uncalibrated mic), an output opened as a source is digital;
    /// another rig's undeclared input has no kind
    /// here, since only that rig could say what is on it.
    pub fn kind(&self) -> Option<&'a InputKind> {
        match self.owner {
            InputOwner::ThisRig => Some(
                self.setup
                    .map_or(undeclared_kind(self.channel), |r| &r.kind),
            ),
            InputOwner::Remote { .. } | InputOwner::NotInStream => self.setup.map(|r| &r.kind),
        }
    }

    /// The mic named on it.
    pub fn mic(&self) -> Option<&'a str> {
        self.setup.and_then(InputSetup::mic)
    }

    /// Whether it is not this rig's: its setup and calibration are changed on its own rig.
    pub fn is_remote(&self) -> bool {
        !matches!(self.owner, InputOwner::ThisRig)
    }

    /// Whether its owner's word on it is in, so a missing setup means "not declared there".
    /// Always for this rig's input. For a remote input, once this rig knows that rig's
    /// stream: before that (no answer yet, no stream there, the input not captured there)
    /// its rig has said nothing of it either way.
    pub fn heard(&self) -> bool {
        match self.owner {
            InputOwner::ThisRig => true,
            InputOwner::NotInStream => false,
            InputOwner::Remote { status, .. } => status.is_some_and(|r| {
                r.setup.is_some()
                    || matches!(
                        r.audio,
                        RemoteAudio::Starting
                            | RemoteAudio::Streaming
                            | RemoteAudio::Replaying
                            | RemoteAudio::RateMismatch { .. }
                    )
            }),
        }
    }

    /// The stream's entry of a remote input.
    pub fn remote(&self) -> Option<&'a RemoteInput> {
        match self.owner {
            InputOwner::Remote { input, .. } => Some(input),
            _ => None,
        }
    }
}

/// The face a calibration status reads in, with the sensitivity entry behind an SPL one.
fn face_of(status: CalStatus, calibration: Option<&CalEntry>) -> MeterFace {
    match status {
        CalStatus::Uncalibrated => MeterFace::Dbfs,
        CalStatus::Line { dbu_fs, .. } => MeterFace::Dbu { full_scale: dbu_fs },
        CalStatus::Verified { .. } | CalStatus::OtherMicOrInput { .. } => {
            calibration.map_or(MeterFace::Dbfs, |e| MeterFace::DbSpl {
                full_scale: DbSpl(e.spl.sensitivity.0),
            })
        }
    }
}

/// The setup and calibration of stream channel `channel` of `s`: a remote input's from its
/// rig (as this rig's daemon relays it), this rig's input from this rig's tables
/// ([`state_input_use`]).
pub fn stream_input(s: &State, channel: u16) -> StreamInput<'_> {
    let Some(slot) = remote_slot(channel) else {
        let u = state_input_use(s, channel);
        return StreamInput {
            channel,
            owner: InputOwner::ThisRig,
            setup: s.inputs.iter().find(|i| i.channel == channel),
            status: u.sensitivity.status(),
            calibration: u.sensitivity.entry(),
            curve: u.curve,
            face: u.face(),
        };
    };
    let input = s
        .stream
        .open
        .as_ref()
        .and_then(|o| o.config.remote_inputs.iter().find(|r| r.slot == slot));
    let Some(input) = input else {
        return StreamInput {
            channel,
            owner: InputOwner::NotInStream,
            setup: None,
            status: CalStatus::Uncalibrated,
            calibration: None,
            curve: CurveUse::NoMic,
            face: MeterFace::Dbfs,
        };
    };
    // The daemon publishes a reopened stream's config and the remote statuses in two
    // changes, so for a moment a slot's status may still be the input that held it before.
    // A status carries its slot and, once declared, the source's channel in its setup, not
    // its rig: one naming another channel is not this input's.
    let status =
        s.remote.inputs.iter().find(|r| {
            r.slot == slot && r.setup.as_ref().is_none_or(|x| x.channel == input.channel)
        });
    let setup = status.and_then(|r| r.setup.as_ref());
    let cal = status.map_or(CalStatus::Uncalibrated, |r| r.cal_status);
    let calibration = status.and_then(|r| r.calibration.as_ref());
    let curve = match (
        setup.and_then(InputSetup::mic),
        status.and_then(|r| r.curve.as_ref()),
    ) {
        (Some(mic), Some(curve)) => CurveUse::Applied { mic, curve },
        (Some(mic), None) => CurveUse::NotApplied { mic },
        (None, _) => CurveUse::NoMic,
    };
    StreamInput {
        channel,
        owner: InputOwner::Remote { input, status },
        setup,
        status: cal,
        calibration,
        curve,
        face: face_of(cal, calibration),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{
        CalBasis, CalKey, CalMethod, CurveChoice, DeviceId, MicCurveRef, REMOTE_BASE, SplCal,
    };
    use crate::units::{Db, Dbfs, Dbu, Hz, RigId, WallNs};

    const AT: WallNs = WallNs(1_790_000_000_000_000_000);

    fn mic_row(channel: u16, mic: &str) -> InputSetup {
        InputSetup {
            channel,
            kind: InputKind::Mic {
                mic: Some(mic.into()),
                curve: CurveChoice::NotChosen,
            },
            pair: None,
        }
    }

    fn line_row(channel: u16) -> InputSetup {
        InputSetup {
            channel,
            kind: InputKind::Line,
            pair: None,
        }
    }

    fn entry(mic: &str, sensitivity: f64) -> CalEntry {
        CalEntry {
            key: CalKey {
                device: DeviceId("pupu-card".into()),
                channel: 1,
                mic: mic.into(),
            },
            spl: SplCal {
                sensitivity: Db(sensitivity),
                method: CalMethod::Acoustic {
                    calibrator_level: crate::units::DbSpl(94.0),
                },
                freq: Hz(1000.0),
                measured: Dbfs(-30.0),
                calibrated_at: AT,
            },
        }
    }

    /// `s` with no inputs declared and stream channel `REMOTE_BASE` taking pupu's input 2,
    /// pupu reporting `setup` with `cal_status`, `calibration` and `curve`.
    fn with_remote(
        setup: Option<InputSetup>,
        cal_status: CalStatus,
        calibration: Option<CalEntry>,
        curve: Option<MicCurveRef>,
    ) -> State {
        let mut s = crate::samples::state();
        s.inputs.clear();
        s.calibrations.clear();
        s.line_calibrations.clear();
        let o = s
            .stream
            .open
            .as_mut()
            .expect("the sample state has a stream");
        o.config.remote_inputs = vec![RemoteInput {
            slot: 0,
            rig: RigId(7),
            rig_name: "pupu".into(),
            channel: 1,
        }];
        o.config.input_channels.push(REMOTE_BASE);
        let mut status = s
            .remote
            .inputs
            .first()
            .cloned()
            .expect("a sample remote input");
        status.slot = 0;
        status.audio = RemoteAudio::Streaming;
        status.setup = setup;
        status.cal_status = cal_status;
        status.calibration = calibration;
        status.curve = curve;
        s.remote.inputs = vec![status];
        s
    }

    #[test]
    fn this_rigs_declared_input_reads_its_own_row() {
        let mut s = with_remote(None, CalStatus::Uncalibrated, None, None);
        s.inputs = vec![line_row(0)];
        let i = stream_input(&s, 0);
        assert_eq!(i.owner, InputOwner::ThisRig);
        assert_eq!(i.kind(), Some(&InputKind::Line));
        assert_eq!(i.status, CalStatus::Uncalibrated);
        assert!(!i.is_remote());
    }

    #[test]
    fn this_rigs_undeclared_input_is_the_default_mic() {
        let s = with_remote(None, CalStatus::Uncalibrated, None, None);
        let i = stream_input(&s, 3);
        assert_eq!(i.setup, None);
        assert_eq!(i.kind(), Some(&super::super::default_kind()));
        assert_eq!(i.face, MeterFace::Dbfs);
    }

    #[test]
    fn a_remote_line_input_is_line_whatever_this_rig_declares() {
        let line = CalStatus::Line {
            calibrated_at: AT,
            dbu_fs: Dbu(18.0),
        };
        let mut s = with_remote(Some(line_row(1)), line, None, None);
        // This rig's own input 2 is a mic: it says nothing of pupu's input 2.
        s.inputs = vec![mic_row(1, "ECM8000")];
        let i = stream_input(&s, REMOTE_BASE);
        assert!(i.is_remote());
        assert_eq!(i.remote().map(|r| r.rig_name.as_str()), Some("pupu"));
        assert_eq!(i.kind(), Some(&InputKind::Line));
        assert_eq!(i.status, line);
        assert_eq!(
            i.face,
            MeterFace::Dbu {
                full_scale: Dbu(18.0)
            }
        );
        assert_eq!(i.curve, CurveUse::NoMic);
    }

    #[test]
    fn a_remote_calibrated_mic_reads_its_rigs_calibration_and_curve() {
        let e = entry("MM1 34804", 120.0);
        let status = CalStatus::Verified {
            calibrated_at: AT,
            basis: CalBasis::Acoustic {
                calibrator_level: crate::units::DbSpl(94.0),
            },
        };
        let curve = MicCurveRef {
            label: "90°".into(),
            file_name: "mm1-90.txt".into(),
            content_hash: "0123456789abcdef".into(),
            points: 3,
            f_lo: Hz(20.0),
            f_hi: Hz(20_000.0),
            imported_at: AT,
            stated_sensitivity: None,
        };
        let s = with_remote(
            Some(mic_row(1, "MM1 34804")),
            status,
            Some(e.clone()),
            Some(curve.clone()),
        );
        let i = stream_input(&s, REMOTE_BASE);
        assert_eq!(i.mic(), Some("MM1 34804"));
        assert_eq!(i.status, status);
        assert_eq!(i.calibration, Some(&e));
        assert_eq!(
            i.face,
            MeterFace::DbSpl {
                full_scale: crate::units::DbSpl(120.0)
            }
        );
        assert_eq!(
            i.curve,
            CurveUse::Applied {
                mic: "MM1 34804",
                curve: &curve
            }
        );
    }

    #[test]
    fn a_remote_uncalibrated_mic_reads_uncalibrated() {
        let s = with_remote(
            Some(mic_row(1, "MM1 34804")),
            CalStatus::Uncalibrated,
            None,
            None,
        );
        let i = stream_input(&s, REMOTE_BASE);
        assert_eq!(i.mic(), Some("MM1 34804"));
        assert_eq!(i.status, CalStatus::Uncalibrated);
        assert_eq!(i.face, MeterFace::Dbfs);
        assert_eq!(i.curve, CurveUse::NotApplied { mic: "MM1 34804" });
    }

    #[test]
    fn a_status_of_another_channel_on_the_slot_is_not_this_inputs() {
        // The slot held pupu's input 4 before the reopen; its status is not yet replaced.
        let mut s = with_remote(Some(line_row(3)), CalStatus::Uncalibrated, None, None);
        s.remote.inputs[0].audio = RemoteAudio::Streaming;
        let i = stream_input(&s, REMOTE_BASE);
        assert!(matches!(i.owner, InputOwner::Remote { status: None, .. }));
        assert_eq!(i.kind(), None);
        assert!(!i.heard());
    }

    #[test]
    fn a_remote_undeclared_input_has_no_kind_never_the_default_mic() {
        let s = with_remote(None, CalStatus::Uncalibrated, None, None);
        let i = stream_input(&s, REMOTE_BASE);
        assert!(i.is_remote());
        assert_eq!(i.setup, None);
        assert_eq!(i.kind(), None);
        assert!(
            i.heard(),
            "pupu streams it: its word is in, and it declared nothing"
        );
        let mut s = s;
        s.remote.inputs[0].audio = RemoteAudio::Waiting;
        assert!(!stream_input(&s, REMOTE_BASE).heard());
    }

    #[test]
    fn a_remote_slot_not_in_the_stream_is_nobodys() {
        let s = with_remote(Some(line_row(1)), CalStatus::Uncalibrated, None, None);
        let i = stream_input(&s, REMOTE_BASE + 1);
        assert_eq!(i.owner, InputOwner::NotInStream);
        assert_eq!(i.kind(), None);
        assert!(i.is_remote());
        let mut s = s;
        s.stream.open = None;
        assert_eq!(stream_input(&s, REMOTE_BASE).owner, InputOwner::NotInStream);
    }
}
