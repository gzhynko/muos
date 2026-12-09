//! Decoder: arg iteration, format string parsing, rendering, string table lookup.
//! Rendering is checked against std's `format!` wherever the two are meant to agree.

mod common;

use common::Rng;
use muos_log::decode::*;
use muos_log::encode::{DeferredWriter, build_strtab_entry, strtab_entry_len};
use muos_log::types::*;

fn render(fmt: &str, args: &[u8]) -> String {
    let mut s = String::new();
    render_deferred(&mut s, fmt, args).unwrap();
    s
}

fn render_w<const CAP: usize>(fmt: &str, w: &DeferredWriter<CAP>) -> String {
    render(fmt, &w.as_bytes()[2..])
}

/// Encodes the args, renders with our decoder, and compares with std's `format!`.
macro_rules! same_as_std {
    ($fmt:literal $(, $v:expr)* $(,)?) => {{
        #[allow(unused_mut)]
        let mut w: DeferredWriter<512> = DeferredWriter::new(6);
        $( w.arg(&$v); )*
        assert!(!w.is_truncated());
        assert_eq!(render_w($fmt, &w), format!($fmt $(, $v)*), "fmt {:?}", $fmt);
    }};
}

// ---- ArgIter ----

#[test]
fn arg_iter_decodes_every_tag() {
    let mut w: DeferredWriter<128> = DeferredWriter::new(0);
    w.arg(&1u8);
    w.arg(&2u16);
    w.arg(&3u32);
    w.arg(&4u64);
    w.arg(&-1i8);
    w.arg(&-2i16);
    w.arg(&-3i32);
    w.arg(&-4i64);
    w.arg(&1.25f32);
    w.arg(&true);
    w.arg(&'é');
    w.arg(&"str");
    w.arg(&&[9u8, 8][..]);
    let got: Vec<Arg> = ArgIter::new(&w.as_bytes()[2..]).collect();
    assert_eq!(
        got,
        [
            Arg::U8(1),
            Arg::U16(2),
            Arg::U32(3),
            Arg::U64(4),
            Arg::I8(-1),
            Arg::I16(-2),
            Arg::I32(-3),
            Arg::I64(-4),
            Arg::F32(1.25),
            Arg::Bool(true),
            Arg::Char('é'),
            Arg::Str("str"),
            Arg::Bytes(&[9, 8]),
        ]
    );
}

#[test]
fn arg_iter_empty() {
    assert_eq!(ArgIter::new(&[]).next(), None);
}

#[test]
fn any_nonzero_bool_byte_is_true() {
    assert_eq!(ArgIter::new(&[tags::BOOL, 0x80]).next(), Some(Arg::Bool(true)));
}

#[test]
fn invalid_char_code_becomes_replacement() {
    let mut b = vec![tags::CHAR];
    b.extend_from_slice(&0xD800u32.to_le_bytes()); // surrogate
    assert_eq!(ArgIter::new(&b).next(), Some(Arg::Char(char::REPLACEMENT_CHARACTER)));
    let mut b = vec![tags::CHAR];
    b.extend_from_slice(&0x11_0000u32.to_le_bytes()); // past max
    assert_eq!(ArgIter::new(&b).next(), Some(Arg::Char(char::REPLACEMENT_CHARACTER)));
}

#[test]
fn unknown_or_invalid_tag_stops_iteration() {
    for bad in [tags::INVALID, 0x0E, 0x7F, 0xFF] {
        let b = [tags::U8, 1, bad, tags::U8, 2];
        let got: Vec<Arg> = ArgIter::new(&b).collect();
        assert_eq!(got, [Arg::U8(1)], "tag {bad:#04x}");
    }
}

#[test]
fn arg_iter_is_fused_after_a_cut_arg() {
    // a u32 cut after 2 of its 4 bytes: once next() says None it must keep saying None.
    // render_deferred calls next() once per placeholder, so a non-fused iterator turns
    // the leftover bytes into fake args for the following placeholders.
    let b = [tags::U32, tags::U8, 0x07];
    let mut it = ArgIter::new(&b);
    assert_eq!(it.next(), None);
    assert_eq!(it.next(), None, "leftover bytes of a cut arg decoded as a new arg");
}

