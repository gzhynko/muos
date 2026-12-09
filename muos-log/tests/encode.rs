//! Program-side encoding: `Encode` impls, `DeferredWriter`, and the const fn helpers
//! the `log!` macro is built from.

mod common;

use common::Rng;
use muos_log::decode::{Arg, ArgIter};
use muos_log::encode::*;
use muos_log::types::*;

/// Encodes one value into a fresh writer and returns the bytes after the string id.
fn enc<T: Encode>(v: T) -> Vec<u8> {
    let mut w: DeferredWriter<64> = DeferredWriter::new(0);
    w.arg(&v);
    assert!(!w.is_truncated());
    w.as_bytes()[2..].to_vec()
}

fn args_of<const CAP: usize>(w: &DeferredWriter<CAP>) -> Vec<Arg<'_>> {
    ArgIter::new(&w.as_bytes()[2..]).collect()
}

// ---- wire format of each type ----

#[test]
fn integers_are_tag_plus_fixed_le() {
    assert_eq!(enc(0xABu8), [tags::U8, 0xAB]);
    assert_eq!(enc(0x1234u16), [tags::U16, 0x34, 0x12]);
    assert_eq!(enc(0xDEAD_BEEFu32), [tags::U32, 0xEF, 0xBE, 0xAD, 0xDE]);
    assert_eq!(enc(0x0102_0304_0506_0708u64), [tags::U64, 8, 7, 6, 5, 4, 3, 2, 1]);
    assert_eq!(enc(-1i8), [tags::I8, 0xFF]);
    assert_eq!(enc(-2i16), [tags::I16, 0xFE, 0xFF]);
    assert_eq!(enc(i32::MIN), [tags::I32, 0, 0, 0, 0x80]);
    assert_eq!(enc(-1i64), [tags::I64, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF]);
}

#[test]
fn f32_is_le_bits() {
    let mut want = vec![tags::F32];
    want.extend_from_slice(&1.5f32.to_le_bytes());
    assert_eq!(enc(1.5f32), want);
}

#[test]
fn bool_is_one_byte() {
    assert_eq!(enc(true), [tags::BOOL, 1]);
    assert_eq!(enc(false), [tags::BOOL, 0]);
}

#[test]
fn char_is_u32_code_point() {
    assert_eq!(enc('A'), [tags::CHAR, 0x41, 0, 0, 0]);
    assert_eq!(enc('日'), [tags::CHAR, 0xE5, 0x65, 0, 0]);
}

#[test]
fn usize_and_isize_are_32_bit() {
    // spec: usize/isize are encoded as u32/i32 (the target is 32-bit)
    assert_eq!(enc(0x1234_5678usize), [tags::U32, 0x78, 0x56, 0x34, 0x12]);
    assert_eq!(enc(-1isize), [tags::I32, 0xFF, 0xFF, 0xFF, 0xFF]);
    assert_eq!(enc(-5isize)[1..], (-5i32).to_le_bytes());
}

#[test]
fn str_is_len_prefixed() {
    assert_eq!(enc("hi"), [tags::STR, 2, b'h', b'i']);
    assert_eq!(enc(""), [tags::STR, 0]);
    assert_eq!(enc("é"), [tags::STR, 2, 0xC3, 0xA9]);
}

#[test]
fn bytes_are_len_prefixed() {
    assert_eq!(enc(&[1u8, 2, 3][..]), [tags::BYTES, 3, 1, 2, 3]);
    assert_eq!(enc(&[][..] as &[u8]), [tags::BYTES, 0]);
}

#[test]
fn references_encode_like_the_value() {
    assert_eq!(enc(&5u32), enc(5u32));
    assert_eq!(enc(&&5u32), enc(5u32));
    let s = String::from("abc");
    assert_eq!(enc(s.as_str()), enc("abc"));
}

