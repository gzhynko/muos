//! Register test: the context switch must preserve r0-r12 for two threads that
//! never stop checking them.
//!
//! Run with `cargo test --release --test regtest`. Runs for
//! `muos_main::harness::SOAK_SECS` (set MUOS_SOAK_SECS at build time).

#![no_std]
#![no_main]

use core::arch::naked_asm;
use core::mem::{offset_of, size_of};
use core::sync::atomic::{AtomicU32, Ordering};

use rp235x_hal as hal;
use muos_main::boot_with_initial_thread;
use muos_main::harness::{finish, SOAK_SECS};

/// One tick: the coordinator cannot wake more often than that anyway.
const CHECK_PERIOD_MS: u32 = 10;
/// One "ok" line per second.
const CHECKS_PER_REPORT: u32 = 100;

const THREADS: usize = 2; // = 4 slots - idle - coordinator
const NAMES: [char; THREADS] = ['A', 'B'];
/// value of r0 in each thread; each following register adds 0x0101010
const PATTERNS: [u32; THREADS] = [0xA0A0_A0A0, 0xB0B0_B0B0];

#[repr(C)]
struct Report {
  passes: AtomicU32,
  failed: AtomicU32,
  bad_reg: AtomicU32,
  bad_value: AtomicU32,
}

static REPORTS: [Report; THREADS] = [const {
  Report {
    passes: AtomicU32::new(0),
    failed: AtomicU32::new(0),
    bad_reg: AtomicU32::new(0),
    bad_value: AtomicU32::new(0),
  }
}; THREADS];

#[hal::entry]
fn main() -> ! {
  boot_with_initial_thread(coordinator, true);
}

fn thread<const ID: usize>() {
  unsafe { check_registers::<ID>() }
}

#[unsafe(naked)]
unsafe extern "C" fn check_registers<const ID: usize>() -> ! {
  naked_asm!(
    // fill every register with its own value
    ".irp reg, 0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12",
    "mov    r\\reg, #({pattern} + \\reg * 0x01010101)",
    ".endr",

    // check them all. r2-r12 are never refilled, so a bad value can't be missed.
    // r0 and r1 go last because counting the pass below overwrites them.
    "2:",
    ".irp reg, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 0, 1",
    "cmp    r\\reg, #({pattern} + \\reg * 0x01010101)",
    "beq    3f",
    "mov    r0, r\\reg", // what it held
    "mov    r1, #\\reg", // which register
    "b      4f",
    "3:",
    ".endr",

    // all good: count the pass, restore r0 and r1, go round again
    "movw   r0, #:lower16:({reports} + {offset})",
    "movt   r0, #:upper16:({reports} + {offset})",
    "ldr    r1, [r0, #{passes}]",
    "add    r1, r1, #1",
    "str    r1, [r0, #{passes}]",
    "mov    r0, #({pattern})",
    "mov    r1, #({pattern} + 0x01010101)",
    "b      2b",

    // mismatch: report it and stop
    "4:",
    "movw   r2, #:lower16:({reports} + {offset})",
    "movt   r2, #:upper16:({reports} + {offset})",
    "str    r0, [r2, #{bad_value}]",
    "str    r1, [r2, #{bad_reg}]",
    "mov    r3, #1",
    "str    r3, [r2, #{failed}]", // last, so the rest is valid once it is set
    "5:",
    "b      5b",

    pattern = const PATTERNS[ID],
    reports = sym REPORTS,
    offset = const ID * size_of::<Report>(),
    passes = const offset_of!(Report, passes),
    failed = const offset_of!(Report, failed),
    bad_reg = const offset_of!(Report, bad_reg),
    bad_value = const offset_of!(Report, bad_value),
  )
}

/// The only thread that logs: defmt panics if two threads log at once.
fn coordinator() {
  defmt::info!("regtest: start");
  muos_abi::syscall::spawn(thread::<0>).expect("failed to spawn thread 0");
  muos_abi::syscall::spawn(thread::<1>).expect("failed to spawn thread 1");

  let mut last_passes = [0; THREADS];
  let mut checks: u32 = 0;
  // time asked for in sleeps; close to the time run, since the coordinator sleeps almost always
  let mut slept_ms: u32 = 0;
  loop {
    muos_abi::syscall::sleep_ms(CHECK_PERIOD_MS).expect("failed to sleep");
    slept_ms += CHECK_PERIOD_MS;

    let mut ok = true;
    for (id, report) in REPORTS.iter().enumerate() {
      let passes = report.passes.load(Ordering::Relaxed);

      if report.failed.load(Ordering::Acquire) != 0 {
        let reg = report.bad_reg.load(Ordering::Relaxed);
        defmt::error!(
          "regtest: FAILED: thread {}: r{} is {:#010x}, expected {:#010x}",
          NAMES[id], reg, report.bad_value.load(Ordering::Relaxed), PATTERNS[id] + reg * 0x0101_0101
        );
        ok = false;
      } else if passes == last_passes[id] {
        defmt::error!("regtest: FAILED: thread {} is stuck at {} passes", NAMES[id], passes);
        ok = false;
      }
      last_passes[id] = passes;
    }
    if !ok {
      finish(false);
    }

    checks += 1;
    if checks % CHECKS_PER_REPORT == 0 {
      defmt::info!("regtest: ok, {} checks", checks);
    }
    if SOAK_SECS != 0 && slept_ms >= SOAK_SECS * 1000 {
      defmt::info!("regtest: PASS, {} checks in about {} s", checks, SOAK_SECS);
      finish(true);
    }
  }
}
