use super::*;
use ac2_proto::model::{BackendKind, ClockRelation};

fn sidecar(name: &str) -> Sidecar {
    let st = ac2_proto::samples::state();
    Sidecar {
        format: FORMAT.into(),
        version: VERSION,
        software: Software {
            ac2: "ac2d 0.0.0".into(),
            build: "test".into(),
            protocol: ac2_proto::PROTO_VERSION,
        },
        audio: AudioFile {
            file: format!("{name}{AUDIO_SUFFIX}"),
            sample_rate_hz: 48_000,
            channels: vec![
                RecordedChannel {
                    input: 0,
                    remote: None,
                    name: Some("Loop return".into()),
                    mic: None,
                    roles: vec![
                        ChannelRole::Loopback,
                        ChannelRole::Reference {
                            measurement: "main".into(),
                        },
                    ],
                },
                RecordedChannel {
                    input: 1,
                    remote: None,
                    name: Some("Room mic".into()),
                    mic: Some("M30".into()),
                    roles: vec![ChannelRole::Measured {
                        measurement: "main".into(),
                    }],
                },
                RecordedChannel {
                    input: ac2_proto::model::REMOTE_BASE,
                    remote: Some(RemoteInput {
                        slot: 0,
                        rig: ac2_proto::units::RigId(7),
                        rig_name: "ketunkolo".into(),
                        channel: 1,
                    }),
                    name: Some("ketunkolo In 2".into()),
                    mic: None,
                    roles: Vec::new(),
                },
            ],
        },
        device: RecordedDevice {
            backend: BackendKind::Fake,
            input_device: DeviceId("fake".into()),
            output_device: DeviceId("fake".into()),
            buffer_frames: 256,
            clock: ClockRelation::SingleCallback,
            stream_epoch: StreamEpoch(3),
            loopback: Some(LoopbackRoute {
                output: 0,
                input: 0,
            }),
        },
        start: Mark::new(1000, 1_790_000_000_000_000_000),
        end: None,
        limits: Limits {
            max_duration: Seconds(60.0),
            max_bytes: None,
        },
        started_by: ClientId("alice".into()),
        initial: Initial {
            measurements: st.measurements.clone(),
            delays: st.delays.clone(),
            generator: st.generator.clone(),
            inputs: st.inputs.clone(),
            calibrations: st.calibrations.clone(),
        },
        timeline: vec![TimelineEntry {
            at_sample: SampleIndex(1500),
            frame: 500,
            wall_ns: WallNs(1_790_000_000_010_000_000),
            change: TimelineChange::Measurement(Box::new(Patch::Set(st.measurements[0].clone()))),
        }],
        discontinuities: vec![
            Discontinuity {
                frame: 256,
                stream_sample: SampleIndex(1256),
                lost_frames: 0,
                estimated: false,
                causes: vec![DiscontinuityCause::Xrun],
            },
            Discontinuity {
                frame: 512,
                stream_sample: SampleIndex(2512),
                lost_frames: 1000,
                estimated: false,
                causes: vec![DiscontinuityCause::RecorderBehind],
            },
            Discontinuity {
                frame: 640,
                stream_sample: SampleIndex(3640),
                lost_frames: 0,
                estimated: false,
                causes: vec![DiscontinuityCause::StampsMoved],
            },
        ],
        remote_gaps: vec![
            RemoteGap {
                channel: 2,
                frame: 280,
                stream_sample: SampleIndex(1280),
                frames: 64,
                late: true,
            },
            RemoteGap {
                channel: 2,
                frame: 600,
                stream_sample: SampleIndex(2600),
                frames: 200,
                late: false,
            },
        ],
        remote_slips: vec![RemoteSlip {
            channel: 2,
            frame: 800,
            stream_sample: SampleIndex(2800),
            samples: -3,
        }],
        remote_timing: vec![
            RemoteTiming {
                channel: 2,
                frame: 0,
                stream_sample: SampleIndex(2000),
                placed: RemotePlacement::Exact,
            },
            RemoteTiming {
                channel: 2,
                frame: 900,
                stream_sample: SampleIndex(2900),
                placed: RemotePlacement::Tracked { ppm: 7.312 },
            },
        ],
    }
}