#[test]
fn tag_consts() {
    assert_eq!(<u8 as Encode>::TAG, tags::U8);
    assert_eq!(<i64 as Encode>::TAG, tags::I64);
    assert_eq!(<usize as Encode>::TAG, tags::U32);
    assert_eq!(<isize as Encode>::TAG, tags::I32);
    assert_eq!(<str as Encode>::TAG, tags::STR);
    assert_eq!(<[u8] as Encode>::TAG, tags::BYTES);
    assert_eq!(<&str as Encode>::TAG, tags::STR);
}

// ---- DeferredWriter ----

#[test]
fn writer_starts_with_string_id() {
    let w: DeferredWriter = DeferredWriter::new(0xBEEF);
    assert_eq!(w.as_bytes(), [0xEF, 0xBE]);
    assert!(!w.is_truncated());
}

#[test]
fn default_capacity_leaves_room_for_image() {
    // fill the default writer completely; with the 4-byte image it must be exactly MAX_PAYLOAD
    let mut w: DeferredWriter = DeferredWriter::new(6);
    for _ in 0..200 {
        w.arg(&0u8);
    }
    assert!(w.is_truncated());
    assert!(w.as_bytes().len() + 4 <= MAX_PAYLOAD);
    assert!(w.as_bytes().len() + 4 >= MAX_PAYLOAD - 1, "only a partial u8 arg can be left over");
}

#[test]
fn args_are_appended_in_order() {
    let mut w: DeferredWriter<64> = DeferredWriter::new(6);
    w.arg(&1u8);
    w.arg(&"ab");
    w.arg(&-3i16);
    w.arg(&true);
    assert_eq!(args_of(&w), [Arg::U8(1), Arg::Str("ab"), Arg::I16(-3), Arg::Bool(true)]);
    assert!(!w.is_truncated());
}

#[test]
fn exact_fit_is_not_truncated() {
    // id 2 + u32 5 + u64 9 = 16
    let mut w: DeferredWriter<16> = DeferredWriter::new(6);
    w.arg(&1u32);
    w.arg(&2u64);
    assert!(!w.is_truncated());
    assert_eq!(w.as_bytes().len(), 16);
    assert_eq!(args_of(&w), [Arg::U32(1), Arg::U64(2)]);
}

#[test]
fn arg_that_does_not_fit_is_dropped_whole() {
    let mut w: DeferredWriter<8> = DeferredWriter::new(6);
    w.arg(&1u32); // 2 + 5 = 7
    w.arg(&2u32); // needs 5, 1 left
    assert!(w.is_truncated());
    assert_eq!(w.as_bytes().len(), 7, "no partial arg written");
    assert_eq!(args_of(&w), [Arg::U32(1)]);
}

#[test]
fn dropped_arg_stops_all_later_args() {
    // regression: a later, smaller arg must not slide into the dropped arg's placeholder
    let mut w: DeferredWriter<16> = DeferredWriter::new(6);
    w.arg(&1u32);
    w.arg(&2u32);
    w.arg(&3u64); // doesn't fit (needs 9, 4 left)
    w.arg(&4u8); // would fit, must not be written
    w.arg(&true);
    assert!(w.is_truncated());
    assert_eq!(args_of(&w), [Arg::U32(1), Arg::U32(2)]);
}

#[test]
fn str_is_cut_to_the_space_left() {
    let mut w: DeferredWriter = DeferredWriter::new(6);
    let s = "x".repeat(150);
    w.arg(&s.as_str());
    assert!(w.is_truncated());
    assert_eq!(w.as_bytes().len(), MAX_PAYLOAD - 4, "string fills the writer");
    assert_eq!(args_of(&w), [Arg::Str(&s[..MAX_PAYLOAD - 4 - 2 - 2])]);
}

#[test]
fn bytes_are_cut_to_the_space_left() {
    let mut w: DeferredWriter<20> = DeferredWriter::new(6);
    let b = [7u8; 50];
    w.arg(&&b[..]);
    assert!(w.is_truncated());
    assert_eq!(args_of(&w), [Arg::Bytes(&b[..20 - 2 - 2])]);
}

