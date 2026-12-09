//! Exact-index check of ac2's Core Audio backend on BlackHole 2ch, BlackHole's own loop from
//! output 1 to input 1.
//!
//! `coreaudio-loop loop`: opens BlackHole through `CoreAudioBackend` `CYCLES` times (default
//! 20) at each buffer size in `BUFFERS` (default `2048,1024`), each a fresh IOProc and
//! stream origin. Output 1 carries a -20 dBFS single-sample impulse every `PERIOD` samples.
//! Per impulse found on input 1 the delay is `input index - output index` on the stream's
//! shared sample index. It passes when every delay equals the stated latency
//! (`StaticLatency::Frames`, input + output), every impulse played comes back, no other
//! sample on either input is non-zero, and the stream ran to the end: BlackHole is a
//! bit-exact loop, so anything else is the backend's doing.
//!
//! A break is a block flagged `XRUN | DISCONTINUITY` (the HAL's I/O thread overloaded) or
//! whose index does not continue the previous block. A round trip from output index k to
//! input index j is across a break when the break's frames (the block, and any frames lost
//! just before it) overlap `[k, j]`: k included, since a break in the block that rendered the
//! impulse moves it as much as one in the block that captured it.
//!
//! `JUDGE=strict` (the default) fails on any break. `JUDGE=lenient`, for a shared hosted
//! runner, reports each flagged HAL overload as a runner event and judges everything outside
//! it as strictly; more than `MAX_EVENTS` (default 2) events in the run fail as "runner too
//! loaded to judge" (exit 3). A break without the backend's flag, an overflow, a
//! configuration change or a stopped stream fails in either mode. The last line is
//! `EVENTS <n>`, the flagged overloads seen.
//!
//! `coreaudio-loop consent`: silent. The microphone authorization, a bounded request for it
//! (does the call return, does its handler run), then a silent open with a short consent
//! wait, which must return rather than hang whatever macOS answers.
//!
//! Refuses anything but BlackHole on a GitHub-hosted runner (the same guards as the sox
//! stimulus in macos-blackhole.sh): on a real interface this would put impulses on a
//! loudspeaker.

#[cfg(not(target_os = "macos"))]
fn main() {
    eprintln!("coreaudio-loop only runs on macOS");
    std::process::exit(2);
}

#[cfg(target_os = "macos")]
fn main() {
    let r = match std::env::args().nth(1).as_deref() {
        Some("loop") => mac::loopback(),
        Some("consent") => mac::consent().map(|ok| if ok { 0 } else { 1 }),
        _ => {
            eprintln!("usage: coreaudio-loop loop|consent");
            std::process::exit(2);
        }
    };
    match r {
        Ok(0) => {}
        Ok(code) => std::process::exit(code),
        Err(e) => {
            eprintln!("coreaudio-loop failed: {e}");
            std::process::exit(2);
        }
    }
}

#[cfg(target_os = "macos")]
mod mac {
    use std::collections::BTreeMap;
    use std::error::Error;
    use std::time::{Duration, Instant};

    use ac2_audio::{
        Backend, BlockFlags, CoreAudioBackend, DeviceId, DeviceSelector, DuplexRequest, Gain,
        HistoryRequest, IndexExactness, MaxLevel, OutputSource, Presence, Route, Slot,
        StaticLatency,
    };

    type Res<T> = Result<T, Box<dyn Error>>;

    const UID: &str = "BlackHole2ch_UID";
    /// Long enough apart that the generator's fade-in (20 ms) is over before the first one.
    const PERIOD: u64 = 4800;
    /// -20 dBFS, the request's maximum level.
    const PEAK: f32 = 0.1;

    struct Pulses {
        n: u64,
    }

    impl ac2_audio::SignalSource for Pulses {
        fn fill(&mut self, out: &mut [f32]) {
            for s in out {
                *s = if self.n.is_multiple_of(PERIOD) {
                    PEAK
                } else {
                    0.0
                };
                self.n += 1;
            }
        }
    }

