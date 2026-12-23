//! Round trips of every message variant, strictness, and version refusal.

use std::collections::BTreeSet;

use ac2_proto::frame::{MAX_HEADER_BYTES, ValidityMask};
use ac2_proto::samples;
use ac2_proto::units::{Blob, RequestId, TransferId};
use ac2_proto::*;

/// Names serde lists in its "unknown variant" error: the complete variant set of an enum,
/// derived from the type itself rather than from a hand-kept list.
pub fn serde_variant_names(err: &str) -> BTreeSet<String> {
    let tail = err.split("expected one of").nth(1).unwrap_or("");
    tail.split('`')
        .enumerate()
        .filter(|(i, _)| i % 2 == 1)
        .map(|(_, s)| s.to_string())
        .collect()
}

#[derive(serde::Serialize)]
struct BadOp<'a> {
    v: u16,
    id: u64,
    cmd: BadCmd<'a>,
}

#[derive(serde::Serialize)]
struct BadCmd<'a> {
    op: &'a str,
}

fn all_command_names() -> BTreeSet<String> {
    let b = rmp_serde::to_vec_named(&BadOp {
        v: PROTO_VERSION,
        id: 1,
        cmd: BadCmd { op: "no.such" },
    })
    .expect("sample message");
    let err = decode_request(&b).expect_err("must be refused").to_string();
    serde_variant_names(&err)
}

#[test]
fn every_command_roundtrips_and_samples_cover_all_variants() {
    let mut seen = BTreeSet::new();
    for (i, cmd) in samples::commands().into_iter().enumerate() {
        let req = Request::new(RequestId(i as u64), cmd.clone());
        let b = encode_request(&req).expect("sample message");
        let back = decode_request(&b).expect("sample message");
        assert_eq!(back, req, "{}", cmd.name());
        assert!(
            seen.insert(cmd.name().to_string()),
            "duplicate {}",
            cmd.name()
        );
    }
    let all = all_command_names();
    assert!(all.len() > 30, "{all:?}");
    assert_eq!(seen, all);
}

#[test]
fn op_on_the_wire_is_the_command_name() {
    #[derive(serde::Deserialize)]
    struct Peek {
        cmd: PeekCmd,
    }
    #[derive(serde::Deserialize)]
    struct PeekCmd {
        op: String,
    }
    for cmd in samples::commands() {
        let b = encode_request(&Request::new(RequestId(1), cmd.clone())).expect("sample message");
        let p: Peek = rmp_serde::from_slice(&b).expect("sample message");
        assert_eq!(p.cmd.op, cmd.name());
    }
}

#[test]
fn every_reply_roundtrips() {
    for (i, r) in samples::replies().into_iter().enumerate() {
        let rep = samples::reply(i, r);
        let b = encode_reply(&rep).expect("sample message");
        let back = decode_reply(&b).expect("sample message");
        // TraceData holds NaN: compare re-encoded bytes.
        assert_eq!(encode_reply(&back).expect("sample message"), b);
    }
}

/// The welcome names the rig: its id is a plain integer on the wire (as
/// `daemon_incarnation`), its name a string, and both come back exactly.
#[test]
fn welcome_carries_the_rig_id_and_name() {
    let w = samples::replies()
        .into_iter()
        .find_map(|r| match r {
            Ok(ReplyBody::Welcome(w)) => Some(w),
            _ => None,
        })
        .expect("a welcome sample");
    #[derive(serde::Deserialize)]
    struct Peek {
        rig_id: u64,
        name: String,
    }
    let b = rmp_serde::to_vec_named(&w).expect("sample message");
    let p: Peek = rmp_serde::from_slice(&b).expect("sample message");
    assert_eq!((p.rig_id, p.name.as_str()), (w.rig_id.0, w.name.as_str()));
    let back: Welcome = rmp_serde::from_slice(&b).expect("sample message");
    assert_eq!(back, w);
}

#[test]
fn every_event_roundtrips() {
    let mut kinds = BTreeSet::new();
    for e in samples::events() {
        let b = encode_event(&e).expect("sample message");
        assert_eq!(decode_event(&b).expect("sample message"), e);
        kinds.insert(e.change.kind());
        let parts = encode_event_message(&e).expect("sample message");
        let refs: Vec<&[u8]> = parts.iter().map(Vec::as_slice).collect();
        assert_eq!(
            decode_data_message(&refs).expect("sample message"),
            DataMessage::Event(e)
        );
    }
    assert_eq!(kinds.len(), 29);
}

