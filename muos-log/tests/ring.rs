//! Ring behavior through the public API: push, read, lapping, padding, drain.
//! The randomized model check is in ring_model.rs; structural invariants that need
//! private fields are in src/ring/tests.rs.

use muos_log::ring::{Cursor, ReadError, ReadMeta, Ring};
use muos_log::types::*;

// ---- helpers ----

/// Payload whose bytes identify the record, so a record read under the wrong seq is caught.
fn payload_for(seq: u64, len: usize) -> Vec<u8> {
    (0..len).map(|i| (seq as usize).wrapping_mul(31).wrapping_add(i * 7) as u8).collect()
}

/// Payload length that makes a record occupy exactly `slot` bytes.
fn len_for_slot(slot: usize) -> usize {
    assert!(slot % 4 == 0 && slot >= RING_HEADER_SIZE && slot <= MAX_RECORD);
    slot - RING_HEADER_SIZE
}

/// Pushes a text record whose payload is `payload_for(seq, len)`; `seq` also goes in ts.
fn push_seq<const N: usize>(r: &mut Ring<N>, seq: u64, len: usize) {
    r.push(Kind::Text, Level::Info, 0, 0, 1, seq, &[&payload_for(seq, len)]);
}

fn read_one<const N: usize>(r: &Ring<N>, c: &mut Cursor) -> Result<(ReadMeta, Vec<u8>), ReadError> {
    let mut out = [0u8; MAX_PAYLOAD];
    r.read(c, &mut out).map(|m| (m, out[..m.payload_len].to_vec()))
}

/// Reads until Empty, asserting each record is `seq` with the payload `push_seq` gave it.
fn expect_seqs<const N: usize>(r: &Ring<N>, c: &mut Cursor, seqs: impl IntoIterator<Item = u64>, len: impl Fn(u64) -> usize) {
    for seq in seqs {
        let (m, p) = read_one(r, c).unwrap_or_else(|e| panic!("reading seq {seq}: {e:?}"));
        assert_eq!(m.seq, seq);
        assert_eq!(m.ts_us, seq, "record labelled seq {seq} carries ts of another record");
        assert_eq!(p, payload_for(seq, len(seq)), "payload of seq {seq}");
    }
    assert_eq!(read_one(r, c).map(|x| x.0), Err(ReadError::Empty));
}

fn drain_all<const N: usize>(r: &Ring<N>) -> Vec<(ReadMeta, Vec<u8>)> {
    let mut v = Vec::new();
    r.drain_tolerant(|m, p| v.push((m, p.to_vec())));
    v
}

// ---- construction ----

static STATIC_RING: Ring<256> = Ring::new();

#[test]
fn can_be_a_static() {
    // the kernel keeps the ring in a static: new() must be const
    let mut c = STATIC_RING.tail_cursor();
    assert_eq!(read_one(&STATIC_RING, &mut c).map(|x| x.0), Err(ReadError::Empty));
}

#[test]
fn empty_ring() {
    let r: Ring<256> = Ring::new();
    assert_eq!(r.tail_cursor(), Cursor { pos: 0, seq: 0 });
    assert_eq!(r.head_cursor(), Cursor { pos: 0, seq: 0 });
    let mut c = r.tail_cursor();
    assert_eq!(read_one(&r, &mut c).map(|x| x.0), Err(ReadError::Empty));
    assert!(drain_all(&r).is_empty());
}

// ---- push / read ----

#[test]
fn push_then_read_all_fields() {
    let mut r: Ring<256> = Ring::new();
    let payload: Vec<u8> = (1..=20).collect();
    r.push(Kind::Deferred, Level::Warn, 0, 1, TID_KERNEL, (1 << 48) - 1, &[&payload]);

    let mut c = r.tail_cursor();
    let (m, p) = read_one(&r, &mut c).unwrap();
    assert_eq!(
        m,
        ReadMeta {
            seq: 0,
            ts_us: (1 << 48) - 1,
            tid: TID_KERNEL,
            kind: Kind::Deferred,
            level: Level::Warn,
            flags: 0,
            cpu: 1,
            payload_len: 20,
        }
    );
    assert_eq!(p, payload);
    assert_eq!(c.seq, 1);
    assert_eq!(read_one(&r, &mut c).map(|x| x.0), Err(ReadError::Empty));
    assert_eq!(r.head_cursor().seq, 1);
}

