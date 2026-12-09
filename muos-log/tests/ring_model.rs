//! Randomized model check of the ring.
//!
//! Every pushed record is kept in a plain Vec (index = seq). After every step the ring
//! must hold a contiguous run of the newest records, byte-for-byte, and every reader must
//! get each record exactly once, in order, or an exact `Lapped { lost }` count.
//! Many ring sizes are used so all padding sizes and wrap positions get hit.

mod common;

use common::Rng;
use muos_log::ring::{Cursor, ReadError, Ring};
use muos_log::types::*;

#[derive(Clone, Debug)]
struct Expected {
    kind: Kind,
    level: Level,
    flags: u8,
    cpu: u8,
    tid: u16,
    ts_us: u64,
    payload: Vec<u8>,
}

struct Reader {
    cursor: Cursor,
    next: u64,
}

fn slot(payload_len: usize) -> usize {
    (RING_HEADER_SIZE + payload_len + 3) & !3
}

fn random_push<const N: usize>(rng: &mut Rng, ring: &mut Ring<N>, log: &mut Vec<Expected>) {
    // mostly in range, sometimes oversize (truncation path)
    let len = if rng.chance(1, 10) { rng.range(MAX_PAYLOAD, MAX_PAYLOAD + 40) } else { rng.range(0, MAX_PAYLOAD) };
    let data = rng.bytes(len);

    // split into 1..=3 parts at random points
    let mut cuts = vec![0, len];
    for _ in 0..rng.range(0, 2) {
        cuts.push(rng.range(0, len));
    }
    cuts.sort();
    let parts: Vec<&[u8]> = cuts.windows(2).map(|w| &data[w[0]..w[1]]).collect();

    let kind = if rng.chance(1, 2) { Kind::Text } else { Kind::Deferred };
    let level = Level::try_from(rng.range(1, 5) as u8).unwrap();
    let caller_flags = if rng.chance(1, 8) { flags::TRUNCATED } else { 0 };
    let cpu = rng.below(2) as u8;
    let tid = if rng.chance(1, 4) { TID_KERNEL } else { rng.below(16) as u16 };
    let ts_us = rng.below(1 << 48);

    ring.push(kind, level, caller_flags, cpu, tid, ts_us, &parts);

    let stored = len.min(MAX_PAYLOAD);
    log.push(Expected {
        kind,
        level,
        flags: caller_flags | if len > MAX_PAYLOAD { flags::TRUNCATED } else { 0 },
        cpu,
        tid,
        ts_us,
        payload: data[..stored].to_vec(),
    });
}

fn check_snapshot<const N: usize>(ring: &Ring<N>, log: &[Expected], ctx: &str) {
    let head = ring.head_cursor().seq;
    let tail = ring.tail_cursor().seq;
    assert_eq!(head, log.len() as u64, "{ctx}: head seq != records pushed");
    assert!(tail <= head, "{ctx}: tail {tail} > head {head}");
    if !log.is_empty() {
        assert!(tail < head, "{ctx}: newest record must always be retained");
    }

    // the drain yields exactly tail..head, each identical to what was pushed
    let mut seen = Vec::new();
    ring.drain_tolerant(|m, p| seen.push((m, p.to_vec())));
    assert_eq!(seen.len() as u64, head - tail, "{ctx}: drain count");
    for (i, (m, p)) in seen.iter().enumerate() {
        let seq = tail + i as u64;
        let e = &log[seq as usize];
        assert_eq!(m.seq, seq, "{ctx}: drain seq");
        assert_eq!(
            (m.kind, m.level, m.flags, m.cpu, m.tid, m.ts_us, m.payload_len),
            (e.kind, e.level, e.flags, e.cpu, e.tid, e.ts_us, e.payload.len()),
            "{ctx}: meta of seq {seq}"
        );
        assert_eq!(p, &e.payload, "{ctx}: payload of seq {seq}");
    }

    // what's retained fits, and the ring didn't drop more than it had to:
    // dropping record tail-1 means that, at the time, it plus the newer records plus at
    // most one padding (< MAX_RECORD) left less than MAX_RECORD free
    let retained: usize = log[tail as usize..].iter().map(|e| slot(e.payload.len())).sum();
    assert!(retained <= N, "{ctx}: retained {retained} bytes > capacity {N}");
    if tail > 0 {
        let with_dropped = retained + slot(log[tail as usize - 1].payload.len());
        assert!(
            with_dropped + 2 * MAX_RECORD > N,
            "{ctx}: record {} dropped although {with_dropped} bytes would have fit in {N}",
            tail - 1
        );
    }
}

