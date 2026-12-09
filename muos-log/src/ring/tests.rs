//! Ring internals: structural invariants and behavior on a corrupted buffer. These need
//! the private fields, so they live inside the crate. Behavior through the public API is
//! tested in tests/ring.rs and tests/ring_model.rs.

use alloc::format;
use super::*;
use std::sync::mpsc;
use std::time::Duration;
use std::vec::Vec;

// ---- helpers ----

struct Rng(u64);

impl Rng {
    fn new(seed: u64) -> Self {
        Self(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1)
    }
    fn next(&mut self) -> u64 {
        let mut x = self.0;
        x ^= x >> 12;
        x ^= x << 25;
        x ^= x >> 27;
        self.0 = x;
        x.wrapping_mul(0x2545_F491_4F6C_DD1D)
    }
    fn below(&mut self, n: u64) -> u64 {
        self.next() % n
    }
}

/// Fails if `f` runs longer than 2s. A panic is accepted: on a corrupted ring a panic is
/// tolerable, but a hang inside the log lock (interrupts masked) kills the system silently.
/// Set MUOS_NO_TIMEOUT=1 (e.g. under gdb) to run `f` inline on the test thread, no timer.
fn must_not_hang<F: FnOnce() + Send + 'static>(what: &str, f: F) {
    if std::env::var_os("MUOS_NO_TIMEOUT").is_some() {
        let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(f));
        return;
    }
    let (tx, rx) = mpsc::channel::<()>();
    std::thread::spawn(move || {
        f();
        let _ = tx.send(());
    });
    match rx.recv_timeout(Duration::from_secs(2)) {
        Ok(()) | Err(mpsc::RecvTimeoutError::Disconnected) => {}
        Err(mpsc::RecvTimeoutError::Timeout) => panic!("{what}: still running after 2s (infinite loop)"),
    }
}

/// Checks everything the ring's bookkeeping promises about its buffer.
fn check_invariants<const N: usize>(r: &Ring<N>, ctx: &str) {
    assert!(r.len <= N, "{ctx}: len {} > N", r.len);
    assert_eq!(r.head % 4, 0, "{ctx}: head unaligned");
    assert_eq!(r.tail % 4, 0, "{ctx}: tail unaligned");
    assert_eq!(r.len % 4, 0, "{ctx}: len unaligned");
    assert!(r.head < N && r.tail < N, "{ctx}: head/tail out of range");
    assert_eq!((r.tail + r.len) % N, r.head, "{ctx}: head != tail + len");

    let mut pos = r.tail;
    let mut walked = 0;
    let mut records = 0u64;
    while walked < r.len {
        let hdr = Header::decode_progressive(&r.buf[pos..])
            .unwrap_or_else(|_| panic!("{ctx}: undecodable header at {pos}"));
        let raw = hdr.len as usize;
        let slot = round_up_4(raw);
        if hdr.kind == Kind::Padding {
            assert_eq!(pos + slot, N, "{ctx}: padding at {pos} doesn't run to the end of the buffer");
            assert!((4..MAX_RECORD).contains(&raw), "{ctx}: padding len {raw}");
        } else {
            assert!((RING_HEADER_SIZE..=MAX_RECORD).contains(&raw), "{ctx}: record len {raw}");
            assert!(pos + slot <= N, "{ctx}: record at {pos} crosses the end of the buffer");
            assert!(r.buf[pos + raw..pos + slot].iter().all(|&b| b == 0), "{ctx}: alignment bytes not zeroed");
            records += 1;
        }
        walked += slot;
        pos = (pos + slot) % N;
    }
    assert_eq!(walked, r.len, "{ctx}: records don't add up to len");
    assert_eq!(records, r.count, "{ctx}: count");
}