#[test]
fn sidecar_round_trips_and_a_foreign_version_is_refused() {
    let dir = tempfile::tempdir().expect("dir");
    let s = sidecar("a");
    write_sidecar(dir.path(), "a", &s).expect("write");
    assert_eq!(read_sidecar(dir.path(), "a").expect("read"), s);
    let mut v: serde_json::Value =
        serde_json::from_slice(&fs::read(sidecar_path(dir.path(), "a")).expect("read"))
            .expect("json");
    v["version"] = serde_json::json!(VERSION + 1);
    v["field_from_the_future"] = serde_json::json!(1);
    fs::write(sidecar_path(dir.path(), "a"), v.to_string()).expect("write");
    let e = read_sidecar(dir.path(), "a").expect_err("newer version");
    assert!(e.to_string().contains("version"), "{e}");
    assert!(matches!(
        read_sidecar(dir.path(), "missing"),
        Err(RawError::NotFound(_))
    ));
}

/// A sidecar whose electrical calibrations state no mic loading (taken unloaded) still
/// reads, as unloaded.
#[test]
fn sidecar_calibration_without_loading_reads_unloaded() {
    use ac2_proto::model::CalMethod;
    let dir = tempfile::tempdir().expect("dir");
    let s = sidecar("a");
    assert!(s.initial.calibrations.iter().any(|e| matches!(
        e.spl.method,
        CalMethod::Electrical {
            loading: Some(_),
            ..
        }
    )));
    write_sidecar(dir.path(), "a", &s).expect("write");
    let mut v: serde_json::Value =
        serde_json::from_slice(&fs::read(sidecar_path(dir.path(), "a")).expect("read"))
            .expect("json");
    let mut removed = 0;
    for e in v["initial"]["calibrations"].as_array_mut().expect("cals") {
        if let Some(m) = e["spl"]["method"].as_object_mut() {
            removed += usize::from(m.remove("loading").is_some());
        }
    }
    assert_eq!(removed, 1);
    fs::write(sidecar_path(dir.path(), "a"), v.to_string()).expect("write");
    let r = read_sidecar(dir.path(), "a").expect("read");
    let mut want = s.initial.calibrations.clone();
    for e in &mut want {
        if let CalMethod::Electrical { loading, .. } = &mut e.spl.method {
            *loading = None;
        }
    }
    assert_eq!(r.initial.calibrations, want);
}

#[test]
fn file_frames_and_stream_samples_map_across_gaps() {
    let s = sidecar("a");
    // Frames 0..512 are samples 1000..1512; the recorder lost 1000 samples before
    // frame 512, which is sample 2512.
    assert_eq!(stream_sample_of(&s, 0), 1000);
    assert_eq!(stream_sample_of(&s, 511), 1511);
    assert_eq!(stream_sample_of(&s, 512), 2512);
    assert_eq!(stream_sample_of(&s, 600), 2600);
    let f = |x| frame_of(1000, &s.discontinuities, x);
    assert_eq!(f(900), 0);
    assert_eq!(f(1000), 0);
    assert_eq!(f(1300), 300);
    assert_eq!(f(1511), 511);
    assert_eq!(
        f(2000),
        512,
        "a lost sample maps to the next recorded frame"
    );
    assert_eq!(f(2512), 512);
    assert_eq!(f(2600), 600);
}