#[test]
fn str_cut_respects_char_boundaries() {
    // 'é' is 2 bytes; with an odd number of bytes left the cut must step back
    for cap_extra in 0..6 {
        let mut w: DeferredWriter<32> = DeferredWriter::new(6);
        w.arg(&0usize); // 5 bytes -> pos 7
        let filler = "a".repeat(cap_extra);
        w.arg(&filler.as_str());
        let s = "é".repeat(20);
        w.arg(&s.as_str());
        let args = args_of(&w);
        let Some(Arg::Str(got)) = args.last() else { panic!("extra {cap_extra}: {args:?}") };
        assert!(s.starts_with(got));
        assert_eq!(got.len() % 2, 0);
        assert!(w.is_truncated());
    }
}

#[test]
fn str_over_255_is_clamped_but_later_args_still_written() {
    // clamped (present, cut) is not the same as dropped: args after it still go in
    let mut w: DeferredWriter<512> = DeferredWriter::new(6);
    let s = "y".repeat(300);
    w.arg(&s.as_str());
    w.arg(&9u8);
    assert!(w.is_truncated());
    assert_eq!(args_of(&w), [Arg::Str(&s[..255]), Arg::U8(9)]);
}

#[test]
fn str_255_clamp_on_char_boundary_leaves_no_gap() {
    // 254 ASCII + 'é' crosses byte 255: the cut must step back to 254 and the next tag must
    // directly follow the bytes actually written (no stray zero bytes between args)
    let mut w: DeferredWriter<512> = DeferredWriter::new(6);
    let s = format!("{}é", "z".repeat(254));
    w.arg(&s.as_str());
    w.arg(&1u8);
    assert_eq!(args_of(&w), [Arg::Str(&s[..254]), Arg::U8(1)]);
}

#[test]
fn bytes_over_255_are_clamped() {
    let mut w: DeferredWriter<512> = DeferredWriter::new(6);
    let b = vec![3u8; 400];
    w.arg(&b.as_slice());
    w.arg(&2u8);
    assert_eq!(args_of(&w), [Arg::Bytes(&b[..255]), Arg::U8(2)]);
}

#[test]
fn tiny_space_left() {
    // 1 byte left: room for a tag but no value -> dropped
    let mut w: DeferredWriter<8> = DeferredWriter::new(6);
    w.arg(&0u32); // pos 7
    w.arg(&1u8);
    assert!(w.is_truncated());
    assert_eq!(w.as_bytes().len(), 7);

    // 2 bytes left: a str fits as an empty, truncated string
    let mut w: DeferredWriter<9> = DeferredWriter::new(6);
    w.arg(&0u32);
    w.arg(&"abc");
    assert!(w.is_truncated());
    assert_eq!(args_of(&w), [Arg::U32(0), Arg::Str("")]);

    // full: nothing more is written
    let mut w: DeferredWriter<7> = DeferredWriter::new(6);
    w.arg(&0u32);
    assert!(!w.is_truncated());
    w.arg(&"");
    assert!(w.is_truncated());
    assert_eq!(w.as_bytes().len(), 7);
}

#[test]
fn id_only_writer() {
    let mut w: DeferredWriter<2> = DeferredWriter::new(42);
    w.arg(&1u8);
    assert!(w.is_truncated());
    assert_eq!(w.as_bytes(), [42, 0]);
}

