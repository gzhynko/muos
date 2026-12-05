//! Thread fault test: one thread at a time does something forbidden, and the
//! kernel is expected to kill that thread and keep everything else running.
//!
//! Run with `cargo run --release --bin faults`.
//!
//! What a pass means, per scenario:
//!   1. the victim reached its faulting instruction,
//!   2. it never ran past it,
//!   3. its slot was freed, and new threads still start, compute correctly and exit.
//!
//! What this test cannot check from inside a thread: that the kernel's fault
//! report names the right cause. Compare the kernel's log line against the
//! "expect:" text printed before each scenario.
//!
//! Until the fault handlers kill the thread and return, the first scenario
//! ends the run (the handler loops, so nothing else gets to run). Use `ONLY`
//! to work on one scenario at a time.

#![no_std]
#![no_main]

use core::arch::asm;
use core::hint::black_box;
use core::sync::atomic::{AtomicU32, AtomicUsize, Ordering};

use muos_abi::syscall::{sleep_ms, spawn_thread};
use muos_kernel::thread::ThreadFn;
use muos_main::boot_with_initial_thread;
use rp235x_hal as hal;

/// `Some(n)` runs only scenario `n` (index into `SCENARIOS`); `None` runs all.
const ONLY: Option<usize> = None;

/// How long the victim gets to reach its fault and be dealt with.
const SETTLE_MS: u32 = 100;
/// How long the canaries get to finish.
const CANARY_TIMEOUT_MS: u32 = 1000;
/// Free thread slots while the coordinator runs: 4 slots - idle - coordinator.
/// Must match the kernel's MAX_THREADS.
const FREE_SLOTS: u32 = 2;

struct Scenario {
  name: &'static str,
  /// What the kernel's fault report should say.
  expect: &'static str,
  trigger: fn(),
}

const SCENARIOS: [Scenario; 7] = [
  Scenario {
    name: "undefined instruction",
    expect: "UsageFault, UNDEFINSTR",
    trigger: undefined_instruction,
  },
  Scenario {
    name: "write to flash",
    expect: "MemManage, DACCVIOL, address 0x10000000",
    trigger: write_to_flash,
  },
  Scenario {
    name: "read a peripheral (no MPU region)",
    expect: "MemManage, DACCVIOL, address 0x40000000",
    trigger: read_unmapped,
  },
  Scenario {
    name: "read a system control register",
    expect: "BusFault, PRECISERR, address 0xE000ED00",
    trigger: read_system_control,
  },
  Scenario {
    name: "jump without the Thumb bit",
    expect: "UsageFault, INVSTATE",
    trigger: jump_without_thumb_bit,
  },
  Scenario {
    name: "execute code on the stack",
    expect: "MemManage, IACCVIOL",
    trigger: execute_from_stack,
  },
  Scenario {
    name: "stack overflow",
    expect: "UsageFault, STKOF (PSPLIM); MemManage if the MPU catches it first",
    trigger: stack_overflow,
  },
];

// ---- shared state ----
// Threads take no argument yet, so the coordinator passes the scenario index
// and collects results through these.

const STAGE_NOT_STARTED: u32 = 0;
const STAGE_ENTERED: u32 = 1;
const STAGE_SURVIVED: u32 = 2;

static CURRENT: AtomicUsize = AtomicUsize::new(0);
static STAGE: AtomicU32 = AtomicU32::new(STAGE_NOT_STARTED);

static CANARY_EXPECTED: AtomicU32 = AtomicU32::new(0);
static CANARY_OK: AtomicU32 = AtomicU32::new(0);
static CANARY_BAD: AtomicU32 = AtomicU32::new(0);

#[hal::entry]
fn main() -> ! {
  boot_with_initial_thread(coordinator as ThreadFn);
}

// ---- the victim ----

fn victim() {
  let scenario = &SCENARIOS[CURRENT.load(Ordering::Acquire)];
  STAGE.store(STAGE_ENTERED, Ordering::Release);
  (scenario.trigger)();
  // Only reached if the fault did not happen, or the thread was resumed after it.
  STAGE.store(STAGE_SURVIVED, Ordering::Release);
}

fn undefined_instruction() {
  // SAFETY: faulting is the point; the kernel is expected to kill this thread.
  unsafe { asm!("udf #0") }
}

fn write_to_flash() {
  // Start of the XIP flash window: read-only for everyone in MPU region 0.
  let flash = 0x1000_0000 as *mut u32;
  // SAFETY: as above.
  unsafe { flash.write_volatile(0xDEAD_BEEF) }
}

fn read_unmapped() {
  // Peripheral space: no MPU region covers it, so threads have no access.
  let peripheral = 0x4000_0000 as *const u32;
  // SAFETY: as above.
  black_box(unsafe { peripheral.read_volatile() });
}

fn read_system_control() {
  // SCB CPUID. The system control space is privileged-only whatever the MPU
  // says, and the CPU reports the violation as a bus fault.
  let cpuid = 0xE000_ED00 as *const u32;
  // SAFETY: as above.
  black_box(unsafe { cpuid.read_volatile() });
}

