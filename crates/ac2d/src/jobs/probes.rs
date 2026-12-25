//! How a math trace asks its live operands' jobs for their results.

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{Receiver, Sender};
use std::sync::{Arc, Mutex, PoisonError};

use ac2_proto::units::MeasId;

use super::{JobMsg, Live};

/// Asks a running job for its current result, as `trace.capture` does, from another thread
/// (a math trace asking its live operands). A probe of a stopped job answers nothing.
#[derive(Clone, Debug)]
pub(crate) struct Probe {
    pub(super) tx: Sender<JobMsg>,
    pub(super) thread: std::thread::Thread,
    pub(super) results: Arc<AtomicU64>,
}

impl Probe {
    /// Sends the request; the answer arrives on the returned channel (nothing if the job
    /// has stopped).
    pub(crate) fn request(&self) -> Option<Receiver<Option<Live>>> {
        let (tx, rx) = std::sync::mpsc::sync_channel(1);
        self.tx.send(JobMsg::Capture(tx)).ok()?;
        self.thread.unpark();
        Some(rx)
    }

    /// The job's result generation as of its last drain of audio and commands: unchanged,
    /// it has nothing new to answer a request with.
    pub(crate) fn results(&self) -> u64 {
        self.results.load(Ordering::Acquire)
    }
}

/// The probes of running transfer, spectrum and RTA jobs by measurement, kept by control as
/// jobs start and stop, read by math traces when they publish.
#[derive(Debug, Default)]
pub(crate) struct Probes(Mutex<HashMap<MeasId, Probe>>);

impl Probes {
    pub(crate) fn set(&self, meas: MeasId, p: Option<Probe>) {
        let mut m = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        match p {
            Some(p) => {
                m.insert(meas, p);
            }
            None => {
                m.remove(&meas);
            }
        }
    }

    pub(crate) fn get(&self, meas: MeasId) -> Option<Probe> {
        self.0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(&meas)
            .cloned()
    }
}