#[test]
fn timestamp_stored_as_48_bits() {
    let mut r: Ring<256> = Ring::new();
    r.push(Kind::Text, Level::Info, 0, 0, 0, (1 << 48) | 5, &[b"x"]);
    let mut c = r.tail_cursor();
    assert_eq!(read_one(&r, &mut c).unwrap().0.ts_us, 5);
}

#[test]
fn every_level_and_kind_survives() {
    let mut r: Ring<1024> = Ring::new();
    let levels = [Level::Error, Level::Warn, Level::Info, Level::Debug, Level::Trace];
    for &l in &levels {
        r.push(Kind::Text, l, 0, 0, 0, 0, &[b"t"]);
        r.push(Kind::Deferred, l, 0, 0, 0, 0, &[b"d"]);
    }
    let mut c = r.tail_cursor();
    for &l in &levels {
        let (m, p) = read_one(&r, &mut c).unwrap();
        assert_eq!((m.kind, m.level, p.as_slice()), (Kind::Text, l, &b"t"[..]));
        let (m, p) = read_one(&r, &mut c).unwrap();
        assert_eq!((m.kind, m.level, p.as_slice()), (Kind::Deferred, l, &b"d"[..]));
    }
}

#[test]
fn parts_are_concatenated() {
    // the kernel prepends `image` as its own part
    let mut r: Ring<256> = Ring::new();
    r.push(Kind::Deferred, Level::Info, 0, 0, 0, 0, &[&[1, 2, 3, 4], &[], &[5, 6], &[7]]);
    let mut c = r.tail_cursor();
    assert_eq!(read_one(&r, &mut c).unwrap().1, vec![1, 2, 3, 4, 5, 6, 7]);
}

#[test]
fn no_parts_and_empty_payload() {
    let mut r: Ring<256> = Ring::new();
    r.push(Kind::Text, Level::Info, 0, 0, 0, 0, &[]);
    r.push(Kind::Text, Level::Info, 0, 0, 0, 0, &[&[]]);
    let mut c = r.tail_cursor();
    for _ in 0..2 {
        let (m, p) = read_one(&r, &mut c).unwrap();
        assert_eq!((m.payload_len, m.flags), (0, 0));
        assert!(p.is_empty());
    }
}

#[test]
fn max_payload_is_not_truncated() {
    let mut r: Ring<256> = Ring::new();
    push_seq(&mut r, 0, MAX_PAYLOAD);
    let mut c = r.tail_cursor();
    let (m, p) = read_one(&r, &mut c).unwrap();
    assert_eq!(m.flags & flags::TRUNCATED, 0);
    assert_eq!(p, payload_for(0, MAX_PAYLOAD));
}

#[test]
fn oversize_payload_is_cut_and_flagged() {
    let mut r: Ring<256> = Ring::new();
    let big = payload_for(9, MAX_PAYLOAD + 50);
    r.push(Kind::Text, Level::Info, 0, 0, 0, 0, &[&big]);
    let mut c = r.tail_cursor();
    let (m, p) = read_one(&r, &mut c).unwrap();
    assert_eq!(m.flags & flags::TRUNCATED, flags::TRUNCATED);
    assert_eq!(m.payload_len, MAX_PAYLOAD);
    assert_eq!(p, big[..MAX_PAYLOAD]);
}

#[test]
fn truncation_across_parts() {
    let mut r: Ring<256> = Ring::new();
    let a = [b'a'; 100];
    let b = [b'b'; 100];
    let c_ = [b'c'; 10];
    r.push(Kind::Text, Level::Info, 0, 0, 0, 0, &[&a, &b, &c_]);
    let mut c = r.tail_cursor();
    let (m, p) = read_one(&r, &mut c).unwrap();
    assert_eq!(m.flags & flags::TRUNCATED, flags::TRUNCATED);
    assert_eq!(&p[..100], &a[..]);
    assert_eq!(&p[100..], &b[..MAX_PAYLOAD - 100]);
}