#[test]
fn an_unfinished_recording_is_finished_as_interrupted() {
    let dir = tempfile::tempdir().expect("dir");
    let mut s = sidecar("cut");
    s.discontinuities.truncate(1);
    write_sidecar(dir.path(), "cut", &s).expect("write");
    let mut w = WavWriter::create(&audio_path(dir.path(), "cut"), 2, 48_000).expect("create");
    w.write(&vec![0.25; 2 * 300]).expect("write");
    // Dropped without finish: the header still says nothing was recorded.
    drop(w);
    let mut done = sidecar("done");
    done.end = Some(End {
        at: Mark::new(1010, 1),
        frames: 10,
        reason: RecordingEnd::Stopped,
    });
    write_sidecar(dir.path(), "done", &done).expect("write");

    assert!(
        recover(dir.path(), 0, std::time::Duration::from_secs(3600))
            .finished
            .is_empty(),
        "a file written just now may still be recording"
    );
    let r = recover(
        dir.path(),
        1_790_000_000_500_000_000,
        std::time::Duration::ZERO,
    )
    .finished;
    assert_eq!(r.len(), 1, "only the unfinished one");
    assert_eq!(r[0].0, "cut");
    assert_eq!(r[0].1.as_ref().ok(), Some(&300));
    let back = read_sidecar(dir.path(), "cut").expect("read");
    let end = back.end.expect("ended");
    assert_eq!(end.reason, RecordingEnd::Interrupted);
    assert_eq!(end.frames, 300);
    assert_eq!(end.at.stream_sample, SampleIndex(1300));
    // Remote marks past the last frame go; a gap the end cuts keeps the part recorded.
    assert_eq!(
        back.remote_gaps
            .iter()
            .map(|g| (g.frame, g.frames))
            .collect::<Vec<_>>(),
        vec![(280, 20)]
    );
    assert!(back.remote_slips.is_empty());
    assert_eq!(
        back.remote_timing
            .iter()
            .map(|t| t.frame)
            .collect::<Vec<_>>(),
        vec![0],
        "the placement from the start holds; the change past the end goes"
    );
    let reader = WavReader::open(&audio_path(dir.path(), "cut")).expect("open");
    assert_eq!(reader.info().frames, 300);
    assert!(
        recover(dir.path(), 0, std::time::Duration::ZERO)
            .finished
            .is_empty(),
        "nothing left to finish"
    );

    let names: Vec<String> = list(dir.path())
        .expect("list")
        .rows
        .into_iter()
        .map(|(n, _)| n)
        .collect();
    assert_eq!(names.len(), 2);
}

#[test]
fn paths_name_their_recording() {
    let p = Path::new("/r/show 1.ac2rec.json");
    assert_eq!(
        split_path(p),
        Some((PathBuf::from("/r"), "show 1".to_owned()))
    );
    assert_eq!(
        split_path(Path::new("/r/show.wav")),
        Some((PathBuf::from("/r"), "show".to_owned()))
    );
    assert_eq!(split_path(Path::new("/r/show.flac")), None);
    assert!(validate_name("show 1").is_ok());
    assert!(validate_name("../x").is_err());
}

/// A 16-bit PCM WAV as a recorder writes it: mono, 48 kHz.
fn pcm16(path: &Path, samples: &[i16]) {
    let data: Vec<u8> = samples.iter().flat_map(|s| s.to_le_bytes()).collect();
    let mut b = Vec::new();
    b.extend_from_slice(b"RIFF");
    b.extend_from_slice(&(36 + data.len() as u32).to_le_bytes());
    b.extend_from_slice(b"WAVEfmt ");
    b.extend_from_slice(&16u32.to_le_bytes());
    b.extend_from_slice(&1u16.to_le_bytes());
    b.extend_from_slice(&1u16.to_le_bytes());
    b.extend_from_slice(&48_000u32.to_le_bytes());
    b.extend_from_slice(&96_000u32.to_le_bytes());
    b.extend_from_slice(&2u16.to_le_bytes());
    b.extend_from_slice(&16u16.to_le_bytes());
    b.extend_from_slice(b"data");
    b.extend_from_slice(&(data.len() as u32).to_le_bytes());
    b.extend_from_slice(&data);
    fs::write(path, b).expect("write");
}