fn random_workload<const N: usize>(seeds: u64, steps: usize) {
    for seed in 1..=seeds {
        let mut rng = Rng::new(seed ^ (N as u64) << 32);
        let mut r: Ring<N> = Ring::new();
        check_invariants(&r, "fresh");
        let mut pushed = 0u64;
        for step in 0..steps {
            let len = rng.below(MAX_PAYLOAD as u64 + 20) as usize;
            let data: Vec<u8> = (0..len).map(|_| rng.next() as u8).collect();
            r.push(Kind::Text, Level::Info, 0, 0, 0, step as u64, &[&data]);
            pushed += 1;
            check_invariants(&r, &std::format!("N={N} seed={seed} step={step}"));
            assert_eq!(r.tail_seq + r.count, pushed);
        }
    }
}

// ---- invariants ----

#[test]
fn invariants_hold_minimal_rings() {
    random_workload::<128>(20, 1000);
    random_workload::<132>(20, 1000);
    random_workload::<136>(20, 1000);
    random_workload::<140>(20, 1000);
}

#[test]
fn invariants_hold_other_sizes() {
    random_workload::<200>(10, 1000);
    random_workload::<256>(10, 1000);
    random_workload::<1000>(5, 2000);
    random_workload::<4096>(3, 3000);
}

#[test]
fn padding_written_only_as_4_bytes() {
    // push() writes len + info of a padding record; the bytes after them are untouched
    let mut r: Ring<132> = Ring::new();
    r.buf.fill(0xAA);
    for _ in 0..4 {
        r.push(Kind::Text, Level::Info, 0, 0, 0, 0, &[&[1u8; 20]]); // 32-byte slots, 4 left
    }
    r.push(Kind::Text, Level::Info, 0, 0, 0, 0, &[&[2u8; 20]]);
    assert_eq!(&r.buf[128..130], &[4, 0], "4-byte padding at the end");
    assert_eq!(r.buf[130] & 7, Kind::Padding as u8);
    check_invariants(&r, "after 4-byte padding");
}

// ---- corrupted buffer ----

#[test]
fn drain_on_zeroed_buffer_reports_nothing() {
    let mut r: Ring<256> = Ring::new();
    r.len = 256;
    r.count = 10;
    let mut n = 0;
    r.drain_tolerant(|_, _| n += 1);
    assert_eq!(n, 0, "zeroed memory must not parse as records");
}

#[test]
fn drain_stops_at_the_first_bad_header_but_keeps_earlier_records() {
    let mut r: Ring<256> = Ring::new();
    for i in 0..3u8 {
        r.push(Kind::Text, Level::Info, 0, 0, 0, i as u64, &[&[i; 8]]); // 20 -> 20-byte slots
    }
    r.buf[20 + 2] = 0; // second record: kind 0
    let mut seen = Vec::new();
    r.drain_tolerant(|m, p| seen.push((m.seq, p.to_vec())));
    assert_eq!(seen, [(0, std::vec![0u8; 8])]);
}

#[test]
fn drain_rejects_impossible_lengths() {
    for bad_len in [0u16, 3, 11, 129, 0xFFFF] {
        let mut r: Ring<256> = Ring::new();
        r.push(Kind::Text, Level::Info, 0, 0, 0, 0, &[b"ok"]);
        r.push(Kind::Text, Level::Info, 0, 0, 0, 0, &[b"ok"]);
        r.buf[16..18].copy_from_slice(&bad_len.to_le_bytes()); // second record's len
        let mut n = 0;
        r.drain_tolerant(|_, _| n += 1);
        assert_eq!(n, 1, "len {bad_len}");
    }
}

