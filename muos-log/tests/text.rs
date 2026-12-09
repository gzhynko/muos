//! Text rendering: what reaches a terminal must never contain raw control characters.

mod common;

use common::Rng;
use muos_log::text::{render_char, render_text};

fn text(b: &[u8]) -> String {
    let mut s = String::new();
    render_text(&mut s, b).unwrap();
    s
}

fn ch(c: char) -> String {
    let mut s = String::new();
    render_char(&mut s, c).unwrap();
    s
}

#[test]
fn plain_text_passes_through() {
    assert_eq!(text(b"hello, world 123 {} []"), "hello, world 123 {} []");
    assert_eq!(text("é 日本語 🦀".as_bytes()), "é 日本語 🦀");
    assert_eq!(text(b""), "");
}

#[test]
fn named_escapes() {
    assert_eq!(text(b"a\nb"), "a\\nb");
    assert_eq!(text(b"a\rb"), "a\\rb");
    assert_eq!(text(b"a\tb"), "a\\tb");
    assert_eq!(text(b"a\0b"), "a\\0b");
    assert_eq!(text(b"a\\b"), "a\\\\b", "backslash is escaped so escapes are unambiguous");
}

#[test]
fn other_control_chars_use_unicode_escapes() {
    assert_eq!(text(b"\x1b[2J"), "\\u{1b}[2J", "ESC: terminal injection");
    assert_eq!(text(b"\x07"), "\\u{7}", "BEL");
    assert_eq!(text(b"\x7f"), "\\u{7f}", "DEL");
    assert_eq!(text("\u{85}".as_bytes()), "\\u{85}", "C1 NEL");
    assert_eq!(text("\u{9b}".as_bytes()), "\\u{9b}", "C1 CSI");
}

#[test]
fn invalid_utf8_is_hex_escaped() {
    assert_eq!(text(b"a\xFFb"), "a\\xffb");
    assert_eq!(text(b"\xC3"), "\\xc3", "lone lead byte");
    assert_eq!(text(b"\xC3\xA9\xC3"), "é\\xc3", "payload cut mid-character by truncation");
    assert_eq!(text(b"\xE6\x97"), "\\xe6\\x97", "two bytes of a three-byte char");
}

#[test]
fn render_char_matches_render_text() {
    for c in ['a', '\n', '\u{1b}', '\\', 'é', '\0', '\u{7f}', '🦀'] {
        let mut buf = [0u8; 4];
        assert_eq!(ch(c), text(c.encode_utf8(&mut buf).as_bytes()), "{c:?}");
    }
}

#[test]
fn random_bytes_never_produce_raw_control_chars() {
    for seed in 1..=2000 {
        let mut rng = Rng::new(seed);
        let len = rng.range(0, 80);
        let b = rng.bytes(len);
        let out = text(&b);
        assert!(!out.chars().any(|c| c.is_control()), "seed {seed}: {out:?}");
    }
}

#[test]
fn escaping_is_lossless_for_valid_utf8() {
    // escaped output is unambiguous: undoing the escapes gives back the input
    fn unescape(s: &str) -> String {
        let mut out = String::new();
        let mut it = s.chars().peekable();
        while let Some(c) = it.next() {
            if c != '\\' {
                out.push(c);
                continue;
            }
            match it.next().unwrap() {
                'n' => out.push('\n'),
                'r' => out.push('\r'),
                't' => out.push('\t'),
                '0' => out.push('\0'),
                '\\' => out.push('\\'),
                'u' => {
                    assert_eq!(it.next(), Some('{'));
                    let hex: String = it.by_ref().take_while(|&c| c != '}').collect();
                    out.push(char::from_u32(u32::from_str_radix(&hex, 16).unwrap()).unwrap());
                }
                other => panic!("unknown escape \\{other}"),
            }
        }
        out
    }
    for seed in 1..=500 {
        let mut rng = Rng::new(seed);
        let s: String = (0..rng.range(0, 40))
            .map(|_| char::from_u32(rng.below(0x200) as u32).unwrap_or('?'))
            .collect();
        assert_eq!(unescape(&text(s.as_bytes())), s, "seed {seed}");
    }
}
