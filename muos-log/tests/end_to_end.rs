//! Whole pipeline: program encodes -> kernel pushes (prepending `image`) -> reader reads ->
//! export wire -> decoder splits the payload, looks up the string, renders.
//! This is what a `log!` call followed by `dmesg` will do.

use muos_log::decode::{lookup_string, render_deferred};
use muos_log::encode::{DeferredWriter, build_strtab_entry, count_placeholders, strtab_entry_len};
use muos_log::export::{EXPORT_HEADER_SIZE, decode_export_record, encode_export_record};
use muos_log::ring::Ring;
use muos_log::text::render_text;
use muos_log::types::*;

const IMAGE: u32 = 0xC0FF_EE11; // first 4 bytes of the program's build-id

const FMT_A: &str = "x={} addr={:#x} name={}";
const FMT_B: &str = "{} of {} done";
const A: [u8; strtab_entry_len(FMT_A, "src/main.rs", 42)] = build_strtab_entry(FMT_A, "src/main.rs", 42);
const B: [u8; strtab_entry_len(FMT_B, "src/job.rs", 7)] = build_strtab_entry(FMT_B, "src/job.rs", 7);

/// The `.muos_log` section as the linker would lay it out, plus each entry's id.
fn section() -> (Vec<u8>, u16, u16) {
    let mut s = STRTAB_MAGIC.to_vec();
    s.extend_from_slice(&STRTAB_VERSION.to_le_bytes());
    let a = s.len() as u16;
    s.extend_from_slice(&A);
    let b = s.len() as u16;
    s.extend_from_slice(&B);
    (s, a, b)
}

/// What the kernel does on the log syscall for a deferred record.
fn kernel_submit<const N: usize>(ring: &mut Ring<N>, tid: u16, ts: u64, level: Level, w_bytes: &[u8], w_truncated: bool) {
    let image = IMAGE.to_le_bytes();
    let flags = if w_truncated { flags::TRUNCATED } else { 0 };
    ring.push(Kind::Deferred, level, flags, 0, tid, ts, &[&image, w_bytes]);
}

/// What `dmesg` does with one wire record: returns "[ts] tid level: text (location)".
fn dmesg_line(wire: &[u8], section: &[u8]) -> String {
    let (h, payload) = decode_export_record(wire).unwrap();
    let mut out = format!("[{}] {} {:?}: ", h.ts_us, h.tid, h.level);
    match h.kind {
        Kind::Text => render_text(&mut out, payload).unwrap(),
        Kind::Deferred => {
            let image = u32::from_le_bytes(payload[0..4].try_into().unwrap());
            assert_eq!(image, IMAGE, "decoder would pick the ELF by this");
            let id = u16::from_le_bytes(payload[4..6].try_into().unwrap());
            let (fmt, loc) = lookup_string(section, id).expect("id resolves");
            render_deferred(&mut out, fmt, &payload[6..]).unwrap();
            out.push_str(&format!(" ({loc})"));
        }
        Kind::Padding => panic!("padding is never exported"),
    }
    if h.flags & flags::TRUNCATED != 0 {
        out.push_str(" [truncated]");
    }
    out
}

fn read_all_as_wire<const N: usize>(ring: &Ring<N>) -> Vec<Vec<u8>> {
    let mut c = ring.tail_cursor();
    let mut out = [0u8; MAX_PAYLOAD];
    let mut v = Vec::new();
    while let Ok(m) = ring.read(&mut c, &mut out) {
        let mut wire = vec![0u8; EXPORT_HEADER_SIZE + MAX_PAYLOAD];
        let n = encode_export_record(m, &out[..m.payload_len], &mut wire).unwrap();
        wire.truncate(n);
        v.push(wire);
    }
    v
}

