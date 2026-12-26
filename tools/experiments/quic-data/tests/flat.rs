//! The proposed frame: exact round trips, and nothing it is given makes it panic or accept
//! what it must refuse.

use ac2_proto::{CodedFrame, samples};
use quic_data::content;
use quic_data::flat::{self, Bad, Decoder, Encoder};

fn coded() -> Vec<CodedFrame> {
    samples::frames()
        .iter()
        .map(|f| CodedFrame::from_frame(f).unwrap())
        .collect()
}

fn same(a: &CodedFrame, b: &CodedFrame) {
    assert_eq!(a.topic, b.topic);
    assert_eq!(a.stamp, b.stamp, "{}", a.topic);
    assert_eq!((a.n, &a.arrays), (b.n, &b.arrays));
    assert!(a.codes == b.codes, "{}", a.topic);
    // Debug text, for NaN is not equal to itself.
    assert_eq!(format!("{:?}", a.meta), format!("{:?}", b.meta));
}

struct Rng(u64);
impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }
}

/// A frame with every code moved a little, as the next frame of its topic.
fn after(f: &CodedFrame, by: u64) -> CodedFrame {
    let mut g = f.clone();
    g.stamp.seq += by;
    g.stamp.audio_sample.0 += 1024 * by;
    g
}

#[test]
fn every_kind_round_trips() {
    let (mut e, mut d) = (Encoder::default(), Decoder::default());
    for f in coded() {
        if let Some(m) = e.describe(&f).unwrap() {
            assert_eq!(d.learn(&m).unwrap(), f.topic);
        }
        let key = e.live(&f, None).unwrap().unwrap();
        same(&f, &d.frame(&key, None).unwrap());
        let g = after(&f, 3);
        assert!(e.describe(&g).unwrap().is_none(), "{}", f.topic);
        if let Some(m) = e.live(&g, Some(&f)).unwrap() {
            assert_eq!(d.peek(&m).unwrap().2, Some(f.stamp.seq));
            same(&g, &d.frame(&m, Some(&f)).unwrap());
            // Any other base is refused, never drawn from.
            assert!(d.frame(&m, None).is_err());
            assert!(d.frame(&m, Some(&g)).is_err());
        }
    }
}

#[test]
fn a_changed_context_needs_a_new_description() {
    let (mut e, mut d) = (Encoder::default(), Decoder::default());
    for f in coded() {
        let m = e.describe(&f).unwrap().expect("first of its topic");
        d.learn(&m).unwrap();
        let changes: [fn(&mut CodedFrame); 3] = [
            |g| g.stamp.stream_epoch.0 += 1,
            |g| g.stamp.daemon_incarnation.0 ^= 1,
            |g| g.stamp.config_rev.0 += 1,
        ];
        for c in changes {
            let mut g = after(&f, 1);
            c(&mut g);
            let m = e.describe(&g).unwrap().expect("described anew");
            let live = e.live(&g, None).unwrap().unwrap();
            // Before its description it is not drawn; after it, exactly.
            assert!(matches!(d.frame(&live, None), Err(Bad::NoDescription)));
            d.learn(&m).unwrap();
            same(&g, &d.frame(&live, None).unwrap());
        }
    }
}

#[test]
fn damage_is_refused_without_a_panic() {
    let mut r = Rng(0x1234_5678_9abc_def1);
    for f in coded() {
        let (mut e, mut d) = (Encoder::default(), Decoder::default());
        let desc = e.describe(&f).unwrap().unwrap();
        for n in 0..desc.len() {
            assert!(Decoder::default().learn(&desc[..n]).is_err(), "{n}");
        }
        d.learn(&desc).unwrap();
        let live = e.live(&f, None).unwrap().unwrap();
        for n in 0..live.len() {
            assert!(d.frame(&live[..n], None).is_err(), "{} cut at {n}", f.topic);
        }
        // Bytes after the end of the deflate stream are ignored, as today's inflater does:
        // the codes are still held to the CRC.
        let mut long = live.clone();
        long.push(0);
        if let Ok(g) = d.frame(&long, None) {
            same(&f, &g);
        }
        for _ in 0..500 {
            let mut m = live.clone();
            let at = r.next() as usize % m.len();
            m[at] ^= 1 << (r.next() % 8);
            // A changed payload never passes the CRC; a changed header field may decode as
            // another value, as it would today: that is the transport's authentication's job.
            if let Ok(g) = d.frame(&m, None) {
                assert!(g.codes == f.codes, "{}", f.topic);
            }
            let mut m = desc.clone();
            let at = r.next() as usize % m.len();
            m[at] = r.next() as u8;
            let _ = Decoder::default().learn(&m);
        }
        for _ in 0..200 {
            let mut m: Vec<u8> = (0..r.next() % 200).map(|_| r.next() as u8).collect();
            if let Some(b) = m.first_mut() {
                *b %= 6;
            }
            let _ = Decoder::default().learn(&m);
            let _ = d.peek(&m);
            let _ = d.frame(&m, None);
            let _ = d.audio(&m);
            let _ = d.learn_audio(&m);
        }
    }
}

#[test]
fn undefined_flags_and_reserved_values_are_refused() {
    let f = coded().remove(0);
    let (mut e, mut d) = (Encoder::default(), Decoder::default());
    d.learn(&e.describe(&f).unwrap().unwrap()).unwrap();
    let live = e.live(&f, None).unwrap().unwrap();
    for bit in 3..8 {
        let mut m = live.clone();
        m[1] |= 1 << bit;
        assert!(d.frame(&m, None).is_err(), "bit {bit}");
    }
}

#[test]
fn audio_round_trips_and_refuses() {
    let h = content::audio_header(7);
    let s = content::samples(3, 7);
    let mut d = Decoder::default();
    let m = flat::encode_audio(3, 9, &h, &s);
    assert_eq!(m.len(), flat::AUDIO_HEADER + s.len());
    assert!(matches!(d.audio(&m), Err(Bad::NoDescription)));
    d.learn_audio(&flat::encode_audio_desc(3, 9, 3, &h))
        .unwrap();
    let (ch, g, b) = d.audio(&m).unwrap();
    assert_eq!((ch, &g, b), (3, &h, &s[..]));
    for n in 0..m.len() {
        assert!(d.audio(&m[..n]).is_err(), "{n}");
    }
}