/// The input-meter kinds only travel on their own topics, with one channel per column.
#[test]
fn meter_frames_are_checked_against_topic_and_channels() {
    let meters: Vec<Frame> = samples::frames()
        .into_iter()
        .filter(|f| {
            matches!(
                f.data,
                FrameData::StreamLevels(_) | FrameData::PreviewLevels(_)
            )
        })
        .collect();
    assert_eq!(meters.len(), 2);
    for f in &meters {
        let mut parts = bytes_of(f);
        assert!(
            parts[0].starts_with(&Subscription::InputMeters.prefix()),
            "{:?}",
            f.topic()
        );
        // Swapping the two meter topics is a kind mismatch.
        parts[0] = match f.topic() {
            Topic::StreamLevels => Topic::PreviewLevels.to_bytes(),
            _ => Topic::StreamLevels.to_bytes(),
        };
        assert_eq!(decode_parts(&parts), Err(DecodeError::KindMismatch));
    }
    let mut bad = meters[0].clone();
    if let FrameData::StreamLevels(s) = &mut bad.data {
        s.meta.channels.pop();
    }
    assert!(matches!(
        decode_parts(&bytes_of(&bad)),
        Err(DecodeError::Schema(_))
    ));
}

#[test]
fn event_wire_shape_is_rev_kind_payload() {
    #[derive(serde::Deserialize)]
    #[serde(deny_unknown_fields)]
    #[allow(dead_code)]
    struct Shape {
        rev: u64,
        kind: String,
        payload: serde::de::IgnoredAny,
    }
    for e in samples::events() {
        let b = encode_event(&e).expect("sample message");
        let s: Shape = rmp_serde::from_slice(&b).expect("sample message");
        assert_eq!(s.rev, e.rev.0);
        assert_eq!(s.kind, e.change.kind());
    }
}

fn bytes_of(f: &Frame) -> Vec<Vec<u8>> {
    encode_frame(f).expect("sample message")
}

fn decode_parts(parts: &[Vec<u8>]) -> Result<Frame, DecodeError> {
    let refs: Vec<&[u8]> = parts.iter().map(Vec::as_slice).collect();
    decode_frame(&refs)
}

/// `[topic, body]` as `[topic, header, payload]` (no payload without arrays), so a test can
/// change one of them.
pub fn split(parts: &[Vec<u8>]) -> Vec<Vec<u8>> {
    use serde::Deserialize as _;
    let body = &parts[1];
    let mut de = rmp_serde::Deserializer::new(std::io::Cursor::new(body.as_slice()));
    serde::de::IgnoredAny::deserialize(&mut de).expect("header");
    let at = de.position() as usize;
    let mut v = vec![parts[0].clone(), body[..at].to_vec()];
    if at < body.len() {
        v.push(body[at..].to_vec());
    }
    v
}

/// [`split`] undone.
pub fn join(p: &[Vec<u8>]) -> Vec<Vec<u8>> {
    vec![p[0].clone(), p[1..].concat()]
}

/// The keyframe of `c`, decoded: a frame whose codes a test changed, under a CRC that
/// matches them.
fn decode_coded(c: &CodedFrame) -> Result<Frame, DecodeError> {
    decode_parts(&encode_key(c).expect("encodes"))
}

#[test]
fn every_frame_kind_roundtrips() {
    let mut kinds = BTreeSet::new();
    for f in samples::frames() {
        let parts = bytes_of(&f);
        let back = decode_parts(&parts).expect("sample message");
        assert_eq!(bytes_of(&back), parts);
        assert_eq!(back.topic(), f.topic());
        kinds.insert(format!("{:?}", f.data.kind()));
    }
    assert_eq!(kinds.len(), 16);
}

#[test]
fn tf_frame_size() {
    let whole = bytes_of(&samples::tf_frame());
    assert_eq!(whole.len(), 2);
    let parts = split(&whole);
    let total: usize = parts.iter().map(Vec::len).sum();
    assert_eq!(parts.len(), 3);
    assert!(parts[1].len() < MAX_HEADER_BYTES);
    // Unpacked: 480 × (2 + 2 + 2 + 4) bytes; the sample's smooth curves deflate far below.
    assert!(
        parts[2].len() < 480 * 10 / 2,
        "payload {} B",
        parts[2].len()
    );
    println!(
        "tf 480 cols: topic {} B, header {} B, payload {} B, total {} B",
        parts[0].len(),
        parts[1].len(),
        parts[2].len(),
        total
    );
}