    fn env<T: std::str::FromStr>(name: &str, default: T) -> T {
        std::env::var(name)
            .ok()
            .and_then(|v| v.parse().ok())
            .unwrap_or(default)
    }

    /// The guards: a GitHub-hosted runner, and BlackHole as Core Audio lists it.
    fn guard() -> Res<DeviceId> {
        if std::env::var("GITHUB_ACTIONS").as_deref() != Ok("true")
            || std::env::var("RUNNER_ENVIRONMENT").as_deref() != Ok("github-hosted")
        {
            return Err("plays only on a GitHub-hosted runner".into());
        }
        let d = cahal::System::device_by_uid(UID)?.ok_or("no BlackHole 2ch device")?;
        let info = d.info()?;
        if !info.name.starts_with("BlackHole") || info.transport != cahal::Transport::Virtual {
            return Err(format!(
                "{UID} is '{}' ({:?}), not the virtual BlackHole: refusing",
                info.name, info.transport
            )
            .into());
        }
        println!(
            "device {} '{}' ({:?}), object id {}",
            UID,
            info.name,
            info.transport,
            d.object_id()
        );
        Ok(DeviceId(format!("coreaudio:{UID}")))
    }

    fn generation(b: &CoreAudioBackend, id: &DeviceId) -> Option<u64> {
        match b.probe(&DeviceSelector::Id(id.clone())) {
            Presence::Present { generation } => Some(generation),
            _ => None,
        }
    }

    /// How a flagged HAL overload is judged.
    #[derive(Clone, Copy, PartialEq, Eq, Debug)]
    enum Judge {
        /// Any break fails.
        Strict,
        /// A flagged overload is reported; everything outside it is judged as strictly.
        Lenient,
    }

    fn judge() -> Res<Judge> {
        match std::env::var("JUDGE").as_deref() {
            Err(_) | Ok("strict") => Ok(Judge::Strict),
            Ok("lenient") => Ok(Judge::Lenient),
            Ok(other) => Err(format!("JUDGE={other}: expected strict or lenient").into()),
        }
    }

