//! Floating-point register test: the context switch must preserve s0-s31 and
//! FPSCR for threads that use the FPU, keep the threads' values apart, and cope
//! with a thread whose frame changes from the basic to the extended one.
//!
//! Run with `cargo test --release --test fpregtest`. Runs for
//! `muos_main::harness::SOAK_SECS` (set MUOS_SOAK_SECS at build time).
//!
//! - Thread A uses the FPU from its first instruction.
//! - Thread B checks only core registers for INT_PASSES passes, never touching
//!   the FPU, then loads its own FP patterns and checks those as well.
//!
//! Both keep r4-r11 fixed throughout and make a `yield` every 64 passes, so FP
//! frames also go through the SVC path, not only through tick preemption.
//! r0-r3 and r12 are scratch (r12 counts B's integer passes down).

#![no_std]
#![no_main]

use core::arch::naked_asm;
use core::mem::{offset_of, size_of};
use core::sync::atomic::{AtomicU32, Ordering};

use muos_main::boot_with_initial_thread;
use muos_main::harness::{finish, SOAK_SECS};
use rp235x_hal as hal;

/// How often the coordinator wakes, and how many wake-ups make one report.
const CHECK_PERIOD_MS: u32 = 10;
const CHECKS_PER_REPORT: u32 = 100;

const THREADS: usize = 2; // = 4 slots - idle - coordinator
const NAMES: [char; THREADS] = ['A', 'B'];

/// Value of r0 in each thread's core pattern; r4-r11 add 0x01010101 per register.
const CORE: [u32; THREADS] = [0xA0A0_A0A0, 0xB0B0_B0B0];
/// Value of s0 in each thread's FP pattern; each following register adds
/// 0x01010101, so s31 is 0x5F5F5F5F for A and 0x7F7F7F7F for B. Every value
/// repeats one byte, so it fits in a single mov/cmp immediate.
const FP: [u32; THREADS] = [0x4040_4040, 0x6060_6060];
/// FPSCR condition flags each thread sets: A = N|V, B = Z|C.
const FPSCR: [u32; THREADS] = [0x9000_0000, 0x6000_0000];
/// Passes before the thread starts using the FPU (at most 65535).
const INT_PASSES: [u32; THREADS] = [0, 60_000];

/// How a failing register is reported in `bad_reg`.
const S_BASE: u32 = 32; // s0..s31 = 32..63
const FPSCR_ID: u32 = 64;

#[repr(C)]
struct Report {
  passes: AtomicU32,
  failed: AtomicU32,
  bad_reg: AtomicU32,
  bad_value: AtomicU32,
  fp_active: AtomicU32,
}

