//! Privilege test: every thread runs with its own privilege after every kind of
//! switch, a thread can give its privilege up but never get it back, and only a
//! privileged thread can spawn a privileged one.
//!
//! Run with `cargo run --release --bin privilege`.
//!
//! Threads read their privilege from CONTROL.nPRIV, which `mrs` allows in
//! unprivileged code too: 0 = privileged, 1 = unprivileged.

#![no_std]
#![no_main]

use core::sync::atomic::{AtomicUsize, Ordering};

use cortex_m::register::control;
use muos_abi::syscall::{
  decode_with_result, sleep_ms, spawn, spawn_privileged, spawn_with, spawn_with_privileged, yield_now, Error,
};
use muos_main::boot_with_initial_thread;
use rp235x_hal as hal;

const PRIVILEGED: usize = 0;
const UNPRIVILEGED: usize = 1;

/// How long a thread gets to exit after it has reported.
const SETTLE_MS: u32 = 50;
/// How often, and how many times, the coordinator looks for a report.
const POLL_MS: u32 = 10;
const POLLS: u32 = 200;
/// Yields each alternating thread makes, checking its privilege after each one.
const ROUNDS: usize = 200;
/// About five 10 ms ticks at 150 MHz.
const BUSY_CYCLES: u32 = 8_000_000;

/// A report slot nobody has written to yet.
const UNSET: usize = usize::MAX;

/// SCB CPUID: only privileged code can read it.
const CPUID: *const u32 = 0xE000_ED00 as *const u32;

struct Check {
  name: &'static str,
  run: fn() -> Outcome,
}

struct Outcome {
  expected: Result<usize, Error>,
  got: Result<usize, Error>,
}

const CHECKS: [Check; 8] = [
  Check { name: "privileged thread keeps privilege while running alone through ticks", run: alone_through_ticks },
  Check { name: "two privileged threads alternating keep privilege", run: privileged_pair },
  Check { name: "privileged and unprivileged threads alternating each keep their own", run: mixed_pair },
  Check { name: "a thread that drops privilege stays unprivileged", run: dropped_stays_dropped },
  Check { name: "privileged spawn from an unprivileged thread is refused", run: unprivileged_asks },
  Check { name: "privileged spawn from a privileged thread gives a privileged child", run: privileged_child },
  Check { name: "plain spawn from a privileged thread gives an unprivileged child", run: plain_child },
  Check { name: "privileged spawn right after dropping privilege is refused", run: drop_then_ask },
];

static REPORTS: [AtomicUsize; 2] = [const { AtomicUsize::new(UNSET) }; 2];
static CPUID_SEEN: AtomicUsize = AtomicUsize::new(0);

#[hal::entry]
fn main() -> ! {
  boot_with_initial_thread(coordinator, true);
}

// ---- helpers the threads use ----

fn npriv() -> usize {
  (control::read().bits() & 1) as usize
}

fn drop_privilege() {
  // SAFETY: only sets nPRIV; the rest of CONTROL is written back unchanged.
  unsafe { control::write(control::Control::from_bits(control::read().bits() | 1)) };
  cortex_m::asm::isb();
}

/// Kernel-style encoding, so a report slot can carry a Result.
fn encode(result: Result<usize, Error>) -> usize {
  match result {
    Ok(value) => value,
    Err(error) => (error as usize).wrapping_neg(),
  }
}

fn noop() {}

// ---- helpers the coordinator uses ----

fn reset_reports() {
  for report in &REPORTS {
    report.store(UNSET, Ordering::Release);
  }
  CPUID_SEEN.store(0, Ordering::Release);
}

/// Waits until `slot` is written, then gives its thread time to exit. A thread
/// that never reports (it faulted, or hangs) shows up as UNSET.
fn wait_for(slot: usize) -> usize {
  for _ in 0..POLLS {
    let value = REPORTS[slot].load(Ordering::Acquire);
    if value != UNSET {
      sleep_ms(SETTLE_MS).expect("failed to sleep");
      return value;
    }
    sleep_ms(POLL_MS).expect("failed to sleep");
  }
  UNSET
}

fn spawned(result: Result<usize, Error>) -> Option<Outcome> {
  match result {
    Ok(_) => None,
    Err(error) => Some(Outcome { expected: Ok(0), got: Err(error) }),
  }
}

// ---- the checks ----

/// The case where the kernel used to demote a thread: preempted, nothing else
/// ready, so the same thread is switched back in.
fn alone_through_ticks() -> Outcome {
  cortex_m::asm::delay(BUSY_CYCLES);
  Outcome { expected: Ok(PRIVILEGED), got: Ok(npriv()) }
}

/// `arg` is the report slot in bit 0 and the expected nPRIV in bit 1. Reports
/// the expected value, or the first wrong one it sees.
fn alternate(arg: usize) {
  let slot = arg & 1;
  let expected = arg >> 1;
  for _ in 0..ROUNDS {
    let seen = npriv();
    if seen != expected {
      REPORTS[slot].store(seen, Ordering::Release);
      return;
    }
    yield_now();
  }
  REPORTS[slot].store(expected, Ordering::Release);
}

/// Both reports in one value: slot 0 in bits 0-3, slot 1 in bits 4-7.
fn pair_outcome(first: usize, second: usize) -> Outcome {
  let a = wait_for(0);
  let b = wait_for(1);
  Outcome {
    expected: Ok(first | (second << 4)),
    got: Ok((a & 0xF) | ((b & 0xF) << 4)),
  }
}