/// A band meter at its window cap: every window's state fits the header, with values that
/// do not pack small (fractional seconds).
#[test]
fn band_leq_frame_with_every_window_fits() {
    use ac2_proto::model::BandLeqConfig;
    let mut f = samples::frames()
        .into_iter()
        .find(|f| matches!(f.data, FrameData::BandLeq(_)))
        .expect("a band_leq sample");
    let FrameData::BandLeq(b) = &mut f.data else {
        unreachable!()
    };
    let w = b.meta.windows[0];
    let n = BandLeqConfig::MAX_WINDOWS;
    b.meta.windows = (0..n)
        .map(|i| frame::BandWindowState {
            band: units::Hz(model::BAND_NOMINAL_HZ[i % model::BAND_NOMINAL_HZ.len()]),
            duration: units::Seconds(86_400.0),
            elapsed: units::Seconds(86_399.5 - i as f64),
            measured: units::Seconds(86_398.25 - i as f64),
            ..w
        })
        .collect();
    for col in [&mut b.leq, &mut b.limit, &mut b.allowed, &mut b.recover] {
        *col = vec![61.5; n];
    }
    b.flags = vec![frame::LeqFlags::LIMIT; n];
    let parts = bytes_of(&f);
    assert!(parts[1].len() <= MAX_HEADER_BYTES, "{} B", parts[1].len());
    println!("band_leq {n} windows: header {} B", parts[1].len());
    assert_eq!(decode_parts(&parts).expect("decodes"), f);
}

#[test]
fn nan_and_bit_patterns_survive() {
    let f = samples::tf_frame();
    let back = decode_parts(&bytes_of(&f)).expect("sample message");
    let (FrameData::Tf(a), FrameData::Tf(b)) = (&f.data, &back.data) else {
        panic!()
    };
    let bits = |v: &[f32]| v.iter().map(|x| x.to_bits()).collect::<Vec<_>>();
    assert_eq!(bits(&a.mag), bits(&b.mag));
    assert!(b.mag[0].is_nan());
    assert_eq!(b.validity[0], ValidityMask::THINNED);
}

#[test]
fn misaligned_payload_decodes() {
    let parts = bytes_of(&samples::tf_frame());
    // Shift every array part by one byte inside a larger buffer so it is not 4-aligned.
    let shifted: Vec<Vec<u8>> = parts
        .iter()
        .map(|p| {
            let mut v = vec![0u8];
            v.extend_from_slice(p);
            v
        })
        .collect();
    let refs: Vec<&[u8]> = shifted.iter().map(|p| &p[1..]).collect();
    let back = decode_frame(&refs).expect("sample message");
    assert_eq!(bytes_of(&back), parts);
}

#[test]
fn malformed_frames_are_refused() {
    let whole = bytes_of(&samples::tf_frame());
    let good = split(&whole);
    let dec = |p: &[Vec<u8>]| decode_parts(&join(p));
    let mut p = good.clone();
    p[2].pop();
    assert!(matches!(dec(&p), Err(DecodeError::Payload { .. })));
    let mut p = good.clone();
    p[2] = vec![0xff; 64];
    assert!(matches!(dec(&p), Err(DecodeError::Payload { .. })));
    // A payload that inflates to more than the arrays take is refused, not truncated.
    let mut p = good.clone();
    p[2] = miniz_oxide::deflate::compress_to_vec(&vec![0; 480 * 10 + 1], 1);
    assert!(matches!(dec(&p), Err(DecodeError::Payload { .. })));
    let mut p = good.clone();
    p.pop();
    assert!(matches!(dec(&p), Err(DecodeError::ArrayCount { .. })));
    let mut p = good.clone();
    p[0] = b"d/1/rta".to_vec();
    assert_eq!(dec(&p), Err(DecodeError::KindMismatch));
    // A header running past the bound: `v`, the form, then a string longer than the rest.
    let mut p = good.clone();
    p[1] = vec![0xdc, 0x00, 0x10];
    p[1].extend(rmp_serde::to_vec(&PROTO_VERSION).expect("version"));
    p[1].extend([0x00, 0xda, 0x30, 0x00]);
    p[1].resize(MAX_HEADER_BYTES + 100, b'a');
    assert!(matches!(dec(&p), Err(DecodeError::HeaderTooLarge(_))));
    // Changed codes under the old CRC.
    let raw = miniz_oxide::inflate::decompress_to_vec(&good[2]).expect("payload");
    let mut bad = raw.clone();
    bad[0] ^= 1;
    let mut p = good.clone();
    p[2] = miniz_oxide::deflate::compress_to_vec(&bad, 1);
    assert!(matches!(dec(&p), Err(DecodeError::Crc { .. })));
    // The codes of the tf sample: mag, phase (i16), coh (u16), validity (u32).
    let coded = CodedFrame::from_frame(&samples::tf_frame()).expect("quantises");
    let (coh, validity) = (480 * 4..480 * 6, 480 * 6..);
    let mut c = coded.clone();
    c.codes[validity].fill(0xff);
    assert_eq!(
        decode_coded(&c),
        Err(DecodeError::UnknownBits(frame::ArrayName::Validity))
    );
    // Coherence codes above 10 000 (other than NaN's) are undefined.
    let mut c = coded.clone();
    c.codes[coh.start..coh.start + 2].copy_from_slice(&10_001u16.to_le_bytes());
    assert_eq!(
        decode_coded(&c),
        Err(DecodeError::UndefinedCode(frame::ArrayName::Coh))
    );
    let mut p = whole.clone();
    p.push(Vec::new());
    assert!(matches!(decode_parts(&p), Err(DecodeError::Parts(3))));
    assert!(matches!(
        decode_parts(&whole[..1]),
        Err(DecodeError::Parts(1))
    ));
}