#[test]
fn cut_arg_renders_as_missing_not_as_garbage() {
    // same bug seen through the renderer
    let b = [tags::U8, 5, tags::U32, tags::U8, 0x07];
    assert_eq!(render("a={} b={} c={}", &b), "a=5 b=<?> c=<?>");
}

#[test]
fn invalid_utf8_str_keeps_later_args() {
    // an invalid UTF-8 str should not cost the args after it
    let b = [tags::STR, 2, 0xFF, 0xFE, tags::U8, 7];
    let got: Vec<Arg> = ArgIter::new(&b).collect();
    assert_eq!(got.len(), 2, "args after the bad str were lost: {got:?}");
    assert_eq!(got[1], Arg::U8(7));
}

#[test]
fn cut_at_every_length_yields_a_prefix() {
    let mut w: DeferredWriter<128> = DeferredWriter::new(0);
    w.arg(&0x1122_3344u32);
    w.arg(&"hello");
    w.arg(&-7i64);
    w.arg(&'x');
    w.arg(&&[1u8, 2, 3][..]);
    w.arg(&false);
    let full_bytes = &w.as_bytes()[2..];
    let full: Vec<Arg> = ArgIter::new(full_bytes).collect();
    assert_eq!(full.len(), 6);
    for cut in 0..=full_bytes.len() {
        let got: Vec<Arg> = ArgIter::new(&full_bytes[..cut]).collect();
        assert!(got.len() <= full.len());
        assert_eq!(got[..], full[..got.len()], "cut {cut}: not a prefix");
    }
}

#[test]
fn random_bytes_never_panic() {
    for seed in 1..=2000 {
        let mut rng = Rng::new(seed);
        let len = rng.range(0, 64);
        let b = rng.bytes(len);
        let n = ArgIter::new(&b).take(100).count();
        assert!(n <= b.len(), "seed {seed}: more args than bytes");
        let _ = render("{} {:x} {:#X} {:08x} {:b} {}", &b);
    }
}

// ---- FmtParser ----

fn segs(fmt: &str) -> Vec<Segment<'_>> {
    let v: Vec<Segment> = FmtParser::new(fmt).take(1000).collect();
    assert!(v.len() < 1000, "{fmt:?}: parser did not terminate");
    v
}

#[test]
fn parser_literals_and_placeholders() {
    use FormatSpec::*;
    use Segment::*;
    assert_eq!(segs(""), []);
    assert_eq!(segs("plain"), [Literal("plain")]);
    assert_eq!(segs("{}"), [Placeholder(Default)]);
    assert_eq!(segs("a={} b={:x}!"), [Literal("a="), Placeholder(Default), Literal(" b="), Placeholder(Hex { alt: false, zero: false, width: 0, upper: false }), Literal("!")]);
}

#[test]
fn parser_specs() {
    use FormatSpec::*;
    let cases = [
        ("{}", Default),
        ("{:x}", Hex { alt: false, zero: false, width: 0, upper: false }),
        ("{:X}", Hex { alt: false, zero: false, width: 0, upper: true }),
        ("{:#x}", Hex { alt: true, zero: false, width: 0, upper: false }),
        ("{:#X}", Hex { alt: true, zero: false, width: 0, upper: true }),
        ("{:b}", Binary { alt: false, zero: false, width: 0 }),
        ("{:#b}", Binary { alt: true, zero: false, width: 0 }),
        ("{:#010b}", Binary { alt: true, zero: true, width: 10 }),
        ("{:08x}", Hex { alt: false, zero: true, width: 8, upper: false }),
        ("{:04X}", Hex { alt: false, zero: true, width: 4, upper: true }),
        ("{:016x}", Hex { alt: false, zero: true, width: 16, upper: false }),
        ("{:0x}", Hex { alt: false, zero: true, width: 0, upper: false }), // std: same as {:x}
        ("{:00x}", Hex { alt: false, zero: true, width: 0, upper: false }),
        ("{:#010x}", Hex { alt: true, zero: true, width: 10, upper: false }),
        ("{:#06X}", Hex { alt: true, zero: true, width: 6, upper: true }),
        ("{:0255x}", Hex { alt: false, zero: true, width: 255, upper: false }),
    ];
    for (fmt, want) in cases {
        assert_eq!(segs(fmt), [Segment::Placeholder(want)], "{fmt:?}");
    }
}