#[test]
fn caller_truncated_flag_is_kept() {
    // the encoder truncates before the kernel sees the payload
    let mut r: Ring<256> = Ring::new();
    r.push(Kind::Deferred, Level::Info, flags::TRUNCATED, 0, 0, 0, &[b"short"]);
    let mut c = r.tail_cursor();
    assert_eq!(read_one(&r, &mut c).unwrap().0.flags, flags::TRUNCATED);
}

#[test]
fn every_payload_length_roundtrips() {
    for len in 0..=MAX_PAYLOAD {
        let mut r: Ring<256> = Ring::new();
        push_seq(&mut r, 0, len);
        push_seq(&mut r, 1, len);
        let mut c = r.tail_cursor();
        expect_seqs(&r, &mut c, 0..2, |_| len);
    }
}

#[test]
fn seq_counts_up() {
    let mut r: Ring<1024> = Ring::new();
    for s in 0..10 {
        push_seq(&mut r, s, 5);
        assert_eq!(r.head_cursor().seq, s + 1);
    }
    let mut c = r.tail_cursor();
    expect_seqs(&r, &mut c, 0..10, |_| 5);
}

// ---- wrapping, padding, dropping ----

#[test]
fn ring_of_exactly_one_max_record() {
    let mut r: Ring<MAX_RECORD> = Ring::new();
    let mut early = r.tail_cursor();
    push_seq(&mut r, 0, MAX_PAYLOAD);
    push_seq(&mut r, 1, MAX_PAYLOAD);
    assert_eq!(r.tail_cursor().seq, 1);
    assert_eq!(read_one(&r, &mut early).map(|x| x.0), Err(ReadError::Lapped { lost: 1 }));
    expect_seqs(&r, &mut early, [1], |_| MAX_PAYLOAD);
}

#[test]
fn small_then_max_record_in_minimal_ring() {
    // the max record needs padding *and* dropping both the small record and that padding
    let mut r: Ring<MAX_RECORD> = Ring::new();
    push_seq(&mut r, 0, len_for_slot(64));
    push_seq(&mut r, 1, MAX_PAYLOAD);
    let mut c = r.tail_cursor();
    assert_eq!(c.seq, 1);
    expect_seqs(&r, &mut c, [1], |_| MAX_PAYLOAD);
}

#[test]
fn record_ending_exactly_at_end_needs_no_padding() {
    let mut r: Ring<128> = Ring::new();
    for s in 0..4 {
        push_seq(&mut r, s, len_for_slot(32));
    }
    assert_eq!(r.head_cursor(), Cursor { pos: 0, seq: 4 }, "4 x 32 fills 128 exactly");
    let mut c = r.tail_cursor();
    expect_seqs(&r, &mut c, 0..4, |_| len_for_slot(32));

    push_seq(&mut r, 4, len_for_slot(32));
    assert_eq!(r.tail_cursor().seq, 1, "exactly one record dropped");
    let mut c = r.tail_cursor();
    expect_seqs(&r, &mut c, 1..5, |_| len_for_slot(32));
}

/// For every possible padding size: fill the ring so exactly `pad` bytes remain before the
/// end, then push a record that can't fit there.
#[test]
fn every_padding_size() {
    const N: usize = 256;
    for pad in (4..=MAX_RECORD - 12).step_by(4) {
        let mut r: Ring<N> = Ring::new();
        let s0 = MAX_RECORD;
        let s1 = N - pad - s0;
        let s2 = round_up_4(pad + 4).max(RING_HEADER_SIZE).min(MAX_RECORD);
        let len = |s: u64| match s {
            0 => len_for_slot(s0),
            1 => len_for_slot(s1),
            _ => len_for_slot(s2),
        };
        push_seq(&mut r, 0, len(0));
        push_seq(&mut r, 1, len(1));
        assert_eq!(r.head_cursor().pos, N - pad, "pad {pad}: setup");

        // a reader that has read everything and is parked where the padding will go
        let mut parked = r.tail_cursor();
        expect_seqs(&r, &mut parked, 0..2, len);
        assert_eq!(parked.pos, N - pad);

        push_seq(&mut r, 2, len(2));
        assert_eq!(r.head_cursor().pos, s2, "pad {pad}: record 2 went to the start");
        assert_eq!(r.tail_cursor().seq, 1, "pad {pad}: only record 0 dropped");

        expect_seqs(&r, &mut parked, [2], len);
        let mut fresh = r.tail_cursor();
        expect_seqs(&r, &mut fresh, 1..3, len);
        let d = drain_all(&r);
        assert_eq!(d.iter().map(|x| x.0.seq).collect::<Vec<_>>(), vec![1, 2], "pad {pad}: drain");

        // and the ring keeps working after it
        for s in 3..40 {
            push_seq(&mut r, s, (s as usize * 13) % (MAX_PAYLOAD + 1));
        }
        let mut c = r.tail_cursor();
        let first = c.seq;
        expect_seqs(&r, &mut c, first..40, |s| (s as usize * 13) % (MAX_PAYLOAD + 1));
    }
}

