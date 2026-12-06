//! Syscall boundary test: the kernel must refuse what a thread is not allowed
//! to ask for, and pass along what it is.
//!
//! Run with `cargo test --release --test syscalls`.
//!
//! Calls with an immediate other than the user one are made with a raw `svc`,
//! because the abi only issues `svc #USER_SVC_IMMEDIATE`.
//!
//! The debug_write checks run from the privileged coordinator on purpose: the
//! kernel checks buffers against what unprivileged code may touch, whoever
//! the caller is, so kernel memory must be refused even here.

#![no_std]
#![no_main]

use core::arch::asm;
use core::sync::atomic::{AtomicUsize, Ordering};

use muos_abi::numbers;
use muos_abi::error::{decode_with_result, Error};
use muos_abi::syscall::{
  debug_write, debug_write_all, exit_thread, get_tid, sleep_ms, spawn, spawn_start, spawn_with, syscall0, ThreadStart,
};
use muos_main::boot_with_initial_thread;
use muos_main::harness::{finish, Shown};
use rp235x_hal as hal;

/// Must match the kernel's KERNEL_SVC_IMMEDIATE and SYSCALL_KERNEL_SCHEDULER_BOOT.
const KERNEL_SVC_IMMEDIATE: u8 = 1;
const KERNEL_BOOT: usize = 200;

/// How long a spawned thread gets to run and exit.
const SETTLE_MS: u32 = 50;
/// How long the threads that fill every slot stay alive.
const PARK_MS: u32 = 100;
/// Free thread slots while the coordinator runs: 8 slots - idle - coordinator.
/// Must match the kernel's MAX_THREADS.
const FREE_SLOTS: usize = 6;

/// Must match the kernel's STACK_SIZE: thread stacks are this size, back to
/// back from `_muos_sstacks`.
const STACK_SIZE: usize = 4096;

/// Addresses no thread may read.
const KERNEL_STACK: usize = 0x2008_1000; // SRAM9
const PERIPHERAL: usize = 0x4000_0000;
const FLASH_BASE: usize = 0x1000_0000;
const FLASH_SIZE: usize = 2 * 1024 * 1024;

/// Stands in for any count from 1 to len - 1 in the short-write check, so a
/// failure shows the count the kernel really returned.
const SHORT_WRITE: usize = 1;

/// Longer than one debug_write call may take, so debug_write_all has to loop.
const LONG_LEN: usize = 1000;
static LONG_TEXT: [u8; LONG_LEN] = alphabet();

unsafe extern "C" {
  /// Start of the thread stacks; set in memory.x.
  static _muos_sstacks: u8;
}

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
const CHECKS: [Check; 24] = [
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
  Check { name: "debug_write: buffer on the caller's stack", run: write_from_stack },
  Check { name: "debug_write: string literal in flash", run: write_from_flash },
  Check { name: "debug_write: null pointer, length 0", run: write_null_empty },
  Check { name: "debug_write: kernel stack, length 0 (pointer not looked at)", run: write_kernel_stack_empty },
  Check { name: "debug_write: null pointer, length 4", run: write_null },
  Check { name: "debug_write: kernel stack (SRAM9)", run: write_kernel_stack },
  Check { name: "debug_write: peripheral", run: write_peripheral },
  Check { name: "debug_write: range wraps around the address space", run: write_wrapping },
  Check { name: "debug_write: own stack running into the next stack", run: write_past_own_stack },
  Check { name: "debug_write: shared RAM running into the stacks", run: write_into_stacks },
  Check { name: "debug_write: 2 MiB of flash is a short write (0x1 = any count below the length)", run: write_huge },
  Check { name: "debug_write_all: 1000 bytes, more than one call", run: write_all_long },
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
    expected: Err(Error::NOT_PERMITTED),
    got: decode_with_result(syscall0_imm::<KERNEL_SVC_IMMEDIATE>(KERNEL_BOOT)),
  }
}

fn unknown_kernel_number() -> Outcome {
  Outcome {
    expected: Err(Error::NOT_IMPLEMENTED),
    got: decode_with_result(syscall0_imm::<KERNEL_SVC_IMMEDIATE>(KERNEL_BOOT + 1)),
  }
}

fn unknown_immediate() -> Outcome {
  Outcome {
    expected: Err(Error::NOT_IMPLEMENTED),
    got: decode_with_result(syscall0_imm::<7>(numbers::GET_TID)),
  }
}

