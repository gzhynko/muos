//! Syscall boundary test: the kernel must refuse what a thread is not allowed
//! to ask for, and pass along what it is.
//!
//! Run with `cargo run --release --bin syscalls`.
//!
//! Calls with an immediate other than the user one are made with a raw `svc`,
//! because the abi only issues `svc #USER_SVC_IMMEDIATE`.

#![no_std]
#![no_main]

use core::arch::asm;
use core::sync::atomic::{AtomicUsize, Ordering};

use muos_abi::numbers;
use muos_abi::syscall::{
  decode_with_result, exit_thread, get_tid, sleep_ms, spawn, spawn_start, spawn_with, syscall0, Error, ThreadStart,
};
use muos_main::boot_with_initial_thread;
use rp235x_hal as hal;

/// Must match the kernel's KERNEL_SVC_IMMEDIATE and SYSCALL_KERNEL_SCHEDULER_BOOT.
const KERNEL_SVC_IMMEDIATE: u8 = 1;
const KERNEL_BOOT: usize = 200;

/// How long a spawned thread gets to run and exit.
const SETTLE_MS: u32 = 50;
/// How long the threads that fill every slot stay alive.
const PARK_MS: u32 = 100;
/// Free thread slots while the coordinator runs: 4 slots - idle - coordinator.
/// Must match the kernel's MAX_THREADS.
const FREE_SLOTS: usize = 2;

const ARG: usize = 0xC0FF_EE42;
const UNSET: usize = usize::MAX;

struct Check {
  name: &'static str,
  run: fn() -> Outcome,
}

struct Outcome {
  expected: Result<usize, Error>,
  got: Result<usize, Error>,
}

/// `spawn with every free slot taken` fills every slot, so it stays last.
const CHECKS: [Check; 12] = [
  Check { name: "boot syscall from a thread", run: boot_from_thread },
  Check { name: "unknown kernel syscall number", run: unknown_kernel_number },
  Check { name: "unknown SVC immediate", run: unknown_immediate },
  Check { name: "reserved syscall number 0", run: reserved_number },
  Check { name: "unknown user syscall number", run: unknown_user_number },
  Check { name: "spawn: trampoline without the Thumb bit", run: spawn_without_thumb_bit },
  Check { name: "spawn: trampoline in SRAM", run: spawn_from_sram },
  Check { name: "spawn: trampoline in the vector table", run: spawn_from_vector_table },
  Check { name: "spawn: null trampoline", run: spawn_null },
  Check { name: "spawn_with: the thread gets its argument", run: argument_arrives },
  Check { name: "spawn_with: the thread sees the tid spawn returned", run: tid_matches },
  Check { name: "spawn with every free slot taken", run: slots_full },
];

static ECHO_ARG: AtomicUsize = AtomicUsize::new(UNSET);
static ECHO_TID: AtomicUsize = AtomicUsize::new(UNSET);
static RAM_WORD: AtomicUsize = AtomicUsize::new(0x4770_4770);

#[hal::entry]
fn main() -> ! {
  boot_with_initial_thread(coordinator, true);
}

// ---- refused calls ----

fn syscall0_imm<const IMM: u8>(mut id_or_return: usize) -> usize {
  // SAFETY: the kernel refuses every call made through here and only writes r0 back.
  unsafe {
    asm!(
      "svc #{imm}",
      imm = const IMM,
      inlateout("r0") id_or_return,
      options(nostack)
    );
  }
  id_or_return
}

fn boot_from_thread() -> Outcome {
  Outcome {
    expected: Err(Error::NotPermitted),
    got: decode_with_result(syscall0_imm::<KERNEL_SVC_IMMEDIATE>(KERNEL_BOOT)),
  }
}

fn unknown_kernel_number() -> Outcome {
  Outcome {
    expected: Err(Error::UnknownSyscall),
    got: decode_with_result(syscall0_imm::<KERNEL_SVC_IMMEDIATE>(KERNEL_BOOT + 1)),
  }
}

fn unknown_immediate() -> Outcome {
  Outcome {
    expected: Err(Error::UnknownSyscall),
    got: decode_with_result(syscall0_imm::<7>(numbers::GET_TID)),
  }
}