fn round_up_4(n: usize) -> usize {
    (n + 3) & !3
}

#[test]
fn one_push_drops_several_records() {
    let mut r: Ring<256> = Ring::new();
    let mut early = r.tail_cursor();
    for s in 0..16 {
        push_seq(&mut r, s, len_for_slot(16));
    }
    push_seq(&mut r, 16, MAX_PAYLOAD); // needs 128 = 8 small records
    assert_eq!(r.tail_cursor().seq, 8);
    assert_eq!(read_one(&r, &mut early).map(|x| x.0), Err(ReadError::Lapped { lost: 8 }));
    expect_seqs(&r, &mut early, 8..17, |s| if s == 16 { MAX_PAYLOAD } else { len_for_slot(16) });
}

// ---- readers ----

#[test]
fn lapped_reader_reports_exact_loss_and_resumes() {
    let mut r: Ring<256> = Ring::new();
    for s in 0..5 {
        push_seq(&mut r, s, len_for_slot(32));
    }
    // `fast` has read everything (seq 5), `slow` only the first 3
    let mut fast = r.tail_cursor();
    expect_seqs(&r, &mut fast, 0..5, |_| len_for_slot(32));
    let mut slow = r.tail_cursor();
    for _ in 0..3 {
        read_one(&r, &mut slow).unwrap();
    }

    for s in 5..55 {
        push_seq(&mut r, s, len_for_slot(32));
    }
    let tail = r.tail_cursor().seq;
    assert_eq!(tail, 55 - 8, "256 / 32 = 8 records retained");
    assert_eq!(read_one(&r, &mut slow).map(|x| x.0), Err(ReadError::Lapped { lost: tail - 3 }));
    assert_eq!(slow, r.tail_cursor(), "lapped reader is moved to the tail");
    expect_seqs(&r, &mut slow, tail..55, |_| len_for_slot(32));

    assert_eq!(read_one(&r, &mut fast).map(|x| x.0), Err(ReadError::Lapped { lost: tail - 5 }));
}

#[test]
fn caught_up_reader_sees_new_records() {
    let mut r: Ring<256> = Ring::new();
    let mut c = r.tail_cursor();
    push_seq(&mut r, 0, 3);
    expect_seqs(&r, &mut c, [0], |_| 3);
    push_seq(&mut r, 1, 4);
    push_seq(&mut r, 2, 5);
    expect_seqs(&r, &mut c, 1..3, |s| s as usize + 3);
}

#[test]
fn head_cursor_only_sees_newer_records_across_a_wrap() {
    let mut r: Ring<256> = Ring::new();
    for s in 0..3 {
        push_seq(&mut r, s, len_for_slot(72)); // head ends at 216, 40 left
    }
    let mut c = r.head_cursor();
    assert_eq!(c.seq, 3);
    push_seq(&mut r, 3, len_for_slot(64)); // pads 40, wraps
    push_seq(&mut r, 4, len_for_slot(16));
    expect_seqs(&r, &mut c, 3..5, |s| if s == 3 { len_for_slot(64) } else { len_for_slot(16) });
}