/// The IR sample's codes: `ir_linear` (`bfp16`: exponent byte, 6 mantissas), `ir_etc`.
#[test]
fn malformed_ir_payloads_are_refused() {
    let ir = samples::frames()
        .into_iter()
        .find(|f| matches!(f.data, FrameData::Ir(_)))
        .expect("an ir sample");
    let coded = CodedFrame::from_frame(&ir).expect("quantises");
    assert_eq!(coded.codes.len(), 1 + 6 * 2 + 6 * 2);
    // 1.0 is the peak: 2^14 · 2^−14.
    assert_eq!(coded.codes[0] as i8, -14);
    // Exponents above 113 would decode to ∞.
    for e in [114u8, 127] {
        let mut c = coded.clone();
        c.codes[0] = e;
        assert_eq!(
            decode_coded(&c),
            Err(DecodeError::UndefinedCode(frame::ArrayName::IrLinear))
        );
    }
    // The lowest exponent is a valid one.
    let mut c = coded.clone();
    c.codes[0] = (-128i8) as u8;
    assert!(decode_coded(&c).is_ok());
    // Without its exponent byte the payload is one byte short.
    let good = split(&bytes_of(&ir));
    let raw = miniz_oxide::inflate::decompress_to_vec(&good[2]).expect("payload");
    let mut p = good.clone();
    p[2] = miniz_oxide::deflate::compress_to_vec(&raw[1..], 1);
    assert!(matches!(
        decode_parts(&join(&p)),
        Err(DecodeError::Payload { .. })
    ));
}

#[test]
fn encode_refuses_ragged_arrays() {
    let mut f = samples::tf_frame();
    if let FrameData::Tf(t) = &mut f.data {
        t.coh.pop();
    }
    assert!(matches!(encode_frame(&f), Err(EncodeError::Length { .. })));
}

#[test]
fn unknown_fields_are_refused() {
    #[derive(serde::Serialize)]
    struct Extra {
        v: u16,
        id: u64,
        cmd: Cmd,
        surprise: bool,
    }
    #[derive(serde::Serialize)]
    struct Cmd {
        op: &'static str,
    }
    let b = rmp_serde::to_vec_named(&Extra {
        v: PROTO_VERSION,
        id: 1,
        cmd: Cmd { op: "gen.stop" },
        surprise: true,
    })
    .expect("sample message");
    assert!(matches!(decode_request(&b), Err(CtrlError::Malformed(_))));

    // Edits are guarded per entity (`base`): a request naming a store-wide rev to expect is
    // not a request, whatever that rev.
    #[derive(serde::Serialize)]
    struct Guarded {
        v: u16,
        id: u64,
        cmd: Cmd,
        expect_rev: Option<u64>,
    }
    let b = rmp_serde::to_vec_named(&Guarded {
        v: PROTO_VERSION,
        id: 1,
        cmd: Cmd { op: "gen.stop" },
        expect_rev: Some(41),
    })
    .expect("sample message");
    assert!(matches!(decode_request(&b), Err(CtrlError::Malformed(_))));

    #[derive(serde::Serialize)]
    struct Args {
        force: bool,
        extra: u8,
    }
    #[derive(serde::Serialize)]
    struct Req2 {
        v: u16,
        id: u64,
        cmd: Cmd2,
    }
    #[derive(serde::Serialize)]
    struct Cmd2 {
        op: &'static str,
        args: Args,
    }
    let b = rmp_serde::to_vec_named(&Req2 {
        v: PROTO_VERSION,
        id: 1,
        cmd: Cmd2 {
            op: "gen.acquire",
            args: Args {
                force: true,
                extra: 1,
            },
        },
    })
    .expect("sample message");
    assert!(matches!(decode_request(&b), Err(CtrlError::Malformed(_))));
}

