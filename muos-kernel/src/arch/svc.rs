use crate::syscall::syscall_dispatcher;
use core::arch::naked_asm;

/// Naked SVC entrypoint.  Reads the mailbox and jumps to `syscall_dispatcher`.
#[unsafe(naked)]
#[unsafe(no_mangle)]
pub unsafe extern "C" fn SVCall() -> ! {
    naked_asm!(
    "mov r0, LR", // save LR to R0 (first arg)
    "tst LR, #4", // test bit 2 of EXC_RETURN (in LR)
    "ite eq", // if-then-else (checks Z = 1, where Z is set by tst above)
    "mrseq r1, MSP", // bit 2 == 0: main stack pointer (MSP) used => save it to R1 (second arg)
    "mrsne r1, PSP", // bit 2 == 1: process stack pointer (PSP) used => ditto

    "b {disp}",
    disp = sym syscall_dispatcher,
    )
}
