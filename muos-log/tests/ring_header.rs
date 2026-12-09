//! Ring record header: the 12-byte layout and its codec.

use muos_log::ring::{Header, round_up_4};
use muos_log::types::*;

fn sample() -> Header {
    Header {
        len: 0x1234,
        kind: Kind::Deferred,
        level: Level::Debug,
        truncated: true,
        cpu: 0xAB,
        tid: 0xBEEF,
        ts_us: 0x6655_4433_2211,
    }
}

#[test]
fn round_up_4_values() {
    let cases = [(0, 0), (1, 4), (3, 4), (4, 4), (5, 8), (12, 12), (13, 16), (127, 128), (128, 128)];
    for (n, want) in cases {
        assert_eq!(round_up_4(n), want, "round_up_4({n})");
    }
}

#[test]
fn byte_layout_matches_spec() {
    let b = sample().encode();
    // info = kind 3 | level 4 << 3 | truncated << 6
    let info = 3 | (4 << 3) | (1 << 6);
    assert_eq!(
        b,
        [0x34, 0x12, info, 0xAB, 0xEF, 0xBE, 0x11, 0x22, 0x33, 0x44, 0x55, 0x66],
        "len LE @0, info @2, cpu @3, tid LE @4, ts 48-bit LE @6"
    );
}

#[test]
fn pack_info_bit_layout() {
    assert_eq!(Header::pack_info(Kind::Text, Level::Error, false), 0b0_0_001_010);
    assert_eq!(Header::pack_info(Kind::Padding, Level::Trace, false), 0b0_0_101_001);
    assert_eq!(Header::pack_info(Kind::Deferred, Level::Warn, true), 0b0_1_010_011);
    // spare bit 7 is never set
    for kind in [Kind::Padding, Kind::Text, Kind::Deferred] {
        for level in [Level::Error, Level::Warn, Level::Info, Level::Debug, Level::Trace] {
            for t in [false, true] {
                assert_eq!(Header::pack_info(kind, level, t) & 0x80, 0);
            }
        }
    }
}

#[test]
fn encode_decode_roundtrip() {
    for kind in [Kind::Text, Kind::Deferred] {
        for level in [Level::Error, Level::Warn, Level::Info, Level::Debug, Level::Trace] {
            for truncated in [false, true] {
                for (len, cpu, tid, ts) in [
                    (12u16, 0u8, 0u16, 0u64),
                    (128, 1, TID_KERNEL, (1 << 48) - 1),
                    (u16::MAX, u8::MAX, 7, 123_456_789),
                ] {
                    let h = Header { len, kind, level, truncated, cpu, tid, ts_us: ts };
                    assert_eq!(Header::decode_progressive(&h.encode()), Ok(h));
                }
            }
        }
    }
}

#[test]
fn timestamp_keeps_only_48_bits() {
    let h = Header { ts_us: (0xABCD << 48) | 0x1234_5678_9ABC, ..sample() };
    let d = Header::decode_progressive(&h.encode()).unwrap();
    assert_eq!(d.ts_us, 0x1234_5678_9ABC);
}

#[test]
fn padding_decodes_from_3_bytes() {
    // padding can be as small as 4 bytes at the end of the ring
    let p = Header::new_padding(8).encode();
    assert_eq!(&p[..2], &[8, 0]);
    let d = Header::decode_progressive(&p[..3]).unwrap();
    assert_eq!(d.kind, Kind::Padding);
    assert_eq!(d.len, 8);
}

#[test]
fn padding_ignores_level_bits() {
    // level is meaningless for padding; even level 0 must decode
    assert_eq!(Header::decode_progressive(&[4, 0, Kind::Padding as u8, 0]).unwrap().len, 4);
    assert_eq!(Header::decode_progressive(&[4, 0, Kind::Padding as u8 | (7 << 3), 0]).unwrap().len, 4);
}

#[test]
fn record_header_needs_all_12_bytes() {
    let b = sample().encode();
    for n in 0..RING_HEADER_SIZE {
        assert!(Header::decode_progressive(&b[..n]).is_err(), "decoded from {n} bytes");
    }
    assert!(Header::decode_progressive(&b).is_ok());
}

#[test]
fn too_short_for_even_the_prefix() {
    assert!(Header::decode_progressive(&[]).is_err());
    assert!(Header::decode_progressive(&[4, 0]).is_err());
}

#[test]
fn zeroed_header_is_rejected() {
    assert!(Header::decode_progressive(&[0; RING_HEADER_SIZE]).is_err());
}

#[test]
fn every_info_byte() {
    // exhaustive: decode succeeds iff kind is valid and (padding or level valid);
    // re-encoding a decoded record header gives the same info byte minus the spare bit
    let mut b = sample().encode();
    for info in 0..=u8::MAX {
        b[2] = info;
        let kind_ok = Kind::try_from(info & 7).is_ok();
        let is_pad = info & 7 == Kind::Padding as u8;
        let level_ok = Level::try_from((info >> 3) & 7).is_ok();
        match Header::decode_progressive(&b) {
            Ok(h) => {
                assert!(kind_ok && (is_pad || level_ok), "info {info:#04x} accepted");
                if !is_pad {
                    assert_eq!(h.encode()[2], info & 0x7F, "info {info:#04x} re-encoded");
                    assert_eq!(h.truncated, info & 0x40 != 0);
                }
            }
            Err(()) => assert!(!(kind_ok && (is_pad || level_ok)), "info {info:#04x} rejected"),
        }
    }
}