fn privileged_pair() -> Outcome {
  reset_reports();
  if let Some(failed) = spawned(spawn_with_privileged(alternate, 0 | (PRIVILEGED << 1))) {
    return failed;
  }
  if let Some(failed) = spawned(spawn_with_privileged(alternate, 1 | (PRIVILEGED << 1))) {
    return failed;
  }
  pair_outcome(PRIVILEGED, PRIVILEGED)
}

fn mixed_pair() -> Outcome {
  reset_reports();
  if let Some(failed) = spawned(spawn_with_privileged(alternate, 0 | (PRIVILEGED << 1))) {
    return failed;
  }
  if let Some(failed) = spawned(spawn_with(alternate, 1 | (UNPRIVILEGED << 1))) {
    return failed;
  }
  pair_outcome(PRIVILEGED, UNPRIVILEGED)
}

fn drop_and_yield() {
  drop_privilege();
  for _ in 0..ROUNDS {
    yield_now();
  }
  REPORTS[0].store(npriv(), Ordering::Release);
}

fn dropped_stays_dropped() -> Outcome {
  reset_reports();
  if let Some(failed) = spawned(spawn_privileged(drop_and_yield)) {
    return failed;
  }
  Outcome { expected: Ok(UNPRIVILEGED), got: Ok(wait_for(0)) }
}

fn ask_for_privileged() {
  REPORTS[0].store(encode(spawn_privileged(noop)), Ordering::Release);
}

fn unprivileged_asks() -> Outcome {
  reset_reports();
  if let Some(failed) = spawned(spawn(ask_for_privileged)) {
    return failed;
  }
  Outcome { expected: Err(Error::NotPermitted), got: decode_with_result(wait_for(0)) }
}

/// Reports its nPRIV. When privileged it also reads CPUID, which faults (and
/// so never reports) if the kernel only claims it is privileged.
fn report_privilege() {
  let seen = npriv();
  if seen == PRIVILEGED {
    // SAFETY: CPUID is a read-only register; the read is the point of the test.
    let cpuid = unsafe { CPUID.read_volatile() };
    CPUID_SEEN.store(cpuid as usize, Ordering::Release);
  }
  REPORTS[0].store(seen, Ordering::Release);
}

fn privileged_child() -> Outcome {
  reset_reports();
  if let Some(failed) = spawned(spawn_privileged(report_privilege)) {
    return failed;
  }
  let seen = wait_for(0);
  let got = if seen == PRIVILEGED && CPUID_SEEN.load(Ordering::Acquire) == 0 {
    Err(Error::UnknownError) // claimed privileged but read nothing from CPUID
  } else {
    Ok(seen)
  };
  Outcome { expected: Ok(PRIVILEGED), got }
}

fn plain_child() -> Outcome {
  reset_reports();
  if let Some(failed) = spawned(spawn(report_privilege)) {
    return failed;
  }
  Outcome { expected: Ok(UNPRIVILEGED), got: Ok(wait_for(0)) }
}

/// No yield between the two, so the kernel's thread table still says
/// privileged when the call arrives. Only the live CONTROL bit is right.
fn drop_then_ask_thread() {
  drop_privilege();
  REPORTS[0].store(encode(spawn_privileged(noop)), Ordering::Release);
}

fn drop_then_ask() -> Outcome {
  reset_reports();
  if let Some(failed) = spawned(spawn_privileged(drop_then_ask_thread)) {
    return failed;
  }
  Outcome { expected: Err(Error::NotPermitted), got: decode_with_result(wait_for(0)) }
}

// ---- the coordinator ----

struct Shown(Result<usize, Error>);

impl defmt::Format for Shown {
  fn format(&self, f: defmt::Formatter) {
    match self.0 {
      Ok(UNSET) => defmt::write!(f, "no report (thread faulted or hung)"),
      Ok(value) => defmt::write!(f, "Ok({=usize:#x})", value),
      Err(error) => defmt::write!(f, "Err({=str})", error_name(error)),
    }
  }
}

fn error_name(error: Error) -> &'static str {
  match error {
    Error::UnknownError => "UnknownError",
    Error::UnknownSyscall => "UnknownSyscall",
    Error::InvalidArgs => "InvalidArgs",
    Error::NoFreeSlots => "NoFreeSlots",
    Error::NotPermitted => "NotPermitted",
  }
}

/// The only thread that logs, and it is privileged, so defmt-rtt's critical
/// section really masks interrupts. After every check it also confirms that it
/// is still privileged itself.
fn coordinator() {
  let total = CHECKS.len();
  let mut failed = 0;

  for (index, check) in CHECKS.iter().enumerate() {
    let outcome = (check.run)();

    if outcome.expected == outcome.got {
      defmt::info!("privilege: [{}/{}] ok: {=str}", index, total - 1, check.name);
    } else {
      failed += 1;
      defmt::error!(
        "privilege: [{}/{}] FAILED: {=str}: expected {}, got {}",
        index, total - 1, check.name, Shown(outcome.expected), Shown(outcome.got)
      );
    }

    if npriv() != PRIVILEGED {
      // logging is no longer safe from here, so this is the last line
      defmt::error!("privilege: FAILED: the coordinator lost its privilege during check {}", index);
      return;
    }
  }

  if failed == 0 {
    defmt::info!("privilege: PASS, {} checks", total);
  } else {
    defmt::error!("privilege: FAILED, {} of {} checks", failed, total);
  }
}