#[test]
fn a_recorders_wav_imports_as_a_finished_recording() {
    let dir = tempfile::tempdir().expect("dir");
    let src = dir.path().join("ZOOM0001.WAV");
    pcm16(&src, &[16_384, -32_768, 1, 0]);
    let s = import_wav(&src, dir.path(), "bedroom", 1_000_000_000).expect("import");
    assert_eq!(s.device.input_device.0, "file:ZOOM0001.WAV");
    assert_eq!(s.audio.sample_rate_hz, 48_000);
    assert_eq!(s.end.as_ref().map(|e| e.frames), Some(4));
    assert_eq!(read_sidecar(dir.path(), "bedroom").expect("read"), s);
    let mut r = WavReader::open(&audio_path(dir.path(), "bedroom")).expect("open");
    let mut b = [0.0f32; 4];
    assert_eq!(r.read(&mut b).expect("read"), 4);
    assert_eq!(b, [0.5, -1.0, 1.0 / 32_768.0, 0.0]);
    assert!(matches!(
        import_wav(&src, dir.path(), "bedroom", 0),
        Err(RawError::Exists(_))
    ));
}

/// What a start finds of a recording this build cannot read (a sidecar of another version,
/// unfinished, its audio never finalised) and of a converter's kept original: neither is
/// listed, and recovery touches neither file.
#[test]
fn a_sidecar_of_another_version_is_left_as_it_is() {
    let dir = tempfile::tempdir().expect("dir");
    write_sidecar(dir.path(), "old", &sidecar("old")).expect("write");
    let mut w = WavWriter::create(&audio_path(dir.path(), "old"), 2, 48_000).expect("create");
    w.write(&vec![0.25; 2 * 300]).expect("write");
    drop(w);
    let side = sidecar_path(dir.path(), "old");
    let mut v: serde_json::Value =
        serde_json::from_slice(&fs::read(&side).expect("read")).expect("json");
    v["version"] = serde_json::json!(VERSION - 1);
    v.as_object_mut().expect("map").remove("remote_timing");
    fs::write(&side, v.to_string()).expect("write");
    fs::copy(&side, dir.path().join("old.ac2rec.json.pre107")).expect("copy");
    let before = |p: &Path| fs::read(p).expect("read");
    let (side_was, audio_was) = (before(&side), before(&audio_path(dir.path(), "old")));

    let listed = list(dir.path()).expect("list");
    assert!(listed.rows.is_empty());
    let unreadable = |u: &[(String, RawError)]| {
        u.iter()
            .map(|(n, e)| (n.clone(), e.to_string()))
            .collect::<Vec<_>>()
    };
    let named = unreadable(&listed.unreadable);
    assert_eq!(
        named.len(),
        1,
        "the old one is named, not dropped: {named:?}"
    );
    assert_eq!(named[0].0, "old");
    assert!(
        named[0].1.contains(&format!(
            "sidecar version {}; this build reads version {VERSION} only",
            VERSION - 1
        )) && named[0].1.contains("old.ac2rec.json"),
        "{}",
        named[0].1
    );
    let rec = recover(dir.path(), 1, std::time::Duration::ZERO);
    assert!(rec.finished.is_empty());
    assert_eq!(unreadable(&rec.unreadable), named, "recovery names it too");
    assert_eq!(before(&side), side_was);
    assert_eq!(before(&audio_path(dir.path(), "old")), audio_was);
    assert_eq!(fs::read_dir(dir.path()).expect("dir").count(), 3);
    let e = read_sidecar(dir.path(), "old").expect_err("another version");
    let says = format!(
        "sidecar version {}; this build reads version {VERSION} only",
        VERSION - 1
    );
    assert!(e.to_string().contains(&says), "{e}");
    assert_eq!(before(&side), side_was);
    assert_eq!(before(&audio_path(dir.path(), "old")), audio_was);
}
