#![no_std]

pub(crate) mod arch;
pub mod scheduler;
mod syscall;
pub mod thread;

use crate::thread::ThreadFn;
use cortex_m::peripheral::scb::SystemHandler;

pub(crate) const SYSTICK_FREQ_MS: u32 = 10; // 10 ms ticks


pub fn boot(
    first_thread: ThreadFn,
    clock_freq: u32,
    mut scb: cortex_m::peripheral::SCB,
    syst: cortex_m::peripheral::SYST,
    mpu: cortex_m::peripheral::MPU,
) -> ! {
    cortex_m::interrupt::disable();

    // set up MSPLIM to the kernel stack limit
    crate::arch::memory::setup_msplim(&scb);

    // max possible priority bit (== lowest priority) for both SysTick and PendSV to allow higher prio interrupts to preempt/finish first
    unsafe {
        scb.set_priority(SystemHandler::PendSV, 0xFF);
        scb.set_priority(SystemHandler::SysTick, 0xFF);
    }

    crate::arch::tick::setup_systick(clock_freq, syst);
    scheduler::init_scheduler(first_thread);

    arch::fault::enable_faults();

    unsafe {
        crate::arch::memory::mpu_init_static();

        cortex_m::interrupt::enable();
    }

    muos_abi::syscall::scheduler_boot();
    unreachable!("kernel still in boot after scheduler_boot");
}
