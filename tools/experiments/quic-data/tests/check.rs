//! The receiver's comparison with the source finds one wrong code.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use ac2_proto::{CodedFrame, encode_key, samples};
use quic_data::content::Content;
use quic_data::recording::Recorded;
use quic_data::rx::{Rx, Seen, Source};
use quic_data::tx::Format;

#[test]
fn a_wrong_code_is_counted() {
    let mut f = samples::frames()
        .iter()
        .map(|f| CodedFrame::from_frame(f).unwrap())
        .find(|f| !f.codes.is_empty())
        .unwrap();
    let rec = [Recorded {
        at: Duration::ZERO,
        frame: Arc::new(f.clone()),
    }];
    let seen = Arc::new(Mutex::new(Seen::default()));
    let source = Arc::new(Source::new(&rec, Content::Session));
    let mut rx = Rx::new(Format::Today, true, source, Arc::clone(&seen));
    let p = encode_key(&f).unwrap();
    rx.parts(&[&p[0], &p[1]]);
    assert_eq!(seen.lock().unwrap().wrong, 0);
    f.stamp.audio_sample.0 += 1;
    let p = encode_key(&f).unwrap();
    rx.parts(&[&p[0], &p[1]]);
    let s = seen.lock().unwrap();
    assert_eq!((s.applied, s.wrong), (2, 1));
}