#[test]
fn drain_on_random_garbage_terminates_without_panicking() {
    for seed in 1..=500u64 {
        let result = std::thread::spawn(move || {
            let mut rng = Rng::new(seed);
            let mut r: Ring<256> = Ring::new();
            for b in r.buf.iter_mut() {
                *b = rng.next() as u8;
            }
            r.tail = (rng.below(64) * 4) as usize;
            r.len = (rng.below(65) * 4) as usize;
            r.head = (r.tail + r.len) % 256;
            r.tail_seq = rng.next() >> 8;
            r.count = rng.below(100);
            let mut n = 0usize;
            r.drain_tolerant(|m, p| {
                assert_eq!(m.payload_len, p.len());
                n += 1;
            });
            n
        })
        .join();
        assert!(result.is_ok(), "seed {seed}: drain_tolerant panicked on garbage");
    }
}

#[test]
fn drain_on_random_garbage_never_hangs() {
    must_not_hang("drain_tolerant on garbage", || {
        for seed in 1..=500u64 {
            let mut rng = Rng::new(seed);
            let mut r: Ring<256> = Ring::new();
            for b in r.buf.iter_mut() {
                *b = rng.next() as u8;
            }
            r.len = 256;
            r.drain_tolerant(|_, _| {});
        }
    });
}

#[test]
fn read_corrupt_header_at_tail_does_not_hang() {
    must_not_hang("read with kind 0 at tail", || {
        let mut r: Ring<256> = Ring::new();
        r.push(Kind::Text, Level::Info, 0, 0, 0, 0, &[b"x"]);
        r.buf[2] = 0;
        let mut c = r.tail_cursor();
        let mut out = [0u8; MAX_PAYLOAD];
        assert!(r.read(&mut c, &mut out).is_err());
    });
}

#[test]
fn read_zero_length_padding_does_not_hang() {
    // a padding record with len 0 would make read() skip 0 bytes forever
    must_not_hang("read over a 0-length padding", || {
        let mut r: Ring<256> = Ring::new();
        r.push(Kind::Text, Level::Info, 0, 0, 0, 0, &[b"x"]);
        r.buf[0..3].copy_from_slice(&[0, 0, Kind::Padding as u8]);
        let mut c = r.tail_cursor();
        let mut out = [0u8; MAX_PAYLOAD];
        let _ = r.read(&mut c, &mut out);
    });
}

#[test]
fn read_record_running_past_the_end_does_not_hang() {
    must_not_hang("read of a record whose len runs past the buffer", || {
        let mut r: Ring<256> = Ring::new();
        let hdr = Header { len: 100, kind: Kind::Text, level: Level::Info, truncated: false, cpu: 0, tid: 0, ts_us: 0 };
        r.buf[240..252].copy_from_slice(&hdr.encode());
        r.tail = 240;
        r.len = 16;
        r.head = 0;
        r.count = 1;
        let mut c = r.tail_cursor();
        let mut out = [0u8; MAX_PAYLOAD];
        let _ = r.read(&mut c, &mut out);
    });
}

#[test]
fn push_over_zero_length_record_at_tail_does_not_hang() {
    // ensure_free() advances the tail by each record's len; len 0 would never advance it
    for kind in [Kind::Padding, Kind::Text] {
        must_not_hang(&format!("push dropping a 0 length record (kind {kind:?})"), move || {
            let mut r: Ring<128> = Ring::new();
            r.push(Kind::Text, Level::Info, 0, 0, 0, 0, &[&[0u8; MAX_PAYLOAD]]);
            r.buf[0..3].copy_from_slice(&[0, 0, Header::pack_info(kind, Level::Info, false)]);
            r.push(Kind::Text, Level::Info, 0, 0, 0, 0, &[b"y"]);
        });
    }
}

// ---- corruption the length check alone doesn't catch ----

fn put_header<const N: usize>(r: &mut Ring<N>, at: usize, kind: Kind, len: u16) {
    let hdr = Header { len, kind, level: Level::Info, truncated: false, cpu: 0, tid: 0, ts_us: 0 };
    let bytes = hdr.encode();
    let n = if kind == Kind::Padding { 3 } else { RING_HEADER_SIZE };
    r.buf[at..at + n].copy_from_slice(&bytes[..n]);
}