#[test]
fn parser_unsupported_specs_fall_back_to_default() {
    // these should become compile errors in `log!` (open item); the decoder must still cope.
    // a width too big for the u8 field must not wrap around ({:0256x} is not {:00x})
    for fmt in ["{:?}", "{:>8}", "{0}", "{name}", "{:0256x}", "{:0999x}", "{:0#10x}", "{:#08}", "{:}"] {
        assert_eq!(segs(fmt), [Segment::Placeholder(FormatSpec::Default)], "{fmt:?}");
    }
}

#[test]
fn parser_escaped_braces() {
    use Segment::*;
    let text: String = segs("{{a}} {{{}}}")
        .iter()
        .map(|s| match s {
            Literal(l) => l.to_string(),
            Placeholder(_) => "#".into(),
        })
        .collect();
    assert_eq!(text, "{a} {#}");
}

#[test]
fn parser_malformed_input_terminates() {
    for fmt in ["}", "a } b", "}}}", "{", "{{{", "a {", "{:x", "}{", "{}}", "{{}"] {
        segs(fmt);
    }
}

#[test]
fn parser_never_loses_or_invents_text() {
    // concatenating the literals of a placeholder-free string gives the string back (modulo escapes)
    for fmt in ["abc", "a}b", "日本語", "x}}y", "x{{y"] {
        let lit: String = segs(fmt)
            .iter()
            .map(|s| match s {
                Segment::Literal(l) => *l,
                Segment::Placeholder(_) => panic!("{fmt:?}: unexpected placeholder"),
            })
            .collect();
        assert_eq!(lit, fmt.replace("{{", "{").replace("}}", "}"), "{fmt:?}");
    }
}

#[test]
fn parser_random_strings_terminate() {
    let alphabet = ['{', '}', ':', 'x', '#', '0', '8', 'a', ' ', 'é'];
    for seed in 1..=2000 {
        let mut rng = Rng::new(seed);
        let s: String = (0..rng.range(0, 20)).map(|_| alphabet[rng.below(alphabet.len() as u64) as usize]).collect();
        let n = FmtParser::new(&s).take(1000).count();
        assert!(n <= s.len() + 1, "seed {seed}: {s:?} gave {n} segments");
    }
}

// ---- rendering vs std ----

macro_rules! int_matrix {
    ($($v:expr),* $(,)?) => {$(
        same_as_std!("{}", $v);
        same_as_std!("{:x}", $v);
        same_as_std!("{:X}", $v);
        same_as_std!("{:#x}", $v);
        same_as_std!("{:#X}", $v);
        same_as_std!("{:b}", $v);
        same_as_std!("{:02x}", $v);
        same_as_std!("{:08x}", $v);
        same_as_std!("{:08X}", $v);
        same_as_std!("{:016x}", $v);
        same_as_std!("{:#010x}", $v);
        same_as_std!("{:#06X}", $v);
        same_as_std!("{:#018x}", $v);
        same_as_std!("{:#04x}", $v);
    )*};
}

#[test]
fn unsigned_ints_match_std() {
    int_matrix!(0u8, 1u8, 0x7Fu8, u8::MAX, 0u16, 0x1234u16, u16::MAX, 0u32, 0xDEAD_BEEFu32, u32::MAX, 0u64, 1u64 << 40, u64::MAX);
}

#[test]
fn signed_ints_match_std() {
    // std prints negative numbers in hex/binary as two's complement of their own width
    int_matrix!(0i8, -1i8, i8::MIN, i8::MAX, -1i16, i16::MIN, i16::MAX, -1i32, i32::MIN, i32::MAX, -1i64, i64::MIN, i64::MAX);
}

