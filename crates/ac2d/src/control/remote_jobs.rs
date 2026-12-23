//! What the jobs of this rig's stream take of its remote inputs: which rig's input a channel
//! is, that rig's calibration and setup of it, and the feed to read it from.

use std::collections::BTreeSet;
use std::sync::Arc;

use ac2_core::mic_curve::MicCurve;
use ac2_proto::ProtoError;
use ac2_proto::model::{InputKind, RemoteInput, input_words, remote_slot};
use ac2_proto::units::RigId;

use super::Control;
use crate::calstore::{self, InputCal};
use crate::stream::Runtime;
use crate::util::{invalid, refused};

impl Control {
    /// The remote input of stream channel `ch`, if it is one.
    pub(super) fn remote_input(&self, ch: u16) -> Option<&RemoteInput> {
        let slot = remote_slot(ch)?;
        self.stream
            .as_ref()?
            .open
            .config
            .remote_inputs
            .iter()
            .find(|r| r.slot == slot)
    }

    /// The calibration and curve a job on remote channel `ch` applies: its own rig's.
    pub(super) fn remote_input_cal(&self, ch: u16) -> InputCal {
        let Some(r) = self.remote_input(ch) else {
            return InputCal::unknown();
        };
        let Some(i) = self
            .remote
            .sources
            .get(&r.rig)
            .and_then(|s| s.stream.as_ref())
            .and_then(|s| s.inputs.iter().find(|i| i.channel == r.channel))
        else {
            return InputCal::unknown();
        };
        let correction = i.curve.as_ref().and_then(|c| {
            let points: Vec<(f64, f64)> = c
                .freq
                .iter()
                .copied()
                .zip(c.gain_db.iter().copied())
                .collect();
            let curve = MicCurve::from_points(&points).ok()?;
            Some(Arc::new(
                curve.normalised(calstore::f_norm(i.calibration.as_ref())),
            ))
        });
        InputCal {
            status: i.cal_status,
            sensitivity: i.calibration.as_ref().map(|e| e.spl.sensitivity.0),
            correction,
            spl_entry: i.calibration.clone(),
            curve: i.curve.as_ref().map(|c| c.reference.clone()),
            known: true,
        }
    }

    /// What is on remote channel `ch`, as its rig declares it.
    pub(super) fn remote_input_kind(&self, ch: u16) -> Option<InputKind> {
        let r = self.remote_input(ch)?;
        let setup = self
            .remote
            .sources
            .get(&r.rig)?
            .stream
            .as_ref()?
            .inputs
            .iter()
            .find(|i| i.channel == r.channel)?
            .setup
            .as_ref()?;
        Some(setup.kind.clone())
    }

    /// Refuses a change on remote channel `ch` that belongs to its own rig.
    pub(super) fn not_remote(&self, ch: u16) -> Result<(), ProtoError> {
        if remote_slot(ch).is_none() {
            return Ok(());
        }
        let name = self
            .remote_input(ch)
            .map_or_else(|| "its rig".to_owned(), |r| r.rig_name.clone());
        Err(refused(format!("set on {name}")))
    }

    /// The block map a job on `inputs` reads: this rig's own, or the joined feed's when any
    /// of them is remote. `Err` for a transfer function on two different remote rigs: its
    /// clocks would have to agree with each other through this rig's, not measured yet.
    pub(super) fn job_map(
        &self,
        rt: &Runtime,
        inputs: &[u16],
        transfer: bool,
    ) -> Result<Option<Vec<u16>>, ProtoError> {
        let mut remote: Vec<&RemoteInput> = Vec::new();
        for &c in inputs {
            if remote_slot(c).is_some() {
                remote.push(
                    self.remote_input(c).ok_or_else(|| {
                        invalid(format!("{} is not in the stream", input_words(c)))
                    })?,
                );
            }
        }
        if remote.is_empty() {
            return Ok(None);
        }
        if transfer
            && remote
                .iter()
                .map(|r| r.rig)
                .collect::<BTreeSet<RigId>>()
                .len()
                > 1
        {
            return Err(refused("both inputs remote on different rigs: not yet"));
        }
        Ok(Some(
            rt.remote
                .as_ref()
                .map(|r| r.joined_map.clone())
                .unwrap_or_default(),
        ))
    }
}