#[test]
fn read_on_a_ring_of_only_paddings_does_not_hang() {
    // every padding has a valid len, but padding must run to the end of the buffer; a
    // padding mid-buffer lets read() skip around the ring forever looking for a record
    must_not_hang("read on a ring of only paddings", || {
        let mut r: Ring<256> = Ring::new();
        for at in (0..256).step_by(4) {
            put_header(&mut r, at, Kind::Padding, 4);
        }
        r.len = 256;
        r.count = 1;
        let mut c = r.tail_cursor();
        let mut out = [0u8; MAX_PAYLOAD];
        let _ = r.read(&mut c, &mut out);
    });
}

#[test]
fn read_reports_corrupt_header_as_corrupt_not_empty() {
    // Empty means "caught up, poll again later": a reader would retry the same broken
    // record forever and never learn the ring is damaged
    let mut r: Ring<256> = Ring::new();
    r.push(Kind::Text, Level::Info, 0, 0, 0, 0, &[b"x"]);
    r.buf[2] = 0; // kind 0 is invalid
    let mut c = r.tail_cursor();
    let mut out = [0u8; MAX_PAYLOAD];
    assert_eq!(r.read(&mut c, &mut out), Err(ReadError::Corrupt));
}

#[test]
fn read_reports_record_running_past_the_end_as_corrupt() {
    // records never straddle the wrap; one that claims to is corrupt, and read() has a
    // Corrupt error for that instead of panicking on the slice
    let r = std::thread::spawn(|| {
        let mut r: Ring<256> = Ring::new();
        put_header(&mut r, 240, Kind::Text, 100);
        r.tail = 240;
        r.len = 16;
        r.head = 0;
        r.count = 1;
        let mut c = r.tail_cursor();
        let mut out = [0u8; MAX_PAYLOAD];
        r.read(&mut c, &mut out)
    })
    .join();
    assert_eq!(r.ok(), Some(Err(ReadError::Corrupt)), "read panicked or returned the wrong error");
}

#[test]
fn push_panics_when_the_record_it_drops_runs_past_the_end() {
    // records never straddle the wrap, so a tail record claiming to is corrupt. ensure_free()
    // must catch it (it panics on other corrupt headers); instead it wraps the tail with % N
    // into the middle of whatever is at the start of the buffer and carries on. With a valid
    // record placed exactly where the wrapped tail lands, nothing else stops it either.
    let res = std::thread::spawn(|| {
        let mut r: Ring<256> = Ring::new();
        put_header(&mut r, 200, Kind::Text, 128); // 200 + 128 > 256
        put_header(&mut r, 72, Kind::Text, 64); // (200 + 128) % 256 == 72
        r.tail = 200;
        r.len = 192;
        r.head = (200 + 192) % 256;
        r.count = 2;
        r.push(Kind::Text, Level::Info, 0, 0, 0, 0, &[&[0u8; MAX_PAYLOAD]]);
    })
    .join();
    assert!(res.is_err(), "push dropped a record that crosses the end of the buffer without noticing");
}

// ---- systematic corruption ----
//
// Rather than hand-picking corrupt headers, take valid rings in many states (empty, partial,
// wrapped, full; several sizes) and damage them every way one corrupt header or one wrong
// bookkeeping field can, then require:
//   read / drain_tolerant: never panic, never hang (corruption is reported, not crashed on)
//   push: may panic, but only through the ring's own checks: the message must contain
//         "corrupt ring" (a slice-index or arithmetic-overflow panic means a check is
//         missing, and in release the overflow doesn't panic at all, it wraps). If push
//         returns from a ring whose bookkeeping was intact, the bookkeeping must still be
//         consistent.
// Content that is corrupt but plausible (a len changed to another valid len) can't be
// detected without a checksum; these tests only ask that it never crashes, hangs or breaks
// the bookkeeping. Failures are grouped by kind, each with the first case that hit it.

