use crate::syscall::syscall_dispatcher;
use core::arch::naked_asm;

/// Naked SVC entrypoint.  Reads the mailbox and jumps to `syscall_dispatcher`.
#[unsafe(naked)]
#[unsafe(no_mangle)]
pub unsafe extern "C" fn SVCall() -> ! {
    naked_asm!(
    // tail‑call into dispatcher(id,r1,r2,r3)
    "b {disp}",
    disp = sym syscall_dispatcher,
    )
}
