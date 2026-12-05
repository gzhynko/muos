#![no_std]
#![no_main]

use core::hint::black_box;
use core::sync::atomic::{AtomicU32, Ordering};

use rp235x_hal::{self as hal};
use muos_main::boot_with_initial_thread;

const WORKERS: usize = 2; // = 4 slots - idle - coordinator
const SEEDS: [u32; WORKERS] = [0x1234_5678, 0x9ABC_DEF0];
#[allow(long_running_const_eval)]
const EXPECTED: [u32; WORKERS] = [compute(SEEDS[0]), compute(SEEDS[1])];

static RESULTS: [AtomicU32; WORKERS] = [const { AtomicU32::new(0) }; WORKERS];

#[hal::entry]
fn main() -> ! {
    boot_with_initial_thread(coordinator);
}

/// xorshift32; iterated long enough for a worker to be preempted midway
#[inline(never)]
const fn compute_one(mut x: u32) -> u32 {
    x ^= x << 13;
    x ^= x >> 17;
    x ^= x << 5;
    x
}

const fn compute(mut x: u32) -> u32 {
    let mut i = 0;
    while i < 800_000 {
        x = compute_one(x);
        i += 1;
    }
    x
}

fn worker<const ID: usize>() {
    // black_box keeps compiler from working out the result at build time
    let result = compute(black_box(SEEDS[ID]));
    RESULTS[ID].store(result, Ordering::Release);
}

fn coordinator() {
    defmt::info!("stress: start");

    let mut round: u32 = 0;

    loop {
        for result in &RESULTS {
            result.store(0, Ordering::Relaxed);
        }

        muos_abi::syscall::spawn(worker::<0>).expect("failed to spawn worker 0");
        muos_abi::syscall::spawn(worker::<1>).expect("failed to spawn worker 1");

        while RESULTS.iter().any(|r| r.load(Ordering::Acquire) == 0) {
            muos_abi::syscall::sleep_ms(10).expect("failed to sleep");
        }

        // workers store their result just before exiting. give them time to exit,
        // because spawning panics when there is no free slot.
        // todo: join() instead to avoid the wait
        muos_abi::syscall::sleep_ms(20).expect("failed to sleep");

        round = round.wrapping_add(1);

        for id in 0..WORKERS {
            let got = RESULTS[id].load(Ordering::Relaxed);

            if got != EXPECTED[id] {
                defmt::error!(
                    "stress: FAILED in round {}, worker {}: got {:#x}, expected {:#x}",
                    round,
                    id,
                    got,
                    EXPECTED[id]
                );
                return;
            }
        }

        if round % 100 == 0 {
            defmt::info!("stress: {} rounds ok", round);
        }
    }
}