#[test]
fn usize_isize_in_32_bit_range_match_std() {
    // usize/isize are u32/i32 on the wire; host usize is 64-bit, so stay in range
    same_as_std!("{}", 0usize);
    same_as_std!("{}", u32::MAX as usize);
    same_as_std!("{:#x}", 0x2000_1000usize);
    same_as_std!("{}", -5isize);
    same_as_std!("{}", i32::MIN as isize);
}

#[test]
fn floats_match_std() {
    for v in [0.0f32, -0.0, 1.5, 0.1, -3.25, 1e-7, 1e10, f32::MAX, f32::MIN_POSITIVE, f32::INFINITY, f32::NEG_INFINITY, f32::NAN] {
        same_as_std!("{}", v);
    }
}

/// How std pads, for the reference renderer below.
#[derive(Copy, Clone, Debug)]
enum Pad {
    None,
    ZeroFlagOnly, // "{:0x}": std ignores a 0 flag without a width
    Spaces(usize),
    Zeros(usize),
}

/// std's rendering of `v` for one point of the spec grid, with the width given at runtime.
fn std_render<T: std::fmt::LowerHex + std::fmt::UpperHex + std::fmt::Binary>(v: T, alt: bool, pad: Pad, ty: char) -> String {
    use Pad::*;
    let pad = if let ZeroFlagOnly = pad { None } else { pad };
    match (alt, pad, ty) {
        (false, None, 'x') => format!("{v:x}"),
        (false, None, 'X') => format!("{v:X}"),
        (false, None, _) => format!("{v:b}"),
        (true, None, 'x') => format!("{v:#x}"),
        (true, None, 'X') => format!("{v:#X}"),
        (true, None, _) => format!("{v:#b}"),
        (false, Spaces(w), 'x') => format!("{v:w$x}"),
        (false, Spaces(w), 'X') => format!("{v:w$X}"),
        (false, Spaces(w), _) => format!("{v:w$b}"),
        (true, Spaces(w), 'x') => format!("{v:#w$x}"),
        (true, Spaces(w), 'X') => format!("{v:#w$X}"),
        (true, Spaces(w), _) => format!("{v:#w$b}"),
        (false, Zeros(w), 'x') => format!("{v:0w$x}"),
        (false, Zeros(w), 'X') => format!("{v:0w$X}"),
        (false, Zeros(w), _) => format!("{v:0w$b}"),
        (true, Zeros(w), 'x') => format!("{v:#0w$x}"),
        (true, Zeros(w), 'X') => format!("{v:#0w$X}"),
        (true, Zeros(w), _) => format!("{v:#0w$b}"),
        (_, ZeroFlagOnly, _) => unreachable!("mapped to None above"),
    }
}

/// Every combination of `#`, `0`, width and x/X/b: whatever the parser accepts (doesn't turn
/// into Default) must render exactly like std. A spec the parser can't honour fully must be
/// rejected, not rendered half-right (e.g. `{:#b}` without the 0b, `{:8x}` without padding).
fn check_spec_grid<T>(v: T, wrong: &mut std::collections::BTreeMap<String, String>)
where
    T: muos_log::encode::Encode + std::fmt::LowerHex + std::fmt::UpperHex + std::fmt::Binary + std::fmt::Debug + Copy,
{
    let mut w: DeferredWriter<64> = DeferredWriter::new(6);
    w.arg(&v);
    let widths = [0usize, 1, 2, 4, 8, 10, 16, 18, 20, 64, 255, 256, 999];
    let mut pads = vec![Pad::None, Pad::ZeroFlagOnly];
    for &n in &widths {
        if n > 0 {
            pads.push(Pad::Spaces(n)); // "{:0x}" would read as the 0 flag, not width 0
        }
        pads.push(Pad::Zeros(n));
    }
    for alt in [false, true] {
        for &pad in &pads {
            for ty in ['x', 'X', 'b'] {
                let (zero, width) = match pad {
                    Pad::None => ("", String::new()),
                    Pad::ZeroFlagOnly => ("0", String::new()),
                    Pad::Spaces(n) => ("", n.to_string()),
                    Pad::Zeros(n) => ("0", n.to_string()),
                };
                let fmt = format!("{{:{}{zero}{width}{ty}}}", if alt { "#" } else { "" });
                if segs(&fmt) == [Segment::Placeholder(FormatSpec::Default)] {
                    continue; // rejected: fine, log! should refuse it at compile time
                }
                let (ours, std) = (render_w(&fmt, &w), std_render(v, alt, pad, ty));
                if ours != std {
                    wrong.entry(fmt).or_insert(format!("{v:?}: got {ours:?}, std {std:?}"));
                }
            }
        }
    }
}

