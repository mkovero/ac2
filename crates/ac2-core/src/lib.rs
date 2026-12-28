//! Pure DSP and acoustics math: MTW transfer function, smoothing, averaging, delay finder,
//! spectrum, RTA, SPL, programme and stereo meters, generator, sweep analysis and room
//! acoustics. No I/O, no threads.
#![forbid(unsafe_code)]

pub mod grid;
pub mod window;

// Filled by phase 2 work; each module owns one concern from PLAN.md §5.
pub mod align;
pub mod average;
pub mod band_leq;
pub mod cal_tone;
pub mod clock_map;
pub mod clock_rate;
pub mod coherence;
pub mod delay;
pub mod device_latency;
pub mod dynamics;
pub mod eq;
pub mod extremes;
pub mod generator;
pub mod group_delay;
pub mod harmonics;
pub mod ir_response;
pub mod ir_view;
pub mod leq;
pub mod level_steps;
pub mod live_ir;
pub mod loopback;
pub mod loudness;
pub mod mic_curve;
pub mod mtw;
pub mod multires;
pub mod noise;
pub mod peaks;
pub mod phase_turns;
pub mod power_average;
pub mod ppm;
pub mod protection;
pub mod resolution;
pub mod room;
pub mod rta;
pub mod simulated;
pub mod sine_fit;
pub mod smoothing;
pub mod spectrum;
pub mod spl;
pub mod stamp_spread;
pub mod stereo;
pub mod sweep;
mod tables;
pub mod target;
pub mod thdn;
pub mod timing;
pub mod weighting;