#[test]
fn version_mismatch_is_a_typed_refusal() {
    let mut req = Request::new(
        RequestId(9),
        Command::GenStop {
            which: ac2_proto::model::GenWhich::All,
        },
    );
    req.v = PROTO_VERSION + 1;
    let b = encode_request(&req).expect("sample message");
    assert_eq!(
        decode_request(&b),
        Err(CtrlError::VersionMismatch {
            ours: PROTO_VERSION,
            theirs: PROTO_VERSION + 1
        })
    );
    let env = peek_envelope(&b).expect("sample message");
    let refusal = Reply::version_refusal(env.id.expect("sample message"), env.v);
    let back =
        decode_reply(&encode_reply(&refusal).expect("sample message")).expect("sample message");
    let err = back.result.expect_err("must be refused");
    assert_eq!(err.code, ErrorCode::VersionMismatch);
    assert_eq!(back.v, PROTO_VERSION);
    assert_eq!(err.detail, None);

    // A message without `v` is refused, never defaulted.
    #[derive(serde::Serialize)]
    struct NoV {
        id: u64,
        cmd: &'static str,
    }
    let b = rmp_serde::to_vec_named(&NoV {
        id: 1,
        cmd: "gen.stop",
    })
    .expect("sample message");
    assert_eq!(decode_request(&b), Err(CtrlError::MissingVersion));
    assert_eq!(
        peek_envelope(&b).expect("sample message").id,
        Some(RequestId(1))
    );

    // A frame header at another version.
    let mut parts = bytes_of(&samples::frames().pop().expect("sample message"));
    // `v` is the first element of the header array, after the array 16 marker, in msgpack's
    // shortest unsigned form.
    let ours = rmp_serde::to_vec(&PROTO_VERSION).expect("version");
    assert_eq!(parts[1][..3], [0xdc, 0x00, 0x10]);
    assert_eq!(parts[1][3..3 + ours.len()], ours[..]);
    let theirs = rmp_serde::to_vec(&(PROTO_VERSION - 1)).expect("version");
    parts[1].splice(3..3 + ours.len(), theirs);
    assert!(matches!(
        decode_parts(&parts),
        Err(DecodeError::VersionMismatch { .. })
    ));
}

#[test]
fn grids_roundtrip_and_ids() {
    for g in samples::grids() {
        let b = rmp_serde::to_vec_named(&g).expect("sample message");
        let back: GridDef = rmp_serde::from_slice(&b).expect("sample message");
        assert_eq!(back.id(), g.id());
        assert_eq!(back, g);
    }
}

#[test]
fn oversized_ctrl_is_refused_naming_its_request_id() {
    let b = vec![0u8; ctrl::MAX_CTRL_BYTES + 1];
    assert_eq!(
        decode_request(&b),
        Err(CtrlError::TooLarge {
            bytes: b.len(),
            id: None
        })
    );
    let req = Request::new(
        RequestId(42),
        Command::FileUploadChunk {
            transfer: TransferId(1),
            offset: 0,
            data: Blob(vec![7; ctrl::MAX_CTRL_BYTES]),
        },
    );
    let b = encode_request(&req).expect("a request");
    assert_eq!(
        decode_request(&b),
        Err(CtrlError::TooLarge {
            bytes: b.len(),
            id: Some(RequestId(42))
        })
    );
}

#[test]
fn lf_harmonics_is_a_named_setting_that_defaults_to_standard() {
    use ac2_proto::model::LfHarmonics;
    assert_eq!(LfHarmonics::default(), LfHarmonics::Standard);
    for (l, name) in [
        (LfHarmonics::Standard, "standard"),
        (LfHarmonics::Fine, "fine"),
    ] {
        let b = rmp_serde::to_vec_named(&l).expect("encode");
        let s: String = rmp_serde::from_slice(&b).expect("a string on the wire");
        assert_eq!(s, name);
        assert_eq!(rmp_serde::from_slice::<LfHarmonics>(&b).expect("decode"), l);
    }
}