#[test]
fn every_accepted_spec_renders_like_std() {
    let mut wrong = std::collections::BTreeMap::new();
    check_spec_grid(0u8, &mut wrong);
    check_spec_grid(0xA5u8, &mut wrong);
    check_spec_grid(0xBEEFu16, &mut wrong);
    check_spec_grid(0xDEAD_BEEFu32, &mut wrong);
    check_spec_grid(u64::MAX, &mut wrong);
    check_spec_grid(-1i8, &mut wrong);
    check_spec_grid(i16::MIN, &mut wrong);
    check_spec_grid(-2i32, &mut wrong);
    check_spec_grid(i64::MIN, &mut wrong);
    let list: Vec<String> = wrong.iter().map(|(f, e)| format!("  {f:<9} first wrong for {e}")).collect();
    assert!(wrong.is_empty(), "{} accepted spec(s) don't render like std:\n{}", wrong.len(), list.join("\n"));
}

#[test]
fn bool_char_str_match_std() {
    same_as_std!("{} {}", true, false);
    same_as_std!("{}{}{}", 'a', 'é', '日');
    same_as_std!("[{}] [{}] [{}]", "hello", "", "日本語");
    same_as_std!("{}", "{} inside an arg is not a placeholder");
}

#[test]
fn mixed_and_escaped_match_std() {
    same_as_std!("a={} b={:#x} c={} d={:08X}!", 1u8, 255u32, "s", 0xABCDu16);
    same_as_std!("pc={:#010x} sp={:#010x}", 0x1000_0f2au32, 0x2003_fff0u32);
    same_as_std!("{{literal}} {} {{{}}}", 5u8, 6u8);
    same_as_std!("no args, {{just}} braces");
    same_as_std!("{:x}{:x}", 0xAu8, 0xBu8);
}

#[test]
fn bytes_render_like_debug_hex() {
    let mut w: DeferredWriter<64> = DeferredWriter::new(0);
    let b = [0x0Au8, 0xFF, 0x00];
    w.arg(&&b[..]);
    assert_eq!(render_w("{}", &w), format!("{:02x?}", &b[..]));
}

// ---- rendering: deliberate differences from std ----

#[test]
fn control_chars_are_escaped() {
    let mut w: DeferredWriter<64> = DeferredWriter::new(0);
    w.arg(&"a\nb\x1b[31m");
    w.arg(&'\u{1b}');
    w.arg(&'\t');
    assert_eq!(render_w("{} {} {}", &w), "a\\nb\\u{1b}[31m \\u{1b} \\t");
}

#[test]
fn hex_of_char_is_its_code_point() {
    let mut w: DeferredWriter<64> = DeferredWriter::new(0);
    w.arg(&'A');
    assert_eq!(render_w("{:#x}", &w), "0x41");
}

#[test]
fn hex_spec_on_non_integer_is_a_type_marker() {
    let mut w: DeferredWriter<64> = DeferredWriter::new(0);
    w.arg(&"s");
    w.arg(&true);
    w.arg(&1.5f32);
    w.arg(&&[1u8][..]);
    assert_eq!(render_w("{:x} {:#X} {:08x} {:b}", &w), "<!type> <!type> <!type> <!type>");
}

#[test]
fn missing_args_render_placeholder_marker() {
    let mut w: DeferredWriter<64> = DeferredWriter::new(0);
    w.arg(&1u8);
    assert_eq!(render_w("{} {} {:x}", &w), "1 <?> <?>");
    assert_eq!(render("{}", &[]), "<?>");
}

