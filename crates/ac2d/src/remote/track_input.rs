//! One remote input's resampler in the joined feed (`docs/design/tracked-clocks.md` §3):
//! the remote rig's samples pushed as they come, this rig's blocks pulled at the positions
//! the rig's servo hands out.

use std::sync::Arc;

use ac2_resampler::{Error, Kernel, Pos, Resampler, Step};

/// What the ring retains beyond a block and the kernel: the longest link offset (0.5 s), the
/// longest a local block is held (1 s) and one burst after a credit stall (about 0.7 s).
const RETAIN_S: f64 = 2.2;
/// Holes lost on the link remembered at once; more within the retained input reset it.
const HOLES: usize = 8;
/// Silence pushed in a hole's place, a chunk at a time.
const ZEROS: [f32; 256] = [0.0; 256];

/// What a pull gave for one block.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) enum Pulled {
    /// The block's first `n` outputs; `margin`: how far the input reaches past the block's
    /// end, s (the input's arrival margin); `hole`: the outputs within them whose kernel
    /// reaches into samples lost on the link (zeros in their place), a gap; `need`: one past
    /// the last remote index the whole block reads, the kernel's lookahead included, for
    /// [`InputTrack::read_to`] once the block is released with this read.
    Out {
        n: usize,
        margin: f64,
        hole: Option<(usize, usize)>,
        need: u64,
    },
    /// The position lies before the input pushed since the resampler's last reset, or within
    /// the kernel's history of it: the reset's head, a gap and nothing amiss.
    Head,
    /// The position lies before input that had been retained: a fault.
    Fault,
}

/// One remote input's resampler. Its input index is the remote index less `base`, the
/// remote index at its last reset.
#[derive(Debug)]
pub(crate) struct InputTrack {
    rs: Resampler,
    /// The input the ring retains, samples.
    retained: u64,
    base: u64,
    /// Pushed since tracking started, from `base` on.
    live: bool,
    /// The remote index the next frame continues from.
    expect: u64,
    /// One past the last input index a released block read of the input, since the last
    /// reset of the resampler or move of the count path's map: a frame below it came after a
    /// block that wanted it was released. Raised only by [`Self::read_to`], for the read a
    /// block was released with (the servo's pull or the count path's samples); a pull whose
    /// outputs were not used raises nothing.
    needed: u64,
    /// Input indices lost on the link, zeros in the ring: `[from, to)`, oldest first.
    holes: [(u64, u64); HOLES],
    n_holes: usize,
    /// The input is taken through the resampler (from the block after its hand-over).
    pub(crate) on_track: bool,
    /// The outputs of the block being joined; one device period, allocated at setup.
    pub(crate) out: Vec<f32>,
}

impl InputTrack {
    /// An input of a stream at `rate` with device period `period`, its ring allocated here
    /// (on the control thread): nothing allocates while tracking.
    pub(crate) fn new(kernel: Arc<Kernel>, rate: u32, period: u32) -> Result<Self, Error> {
        let block = period.max(1) as usize;
        let taps = kernel.taps();
        let retain = (RETAIN_S * f64::from(rate)).ceil() as usize;
        // `Resampler::new` rounds block + backlog + taps up to a power of two: asking for
        // that power itself keeps the whole of it as backlog.
        let ring = (retain + block + taps).next_power_of_two();
        Ok(Self {
            rs: Resampler::new(kernel, block, ring - block - taps)?,
            retained: (ring - block - taps) as u64,
            base: 0,
            live: false,
            expect: 0,
            needed: 0,
            holes: [(0, 0); HOLES],
            n_holes: 0,
            on_track: false,
            out: vec![0.0; block],
        })
    }

    /// Tracking stopped, or starts afresh: the next frame resets the resampler.
    pub(crate) fn stop(&mut self) {
        self.live = false;
        self.on_track = false;
    }

    pub(crate) fn live(&self) -> bool {
        self.live
    }

    /// The remote index at the resampler's last reset.
    #[cfg(test)]
    pub(crate) fn base(&self) -> u64 {
        self.base
    }