    pub(crate) fn loopback() -> Res<i32> {
        let id = guard()?;
        let judge = judge()?;
        let max_events: u32 = env("MAX_EVENTS", 2);
        let cycles: u32 = env("CYCLES", 20);
        let seconds: f64 = env("SECONDS", 2.0);
        let buffers: Vec<u32> = std::env::var("BUFFERS")
            .unwrap_or_else(|_| "2048,1024".into())
            .split(',')
            .filter_map(|s| s.trim().parse().ok())
            .collect();
        let backend = CoreAudioBackend::new().with_consent_wait(Duration::from_secs(5));
        let caps = backend
            .enumerate()?
            .into_iter()
            .find(|c| c.id == id)
            .ok_or("BlackHole is not in the Core Audio backend's list")?;
        println!(
            "listed: '{}', clock {:?}, index {:?}, latency {:?}, notes {:?}; judging {judge:?}",
            caps.name, caps.duplex_clock, caps.index, caps.latency, caps.notes
        );
        let mut anomalies = 0u32;
        let mut events = 0u32;
        let mut generations = Vec::new();
        for &buffer in &buffers {
            let mut delays: BTreeMap<i64, u32> = BTreeMap::new();
            let mut across: BTreeMap<i64, u32> = BTreeMap::new();
            let mut stated_all: BTreeMap<u32, u32> = BTreeMap::new();
            let mut outin_all: BTreeMap<i64, u32> = BTreeMap::new();
            let (mut buffer_anomalies, mut buffer_events) = (0u32, 0u32);
            for cycle in 0..cycles {
                generations.push(generation(&backend, &id));
                let r = one_cycle(&backend, &id, buffer, seconds)?;
                *stated_all.entry(r.stated).or_default() += 1;
                for (d, n) in &r.delays {
                    *delays.entry(*d).or_default() += n;
                }
                for (d, n) in &r.across {
                    *across.entry(*d).or_default() += n;
                }
                let found = r.anomalies();
                let verdict = match (found.is_empty(), r.events, judge) {
                    (true, 0, _) => "ok".to_string(),
                    (true, n, Judge::Lenient) => format!("{n} reported runner event(s)"),
                    (true, n, Judge::Strict) => format!("MISMATCH: {n} flagged break(s), strict"),
                    (false, _, _) => format!("MISMATCH: {}", found.join("; ")),
                };
                println!(
                    "{buffer} cycle {cycle:2}: {} Hz, buffer {:?}, stated {} (in {} + out {}), \
                     {} out / {} in impulses, delays {:?}, across a break {:?}, missing {} \
                     (+{} across a break), strays {} (+{} across a break), breaks [{}], \
                     events {}, out-in {:?}, host jumps {:?}, {verdict}",
                    r.rate,
                    r.buffer,
                    r.stated,
                    r.stated_in,
                    r.stated_out,
                    r.outputs,
                    r.inputs,
                    r.delays,
                    r.across,
                    r.missing,
                    r.missing_across,
                    r.strays,
                    r.strays_across,
                    r.breaks
                        .iter()
                        .map(Break::describe)
                        .collect::<Vec<_>>()
                        .join(" "),
                    r.stream_events,
                    r.outin,
                    &r.host_jumps[..r.host_jumps.len().min(8)],
                );
                for o in &r.odd {
                    println!("ODD buffer {buffer} cycle {cycle}: {o}");
                }
                for (d, n) in &r.outin {
                    *outin_all.entry(*d).or_default() += n;
                }
                buffer_anomalies += u32::from(!found.is_empty());
                buffer_events += r.events;
            }
            let clean = buffer_anomalies == 0 && (judge == Judge::Lenient || buffer_events == 0);
            println!(
                "RESULT buffer {buffer}: stated {stated_all:?}, measured {delays:?}, across a flagged \
                 break {across:?}, per-cycle out-in {outin_all:?}, {buffer_events} flagged \
                 overload(s), {}",
                match (clean, buffer_events) {
                    (false, _) => "FAIL",
                    (true, 0) => "exact",
                    (true, _) => "exact outside the reported runner events",
                }
            );
            anomalies += buffer_anomalies;
            events += buffer_events;
        }
        generations.push(generation(&backend, &id));
        generations.dedup();
        println!("probe generations (object ids) across every open/close: {generations:?}");
        let code = match judge {
            _ if anomalies > 0 => {
                println!("FAIL: {anomalies} cycle(s) with an impulse, sample or stream wrong");
                1
            }
            Judge::Strict if events > 0 => {
                println!("FAIL: {events} flagged break(s); strict judging fails on any");
                1
            }
            Judge::Lenient if events > max_events => {
                println!(
                    "FAIL: runner too loaded to judge: {events} flagged HAL overloads (more than \
                     {max_events}); everything outside them held"
                );
                3
            }
            _ if events > 0 => {
                println!(
                    "PASS with {events} reported runner event(s): every impulse outside a \
                     flagged HAL overload back at T + stated latency"
                );
                0
            }
            _ => {
                println!("PASS: every impulse back at T + stated latency");
                0
            }
        };
        println!("EVENTS {events}");
        Ok(code)
    }

    /// A block the backend flagged as breaking continuity, or whose index does not continue
    /// the previous block.
    struct Break {
        /// The block's first index.
        at: u64,
        frames: u32,
        /// Indexes skipped just before the block.
        lost: u64,
        flags: BlockFlags,
    }

    impl Break {
        /// The HAL overloaded its I/O thread and said so: the only break a loaded runner
        /// excuses. Anything else (an unflagged jump, an overflow of this tool's ring, a
        /// configuration change) is not the runner's load.
        fn overload(&self) -> bool {
            self.flags
                .intersects(BlockFlags::XRUN | BlockFlags::DISCONTINUITY)
                && !self
                    .flags
                    .intersects(BlockFlags::OVERFLOW | BlockFlags::CONFIG_CHANGE)
                && (self.lost == 0 || self.flags.contains(BlockFlags::DISCONTINUITY))
        }