#[test]
fn random_args_never_overflow_and_always_decode_to_a_prefix() {
    for seed in 1..=300 {
        let mut rng = Rng::new(seed);
        let mut w: DeferredWriter = DeferredWriter::new(seed as u16);
        let mut owned_strs = Vec::new();
        let mut want: Vec<String> = Vec::new();
        for _ in 0..rng.range(0, 30) {
            match rng.below(6) {
                0 => {
                    let v = rng.next_u64() as u8;
                    w.arg(&v);
                    want.push(format!("{:?}", Arg::U8(v)));
                }
                1 => {
                    let v = rng.next_u64() as u32;
                    w.arg(&v);
                    want.push(format!("{:?}", Arg::U32(v)));
                }
                2 => {
                    let v = rng.next_u64() as i64;
                    w.arg(&v);
                    want.push(format!("{:?}", Arg::I64(v)));
                }
                3 => {
                    let v = rng.chance(1, 2);
                    w.arg(&v);
                    want.push(format!("{:?}", Arg::Bool(v)));
                }
                _ => {
                    let s: String = (0..rng.range(0, 60)).map(|i| if i % 7 == 3 { 'ü' } else { 'k' }).collect();
                    w.arg(&s.as_str());
                    want.push(format!("{:?}", Arg::Str(&s)));
                    owned_strs.push(s);
                }
            }
        }
        assert!(w.as_bytes().len() <= MAX_PAYLOAD - 4, "seed {seed}: overflow");
        let got: Vec<String> = args_of(&w).iter().map(|a| format!("{a:?}")).collect();
        // every decoded arg equals the arg passed, except the last may be a cut string
        for (i, g) in got.iter().enumerate() {
            if i + 1 == got.len() && w.is_truncated() && g.starts_with("Str(") {
                continue;
            }
            assert_eq!(g, &want[i], "seed {seed}: arg {i}");
        }
        if !w.is_truncated() {
            assert_eq!(got.len(), want.len(), "seed {seed}: args lost without truncation flag");
        }
    }
}

// ---- count_placeholders ----

#[test]
fn count_placeholders_cases() {
    let cases = [
        ("", 0),
        ("plain", 0),
        ("{}", 1),
        ("a={} b={}", 2),
        ("{:x} {:#x} {:08X} {:b}", 4),
        ("{{}}", 0),
        ("{{{}}}", 1),
        ("}}{{", 0),
        ("{}{}{}", 3),
        ("x = {} }}", 1),
        ("日本 {} 語", 1),
    ];
    for (fmt, want) in cases {
        assert_eq!(count_placeholders(fmt), want, "{fmt:?}");
    }
}

#[test]
fn count_placeholders_is_const() {
    const N: usize = count_placeholders("a={} b={:x}");
    assert_eq!(N, 2);
}

#[test]
#[should_panic]
fn count_placeholders_rejects_unclosed_brace() {
    count_placeholders("oops {");
}

#[test]
#[should_panic]
fn count_placeholders_rejects_lone_close_brace() {
    count_placeholders("oops } here");
}

#[test]
#[should_panic]
fn count_placeholders_rejects_trailing_close_brace() {
    count_placeholders("oops }");
}

// ---- string table entries ----

#[test]
fn strtab_entry_layout() {
    const LEN: usize = strtab_entry_len("x={}", "src/main.rs", 42);
    const E: [u8; LEN] = build_strtab_entry("x={}", "src/main.rs", 42);
    assert_eq!(&E[..], b"x={}\0src/main.rs:42\0");
}

#[test]
fn strtab_entry_line_numbers() {
    fn entry(line: u32) -> Vec<u8> {
        // can't use const generics with a runtime value: compare against a manual build
        let mut v = b"f\0a.rs:".to_vec();
        v.extend_from_slice(line.to_string().as_bytes());
        v.push(0);
        v
    }
    macro_rules! check {
        ($($line:expr),*) => {$(
            assert_eq!(strtab_entry_len("f", "a.rs", $line), entry($line).len(), "len for line {}", $line);
            let e: [u8; strtab_entry_len("f", "a.rs", $line)] = build_strtab_entry("f", "a.rs", $line);
            assert_eq!(&e[..], &entry($line)[..], "line {}", $line);
        )*};
    }
    check!(0, 1, 9, 10, 99, 100, 12345, 999_999_999, 1_000_000_000, u32::MAX);
}

#[test]
fn strtab_entry_empty_parts() {
    let e: [u8; strtab_entry_len("", "", 7)] = build_strtab_entry("", "", 7);
    assert_eq!(&e[..], b"\0:7\0");
}

#[test]
#[should_panic]
fn strtab_entry_wrong_length_panics() {
    let _: [u8; 3] = build_strtab_entry("x={}", "a.rs", 1);
}
