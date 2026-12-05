//! Support for the on-target tests in `tests/`.
//!
//! Each test is its own binary that boots the kernel, runs, and ends with
//! [`finish`], which stops the program through semihosting. probe-rs turns that
//! into its exit status, so `cargo test` sees pass or fail like for host tests.

use core::arch::asm;

use muos_abi::syscall::Error;

/// How long the soak tests (regtest, fpregtest, stress) run before passing.
/// Set at build time: `MUOS_SOAK_SECS=600 cargo test --release`. 0 runs forever.
pub const SOAK_SECS: u32 = parse_u32(option_env!("MUOS_SOAK_SECS"), 10);

/// Semihosting operation and the two exit reasons probe-rs tells apart.
const SYS_EXIT: u32 = 0x18;
const ADP_STOPPED_APPLICATION_EXIT: u32 = 0x2_0026; // success
const ADP_STOPPED_RUN_TIME_ERROR_UNKNOWN: u32 = 0x2_0023; // failure

/// About 200 ms at 150 MHz: time for the probe to read the last log lines out
/// of the RTT buffer before the program stops.
const DRAIN_CYCLES: u32 = 30_000_000;

/// Ends the test run: probe-rs exits with success if `passed`, failure otherwise.
/// Log the summary before calling this; it does not log anything itself, so it
/// is safe to call from a thread that must not log.
///
/// Only works with a debugger attached (always true under probe-rs). Without
/// one, the `bkpt` faults.
pub fn finish(passed: bool) -> ! {
  cortex_m::asm::delay(DRAIN_CYCLES);

  let reason = if passed { ADP_STOPPED_APPLICATION_EXIT } else { ADP_STOPPED_RUN_TIME_ERROR_UNKNOWN };
  // SAFETY: semihosting call; the debugger handles the breakpoint and stops the target.
  unsafe {
    asm!(
      "bkpt #0xAB",
      in("r0") SYS_EXIT,
      in("r1") reason,
      options(nostack)
    );
  }
  // Only reached if the debugger resumed the target anyway.
  loop {
    cortex_m::asm::wfi();
  }
}

/// Formats a syscall result for test logs: `Ok(0x2a)` or `Err(NotPermitted)`.
pub struct Shown(pub Result<usize, Error>);

impl defmt::Format for Shown {
  fn format(&self, f: defmt::Formatter) {
    match self.0 {
      Ok(usize::MAX) => defmt::write!(f, "no report (thread faulted or hung)"),
      Ok(value) => defmt::write!(f, "Ok({=usize:#x})", value),
      Err(error) => defmt::write!(f, "Err({=str})", error_name(error)),
    }
  }
}

pub fn error_name(error: Error) -> &'static str {
  match error {
    Error::UnknownError => "UnknownError",
    Error::UnknownSyscall => "UnknownSyscall",
    Error::InvalidArgs => "InvalidArgs",
    Error::NoFreeSlots => "NoFreeSlots",
    Error::NotPermitted => "NotPermitted",
  }
}

const fn parse_u32(value: Option<&str>, default: u32) -> u32 {
  let Some(value) = value else { return default };
  let bytes = value.as_bytes();
  if bytes.is_empty() {
    return default;
  }
  let mut result: u32 = 0;
  let mut i = 0;
  while i < bytes.len() {
    let digit = bytes[i];
    assert!(digit >= b'0' && digit <= b'9', "MUOS_SOAK_SECS must be a whole number of seconds");
    result = result * 10 + (digit - b'0') as u32;
    i += 1;
  }
  result
}