    /// A frame of the remote rig from index `start`. After a gap on the remote rig its index
    /// no longer counts its capture, so the resampler starts over. Frames lost on the link
    /// leave the index counting: zeros hold their place, remembered as a hole, so the
    /// retained input the released blocks still need (a link offset behind) is kept. Where
    /// the frame is late (a block that wanted it was released without it), how many of its
    /// samples the released blocks had wanted.
    pub(crate) fn push(&mut self, start: u64, samples: &[f32], gap: bool) -> Option<u64> {
        let lost = start.checked_sub(self.expect);
        let fill = lost
            .filter(|&n| self.live && !gap && (n == 0 || (n <= self.retained && self.hole_room())));
        match fill {
            Some(0) => {}
            Some(n) => {
                let from = self.expect - self.base;
                let mut left = n as usize;
                while left > 0 {
                    let k = left.min(ZEROS.len());
                    self.rs.push(&ZEROS[..k]);
                    left -= k;
                }
                self.holes[self.n_holes] = (from, from + n);
                self.n_holes += 1;
            }
            None => {
                self.rs.reset();
                self.base = start;
                self.live = true;
                self.n_holes = 0;
                self.needed = 0;
            }
        }
        let late = self
            .needed
            .checked_sub(start - self.base)
            .filter(|&n| n > 0);
        self.rs.push(samples);
        self.expect = start + samples.len() as u64;
        late
    }

    /// Room for one more hole, forgetting those no longer retained.
    fn hole_room(&mut self) -> bool {
        let oldest = self.rs.oldest();
        let gone = self.holes[..self.n_holes]
            .iter()
            .take_while(|h| h.1 <= oldest)
            .count();
        self.holes.copy_within(gone..self.n_holes, 0);
        self.n_holes -= gone;
        self.n_holes < HOLES
    }

    /// The outputs `[0, n)` from input position `at` by `step` whose kernel reaches into a
    /// hole, as one span covering them all.
    fn holes_in(&self, at: Pos, step: Step, n: usize) -> Option<(usize, usize)> {
        let p0 = at.index() as f64 + at.fraction();
        let s = step.get();
        let (ahead, behind) = (
            self.rs.kernel().lookahead() as f64,
            self.rs.kernel().history() as f64,
        );
        let mut span: Option<(usize, usize)> = None;
        for &(h0, h1) in &self.holes[..self.n_holes] {
            // Output k reads input floor(p_k) − history ..= floor(p_k) + lookahead. Both edges
            // are padded by a sample: `p0` in f64 rounds a position this far in by up to
            // 2⁻³⁷ samples, enough to move an output across an exact edge.
            let lo = ((h0 as f64 - ahead - 1.0 - p0) / s).floor().max(0.0) as usize;
            let hi = (((h1 as f64 + behind + 1.0 - p0) / s).ceil().max(0.0) as usize).min(n);
            if lo < hi {
                span = Some(span.map_or((lo, hi), |(a, b)| (a.min(lo), b.max(hi))));
            }
        }
        span
    }

    /// A released block read the remote rig's samples up to `end`, exclusive: a frame below
    /// it that comes after is late. The servo's pull of a block reaches the kernel's
    /// lookahead past it, the count path's only its end, so the furthest read of a released
    /// block is what a frame is late against.
    pub(crate) fn read_to(&mut self, end: u64) {
        if self.live {
            self.needed = self.needed.max(end.saturating_sub(self.base));
        }
    }

    /// The count path's map moved: the reads released before it were of audio placed on a
    /// map that no longer says when it should have arrived, so no frame is late against
    /// them. The next released block's read sets what is needed again.
    pub(crate) fn forget_reads(&mut self) {
        self.needed = 0;
    }

    /// Pulls a block of `len` outputs from remote position `pos` into [`Self::out`].
    pub(crate) fn pull(&mut self, pos: Pos, step: Step, len: usize, rate: f64) -> Pulled {
        if !self.live {
            return Pulled::Head;
        }
        let Some(at) = pos.shifted(-(self.base as f64)) else {
            return Pulled::Head;
        };
        let n = match self.rs.available(at, step) {
            Ok(n) => n.min(len),
            Err(Error::BeforeHistory { oldest: 0, .. }) => return Pulled::Head,
            Err(_) => return Pulled::Fault,
        };
        if self.out.len() < n {
            // Only a block longer than the device period: never on a device stream.
            self.out.resize(n, 0.0);
        }
        if self.rs.pull(at, step, &mut self.out[..n]).is_err() {
            return Pulled::Fault;
        }
        let end = at.advanced(step, len as u64).unwrap_or(at);
        // The last output reads up to its index plus the lookahead.
        let last = at
            .advanced(step, len.saturating_sub(1) as u64)
            .unwrap_or(at);
        let need = self.base + last.index() + self.rs.kernel().lookahead() + 1;
        let reach = self
            .rs
            .pushed()
            .saturating_sub(self.rs.kernel().lookahead());
        Pulled::Out {
            n,
            margin: Pos::from_index(reach).diff(end) / rate,
            hole: self.holes_in(at, step, n),
            need,
        }
    }
}

#[cfg(test)]
#[path = "track_input_tests.rs"]
mod tests;
