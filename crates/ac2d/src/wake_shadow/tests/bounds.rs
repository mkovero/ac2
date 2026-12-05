//! No input makes a row too long or the shadow panic; blocks without a wake time.

use super::*;

/// A small deterministic generator for garbage inputs.
struct Lcg(u64);

impl Lcg {
    fn next(&mut self) -> u64 {
        self.0 = self
            .0
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        self.0
    }

    fn f(&mut self) -> f64 {
        const ODD: [f64; 8] = [
            f64::MAX,
            f64::MIN,
            f64::NAN,
            f64::INFINITY,
            f64::NEG_INFINITY,
            -1e300,
            1e-300,
            -123_456_789_012.0,
        ];
        ODD[(self.next() % 8) as usize]
    }
}

#[test]
fn wake_shadow_rows_stay_under_600_bytes_for_any_values() {
    let mut g = Lcg(7);
    let secs: Vec<Sec> = (0..60)
        .map(|_| Sec {
            seq: u64::MAX,
            wall_s: u64::MAX,
            at_ns: u64::MAX,
            frame: g.next(),
            floor: g.f(),
            floor_x: g.f(),
            mean_x: g.f(),
            stamp_x: g.f(),
            wake: g.f(),
            stamp: g.f(),
            srv_cb: g.f(),
            fit: g.f(),
            lag: g.f(),
            unc: g.f(),
            mode: Fit::Gathering,
            blocks: u32::MAX,
        })
        .collect();
    let line = Line {
        id: u32::MAX,
        frame: u64::MAX,
        ns: u64::MAX,
        frozen: None,
        seq: u64::MAX,
        stamped: true,
    };
    for (a, b) in [(f64::MAX, 1e300), (-1e300, -1e300), (f64::NAN, 1e-300)] {
        let frozen = Frozen {
            frame0: u64::MAX,
            a,
            b,
        };
        for end in [
            End::Turn,
            End::Stepped,
            End::Break(Reason::IndexBack),
            End::Stop,
        ] {
            let mut out = String::new();
            rows::minute(
                &mut out,
                &rows::MinuteIn {
                    secs: &secs,
                    line: &line,
                    frozen: &frozen,
                    nom_ns: 1e-300,
                    at_ns: u64::MAX,
                    blocks: u32::MAX,
                    breaks: u32::MAX,
                    no_wake: u32::MAX,
                    end,
                },
            );
            assert!(out.len() < 600, "{} B: {out}", out.len());
            out.clear();
            rows::second(&mut out, i64::MIN, &secs[3], &frozen);
            assert!(out.len() < 600, "{} B: {out}", out.len());
            out.clear();
            rows::hour(
                &mut out,
                &rows::HourIn {
                    at_ns: u64::MAX,
                    seconds: usize::MAX,
                    spreads: [(f64::MAX, f64::NAN), (-1e300, 1e300), (0.0, 0.0)],
                    events: u32::MAX,
                    shown: u32::MAX,
                    breaks: u32::MAX,
                    settled_share: f64::NAN,
                    cost_mean_ns: u64::MAX,
                    cost_max_ns: u64::MAX,
                    rows: u32::MAX,
                    rows_max_ns: u64::MAX,
                    bytes: u64::MAX,
                    end,
                },
            );
            assert!(out.len() < 600, "{} B: {out}", out.len());
        }
    }
}

#[test]
fn wake_shadow_takes_garbage_blocks_without_panic() {
    let mut g = Lcg(11);
    let rows = Rows::default();
    let log = Rc::clone(&rows.0);
    let mut shadow = WakeShadow::with_out(48_000.0, false, rows);
    let mut b = Block::new(0, 256, 1, BlockFlags::NONE, 0, vec![0.0; 256]);
    // Runs of sane blocks broken by garbage, so lines freeze and rows get written too.
    let mut frame = 0u64;
    let mut ns = 1u64 << 62;
    for k in 0..400_000u64 {
        if k % 5_000 < 30 {
            b.start_sample = g.next();
            b.frames = (g.next() % 5_000) as u32;
            b.callback_ns = g.next() % 3;
            b.host_ns = g.next();
            b.wall_ns = g.next();
            b.capture_stamp = g.next().is_multiple_of(2);
            b.flags = if g.next().is_multiple_of(3) {
                BlockFlags::XRUN
            } else {
                BlockFlags::NONE
            };
        } else {
            frame = frame.wrapping_add(256);
            ns = ns.wrapping_add(5_333_333 + g.next() % 50_000);
            b.start_sample = frame;
            b.frames = 256;
            b.callback_ns = ns;
            b.host_ns = ns.wrapping_sub(g.next() % 4_000_000);
            b.wall_ns = ns;
            b.capture_stamp = true;
            b.flags = BlockFlags::NONE;
        }
        shadow.block(&b);
    }
    drop(shadow);
    assert!(!log.borrow().is_empty());
}

#[test]
fn wake_shadow_skips_and_counts_a_block_without_a_wake_time() {
    let mut s = Sim::new(256);
    s.run(150.0, steady);
    // One block in the 150th second carries no wake time; the stream goes on.
    s.step(BlockFlags::NONE, steady);
    s.block.callback_ns = 0;
    s.block.start_sample += 256;
    s.shadow.as_mut().expect("running").block(&s.block);
    s.k += 1;
    s.run(250.0, steady);
    assert!(s.rows(Row::Notice).iter().all(|r| !r.contains("wake time")));
    let minutes = s.rows(Row::Minute);
    let counted: Vec<&String> = minutes.iter().filter(|r| r.contains("no-wake")).collect();
    assert_eq!(counted.len(), 1, "{minutes:#?}");
    assert_eq!(num(counted[0], "no-wake blocks "), 1.0, "{}", counted[0]);
    assert!(counted[0].starts_with("wake shadow, minute: at 1764892920."));
    assert_eq!(s.rows(Row::Break).len(), 0);
    assert_eq!(minutes.len(), 3, "{minutes:#?}");
}

#[test]
fn wake_shadow_without_wake_times_says_so_once() {
    let mut s = Sim::new(256);
    for k in 0..40_000u64 {
        s.block.start_sample = k * 256;
        s.block.callback_ns = 0;
        s.block.host_ns = 1_000 + k;
        s.block.wall_ns = WALL0_NS + k * 5_333_333;
        s.shadow.as_mut().expect("running").block(&s.block);
    }
    s.stop();
    let rows = s.all();
    assert_eq!(rows.len(), 1, "{rows:#?}");
    assert_eq!(rows[0].0, Row::Notice);
    assert!(
        rows[0]
            .1
            .contains("a whole minute of blocks without a wake time")
    );
}