#[inline(never)]
fn landing() {}

fn jump_without_thumb_bit() {
  // A real function's address with bit 0 cleared: `bx` then leaves Thumb
  // state, which this CPU does not have.
  let target = (landing as fn() as usize) & !1;
  // SAFETY: as above.
  unsafe { asm!("bx {target}", target = in(reg) target, options(noreturn)) }
}

fn execute_from_stack() {
  // Two `bx lr` instructions. If the stack were executable this would simply
  // return, and the test would report that the victim survived.
  let code: [u16; 2] = black_box([0x4770, 0x4770]);
  let entry = (code.as_ptr() as usize) | 1;
  // SAFETY: as above.
  let run: extern "C" fn() = unsafe { core::mem::transmute(entry) };
  run();
  black_box(&code);
}

fn stack_overflow() {
  black_box(recurse(0));
}

/// Recursion the compiler cannot turn into a loop: each level keeps a local
/// alive across the call and uses the result afterwards.
#[inline(never)]
fn recurse(depth: u32) -> u32 {
  let pad = black_box([depth; 16]);
  if black_box(depth) == u32::MAX {
    return 0;
  }
  recurse(depth + 1).wrapping_add(pad[(depth % 16) as usize])
}

// ---- the canaries ----

/// A short computation with a known answer, done by a fresh thread.
fn canary() {
  if checksum(black_box(0x1234_5678)) == CANARY_EXPECTED.load(Ordering::Acquire) {
    CANARY_OK.fetch_add(1, Ordering::AcqRel);
  } else {
    CANARY_BAD.fetch_add(1, Ordering::AcqRel);
  }
}

#[inline(never)]
fn checksum(mut x: u32) -> u32 {
  for _ in 0..50_000 {
    x ^= x << 13;
    x ^= x >> 17;
    x ^= x << 5;
  }
  x
}

// ---- the coordinator ----

/// The only thread that logs. It never logs between spawning a thread and
/// going to sleep, so the kernel's fault report cannot land in the middle of
/// one of its log calls.
fn coordinator() {
  CANARY_EXPECTED.store(checksum(black_box(0x1234_5678)), Ordering::Release);

  let total = SCENARIOS.len();
  let mut run = 0;
  for (index, scenario) in SCENARIOS.iter().enumerate() {
    if ONLY.is_some_and(|only| only != index) {
      continue;
    }
    run += 1;

    defmt::info!("faults: [{}/{}] {=str}", index, total - 1, scenario.name);
    defmt::info!("faults:   expect: {=str}", scenario.expect);

    if !run_scenario(index) {
      defmt::error!("faults: FAILED in scenario {} ({=str})", index, scenario.name);
      return;
    }
    defmt::info!("faults:   ok");
  }

  defmt::info!("faults: PASS, {} scenario(s); now check each report against its 'expect' line", run);
}

fn run_scenario(index: usize) -> bool {
  // 1. Let the victim run into its fault.
  CURRENT.store(index, Ordering::Release);
  STAGE.store(STAGE_NOT_STARTED, Ordering::Release);
  spawn_thread(victim);
  sleep_ms(SETTLE_MS);

  match STAGE.load(Ordering::Acquire) {
    STAGE_ENTERED => {}
    STAGE_NOT_STARTED => {
      defmt::error!("faults:   the victim never ran");
      return false;
    }
    _ => {
      defmt::error!("faults:   the victim ran past its fault: no fault was raised, or the thread was resumed");
      return false;
    }
  }

  // 2. Fill every free slot with a canary. That only works if the victim's
  //    slot was freed, and it shows that new threads still run correctly.
  //    todo: once spawn returns an error and join exists, use those instead.
  defmt::info!("faults:   victim stopped; starting canaries (a 'No available thread slot' panic here means the victim was not removed)");
  CANARY_OK.store(0, Ordering::Release);
  CANARY_BAD.store(0, Ordering::Release);
  for _ in 0..FREE_SLOTS {
    spawn_thread(canary);
  }

  let mut waited = 0;
  while CANARY_OK.load(Ordering::Acquire) + CANARY_BAD.load(Ordering::Acquire) < FREE_SLOTS {
    if waited >= CANARY_TIMEOUT_MS {
      defmt::error!(
        "faults:   canaries did not finish: {} ok, {} wrong, of {}",
        CANARY_OK.load(Ordering::Acquire), CANARY_BAD.load(Ordering::Acquire), FREE_SLOTS
      );
      return false;
    }
    sleep_ms(10);
    waited += 10;
  }
  // The canaries count themselves just before exiting; give them time to
  // exit so the next scenario finds the slots free.
  sleep_ms(20);

  let bad = CANARY_BAD.load(Ordering::Acquire);
  if bad != 0 {
    defmt::error!("faults:   {} canary result(s) wrong after the fault", bad);
    return false;
  }
  true
}
