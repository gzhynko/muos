//! Export record: the wide, ABI-stable form readers get.

mod common;

use common::Rng;
use muos_log::export::*;
use muos_log::ring::{ReadMeta, Ring};
use muos_log::types::*;

fn meta() -> ReadMeta {
    ReadMeta {
        seq: 0x0102_0304_0506_0708,
        ts_us: 0x1112_1314_1516_1718,
        tid: 0xBEEF,
        kind: Kind::Deferred,
        level: Level::Debug,
        flags: flags::TRUNCATED,
        cpu: 1,
        payload_len: 3,
    }
}

#[test]
fn header_size() {
    assert_eq!(EXPORT_HEADER_SIZE, 24);
}

#[test]
fn byte_layout_matches_spec() {
    let b = ExportHeader::from_meta(meta()).encode();
    assert_eq!(&b[0..8], &0x0102_0304_0506_0708u64.to_le_bytes(), "seq @0");
    assert_eq!(&b[8..16], &0x1112_1314_1516_1718u64.to_le_bytes(), "ts @8");
    assert_eq!(&b[16..18], &0xBEEFu16.to_le_bytes(), "tid @16");
    assert_eq!(b[18], Kind::Deferred as u8, "kind @18");
    assert_eq!(b[19], Level::Debug as u8, "level @19");
    assert_eq!(b[20], flags::TRUNCATED, "flags @20");
    assert_eq!(b[21], 1, "cpu @21");
    assert_eq!(&b[22..24], &3u16.to_le_bytes(), "payload_len @22");
}

#[test]
fn from_meta_copies_every_field() {
    let m = meta();
    let h = ExportHeader::from_meta(m);
    assert_eq!(
        (h.seq, h.ts_us, h.tid, h.kind, h.level, h.flags, h.cpu, h.payload_len as usize),
        (m.seq, m.ts_us, m.tid, m.kind, m.level, m.flags, m.cpu, m.payload_len)
    );
}

#[test]
fn header_roundtrip_random() {
    let levels = [Level::Error, Level::Warn, Level::Info, Level::Debug, Level::Trace];
    for seed in 1..=500 {
        let mut rng = Rng::new(seed);
        let h = ExportHeader {
            seq: rng.next_u64(),
            ts_us: rng.next_u64(),
            tid: rng.next_u64() as u16,
            kind: if rng.chance(1, 2) { Kind::Text } else { Kind::Deferred },
            level: levels[rng.below(5) as usize],
            flags: rng.next_u64() as u8,
            cpu: rng.next_u64() as u8,
            payload_len: rng.next_u64() as u16,
        };
        assert_eq!(ExportHeader::decode(&h.encode()), Ok(h), "seed {seed}");
    }
}

#[test]
fn header_decode_rejects_short_or_invalid() {
    let b = ExportHeader::from_meta(meta()).encode();
    for n in 0..EXPORT_HEADER_SIZE {
        assert!(ExportHeader::decode(&b[..n]).is_err(), "{n} bytes");
    }
    let mut bad = b;
    bad[18] = 0;
    assert!(ExportHeader::decode(&bad).is_err(), "kind 0");
    let mut bad = b;
    bad[19] = 6;
    assert!(ExportHeader::decode(&bad).is_err(), "level 6");
}

#[test]
fn record_roundtrip() {
    let payload = [7u8, 8, 9];
    let mut dst = [0u8; 64];
    let n = encode_export_record(meta(), &payload, &mut dst).unwrap();
    assert_eq!(n, EXPORT_HEADER_SIZE + 3);
    let (h, p) = decode_export_record(&dst[..n]).unwrap();
    assert_eq!(h, ExportHeader::from_meta(meta()));
    assert_eq!(p, payload);
}

#[test]
fn record_payload_len_comes_from_the_payload() {
    // meta says 3 but 5 bytes are passed: the header must describe what was written
    let mut dst = [0u8; 64];
    let n = encode_export_record(meta(), &[1, 2, 3, 4, 5], &mut dst).unwrap();
    let (h, p) = decode_export_record(&dst[..n]).unwrap();
    assert_eq!(h.payload_len, 5);
    assert_eq!(p, [1, 2, 3, 4, 5]);
}

#[test]
fn record_encode_needs_room() {
    let mut exact = [0u8; EXPORT_HEADER_SIZE + 3];
    assert_eq!(encode_export_record(meta(), &[1, 2, 3], &mut exact), Ok(EXPORT_HEADER_SIZE + 3));
    let mut short = [0u8; EXPORT_HEADER_SIZE + 2];
    assert!(encode_export_record(meta(), &[1, 2, 3], &mut short).is_err());
}

#[test]
fn record_decode_rejects_short_payload_and_ignores_trailing_bytes() {
    let mut dst = [0u8; 64];
    let n = encode_export_record(meta(), &[1, 2, 3], &mut dst).unwrap();
    assert!(decode_export_record(&dst[..n - 1]).is_err(), "payload cut short");
    let (_, p) = decode_export_record(&dst[..n + 10]).unwrap();
    assert_eq!(p, [1, 2, 3], "bytes after the record are not part of it");
}

#[test]
fn ring_to_export_and_back() {
    let mut r: Ring<512> = Ring::new();
    r.push(Kind::Text, Level::Warn, 0, 1, 3, 123_456, &[b"hello"]);
    r.push(Kind::Deferred, Level::Trace, flags::TRUNCATED, 0, TID_KERNEL, 999, &[&[1, 2, 3, 4], &[6, 0, 9]]);

    let mut c = r.tail_cursor();
    let mut out = [0u8; MAX_PAYLOAD];
    for want_seq in 0..2 {
        let m = r.read(&mut c, &mut out).unwrap();
        let mut wire = [0u8; EXPORT_HEADER_SIZE + MAX_PAYLOAD];
        let n = encode_export_record(m, &out[..m.payload_len], &mut wire).unwrap();
        let (h, p) = decode_export_record(&wire[..n]).unwrap();
        assert_eq!(h.seq, want_seq);
        assert_eq!((h.ts_us, h.tid, h.kind, h.level, h.flags, h.cpu), (m.ts_us, m.tid, m.kind, m.level, m.flags, m.cpu));
        assert_eq!(p, &out[..m.payload_len]);
    }
}