const DELIBERATE_PANIC: &str = "corrupt ring";

std::thread_local! {
    static PANIC_AT: core::cell::RefCell<String> = Default::default();
}

fn panic_message(e: &(dyn std::any::Any + Send)) -> String {
    if let Some(s) = e.downcast_ref::<&str>() {
        (*s).into()
    } else if let Some(s) = e.downcast_ref::<String>() {
        s.clone()
    } else {
        "<non-string panic>".into()
    }
}

/// Panic message plus where it was raised.
fn panic_text(e: &(dyn std::any::Any + Send)) -> String {
    let at = PANIC_AT.with(|p| p.borrow().clone());
    format!("{} (at {at})", panic_message(e))
}

/// The fuzz threads cause thousands of panics on purpose: keep them off stderr, but
/// remember where each was raised so a failure can say.
fn quiet_panics_on_fuzz_threads() {
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| {
        let prev = std::panic::take_hook();
        std::panic::set_hook(Box::new(move |info| {
            if std::thread::current().name().is_some_and(|n| n.starts_with("fuzz:")) {
                let at = info.location().map(|l| format!("{}:{}", l.file(), l.line())).unwrap_or_default();
                PANIC_AT.with(|p| *p.borrow_mut() = at);
            } else {
                prev(info)
            }
        }));
    });
}

/// The case a fuzz thread is on, so a hang can name it.
type Case = std::sync::Arc<std::sync::Mutex<String>>;
type Fuzz = fn(&Case) -> Result<(), String>;

fn run_fuzz(name: &'static str, f: Fuzz) -> Result<(), String> {
    quiet_panics_on_fuzz_threads();
    let case: Case = Default::default();
    let c2 = case.clone();
    let (tx, rx) = mpsc::channel();
    std::thread::Builder::new()
        .name(format!("fuzz:{name}"))
        .spawn(move || {
            let _ = tx.send(f(&c2));
        })
        .unwrap();
    let limit = if std::env::var_os("MUOS_NO_TIMEOUT").is_some() { 3600 } else { 30 };
    match rx.recv_timeout(Duration::from_secs(limit)) {
        Ok(Ok(())) => Ok(()),
        Ok(Err(e)) => Err(format!("{name}: {e}")),
        Err(mpsc::RecvTimeoutError::Timeout) => Err(format!("{name}: hung on {}", case.lock().unwrap())),
        Err(mpsc::RecvTimeoutError::Disconnected) => Err(format!("{name}: fuzz harness panicked")),
    }
}