        fn end(&self) -> u64 {
            self.at + u64::from(self.frames)
        }

        /// The break's frames (the lost ones and the block) overlap `[k, j]`.
        fn overlaps(&self, k: u64, j: u64) -> bool {
            self.at - self.lost <= j && self.end() > k
        }

        fn describe(&self) -> String {
            format!(
                "{}+{}{}:f{:#x}{}",
                self.at,
                self.frames,
                if self.lost > 0 {
                    format!(" lost {}", self.lost)
                } else {
                    String::new()
                },
                self.flags.bits(),
                if self.overload() { "" } else { ":UNFLAGGED" }
            )
        }
    }

    struct CycleResult {
        rate: u32,
        buffer: Option<u32>,
        stated: u32,
        stated_in: u32,
        stated_out: u32,
        exact: bool,
        outputs: usize,
        inputs: usize,
        delays: BTreeMap<i64, u32>,
        /// Round trips across a flagged break, kept apart.
        across: BTreeMap<i64, u32>,
        /// Impulses played whose return falls in the captured span but never came.
        missing: u32,
        missing_across: u32,
        strays: u64,
        strays_across: u64,
        breaks: Vec<Break>,
        /// Flagged HAL overloads; adjacent flagged blocks (the xrun, then the gap a cycle
        /// later) are one.
        events: u32,
        /// Breaks that are not a flagged overload.
        unflagged: usize,
        /// Frames captured against those due over the capture loop.
        captured: u64,
        due: u64,
        stream_events: String,
        /// The host stopped, reset or reported an error or a configuration change.
        stopped: bool,
        /// Histogram of each cycle's out - in, frames from host times.
        outin: BTreeMap<i64, u32>,
        /// (block start, frames) where a block's host time step is not its frame count.
        host_jumps: Vec<(u64, i64)>,
        /// Every impulse not back at the stated latency, with the cycles around it.
        odd: Vec<String>,
    }

    impl CycleResult {
        /// Everything wrong outside the flagged overloads; empty when the cycle holds.
        fn anomalies(&self) -> Vec<String> {
            let stated = i64::from(self.stated);
            let mut v = Vec::new();
            if !self.exact {
                v.push("index not exact".into());
            }
            if self.delays.keys().any(|&d| d != stated) {
                v.push(format!("delays {:?} besides {stated}", self.delays));
            }
            if self.delays.is_empty() {
                v.push("no round trip outside a break".into());
            }
            if self.missing > 0 {
                v.push(format!("{} impulse(s) missing", self.missing));
            }
            if self.strays > 0 {
                v.push(format!("{} stray sample(s)", self.strays));
            }
            if self.unflagged > 0 {
                v.push(format!(
                    "{} break(s) not a flagged overload",
                    self.unflagged
                ));
            }
            if self.stopped {
                v.push(format!("stream stopped or erred: {}", self.stream_events));
            }
            // Half the due frames: callback scheduling never costs that much; a device that
            // stopped delivering does.
            if self.captured * 2 < self.due {
                v.push(format!("captured {} of {} frames", self.captured, self.due));
            }
            v
        }
    }

