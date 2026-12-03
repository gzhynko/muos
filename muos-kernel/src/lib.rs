#![no_std]

pub mod thread;
pub mod scheduler;
mod syscall;
pub(crate) mod arch;

use cortex_m::peripheral::scb::SystemHandler;
use crate::arch::mpu::{mpu_init_static, mpu_program_thread};
use crate::arch::tick::init_systick;
use crate::thread::ThreadFn;

pub(crate) const SYSTICK_FREQ_MS: u32 = 10; // 10 ms ticks

pub fn boot(clock_freq: u32, core_periph: &mut cortex_m::peripheral::Peripherals, first_thread: ThreadFn) {
    unsafe {
        core_periph.SCB.set_priority(SystemHandler::PendSV, 0xFF);
    }

    init_systick(clock_freq, core_periph);
    scheduler::init_scheduler(first_thread);

    unsafe {
        mpu_init_static();

        cortex_m::interrupt::enable();
        muos_abi::scheduler_boot();
    }
}


