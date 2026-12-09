//! `types`: the spec as code. These pin the numbers the ABI depends on.

use muos_log::types::*;

#[test]
fn level_values_match_spec() {
    assert_eq!(Level::Error as u8, 1);
    assert_eq!(Level::Warn as u8, 2);
    assert_eq!(Level::Info as u8, 3);
    assert_eq!(Level::Debug as u8, 4);
    assert_eq!(Level::Trace as u8, 5);
}

#[test]
fn level_try_from_roundtrips_and_rejects_everything_else() {
    for v in 0..=u8::MAX {
        match Level::try_from(v) {
            Ok(l) => {
                assert!((1..=5).contains(&v), "{v} accepted");
                assert_eq!(l as u8, v);
            }
            Err(()) => assert!(!(1..=5).contains(&v), "{v} rejected"),
        }
    }
}

#[test]
fn level_is_ordered_by_severity() {
    // filtering is a single compare: "show everything at or above Warn" == `level <= Warn`
    assert!(Level::Error < Level::Warn);
    assert!(Level::Warn < Level::Info);
    assert!(Level::Info < Level::Debug);
    assert!(Level::Debug < Level::Trace);
}

#[test]
fn kind_values_match_spec() {
    assert_eq!(Kind::Padding as u8, 1);
    assert_eq!(Kind::Text as u8, 2);
    assert_eq!(Kind::Deferred as u8, 3);
}

#[test]
fn kind_try_from_roundtrips_and_rejects_everything_else() {
    for v in 0..=u8::MAX {
        match Kind::try_from(v) {
            Ok(k) => {
                assert!((1..=3).contains(&v), "{v} accepted");
                assert_eq!(k as u8, v);
            }
            Err(()) => assert!(!(1..=3).contains(&v), "{v} rejected"),
        }
    }
}

#[test]
fn zero_is_invalid_for_kind_and_level() {
    // zeroed memory must never parse as a valid record
    assert!(Kind::try_from(0).is_err());
    assert!(Level::try_from(0).is_err());
}

#[test]
fn kind_and_level_fit_their_info_bits() {
    // info byte: kind:3 | level:3
    assert!((Kind::Deferred as u8) < 8);
    assert!((Level::Trace as u8) < 8);
}

#[test]
fn size_constants_are_consistent() {
    assert_eq!(RING_HEADER_SIZE, 12);
    assert_eq!(MAX_PAYLOAD, MAX_RECORD - RING_HEADER_SIZE);
    assert!(MAX_RECORD <= u16::MAX as usize, "len is a u16");
    assert_eq!(MAX_RECORD % 4, 0, "records are 4-aligned");
    // the deferred writer leaves room for the 4-byte image the kernel prepends
    assert!(MAX_PAYLOAD > 4 + 2);
}

#[test]
fn strtab_constants() {
    assert_eq!(SECTION_NAME, ".muos_log");
    assert_eq!(&STRTAB_MAGIC, b"MLOG");
    assert_eq!(STRTAB_HEADER_SIZE, STRTAB_MAGIC.len() + core::mem::size_of_val(&STRTAB_VERSION));
    assert!(STRTAB_HEADER_SIZE > 0, "id 0 must be invalid");
}

#[test]
fn tid_kernel_sentinel() {
    assert_eq!(TID_KERNEL, 0xFFFF);
}

#[test]
fn truncated_flag_is_bit_0() {
    assert_eq!(flags::TRUNCATED, 1);
}

#[test]
fn tags_match_spec_and_are_distinct() {
    let all = [
        (tags::INVALID, 0x00),
        (tags::U8, 0x01),
        (tags::U16, 0x02),
        (tags::U32, 0x03),
        (tags::U64, 0x04),
        (tags::I8, 0x05),
        (tags::I16, 0x06),
        (tags::I32, 0x07),
        (tags::I64, 0x08),
        (tags::F32, 0x09),
        (tags::BOOL, 0x0A),
        (tags::CHAR, 0x0B),
        (tags::STR, 0x0C),
        (tags::BYTES, 0x0D),
    ];
    for (i, &(tag, want)) in all.iter().enumerate() {
        assert_eq!(tag, want);
        for &(other, _) in &all[i + 1..] {
            assert_ne!(tag, other);
        }
        assert!(tag < 0x0E, "0x0E.. is reserved");
    }
}