#[test]
fn deferred_and_text_records_render() {
    let (sec, id_a, id_b) = section();
    let mut ring: Ring<1024> = Ring::new();

    assert_eq!(count_placeholders(FMT_A), 3);
    let mut w: DeferredWriter = DeferredWriter::new(id_a);
    w.arg(&5u32);
    w.arg(&0x2000_1000usize);
    w.arg(&"blinky");
    kernel_submit(&mut ring, 3, 1000, Level::Info, w.as_bytes(), w.is_truncated());

    ring.push(Kind::Text, Level::Warn, 0, 0, TID_KERNEL, 1500, &[b"stack low\x1b[31m"]);

    let mut w: DeferredWriter = DeferredWriter::new(id_b);
    w.arg(&3u8);
    w.arg(&10u8);
    kernel_submit(&mut ring, 4, 2000, Level::Debug, w.as_bytes(), w.is_truncated());

    let lines: Vec<String> = read_all_as_wire(&ring).iter().map(|w| dmesg_line(w, &sec)).collect();
    assert_eq!(
        lines,
        [
            "[1000] 3 Info: x=5 addr=0x20001000 name=blinky (src/main.rs:42)",
            "[1500] 65535 Warn: stack low\\u{1b}[31m",
            "[2000] 4 Debug: 3 of 10 done (src/job.rs:7)",
        ]
    );
}

#[test]
fn full_writer_plus_image_fits_without_kernel_truncation() {
    // the writer's default capacity leaves exactly enough room for the 4-byte image,
    // so the kernel never has to cut a deferred payload mid-arg
    let (sec, id_a, _) = section();
    let mut ring: Ring<1024> = Ring::new();
    let mut w: DeferredWriter = DeferredWriter::new(id_a);
    w.arg(&1u32);
    w.arg(&2u32);
    w.arg(&"n".repeat(200).as_str());
    assert!(w.is_truncated());
    kernel_submit(&mut ring, 1, 0, Level::Info, w.as_bytes(), w.is_truncated());

    let wire = read_all_as_wire(&ring);
    let (h, payload) = decode_export_record(&wire[0]).unwrap();
    assert_eq!(payload.len(), MAX_PAYLOAD, "image + full writer == MAX_PAYLOAD");
    assert_eq!(h.flags, flags::TRUNCATED, "flag set by the encoder, not by a kernel cut");

    let line = dmesg_line(&wire[0], &sec);
    let name_len = MAX_PAYLOAD - 4 - 2 - 5 - 5 - 2;
    assert_eq!(
        line,
        format!("[0] 1 Info: x=1 addr=0x2 name={} (src/main.rs:42) [truncated]", "n".repeat(name_len))
    );
}

#[test]
fn kernel_cut_of_an_oversize_deferred_payload_still_renders() {
    // a buggy/hostile program submits more than MAX_PAYLOAD: the kernel cuts mid-arg,
    // and the decoder must show what it can plus <?> for the rest
    let (sec, _, id_b) = section();
    let mut ring: Ring<1024> = Ring::new();
    let mut w: DeferredWriter<512> = DeferredWriter::new(id_b);
    w.arg(&"m".repeat(200).as_str());
    w.arg(&7u8);
    kernel_submit(&mut ring, 1, 0, Level::Info, w.as_bytes(), false);

    let wire = read_all_as_wire(&ring);
    let line = dmesg_line(&wire[0], &sec);
    assert!(line.ends_with("<?> of <?> done (src/job.rs:7) [truncated]"), "{line}");
}

#[test]
fn records_survive_wrapping_through_the_pipeline() {
    let (sec, _, id_b) = section();
    let mut ring: Ring<256> = Ring::new();
    for i in 0..100u32 {
        let mut w: DeferredWriter = DeferredWriter::new(id_b);
        w.arg(&i);
        w.arg(&100u32);
        kernel_submit(&mut ring, 2, i as u64, Level::Info, w.as_bytes(), false);
    }
    let lines: Vec<String> = read_all_as_wire(&ring).iter().map(|w| dmesg_line(w, &sec)).collect();
    let first = 100 - lines.len() as u32;
    for (k, line) in lines.iter().enumerate() {
        let i = first + k as u32;
        assert_eq!(line, &format!("[{i}] 2 Info: {i} of 100 done (src/job.rs:7)"));
    }
}