/// Runs every ring size, then fails with all their reports together.
fn run_all(runs: &[(&'static str, Fuzz)]) {
    let failed: Vec<String> = runs.iter().filter_map(|&(name, f)| run_fuzz(name, f).err()).collect();
    assert!(failed.is_empty(), "\n{}", failed.join("\n"));
}

/// Valid rings in varied states: empty, partly full, wrapped once, wrapped many times.
fn valid_rings<const N: usize>() -> Vec<(String, Ring<N>)> {
    let mut out = Vec::new();
    for seed in 1..=3u64 {
        for steps in [0usize, 1, 2, 3, 5, 8, 13, 40] {
            let mut rng = Rng::new(seed * 1000 + steps as u64);
            let mut r: Ring<N> = Ring::new();
            for s in 0..steps {
                let len = rng.below(MAX_PAYLOAD as u64 + 1) as usize;
                r.push(Kind::Text, Level::Info, 0, 0, 0, s as u64, &[&vec![0xAB; len]]);
            }
            out.push((format!("N={N} seed={seed} steps={steps}"), r));
        }
    }
    out
}

/// Byte offsets of every header in the used region, tail first.
fn header_positions<const N: usize>(r: &Ring<N>) -> Vec<usize> {
    let mut v = Vec::new();
    let (mut pos, mut walked) = (r.tail, 0);
    while walked < r.len {
        v.push(pos);
        let slot = round_up_4(Header::decode_progressive(&r.buf[pos..]).unwrap().len as usize);
        walked += slot;
        pos = (pos + slot) % N;
    }
    v
}

/// The cheap facts about the bookkeeping that must always hold. check_invariants also walks
/// the records, which a corrupt but plausible header can legitimately fool.
fn bookkeeping_consistent<const N: usize>(r: &Ring<N>) -> bool {
    r.len <= N
        && r.head < N
        && r.tail < N
        && r.head % 4 == 0
        && r.tail % 4 == 0
        && r.len % 4 == 0
        && (r.tail + r.len) % N == r.head
        // a count that wrapped below 0 (release builds don't trap the overflow)
        && r.count as usize <= N / RING_HEADER_SIZE
}

/// Checks read, drain_tolerant and push on one (possibly corrupt) ring.
/// `intact`: the bookkeeping fields weren't touched, so push must keep them consistent.
fn exercise<const N: usize>(r: &Ring<N>, intact: bool) -> Result<(), String> {
    use std::panic::{catch_unwind, AssertUnwindSafe};

    // read everything from the tail; read() has no deliberate panics
    let reads = catch_unwind(AssertUnwindSafe(|| {
        let mut c = r.tail_cursor();
        let mut out = [0u8; MAX_PAYLOAD];
        for _ in 0..10_000 {
            match r.read(&mut c, &mut out) {
                Ok(_) | Err(ReadError::Lapped { .. }) => {}
                Err(_) => return,
            }
        }
        panic!("read never ran out of records");
    }));
    if let Err(e) = reads {
        return Err(format!("read panicked: {}", panic_text(&*e)));
    }

    if let Err(e) = catch_unwind(AssertUnwindSafe(|| r.drain_tolerant(|_, _| {}))) {
        return Err(format!("drain_tolerant panicked: {}", panic_text(&*e)));
    }

    // pushes of different sizes, each from the damaged state
    for size in [0usize, 57, MAX_PAYLOAD] {
        let mut r2 = Ring::<N> { buf: r.buf, ..*r };
        let pushed = catch_unwind(AssertUnwindSafe(|| {
            r2.push(Kind::Text, Level::Info, 0, 0, 0, 0, &[&vec![1u8; size]])
        }));
        match pushed {
            Err(e) if !panic_message(&*e).contains(DELIBERATE_PANIC) => {
                return Err(format!("push panicked without catching the corruption: {}", panic_text(&*e)));
            }
            Ok(()) if intact && !bookkeeping_consistent(&r2) => {
                return Err("push returned and left the bookkeeping inconsistent".into());
            }
            _ => {}
        }
    }
    Ok(())
}

/// One line per distinct failure, with the first case that hit it.
fn report(found: std::collections::BTreeMap<String, String>) -> Result<(), String> {
    if found.is_empty() {
        return Ok(());
    }
    let mut s = format!("{} distinct failure(s):", found.len());
    for (failure, case) in found {
        s += &format!("\n  - {failure}\n      first seen: {case}");
    }
    Err(s)
}

/// Every value of each structural header byte (len lo, len hi, info), one byte at a time.
fn corrupt_header_bytes<const N: usize>(case: &Case) -> Result<(), String> {
    let mut found = std::collections::BTreeMap::new();
    for (name, ring) in valid_rings::<N>() {
        for pos in header_positions(&ring) {
            for byte in 0..3 {
                for value in 0..=255u8 {
                    let mut r = Ring::<N> { buf: ring.buf, ..ring };
                    r.buf[pos + byte] = value;
                    let what = format!("{name}: header at {pos}, byte {byte} = {value:#04x}");
                    *case.lock().unwrap() = what.clone();
                    if let Err(e) = exercise(&r, true) {
                        found.entry(e).or_insert(what);
                    }
                }
            }
        }
    }
    report(found)
}

/// len and info changed together (one byte at a time can't turn a record into a padding of
/// a different length): every info byte against the boundary lengths, plus random headers.
fn corrupt_whole_headers<const N: usize>(case: &Case) -> Result<(), String> {
    let mut found = std::collections::BTreeMap::new();
    let lens: [u16; 9] = [0, 3, 4, 11, 12, 124, 125, 128, 129];
    for (name, ring) in valid_rings::<N>() {
        let mut rng = Rng::new(N as u64);
        for pos in header_positions(&ring) {
            let mut headers: Vec<[u8; 3]> = (0..100)
                .map(|_| {
                    let x = rng.next();
                    [x as u8, (x >> 8) as u8, (x >> 16) as u8]
                })
                .collect();
            for info in 0..=255u8 {
                for len in lens {
                    headers.push([len as u8, (len >> 8) as u8, info]);
                }
            }
            for h in headers {
                let mut r = Ring::<N> { buf: ring.buf, ..ring };
                r.buf[pos..pos + 3].copy_from_slice(&h);
                let what = format!("{name}: header at {pos} = {h:02x?}");
                *case.lock().unwrap() = what.clone();
                if let Err(e) = exercise(&r, true) {
                    found.entry(e).or_insert(what);
                }
            }
        }
    }
    report(found)
}

/// One bookkeeping field off by a little or a lot.
fn corrupt_bookkeeping<const N: usize>(case: &Case) -> Result<(), String> {
    let mut found = std::collections::BTreeMap::new();
    for (name, ring) in valid_rings::<N>() {
        for field in ["tail", "head", "len", "len and head", "count"] {
            for d in [-64isize, -8, -4, 4, 8, 64] {
                let mut r = Ring::<N> { buf: ring.buf, ..ring };
                let wrap = |x: usize| (x as isize + d).rem_euclid(N as isize) as usize;
                let resize = |x: usize| (x as isize + d).clamp(0, N as isize) as usize;
                let what = match field {
                    "tail" => { r.tail = wrap(r.tail); format!("tail {d:+}") }
                    "head" => { r.head = wrap(r.head); format!("head {d:+}") }
                    "len" => { r.len = resize(r.len); format!("len {d:+}") }
                    "len and head" => {
                        r.len = resize(r.len);
                        r.head = (r.tail + r.len) % N;
                        format!("len and head {d:+}")
                    }
                    _ => {
                        r.count = (r.count as i64 + d as i64 / 4).max(0) as u64;
                        format!("count {:+}", d / 4)
                    }
                };
                let what = format!("{name}: {what}");
                *case.lock().unwrap() = what.clone();
                if let Err(e) = exercise(&r, false) {
                    found.entry(e).or_insert(what);
                }
            }
        }
    }
    report(found)
}

#[test]
fn corrupt_header_byte_values_are_all_handled() {
    run_all(&[
        ("header bytes N=128", corrupt_header_bytes::<128>),
        ("header bytes N=132", corrupt_header_bytes::<132>),
        ("header bytes N=256", corrupt_header_bytes::<256>),
        ("header bytes N=500", corrupt_header_bytes::<500>),
    ]);
}

#[test]
fn corrupt_whole_headers_are_handled() {
    run_all(&[
        ("whole headers N=128", corrupt_whole_headers::<128>),
        ("whole headers N=132", corrupt_whole_headers::<132>),
        ("whole headers N=256", corrupt_whole_headers::<256>),
        ("whole headers N=500", corrupt_whole_headers::<500>),
    ]);
}

#[test]
fn corrupt_bookkeeping_is_handled() {
    run_all(&[
        ("bookkeeping N=128", corrupt_bookkeeping::<128>),
        ("bookkeeping N=132", corrupt_bookkeeping::<132>),
        ("bookkeeping N=256", corrupt_bookkeeping::<256>),
        ("bookkeeping N=500", corrupt_bookkeeping::<500>),
    ]);
}