/// The stale-cursor bug: a reader parks at the end of the buffer, a padding record is
/// written there, then dropped and overwritten while the reader's next record is still live.
fn stale_cursor_case<const N: usize>() {
    let mut r: Ring<N> = Ring::new();
    for s in 0..3 {
        push_seq(&mut r, s, 28); // 40-byte slots
    }
    let mut c = r.tail_cursor();
    expect_seqs(&r, &mut c, 0..3, |_| 28);
    assert_eq!(c.pos, 120);

    push_seq(&mut r, 3, 28); // padding at 120, record 3 at 0
    push_seq(&mut r, 4, 32); // record 4 at 40
    push_seq(&mut r, 5, 32); // drops the padding; record 5 at 84 overwrites 120..128
    assert_eq!(r.tail_cursor().seq, 3, "record 3 must still be live for this case");

    expect_seqs(&r, &mut c, 3..6, |s| if s == 3 { 28 } else { 32 });
}

#[test]
fn reader_parked_on_dropped_padding_8() {
    stale_cursor_case::<128>();
}

#[test]
fn reader_parked_on_dropped_padding_12() {
    stale_cursor_case::<132>();
}

#[test]
fn readers_are_independent() {
    let mut r: Ring<1024> = Ring::new();
    for s in 0..6 {
        push_seq(&mut r, s, 10);
    }
    let mut a = r.tail_cursor();
    let mut b = r.tail_cursor();
    for _ in 0..4 {
        read_one(&r, &mut a).unwrap();
    }
    expect_seqs(&r, &mut b, 0..6, |_| 10);
    expect_seqs(&r, &mut a, 4..6, |_| 10);
}

#[test]
fn buffer_too_small_does_not_consume_the_record() {
    let mut r: Ring<256> = Ring::new();
    push_seq(&mut r, 0, 50);
    let mut c = r.tail_cursor();
    let mut small = [0u8; 10];
    assert_eq!(r.read(&mut c, &mut small), Err(ReadError::BufferTooSmall));
    assert_eq!(c.seq, 0);
    expect_seqs(&r, &mut c, [0], |_| 50);
}

#[test]
fn exact_size_buffer_is_enough() {
    let mut r: Ring<256> = Ring::new();
    push_seq(&mut r, 0, 50);
    let mut c = r.tail_cursor();
    let mut out = [0u8; 50];
    assert_eq!(r.read(&mut c, &mut out).unwrap().payload_len, 50);
}

#[test]
fn bogus_cursors_do_not_panic() {
    let mut r: Ring<256> = Ring::new();
    for s in 0..3 {
        push_seq(&mut r, s, 20);
    }
    for bogus in [
        Cursor { pos: 3, seq: 1 },
        Cursor { pos: 255, seq: 2 },
        Cursor { pos: 256, seq: 1 },
        Cursor { pos: usize::MAX, seq: 1 },
        Cursor { pos: 0, seq: 1000 },
        Cursor { pos: 0, seq: u64::MAX },
    ] {
        let mut c = bogus;
        let res = read_one(&r, &mut c).map(|x| x.0);
        assert!(
            matches!(res, Err(ReadError::Empty) | Err(ReadError::Lapped { .. }) | Err(ReadError::Corrupt) | Ok(_)),
            "{bogus:?} -> {res:?}"
        );
    }
}

// ---- drain ----

#[test]
fn drain_matches_read_after_wraps() {
    let mut r: Ring<300> = Ring::new();
    for s in 0..200u64 {
        push_seq(&mut r, s, (s as usize * 37) % (MAX_PAYLOAD + 1));
        let d = drain_all(&r);
        let mut c = r.tail_cursor();
        let mut via_read = Vec::new();
        while let Ok(x) = read_one(&r, &mut c) {
            via_read.push(x);
        }
        assert_eq!(d, via_read, "after push {s}");
        assert_eq!(d.first().unwrap().0.seq, r.tail_cursor().seq);
        assert_eq!(d.last().unwrap().0.seq, s, "newest record always retained");
    }
}

#[test]
fn drain_does_not_move_readers() {
    let mut r: Ring<256> = Ring::new();
    push_seq(&mut r, 0, 5);
    let mut c = r.tail_cursor();
    assert_eq!(drain_all(&r).len(), 1);
    assert_eq!(drain_all(&r).len(), 1, "drain is repeatable");
    expect_seqs(&r, &mut c, [0], |_| 5);
}