fn random_read<const N: usize>(rng: &mut Rng, ring: &Ring<N>, log: &[Expected], r: &mut Reader, ctx: &str) {
    let mut out = [0u8; MAX_PAYLOAD];
    for _ in 0..rng.range(1, 6) {
        let tail = ring.tail_cursor().seq;
        let head = ring.head_cursor().seq;
        match ring.read(&mut r.cursor, &mut out) {
            Ok(m) => {
                assert!(r.next >= tail, "{ctx}: Ok although reader at {} was lapped (tail {tail})", r.next);
                assert_eq!(m.seq, r.next, "{ctx}: reader skipped or repeated a record");
                let e = &log[m.seq as usize];
                assert_eq!(&out[..m.payload_len], &e.payload[..], "{ctx}: reader payload of seq {}", m.seq);
                assert_eq!(m.ts_us, e.ts_us, "{ctx}: reader ts of seq {}", m.seq);
                r.next += 1;
            }
            Err(ReadError::Lapped { lost }) => {
                assert!(r.next < tail, "{ctx}: Lapped although reader at {} >= tail {tail}", r.next);
                assert_eq!(lost, tail - r.next, "{ctx}: lost count");
                r.next = tail;
            }
            Err(ReadError::Empty) => {
                assert_eq!(r.next, head, "{ctx}: Empty although records {}..{head} exist", r.next);
                break;
            }
            Err(e) => panic!("{ctx}: unexpected {e:?}"),
        }
    }
}

fn run<const N: usize>(seeds: std::ops::RangeInclusive<u64>, steps: usize) {
    for seed in seeds {
        let mut rng = Rng::new(seed ^ (N as u64) << 32);
        let mut ring: Ring<N> = Ring::new();
        let mut log = Vec::new();
        let mut readers: Vec<Reader> =
            (0..3).map(|_| Reader { cursor: ring.tail_cursor(), next: 0 }).collect();

        for step in 0..steps {
            let ctx = format!("N={N} seed={seed} step={step}");
            if rng.chance(3, 5) {
                random_push(&mut rng, &mut ring, &mut log);
            } else {
                let i = rng.below(readers.len() as u64) as usize;
                random_read(&mut rng, &ring, &log, &mut readers[i], &ctx);
            }
            check_snapshot(&ring, &log, &ctx);
        }
    }
}

#[test]
fn model_minimal_rings() {
    run::<128>(1..=30, 2000);
    run::<132>(1..=30, 2000);
    run::<136>(1..=30, 2000);
    run::<140>(1..=30, 2000);
    run::<144>(1..=30, 2000);
}

#[test]
fn model_odd_sizes() {
    run::<160>(1..=20, 2000);
    run::<196>(1..=20, 2000);
    run::<252>(1..=20, 2000);
    run::<300>(1..=20, 2000);
    run::<1000>(1..=10, 2000);
}

#[test]
fn model_power_of_two_sizes() {
    run::<256>(1..=20, 2000);
    run::<512>(1..=10, 2000);
    run::<4096>(1..=5, 3000);
}

/// Only tiny records: lots of records per wrap, so seq arithmetic gets a workout.
#[test]
fn model_tiny_records() {
    for seed in 1..=10 {
        let mut rng = Rng::new(seed);
        let mut ring: Ring<256> = Ring::new();
        let mut log = Vec::new();
        let mut reader = Reader { cursor: ring.tail_cursor(), next: 0 };
        for step in 0..5000 {
            let ctx = format!("tiny seed={seed} step={step}");
            if rng.chance(4, 5) {
                let len = rng.range(0, 4);
                let data = rng.bytes(len);
                ring.push(Kind::Text, Level::Info, 0, 0, 0, step as u64, &[&data]);
                log.push(Expected {
                    kind: Kind::Text,
                    level: Level::Info,
                    flags: 0,
                    cpu: 0,
                    tid: 0,
                    ts_us: step as u64,
                    payload: data,
                });
            } else {
                random_read(&mut rng, &ring, &log, &mut reader, &ctx);
            }
            check_snapshot(&ring, &log, &ctx);
        }
    }
}
