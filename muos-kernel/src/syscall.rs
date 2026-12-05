use muos_abi::numbers::{EXIT_THREAD, SCHEDULER_BOOT, SLEEP_MS, SPAWN_THREAD, YIELD_NOW};
use crate::{scheduler};
use crate::thread::{ExitReason, ThreadFn};

#[unsafe(no_mangle)]
pub unsafe extern "C" fn syscall_dispatcher(
    id: usize,    // r0
    a1: usize,    // r1
    a2: usize,    // r2
    a3: usize,    // r3
) {
    //defmt::trace!("syscall dispatch: {:#x} {:#x} {:#x} {:#x}", id, a1, a2, a3);
    match id {
        SCHEDULER_BOOT => boot_handler(a1, a2, a3),
        YIELD_NOW => yield_handler(a1, a2, a3),
        SLEEP_MS => sleep_ms_handler(a1, a2, a3),
        SPAWN_THREAD => spawn_thread_handler(a1, a2, a3),
        EXIT_THREAD => exit_handler(a1, a2, a3),
        _ => panic!("syscall_dispatcher: no handler registered for id {}", id),
    }
}

extern "C" fn boot_handler(_: usize, _: usize, _: usize) {
    defmt::trace!("boot handler");
    let (psp, ctrl, eret, stack_base, stack_size) =
        scheduler::with_scheduler(|s| {
            let (psp, ctrl, eret) = s.get_initial_thread_registers();
            let (stack_base, stack_size) = s.get_current_thread_stack();

            (psp, ctrl, eret, stack_base, stack_size)
        });

    crate::arch::tick::kickstart_systick();

    unsafe {
        crate::arch::memory::protect_for_thread(stack_base, stack_size);
        crate::arch::switch::do_setup(psp, ctrl, eret, (&crate::arch::memory::_stack_start as *const u32) as u32)
    }
}

extern "C" fn yield_handler(_: usize, _: usize, _: usize) {
    defmt::trace!("yield handler");
    cortex_m::peripheral::SCB::set_pendsv();
}

extern "C" fn sleep_ms_handler(ms: usize, _: usize, _: usize) {
    defmt::trace!("sleep_ms handler: {}", ms);
    scheduler::with_scheduler(|sched| sched.syscall_sleep_ms(ms));
    cortex_m::peripheral::SCB::set_pendsv();
}

unsafe extern "C" fn spawn_thread_handler(fn_ptr: usize, _: usize, _: usize) {
    // SAFETY: ThreadFn is used as the function's address; address is usize (32 bit on cortex-m33)
    let thread_fn = unsafe { core::mem::transmute::<usize, ThreadFn>(fn_ptr) };
    scheduler::spawn_thread(thread_fn);
}

extern "C" fn exit_handler(_: usize, _: usize, _: usize) {
    defmt::trace!("exit handler");
    scheduler::with_scheduler(|sched| sched.exit_current_thread(ExitReason::Syscall));
    cortex_m::peripheral::SCB::set_pendsv();
}