fn reserved_number() -> Outcome {
  Outcome {
    expected: Err(Error::NOT_IMPLEMENTED),
    got: decode_with_result(syscall0(0)),
  }
}

fn unknown_user_number() -> Outcome {
  Outcome {
    expected: Err(Error::NOT_IMPLEMENTED),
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
  Outcome { expected: Err(Error::INVALID_ARGUMENTS), got: spawn_at(target) }
}

fn spawn_from_sram() -> Outcome {
  let target = (&RAM_WORD as *const AtomicUsize as usize) | 1;
  Outcome { expected: Err(Error::INVALID_ARGUMENTS), got: spawn_at(target) }
}

fn spawn_from_vector_table() -> Outcome {
  Outcome { expected: Err(Error::INVALID_ARGUMENTS), got: spawn_at(0x1000_0000 | 1) }
}

fn spawn_null() -> Outcome {
  Outcome { expected: Err(Error::INVALID_ARGUMENTS), got: spawn_at(1) }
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

// ---- debug_write ----

const fn alphabet() -> [u8; LONG_LEN] {
  let mut text = [0u8; LONG_LEN];
  let mut i = 0;
  while i < LONG_LEN {
    text[i] = b'a' + (i % 26) as u8;
    i += 1;
  }
  text
}

fn sstacks() -> usize {
  &raw const _muos_sstacks as usize
}

fn write_from_stack() -> Outcome {
  let buf = core::hint::black_box(*b"debug_write from the stack");
  Outcome { expected: Ok(buf.len()), got: debug_write(buf.as_ptr() as usize, buf.len()) }
}

fn write_from_flash() -> Outcome {
  let text = "debug_write from flash";
  Outcome { expected: Ok(text.len()), got: debug_write(text.as_ptr() as usize, text.len()) }
}

fn write_null_empty() -> Outcome {
  Outcome { expected: Ok(0), got: debug_write(0, 0) }
}

fn write_kernel_stack_empty() -> Outcome {
  Outcome { expected: Ok(0), got: debug_write(KERNEL_STACK, 0) }
}

fn write_null() -> Outcome {
  Outcome { expected: Err(Error::BAD_ADDRESS), got: debug_write(0, 4) }
}

fn write_kernel_stack() -> Outcome {
  Outcome { expected: Err(Error::BAD_ADDRESS), got: debug_write(KERNEL_STACK, 16) }
}

fn write_peripheral() -> Outcome {
  Outcome { expected: Err(Error::BAD_ADDRESS), got: debug_write(PERIPHERAL, 4) }
}

fn write_wrapping() -> Outcome {
  Outcome { expected: Err(Error::BAD_ADDRESS), got: debug_write(0xFFFF_FFF0, 0x20) }
}

/// 16 bytes at the top of the coordinator's stack and 16 of the stack above
/// it, which belongs to another thread (or to nobody, for the last slot).
fn write_past_own_stack() -> Outcome {
  let local = core::hint::black_box(0u8);
  let here = &local as *const u8 as usize;
  let slot = (here - sstacks()) / STACK_SIZE;
  let top = sstacks() + (slot + 1) * STACK_SIZE;
  Outcome { expected: Err(Error::BAD_ADDRESS), got: debug_write(top - 16, 32) }
}

/// 16 bytes at the end of the RAM every thread may use and 16 of the first
/// thread stack.
fn write_into_stacks() -> Outcome {
  Outcome { expected: Err(Error::BAD_ADDRESS), got: debug_write(sstacks() - 16, 32) }
}

/// The kernel takes a bounded number of bytes per call, so this returns at
/// once with a count below the length. Without the bound it would log 2 MiB
/// with the scheduler stopped, and the run would time out.
fn write_huge() -> Outcome {
  let got = debug_write(FLASH_BASE, FLASH_SIZE);
  Outcome {
    expected: Ok(SHORT_WRITE),
    got: got.map(|n| if n > 0 && n < FLASH_SIZE { SHORT_WRITE } else { n }),
  }
}

fn write_all_long() -> Outcome {
  Outcome { expected: Ok(LONG_LEN), got: debug_write_all(&LONG_TEXT) }
}

// ---- slots ----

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
    Outcome { expected: Err(Error::TEMPORARILY_UNAVAILABLE), got: spawn(park) }
  };
  sleep_ms(PARK_MS + SETTLE_MS).expect("failed to sleep");
  outcome
}

// ---- the coordinator ----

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
  finish(failed == 0);
}
