//! The routing check of a transfer job: one source patched to both inputs, or a silent
//! reference beside a live measurement input.

/// Zero-lag correlation above which reference and measurement are taken to be the same
/// signal. An acoustic path always delays the measurement, and broadband programme or noise
/// decorrelates within a few samples, so this only happens when one source is patched to
/// both inputs.
const ROUTING_CORRELATION: f64 = 0.99;
/// Measurement level above which a silent reference means swapped inputs, dBFS.
const ROUTING_SIGNAL_DBFS: f64 = -60.0;
/// A mis-patch is a standing fault, not a moment: CHECK ROUTING rises only after the finding
/// has held this long, and clears after it has been absent this long, so room noise
/// hovering at the level rule's threshold cannot flash it.
const ROUTING_RAISE_S: f64 = 1.0;
const ROUTING_CLEAR_S: f64 = 2.0;

/// What one interval of the routing check found.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Routing {
    /// Nothing to say (or nothing measured).
    Clean,
    /// The same signal on both inputs: one source patched to both.
    Identical,
    /// A silent reference with a live measurement input: the inputs may be swapped, or the
    /// reference is simply missing (which NO REFERENCE already reports).
    ReferenceSilent,
}

/// Zero-lag routing check over one frame interval.
#[derive(Debug, Default, Clone, Copy)]
pub(crate) struct RoutingCheck {
    rr: f64,
    mm: f64,
    rm: f64,
    n: u64,
}

impl RoutingCheck {
    pub(crate) fn push(&mut self, r: &[f32], m: &[f32]) {
        for (a, b) in r.iter().zip(m) {
            let (a, b) = (f64::from(*a), f64::from(*b));
            self.rr += a * a;
            self.mm += b * b;
            self.rm += a * b;
        }
        self.n += r.len().min(m.len()) as u64;
    }

    /// What the interval looks like, given the reference floor, and its length in samples;
    /// then a new interval.
    pub(crate) fn take(&mut self, reference_floor_dbfs: f64) -> (Routing, u64) {
        let c = *self;
        *self = Self::default();
        if c.n == 0 {
            return (Routing::Clean, 0);
        }
        let n = c.n as f64;
        let ref_db = ac2_core::spectrum::rms_dbfs((c.rr / n).sqrt());
        let meas_db = ac2_core::spectrum::rms_dbfs((c.mm / n).sqrt());
        if ref_db < reference_floor_dbfs && meas_db > ROUTING_SIGNAL_DBFS {
            return (Routing::ReferenceSilent, c.n);
        }
        if ref_db >= reference_floor_dbfs && c.mm > 0.0 {
            let corr = c.rm / (c.rr * c.mm).sqrt();
            if corr.abs() >= ROUTING_CORRELATION {
                return (Routing::Identical, c.n);
            }
        }
        (Routing::Clean, c.n)
    }
}

/// CHECK ROUTING with time hysteresis (see [`ROUTING_RAISE_S`]).
#[derive(Debug, Default, Clone, Copy)]
pub(crate) struct RoutingLatch {
    up: bool,
    present_s: f64,
    absent_s: f64,
}

impl RoutingLatch {
    /// One interval of `dt_s` seconds in which the finding was (or was not) present.
    pub(crate) fn step(&mut self, present: bool, dt_s: f64) -> bool {
        if present {
            self.present_s += dt_s;
            self.absent_s = 0.0;
            if self.present_s >= ROUTING_RAISE_S {
                self.up = true;
            }
        } else {
            self.absent_s += dt_s;
            self.present_s = 0.0;
            if self.absent_s >= ROUTING_CLEAR_S {
                self.up = false;
            }
        }
        self.up
    }
}
