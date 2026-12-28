//! A measured delay less the latency an audio backend states for its device.
//!
//! With an output's own samples as the reference, the delay to an input of the same stream is
//! the path between the converters plus the two device latencies: a sample written at index
//! `i` leaves `output` frames later, and one read at index `i` arrived `input` frames before.
//! The statement is the driver's word, not a measurement, so the difference is a second
//! figure and never the delay itself.

/// The latency of `input_frames` and `output_frames` together at `rate_hz`, s.
pub fn round_trip_s(input_frames: u32, output_frames: u32, rate_hz: u32) -> f64 {
    (f64::from(input_frames) + f64::from(output_frames)) / f64::from(rate_hz)
}

/// `delay_s` with a stated `latency_s` taken off. Negative where the device states more than
/// was measured: the statement is then wrong, which clamping at zero would hide.
pub fn without(delay_s: f64, latency_s: f64) -> f64 {
    delay_s - latency_s
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn both_directions_come_off_and_an_overstated_latency_reads_negative() {
        let l = round_trip_s(288, 672, 96_000);
        assert!((l - 0.010).abs() < 1e-12);
        assert!((without(0.012_5, l) - 0.002_5).abs() < 1e-12);
        assert!((without(0.009, l) + 0.001).abs() < 1e-12);
    }
}