/// A spectrum's reading of the generator's sine: `read`, `settling` and `unreadable` are
/// told apart by `type`, the reasons are named, and a distortion without a resolved
/// harmonic, or with no harmonic in the band, is nil, never a number standing for "none".
#[test]
fn harmonic_readings_roundtrip_by_name() {
    use std::collections::BTreeMap;

    use ac2_proto::frame::{
        HarmonicLevel, HarmonicReading, HarmonicUnreadable, SpecHarmonics, ThdnReading,
        ThdnUnreadable, Unsteady,
    };
    use ac2_proto::model::FreqRange;
    use ac2_proto::units::{Db, Hz};

    for (reason, name) in [
        (HarmonicUnreadable::RectangularOffBin, "rectangular_off_bin"),
        (HarmonicUnreadable::TooLow, "too_low"),
        (HarmonicUnreadable::OutOfBand, "out_of_band"),
        (HarmonicUnreadable::NoFundamental, "no_fundamental"),
        (HarmonicUnreadable::OtherTone, "other_tone"),
    ] {
        let r = HarmonicReading::Unreadable { reason };
        let b = rmp_serde::to_vec_named(&r).expect("encode");
        let m: BTreeMap<String, String> = rmp_serde::from_slice(&b).expect("a map of names");
        let want = [("type", "unreadable"), ("reason", name)];
        assert_eq!(
            m,
            want.into_iter()
                .map(|(k, v)| (k.to_owned(), v.to_owned()))
                .collect()
        );
        assert_eq!(
            rmp_serde::from_slice::<HarmonicReading>(&b).expect("decode"),
            r
        );
    }

    /// What a client reading only these two fields sees.
    #[derive(serde::Deserialize)]
    struct Limits {
        r#type: String,
        thd: Option<f64>,
        thd_bound: Option<f64>,
    }
    let h = SpecHarmonics {
        f0: Hz(1000.0),
        on_bin: true,
        band: FreqRange {
            lo_hz: Hz(20.0),
            hi_hz: Hz(20_000.0),
        },
        lobe_kept: true,
        louder: Vec::new(),
        thd_n: ThdnReading::Unreadable {
            reason: ThdnUnreadable::NotSteady {
                f_fit: Hz(1000.4),
                why: Unsteady::FrequencyMoving,
            },
        },
        reading: HarmonicReading::Read {
            fundamental: 94.0,
            harmonics: vec![HarmonicLevel {
                order: 2,
                level: Db(-131.0),
                floor: Db(-131.0),
                resolved: false,
                other_tone: false,
            }],
            thd: None,
            thd_bound: None,
        },
    };
    let b = rmp_serde::to_vec_named(&h).expect("encode");
    assert_eq!(
        rmp_serde::from_slice::<SpecHarmonics>(&b).expect("decode"),
        h
    );
    let b = rmp_serde::to_vec_named(&h.reading).expect("encode");
    let l: Limits = rmp_serde::from_slice(&b).expect("a map");
    assert_eq!(
        (l.r#type.as_str(), l.thd, l.thd_bound),
        ("read", None, None)
    );
    let b = rmp_serde::to_vec_named(&HarmonicReading::Settling).expect("encode");
    let m: BTreeMap<String, String> = rmp_serde::from_slice(&b).expect("a map");
    assert_eq!(m.get("type").map(String::as_str), Some("settling"));

    // THD+N's reasons, by name; the moving ones carry where the sine was found.
    let b = rmp_serde::to_vec_named(&h.thd_n).expect("encode");
    let v: serde_json::Value = rmp_serde::from_slice(&b).expect("a map");
    assert_eq!(
        v,
        serde_json::json!({"type": "unreadable", "reason": {
            "type": "not_steady", "f_fit": 1000.4, "why": "frequency_moving"}})
    );
    for (reason, name) in [
        (ThdnUnreadable::Settling, "settling"),
        (ThdnUnreadable::NoSine, "no_sine"),
        (ThdnUnreadable::TooFewCycles, "too_few_cycles"),
        (ThdnUnreadable::OutOfBand, "out_of_band"),
        (ThdnUnreadable::OtherTone, "other_tone"),
        (
            ThdnUnreadable::OffNominal { f_fit: Hz(1000.4) },
            "off_nominal",
        ),
    ] {
        let r = ThdnReading::Unreadable { reason };
        let b = rmp_serde::to_vec_named(&r).expect("encode");
        let v: serde_json::Value = rmp_serde::from_slice(&b).expect("a map");
        assert_eq!(v["reason"]["type"], name);
        assert_eq!(rmp_serde::from_slice::<ThdnReading>(&b).expect("decode"), r);
    }
}

/// Encode and decode time of a transfer function on the live transfer grid (720 columns:
/// 48 per octave, k −336…383) with measurement-like noise, printed (`cargo test --release
/// -p ac2-proto --test it codec_cost -- --ignored --nocapture`).
#[test]
#[ignore = "measurement, not a check"]
fn codec_cost() {
    let n = 720;
    let mut f = samples::tf_frame();
    f.stamp.grid_id = Some(
        GridDef::Log {
            ppo: 48,
            k_min: -336,
            k_max: 383,
        }
        .id(),
    );
    let FrameData::Tf(t) = &mut f.data else {
        unreachable!()
    };
    // The sample's other columns, repeated across the wider grid.
    let widen = |v: &mut Vec<f32>| *v = (0..n).map(|i| v[i % v.len()]).collect();
    for v in [&mut t.mag, &mut t.phase, &mut t.coh] {
        widen(v);
    }
    if let Some(a) = &mut t.align {
        for v in [
            &mut a.phase_before,
            &mut a.phase_after,
            &mut a.sum_before,
            &mut a.sum_after,
        ] {
            widen(v);
        }
    }
    if let Some(r) = &mut t.range {
        for v in [&mut r.lo, &mut r.hi, &mut r.coh] {
            widen(v);
        }
    }
    t.validity.resize(n, ValidityMask::NONE);
    let mut seed = 1u32;
    let mut noise = move || {
        seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        (seed >> 8) as f32 / (1u32 << 24) as f32 - 0.5
    };
    for i in 0..n {
        let hf = i as f32 / n as f32;
        t.mag[i] = -3.0 * hf + noise() * hf;
        t.phase[i] = -40.0 * hf + 20.0 * noise() * hf;
        t.coh[i] = (1.0 - 0.5 * hf * hf + 0.05 * noise() * hf).clamp(0.0, 1.0);
    }
    let rounds = 2000;
    let t0 = std::time::Instant::now();
    let mut parts = Vec::new();
    for _ in 0..rounds {
        parts = bytes_of(&f);
    }
    let enc = t0.elapsed() / rounds;
    let t0 = std::time::Instant::now();
    for _ in 0..rounds {
        std::hint::black_box(decode_parts(&parts).expect("decodes"));
    }
    let dec = t0.elapsed() / rounds;
    println!(
        "tf {n} cols: {} B on the wire, encode {enc:?}, decode {dec:?}",
        parts.iter().map(Vec::len).sum::<usize>()
    );

    // A live IR: 4096 points, a direct sound and a decaying noise tail over a −60 dB floor.
    let mut f = samples::frames()
        .into_iter()
        .find(|f| matches!(f.data, FrameData::Ir(_)))
        .expect("an ir sample");
    let FrameData::Ir(ir) = &mut f.data else {
        unreachable!()
    };
    let n = 4096usize;
    ir.linear = (0..n)
        .map(|i| {
            let after = i.saturating_sub(n / 2) as f32;
            let tail = if i >= n / 2 {
                0.2 * (-after / 400.0).exp()
            } else {
                0.0
            };
            let direct = if i == n / 2 { 0.8 } else { 0.0 };
            direct + (tail + 1e-3) * noise()
        })
        .collect();
    ir.etc = Some(
        ir.linear
            .iter()
            .map(|x| 20.0 * x.abs().max(1e-10).log10())
            .collect(),
    );
    let t0 = std::time::Instant::now();
    for _ in 0..rounds {
        parts = bytes_of(&f);
    }
    let enc = t0.elapsed() / rounds;
    let t0 = std::time::Instant::now();
    for _ in 0..rounds {
        std::hint::black_box(decode_parts(&parts).expect("decodes"));
    }
    let dec = t0.elapsed() / rounds;
    println!(
        "ir 4096 points: {} B on the wire, encode {enc:?}, decode {dec:?}",
        parts.iter().map(Vec::len).sum::<usize>()
    );
}

#[test]
fn plan_types_roundtrip_and_refuse_unknown_fields() {
    use ac2_proto::model::{Marker, MarkerKind, PlanSpec, Surface, SurfaceTag, ZoneSpec};
    let plan = PlanSpec {
        name: "Hall".into(),
        outline: vec![[0.0, 0.0], [20.0, 0.0], [20.0, 30.0], [0.0, 30.0]],
        ceiling: Some(9.5),
        zones: vec![ZoneSpec {
            name: "Stalls".into(),
            outline: vec![[2.0, 8.0], [18.0, 8.0], [18.0, 28.0], [2.0, 28.0]],
            ear_height: 1.2,
            weight: None,
            seats: Some(600),
        }],
        markers: vec![Marker {
            name: "FOH".into(),
            kind: MarkerKind::Foh,
            at: [10.0, 20.0, 1.5],
            heading_deg: Some(-90.0),
        }],
        surfaces: vec![
            SurfaceTag {
                surface: Surface::Wall { edge: 2 },
                material: "brick".into(),
            },
            SurfaceTag {
                surface: Surface::Ceiling,
                material: "plaster".into(),
            },
        ],
    };
    let b = rmp_serde::to_vec_named(&plan).expect("plan encodes");
    let back: PlanSpec = rmp_serde::from_slice(&b).expect("plan decodes");
    assert_eq!(back, plan);

    #[derive(serde::Serialize)]
    struct ExtraMarker {
        name: &'static str,
        kind: &'static str,
        at: [f64; 3],
        heading_deg: Option<f64>,
        surprise: bool,
    }
    let b = rmp_serde::to_vec_named(&ExtraMarker {
        name: "x",
        kind: "speaker",
        at: [0.0; 3],
        heading_deg: None,
        surprise: true,
    })
    .expect("probe encodes");
    assert!(rmp_serde::from_slice::<Marker>(&b).is_err());
}

/// The largest simulation a state holds (every result with its most arrivals, each four
/// reflections deep, its most echogram bins, all seven octave bands) fits in one event,
/// with room for the rest of a snapshot.
#[test]
fn the_largest_simulation_fits_in_an_event() {
    use ac2_proto::model::*;
    use ac2_proto::units::{Hz, Rev, Seconds};
    let bands = 7;
    let mut s = samples::sim_state();
    s.bands = (0..bands).map(|i| Hz(125.0 * 2f64.powi(i))).collect();
    let mut r = s.sources[0].receivers[0].clone();
    r.arrivals = (0..SimReceiver::MAX_ARRIVALS)
        .map(|i| SimArrival {
            time: Seconds(0.012_345_678 * i as f64),
            energy: vec![0.123_456_7; bands as usize],
            path: (0..4).map(|e| Surface::Wall { edge: e + 10 }).collect(),
        })
        .collect();
    r.late.energy = vec![vec![0.123_456_7; SimEchogram::MAX_BINS]; bands as usize];
    let band = r.room.octave[0].clone();
    r.room.octave = vec![band; bands as usize];
    r.label = "P64 · balcony left".into();
    s.sources = vec![SimSource {
        receivers: vec![r; SimSettings::MAX_RESULTS],
        ..s.sources[0].clone()
    }];
    let b = encode_event(&event::Event {
        rev: Rev(1),
        change: event::Change::Sim(s),
    })
    .expect("sample message");
    assert!(
        b.len() < event::MAX_EVENT_BYTES * 9 / 10,
        "{} bytes of {}",
        b.len(),
        event::MAX_EVENT_BYTES
    );
}

/// The largest coverage map (every cell of [`SimMapRequest::MAX_CELLS`] with a
/// non-round level) fits in one event with room for the rest of a snapshot.
#[test]
fn the_largest_map_fits_in_an_event() {
    use ac2_proto::model::*;
    use ac2_proto::units::Rev;
    let mut s = samples::sim_map_state();
    let map = s.map.as_mut().expect("a map");
    map.cells = (0..SimMapRequest::MAX_CELLS)
        .map(|i| SimMapCell {
            col: 1000 + (i % 64) as u16,
            row: 1000 + (i / 64) as u16,
            db: -12.345_678,
        })
        .collect();
    let b = encode_event(&event::Event {
        rev: Rev(1),
        change: event::Change::SimMap(Some(s)),
    })
    .expect("sample message");
    assert!(
        b.len() < event::MAX_EVENT_BYTES / 4,
        "{} bytes of {}",
        b.len(),
        event::MAX_EVENT_BYTES
    );
}