#[test]
fn extra_args_are_ignored() {
    let mut w: DeferredWriter<64> = DeferredWriter::new(0);
    w.arg(&1u8);
    w.arg(&2u8);
    assert_eq!(render_w("only {}", &w), "only 1");
}

#[test]
fn unsupported_spec_renders_as_default() {
    let mut w: DeferredWriter<64> = DeferredWriter::new(0);
    w.arg(&5u8);
    assert_eq!(render_w("{:?}", &w), "5");
}

#[test]
fn truncated_payload_renders_markers_for_every_missing_arg() {
    let mut w: DeferredWriter<128> = DeferredWriter::new(0);
    w.arg(&1u32);
    w.arg(&"two");
    w.arg(&3u64);
    w.arg(&'4');
    let fmt = "{} {} {} {}";
    let full = &w.as_bytes()[2..];
    for cut in 0..=full.len() {
        let decoded = ArgIter::new(&full[..cut]).count();
        let out = render(fmt, &full[..cut]);
        assert_eq!(out.matches("<?>").count(), 4 - decoded, "cut {cut}: {out:?}");
    }
}

// ---- string table lookup ----

fn table(entries: &[&[u8]]) -> (Vec<u8>, Vec<u16>) {
    let mut t = STRTAB_MAGIC.to_vec();
    t.extend_from_slice(&STRTAB_VERSION.to_le_bytes());
    let mut ids = Vec::new();
    for e in entries {
        ids.push(t.len() as u16);
        t.extend_from_slice(e);
    }
    (t, ids)
}

const E1: [u8; strtab_entry_len("x={}", "src/a.rs", 7)] = build_strtab_entry("x={}", "src/a.rs", 7);
const E2: [u8; strtab_entry_len("{:#x}", "b.rs", 1234)] = build_strtab_entry("{:#x}", "b.rs", 1234);

#[test]
fn lookup_finds_entries() {
    let (t, ids) = table(&[&E1, &E2]);
    assert_eq!(ids[0] as usize, STRTAB_HEADER_SIZE);
    assert_eq!(lookup_string(&t, ids[0]), Some(("x={}", "src/a.rs:7")));
    assert_eq!(lookup_string(&t, ids[1]), Some(("{:#x}", "b.rs:1234")));
}

#[test]
fn lookup_rejects_ids_in_header_or_past_end() {
    let (t, _) = table(&[&E1]);
    for id in 0..STRTAB_HEADER_SIZE as u16 {
        assert_eq!(lookup_string(&t, id), None, "id {id}");
    }
    assert_eq!(lookup_string(&t, t.len() as u16), None);
    assert_eq!(lookup_string(&t, u16::MAX), None);
}

#[test]
fn lookup_rejects_bad_header() {
    let (mut t, ids) = table(&[&E1]);
    t[0] = b'X';
    assert_eq!(lookup_string(&t, ids[0]), None, "bad magic");

    let (mut t, ids) = table(&[&E1]);
    t[4..6].copy_from_slice(&(STRTAB_VERSION + 1).to_le_bytes());
    assert_eq!(lookup_string(&t, ids[0]), None, "unknown version");

    assert_eq!(lookup_string(&[], 6), None);
    assert_eq!(lookup_string(b"MLO", 6), None);
}

#[test]
fn lookup_rejects_unterminated_or_non_utf8_entries() {
    let (t, ids) = table(&[b"fmt\0loc"]); // location missing its NUL
    assert_eq!(lookup_string(&t, ids[0]), None);
    let (t, ids) = table(&[b"fmt"]); // fmt missing its NUL
    assert_eq!(lookup_string(&t, ids[0]), None);
    let (t, ids) = table(&[b"\xFF\0loc\0"]);
    assert_eq!(lookup_string(&t, ids[0]), None);
}

#[test]
fn lookup_any_id_never_panics() {
    // a wrong ELF gives ids that point anywhere, including mid-entry
    let (t, _) = table(&[&E1, &E2]);
    for id in 0..=(t.len() as u16 + 4) {
        let _ = lookup_string(&t, id);
    }
}