    fn one_cycle(
        b: &CoreAudioBackend,
        id: &DeviceId,
        buffer: u32,
        seconds: f64,
    ) -> Res<CycleResult> {
        let (mut gen_handle, port) = ac2_audio::generator(2)?;
        gen_handle.set_routes(Slot::FIRST, &[Route::unity(0)])?;
        gen_handle.set_ceiling_rms(f64::from(PEAK))?;
        let mut req = DuplexRequest::new(vec![0, 1], 2, MaxLevel::from_peak_db(-20.0)?);
        req.input_device = DeviceSelector::Id(id.clone());
        req.output_device = DeviceSelector::Id(id.clone());
        req.buffer_frames = Some(buffer);
        req.output = OutputSource::Generator(port);
        req.history = Some(HistoryRequest {
            channel: 0,
            seconds: seconds + 2.0,
        });
        let mut stream = b.open(req)?;
        let neg = stream.negotiated().clone();
        let (stated_in, stated_out) = match neg.latency {
            StaticLatency::Frames { input, output, .. } => (input, output),
            other => return Err(format!("stated latency {other:?}, expected frames").into()),
        };
        gen_handle.set_gain(Slot::FIRST, Gain::UNITY);
        // Declared at its peak, an upper bound on its RMS, with a crest of 1.
        let Ok(generation) = gen_handle.set_source(
            Slot::FIRST,
            Box::new(Pulses { n: 1 }),
            ac2_audio::SourceLevel::fixed(f64::from(PEAK), 1.0),
        ) else {
            return Err("generator refused its source".into());
        };
        if gen_handle.fire(Slot::FIRST, generation, None).is_err() {
            return Err("generator fire queue full".into());
        }

        let mut inputs = Vec::new();
        let mut stray_at = Vec::new();
        let mut breaks = Vec::new();
        let mut next: Option<u64> = None;
        let mut first = None;
        let mut captured = 0u64;
        // Per capture block: (start, frames, flags, callback_ns, capture_ns); per output
        // tick: (start, frames, flags, playback_ns). The same cycle shares the start index,
        // so playback_ns - capture_ns is that cycle's inOutputTime - inInputTime in host time.
        let mut blocks: Vec<(u64, u32, u32, u64, Option<u64>)> = Vec::new();
        let mut ticks: Vec<(u64, u32, u32, Option<u64>)> = Vec::new();
        let t0 = Instant::now();
        // Only what arrived while the generator ran at full level: its fade-out on stop
        // would scale an impulse into a stray.
        while t0.elapsed() < Duration::from_secs_f64(seconds) {
            while let Some(()) = stream.capture().pop_with(|h, a, c| {
                let ch = usize::from(h.channels);
                let s = if c.is_empty() {
                    a.to_vec()
                } else {
                    [a, c].concat()
                };
                for (i, f) in s.chunks(ch).enumerate() {
                    let at = h.start_sample + i as u64;
                    if (f[0] - PEAK).abs() < 1e-4 {
                        inputs.push(at);
                    } else if f[0] != 0.0 {
                        stray_at.push(at);
                    }
                    if f[1..].iter().any(|v| *v != 0.0) {
                        stray_at.push(at);
                    }
                }
                let jumped = next.is_some_and(|n| n != h.start_sample);
                if jumped || h.flags.breaks_continuity() {
                    breaks.push(Break {
                        at: h.start_sample,
                        frames: h.frames,
                        lost: next.map_or(0, |n| h.start_sample.saturating_sub(n)),
                        flags: h.flags,
                    });
                }
                first.get_or_insert(h.start_sample);
                captured += u64::from(h.frames);
                next = Some(h.start_sample + u64::from(h.frames));
                blocks.push((
                    h.start_sample,
                    h.frames,
                    h.flags.bits(),
                    h.callback_ns,
                    h.capture_ns,
                ));
            }) {}
            while let Some(t) = stream.pop_output_tick() {
                ticks.push((t.start_sample, t.frames, t.flags.bits(), t.playback_ns));
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        let due = (seconds * f64::from(neg.sample_rate)) as u64;
        gen_handle.stop(Slot::FIRST);
        let mut outputs = Vec::new();
        if let Some(h) = stream.history() {
            let end = h.written_end();
            let start = end.saturating_sub(h.capacity());
            let mut buf = vec![0.0f32; (end - start) as usize];
            h.read(start, &mut buf)?;
            outputs = buf
                .iter()
                .enumerate()
                .filter(|(_, v)| (**v - PEAK).abs() < 1e-4)
                .map(|(i, _)| start + i as u64)
                .collect();
        }
        let ev = stream.events();
        let stopped = ev.ended || ev.reset.is_some() || ev.errors > 0 || ev.config_changes > 0;
        let stream_events = format!("{ev:?}");
        let _ = stream.stop(Duration::from_secs(2));
        let rate = f64::from(neg.sample_rate);
        let fr = |ns: i128| (ns as f64 * rate / 1e9).round() as i64;
        let cap: BTreeMap<u64, Option<u64>> = blocks.iter().map(|b| (b.0, b.4)).collect();
        // Per cycle out - in (frames, from host times); and where the host time of a block
        // does not advance by its frame count (sample time and host time disagree).
        let mut outin: BTreeMap<i64, u32> = BTreeMap::new();
        let outin_of =
            |t: &(u64, u32, u32, Option<u64>)| match (cap.get(&t.0).copied().flatten(), t.3) {
                (Some(c), Some(p)) => Some(fr(p as i128 - c as i128)),
                _ => None,
            };
        for t in &ticks {
            if let Some(d) = outin_of(t) {
                *outin.entry(d).or_default() += 1;
            }
        }
        let mut host_jumps = Vec::new();
        for w in blocks.windows(2) {
            if let (Some(a), Some(b)) = (w[0].4, w[1].4) {
                let dev = fr(b as i128 - a as i128) - (w[1].0 - w[0].0) as i64;
                if dev != 0 {
                    host_jumps.push((w[1].0, dev));
                }
            }
        }
        let stated = i64::from(stated_in + stated_out);
        let across_break = |k: u64, j: u64| breaks.iter().any(|b| b.overlaps(k, j));
        let mut odd = Vec::new();
        let mut delays: BTreeMap<i64, u32> = BTreeMap::new();
        let mut across: BTreeMap<i64, u32> = BTreeMap::new();
        for &j in &inputs {
            if let Some(&k) = outputs.iter().rev().find(|&&k| k <= j) {
                // A round trip with a break in any block it touched, the rendering one
                // included, is outside the exactness claim: the stream said the line broke.
                let flagged = across_break(k, j);
                let into = if flagged { &mut across } else { &mut delays };
                *into.entry(j as i64 - k as i64).or_default() += 1;
                if j as i64 - k as i64 != stated {
                    let tick = ticks.iter().find(|t| t.0 <= k && k < t.0 + u64::from(t.1));
                    let bi = blocks
                        .iter()
                        .position(|b| b.0 <= j && j < b.0 + u64::from(b.1));
                    let around: Vec<String> = bi
                        .map(|i| {
                            blocks[i.saturating_sub(3)..(i + 2).min(blocks.len())]
                                .iter()
                                .map(|b| {
                                    format!(
                                        "{}:f{:#x}:cb-cap={:?}fr",
                                        b.0,
                                        b.2,
                                        b.4.map(|c| fr(b.3 as i128 - c as i128))
                                    )
                                })
                                .collect()
                        })
                        .unwrap_or_default();
                    let ticks_near: Vec<String> = ticks
                        .iter()
                        .filter(|t| t.0 + 3 * u64::from(t.1) >= k && t.0 <= k + 3 * u64::from(t.1))
                        .map(|t| format!("{}:f{:#x}:out-in={:?}", t.0, t.2, outin_of(t)))
                        .collect();
                    odd.push(format!(
                        "in {j} out {k} delay {} (k in cycle {:?}, k-cycle {}), flagged {flagged}; \
                         out ticks near k [{}]; in blocks near j [{}]",
                        j as i64 - k as i64,
                        tick.map(|t| t.0),
                        tick.map(|t| k - t.0).unwrap_or(0),
                        ticks_near.join(" "),
                        around.join(" ")
                    ));
                }
            }
        }
        // Every impulse played whose return lies inside what was captured must be there.
        let back: std::collections::BTreeSet<u64> = inputs.iter().copied().collect();
        let span = first.zip(next);
        let (mut missing, mut missing_across) = (0u32, 0u32);
        for &k in &outputs {
            let j = k + u64::from(stated_in + stated_out);
            if span.is_some_and(|(a, e)| j >= a && j < e) && !back.contains(&j) {
                if across_break(k, j) {
                    missing_across += 1;
                } else {
                    missing += 1;
                }
            }
        }
        // A stray at input j may be an impulse rendered at j - stated in a broken block.
        let back_to = |j: u64| j.saturating_sub(u64::from(stated_in + stated_out));
        let strays_across = stray_at
            .iter()
            .filter(|&&j| across_break(back_to(j), j))
            .count() as u64;
        let strays = stray_at.len() as u64 - strays_across;
        let unflagged = breaks.iter().filter(|b| !b.overload()).count();
        let mut events = 0u32;
        let mut prev_end = None;
        for b in breaks.iter().filter(|b| b.overload()) {
            if prev_end != Some(b.at - b.lost) {
                events += 1;
            }
            prev_end = Some(b.end());
        }
        // An overload the host reported whose block never reached this loop is one too.
        if events == 0 && ev.xruns > 0 {
            events = 1;
        }
        Ok(CycleResult {
            rate: neg.sample_rate,
            buffer: neg.buffer_frames,
            stated: stated_in + stated_out,
            stated_in,
            stated_out,
            exact: neg.index == IndexExactness::Exact,
            outputs: outputs.len(),
            inputs: inputs.len(),
            delays,
            across,
            missing,
            missing_across,
            strays,
            strays_across,
            breaks,
            events,
            unflagged,
            captured,
            due,
            stream_events,
            stopped,
            outin,
            host_jumps,
            odd,
        })
    }

    /// Silent. Reports what macOS does with a microphone request from this process, then
    /// that a silent open returns within its consent wait.
    pub(crate) fn consent() -> Res<bool> {
        let id = guard()?;
        let wait: u64 = env("WAIT", 10);
        println!("authorization before: {:?}", cahal::consent::microphone());
        let t = Instant::now();
        let r = cahal::consent::request_microphone(Duration::from_secs(wait));
        println!(
            "request (bounded at {wait} s): {:?} after {:.2} s; call returned {}, handler ran {}",
            r.authorization,
            t.elapsed().as_secs_f64(),
            r.call_returned,
            r.answered
        );
        println!("authorization after: {:?}", cahal::consent::microphone());

        let (tx, rx) = std::sync::mpsc::channel();
        let open_id = id.clone();
        std::thread::spawn(move || {
            let b = CoreAudioBackend::new().with_consent_wait(Duration::from_secs(5));
            let mut req =
                DuplexRequest::new(vec![0, 1], 2, MaxLevel::from_peak_db(-20.0).expect("level"));
            req.input_device = DeviceSelector::Id(open_id.clone());
            req.output_device = DeviceSelector::Id(open_id);
            let t = Instant::now();
            let r = b.open(req).map(|mut s| {
                std::thread::sleep(Duration::from_millis(500));
                let mut blocks = 0u64;
                while let Some(()) = s.capture().pop_with(|_, _, _| blocks += 1) {}
                let _ = s.stop(Duration::from_secs(2));
                blocks
            });
            let _ = tx.send((r.map_err(|e| e.to_string()), t.elapsed()));
        });
        match rx.recv_timeout(Duration::from_secs(30)) {
            Ok((Ok(blocks), t)) => println!(
                "silent open: ran, {blocks} blocks in 0.5 s (opened in {:.2} s)",
                t.as_secs_f64()
            ),
            Ok((Err(e), t)) => {
                println!("silent open: refused in {:.2} s: {e}", t.as_secs_f64())
            }
            Err(_) => {
                println!("silent open: HANG (no answer in 30 s)");
                return Ok(false);
            }
        }
        Ok(true)
    }
}