fn reserved_number() -> Outcome {
  Outcome {
    expected: Err(Error::UnknownSyscall),
    got: decode_with_result(syscall0(0)),
  }
}

fn unknown_user_number() -> Outcome {
  Outcome {
    expected: Err(Error::UnknownSyscall),
    got: decode_with_result(syscall0(99)),
  }
}

extern "C" fn never_started(_: usize) -> ! {
  exit_thread()
}

fn spawn_at(trampoline: usize) -> Result<usize, Error> {
  spawn_start(ThreadStart { trampoline, r0: 0, r1: 0 })
}

fn spawn_without_thumb_bit() -> Outcome {
  let target = (never_started as extern "C" fn(usize) -> ! as usize) & !1;
  Outcome { expected: Err(Error::InvalidArgs), got: spawn_at(target) }
}

fn spawn_from_sram() -> Outcome {
  let target = (&RAM_WORD as *const AtomicUsize as usize) | 1;
  Outcome { expected: Err(Error::InvalidArgs), got: spawn_at(target) }
}

fn spawn_from_vector_table() -> Outcome {
  Outcome { expected: Err(Error::InvalidArgs), got: spawn_at(0x1000_0000 | 1) }
}

fn spawn_null() -> Outcome {
  Outcome { expected: Err(Error::InvalidArgs), got: spawn_at(1) }
}

// ---- passed along ----

fn echo(arg: usize) {
  ECHO_ARG.store(arg, Ordering::Release);
  ECHO_TID.store(get_tid().unwrap_or(UNSET), Ordering::Release);
}

fn spawn_echo() -> Result<usize, Error> {
  ECHO_ARG.store(UNSET, Ordering::Release);
  ECHO_TID.store(UNSET, Ordering::Release);
  let spawned = spawn_with(echo, ARG);
  sleep_ms(SETTLE_MS).expect("failed to sleep");
  spawned
}

fn argument_arrives() -> Outcome {
  let spawned = spawn_echo();
  Outcome {
    expected: Ok(ARG),
    got: spawned.map(|_| ECHO_ARG.load(Ordering::Acquire)),
  }
}

fn tid_matches() -> Outcome {
  let spawned = spawn_echo();
  Outcome {
    expected: Ok(*spawned.as_ref().unwrap_or(&UNSET)),
    got: spawned.map(|_| ECHO_TID.load(Ordering::Acquire)),
  }
}

fn park() {
  let _ = sleep_ms(PARK_MS);
}

fn slots_full() -> Outcome {
  let mut filled = 0;
  for _ in 0..FREE_SLOTS {
    if spawn(park).is_err() {
      break;
    }
    filled += 1;
  }
  let outcome = if filled < FREE_SLOTS {
    Outcome { expected: Ok(FREE_SLOTS), got: Ok(filled) }
  } else {
    Outcome { expected: Err(Error::NoFreeSlots), got: spawn(park) }
  };
  sleep_ms(PARK_MS + SETTLE_MS).expect("failed to sleep");
  outcome
}

// ---- the coordinator ----

struct Shown(Result<usize, Error>);

impl defmt::Format for Shown {
  fn format(&self, f: defmt::Formatter) {
    match self.0 {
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

/// The only thread that logs. It sleeps after every check before logging, so
/// a thread that a broken check let through has faulted or exited by then.
fn coordinator() {
  let total = CHECKS.len();
  let mut failed = 0;

  for (index, check) in CHECKS.iter().enumerate() {
    let outcome = (check.run)();
    sleep_ms(SETTLE_MS).expect("failed to sleep");

    if outcome.expected == outcome.got {
      defmt::info!("syscalls: [{}/{}] ok: {=str}", index, total - 1, check.name);
    } else {
      failed += 1;
      defmt::error!(
        "syscalls: [{}/{}] FAILED: {=str}: expected {}, got {}",
        index, total - 1, check.name, Shown(outcome.expected), Shown(outcome.got)
      );
    }
  }

  if failed == 0 {
    defmt::info!("syscalls: PASS, {} checks", total);
  } else {
    defmt::error!("syscalls: FAILED, {} of {} checks", failed, total);
  }
}
