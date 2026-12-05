#![no_std]

pub(crate) mod arch;
pub mod scheduler;
mod syscall;
pub mod thread;
mod config;

use core::arch::asm;
use cortex_m::peripheral::scb::SystemHandler;

pub fn boot(
    first_thread: fn(),
    first_thread_privileged: bool,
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
    
    let first_thread = muos_abi::syscall::ThreadStart::new(first_thread);
    scheduler::init_scheduler(first_thread, first_thread_privileged);

    arch::fault::enable_faults();

    unsafe {
        crate::arch::memory::mpu_init_static();

        cortex_m::interrupt::enable();
    }

    syscall0_imm(syscall::SYSCALL_KERNEL_SCHEDULER_BOOT);
    unreachable!("kernel still in boot after scheduler_boot");
}

#[inline(always)]
fn syscall0_imm(mut id_or_return: usize) -> usize {
    unsafe {
        asm!(
        "svc #{imm}",
        imm = const syscall::KERNEL_SVC_IMMEDIATE,
        inlateout("r0") id_or_return,
        options(nostack)
        );
        id_or_return
    }
}
