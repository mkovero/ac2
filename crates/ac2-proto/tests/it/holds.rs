//! A live curve's holds: the `hold/<meas>/<kind>` topic beside `d/` and its frame.
#![allow(clippy::unwrap_used)]

use ac2_proto::frame::{FrameData, HoldFrame, HoldMeta};
use ac2_proto::topic::HoldKind;
use ac2_proto::units::MeasId;
use ac2_proto::*;

fn refs(p: &[Vec<u8>]) -> Vec<&[u8]> {
    p.iter().map(Vec::as_slice).collect()
}

fn of(hold: HoldKind, lo: Option<Vec<f32>>) -> Frame {
    Frame {
        stamp: samples::stamp(None),
        data: FrameData::Hold(HoldFrame {
            meas: MeasId(4),
            meta: HoldMeta {
                hold,
                reading: None,
                blank_below: (hold == HoldKind::MinMax).then_some(0.4),
            },
            hi: vec![-3.0, f32::NAN, 1.5],
            lo,
        }),
    }
}

#[test]
fn topics_spell_one_way_and_stand_beside_the_streams() {
    for (hold, name) in [(HoldKind::Peak, "peak"), (HoldKind::MinMax, "min_max")] {
        let t = Topic::Hold {
            meas: MeasId(12),
            hold,
        };
        assert_eq!(t.to_string(), format!("hold/12/{name}"));
        assert_eq!(Topic::parse(&t.to_bytes()), Ok(t));
        assert_eq!(
            Subscription::parse_prefix(&t.to_bytes()),
            Ok(Subscription::Topic(t))
        );
        for sub in [Subscription::AllData, Subscription::Meas(MeasId(12))] {
            assert!(!sub.matches(&t), "{sub:?}");
        }
    }
    for bad in [&b"hold/1/tf"[..], b"hold/01/peak", b"hold/1", b"d/1/peak"] {
        assert!(Topic::parse(bad).is_err(), "{bad:?}");
    }
}

#[test]
fn each_hold_roundtrips_with_its_edges() {
    for f in [
        of(HoldKind::Peak, None),
        of(HoldKind::MinMax, Some(vec![-9.0, f32::NAN, 0.25])),
    ] {
        let parts = encode_frame(&f).unwrap();
        let back = decode_frame(&refs(&parts)).unwrap();
        assert_eq!(encode_frame(&back).unwrap(), parts);
        let (FrameData::Hold(a), FrameData::Hold(b)) = (&back.data, &f.data) else {
            panic!("{back:?}");
        };
        assert_eq!(a.meta, b.meta);
        assert_eq!(a.lo.is_some(), b.lo.is_some());
        assert_eq!((a.hi[0], a.hi[2]), (-3.0, 1.5));
        assert!(a.hi[1].is_nan());
    }
}

/// A peak hold has no low edge and a band has one: a frame of the other shape is refused,
/// and so is one whose topic names the other hold.
#[test]
fn a_frame_of_the_other_shape_or_topic_is_refused() {
    for f in [
        of(HoldKind::Peak, Some(vec![-9.0; 3])),
        of(HoldKind::MinMax, None),
    ] {
        let parts = encode_frame(&f).unwrap();
        assert!(decode_frame(&refs(&parts)).is_err(), "{f:?}");
    }
    let mut parts = encode_frame(&of(HoldKind::Peak, None)).unwrap();
    parts[0] = b"hold/4/min_max".to_vec();
    assert!(decode_frame(&refs(&parts)).is_err());
}
