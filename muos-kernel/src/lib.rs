#![no_std]

pub(crate) mod arch;
pub(crate) mod scheduler;
pub(crate) mod syscall;
pub(crate) mod thread;
pub(crate) mod config;
pub(crate) mod user_slice;

use core::arch::asm;
use cortex_m::peripheral::scb::SystemHandler;

pub fn boot(
    first_thread: fn(),
    first_thread_privileged: bool,
    clock_freq: u32,
    mut scb: cortex_m::peripheral::SCB,
    syst: cortex_m::peripheral::SYST,
    #[allow(unused)] mpu: cortex_m::peripheral::MPU, // consume the mpu instance even if not used here
    mut fpu: cortex_m::peripheral::FPU,
) -> ! {
    cortex_m::interrupt::disable();

    // set up MSPLIM to the kernel stack limit
    crate::arch::memory::setup_msplim(&scb);

    // max possible priority bit (== lowest priority) for both SysTick and PendSV to allow higher prio interrupts to preempt/finish first
    unsafe {
        scb.set_priority(SystemHandler::PendSV, 0xFF);
        scb.set_priority(SystemHandler::SysTick, 0xFF);
    }

    enable_fpu(&mut scb, &mut fpu);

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

const FPCCR_ASPEN_MASK: u32 = 1 << 31;
const FPCCR_LSPEN_MASK: u32 = 1 << 30;

fn enable_fpu(scb: &mut cortex_m::peripheral::SCB, fpu: &mut cortex_m::peripheral::FPU) {
    // grant full access (0b11) to CP10 and CP11 in CPACR (bits [23:20])
    scb.enable_fpu();

    // configure FPCCR: enable automatic state preservation (ASPEN) and lazy stacking (LSPEN)
    // SAFETY: only writes the well-known ASPEN and LSPEN bits
    unsafe {
        fpu.fpccr.modify(|r| r | FPCCR_ASPEN_MASK | FPCCR_LSPEN_MASK);
    }

    // sync pipeline before any FPU instruction runs
    cortex_m::asm::dsb();
    cortex_m::asm::isb();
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