static REPORTS: [Report; THREADS] = [const {
  Report {
    passes: AtomicU32::new(0),
    failed: AtomicU32::new(0),
    bad_reg: AtomicU32::new(0),
    bad_value: AtomicU32::new(0),
    fp_active: AtomicU32::new(0),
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
    // naked_asm is assembled without the crate's FPU target feature, so the
    // assembler has to be told the FPU exists (Cortex-M33: FPv5, single precision)
    ".fpu   fpv5-sp-d16",

    // core pattern, never refilled
    ".irp reg, 4, 5, 6, 7, 8, 9, 10, 11",
    "mov    r\\reg, #({core} + \\reg * 0x01010101)",
    ".endr",

    // ---- integer phase: no FP instruction anywhere in this loop ----
    "movw   r12, #{int_passes}",
    "cmp    r12, #0",
    "beq    20f",
    "10:",
    ".irp reg, 4, 5, 6, 7, 8, 9, 10, 11",
    "cmp    r\\reg, #({core} + \\reg * 0x01010101)",
    "beq    3f",
    "mov    r0, r\\reg",
    "mov    r1, #\\reg",
    "b      90f",
    "3:",
    ".endr",
    // count the pass; yield every 64th
    "movw   r0, #:lower16:({reports} + {offset})",
    "movt   r0, #:upper16:({reports} + {offset})",
    "ldr    r1, [r0, #{passes}]",
    "add    r1, r1, #1",
    "str    r1, [r0, #{passes}]",
    "tst    r1, #63",
    "bne    5f",
    "movs   r0, #{yield_now}",
    "svc    #{svc_imm}",
    "5:",
    "subs   r12, r12, #1",
    "bne    10b",

    // ---- switch to the FPU: fill s0-s31 and FPSCR ----
    "20:",
    ".irp reg, 0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16, 17, 18, 19, 20, 21, 22, 23, 24, 25, 26, 27, 28, 29, 30, 31",
    "mov    r0, #({fp} + \\reg * 0x01010101)",
    "vmov   s\\reg, r0",
    ".endr",
    "mov    r0, #{fpscr}",
    "vmsr   fpscr, r0",
    "movw   r0, #:lower16:({reports} + {offset})",
    "movt   r0, #:upper16:({reports} + {offset})",
    "mov    r1, #1",
    "str    r1, [r0, #{fp_active}]",

    // ---- FP phase: core, s0-s31 and FPSCR, forever ----
    "30:",
    ".irp reg, 4, 5, 6, 7, 8, 9, 10, 11",
    "cmp    r\\reg, #({core} + \\reg * 0x01010101)",
    "beq    3f",
    "mov    r0, r\\reg",
    "mov    r1, #\\reg",
    "b      90f",
    "3:",
    ".endr",
    ".irp reg, 0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16, 17, 18, 19, 20, 21, 22, 23, 24, 25, 26, 27, 28, 29, 30, 31",
    "vmov   r0, s\\reg",
    "cmp    r0, #({fp} + \\reg * 0x01010101)",
    "beq    3f",
    "mov    r1, #({s_base} + \\reg)",
    "b      90f",
    "3:",
    ".endr",
    "vmrs   r0, fpscr",
    "cmp    r0, #{fpscr}",
    "beq    3f",
    "mov    r1, #{fpscr_id}",
    "b      90f",
    "3:",
    // count the pass; yield every 64th
    "movw   r0, #:lower16:({reports} + {offset})",
    "movt   r0, #:upper16:({reports} + {offset})",
    "ldr    r1, [r0, #{passes}]",
    "add    r1, r1, #1",
    "str    r1, [r0, #{passes}]",
    "tst    r1, #63",
    "bne    5f",
    "movs   r0, #{yield_now}",
    "svc    #{svc_imm}",
    "5:",
    "b      30b",

    // ---- mismatch: r0 = what the register held, r1 = which register ----
    "90:",
    "movw   r2, #:lower16:({reports} + {offset})",
    "movt   r2, #:upper16:({reports} + {offset})",
    "str    r0, [r2, #{bad_value}]",
    "str    r1, [r2, #{bad_reg}]",
    "mov    r3, #1",
    "str    r3, [r2, #{failed}]", // last, so the rest is valid once it is set
    "91:",
    "b      91b",

    core = const CORE[ID],
    fp = const FP[ID],
    fpscr = const FPSCR[ID],
    int_passes = const INT_PASSES[ID],
    s_base = const S_BASE,
    fpscr_id = const FPSCR_ID,
    yield_now = const muos_abi::numbers::YIELD_NOW,
    svc_imm = const muos_abi::syscall::USER_SVC_IMMEDIATE,
    reports = sym REPORTS,
    offset = const ID * size_of::<Report>(),
    passes = const offset_of!(Report, passes),
    failed = const offset_of!(Report, failed),
    bad_reg = const offset_of!(Report, bad_reg),
    bad_value = const offset_of!(Report, bad_value),
    fp_active = const offset_of!(Report, fp_active),
  )
}

// ---- the coordinator ----

struct RegName(u32);

impl defmt::Format for RegName {
  fn format(&self, f: defmt::Formatter) {
    match self.0 {
      FPSCR_ID => defmt::write!(f, "FPSCR"),
      n if n >= S_BASE => defmt::write!(f, "s{}", n - S_BASE),
      n => defmt::write!(f, "r{}", n),
    }
  }
}

fn expected_value(id: usize, reg: u32) -> u32 {
  match reg {
    FPSCR_ID => FPSCR[id],
    n if n >= S_BASE => FP[id] + (n - S_BASE) * 0x0101_0101,
    n => CORE[id] + n * 0x0101_0101,
  }
}

/// The only thread that logs (privileged, so defmt-rtt's critical section
/// really masks interrupts). Checks for a mismatch on every wake-up, and that
/// both threads are still making progress once per report.
fn coordinator() {
  defmt::info!("fpregtest: start");
  muos_abi::syscall::spawn(thread::<0>).expect("failed to spawn thread A");
  muos_abi::syscall::spawn(thread::<1>).expect("failed to spawn thread B");

  let mut last_passes = [0; THREADS];
  let mut fp_seen = [false; THREADS];
  let mut checks: u32 = 0;
  let mut slept_ms: u32 = 0;
  loop {
    muos_abi::syscall::sleep_ms(CHECK_PERIOD_MS).expect("failed to sleep");
    slept_ms += CHECK_PERIOD_MS;
    checks += 1;
    let report_due = checks % CHECKS_PER_REPORT == 0;

    let mut ok = true;
    for (id, report) in REPORTS.iter().enumerate() {
      if report.failed.load(Ordering::Acquire) != 0 {
        let reg = report.bad_reg.load(Ordering::Relaxed);
        defmt::error!(
          "fpregtest: FAILED: thread {}: {} is {:#010x}, expected {:#010x}",
          NAMES[id], RegName(reg), report.bad_value.load(Ordering::Relaxed), expected_value(id, reg)
        );
        ok = false;
        continue;
      }

      if !fp_seen[id] && report.fp_active.load(Ordering::Acquire) != 0 {
        fp_seen[id] = true;
        defmt::info!(
          "fpregtest: thread {} is using the FPU (after {} passes)",
          NAMES[id], report.passes.load(Ordering::Relaxed)
        );
      }

      if report_due {
        let passes = report.passes.load(Ordering::Relaxed);
        if passes == last_passes[id] {
          defmt::error!("fpregtest: FAILED: thread {} is stuck at {} passes", NAMES[id], passes);
          ok = false;
        }
        last_passes[id] = passes;
      }
    }
    if !ok {
      finish(false);
    }

    if report_due {
      defmt::info!(
        "fpregtest: ok, {} checks; passes A={} B={}",
        checks, last_passes[0], last_passes[1]
      );
    }
    if SOAK_SECS != 0 && slept_ms >= SOAK_SECS * 1000 {
      if !fp_seen.iter().all(|&seen| seen) {
        defmt::error!("fpregtest: FAILED: a thread never reached its FPU phase; raise MUOS_SOAK_SECS or lower INT_PASSES");
        finish(false);
      }
      defmt::info!("fpregtest: PASS, {} checks in about {} s", checks, SOAK_SECS);
      finish(true);
    }
  }
}
