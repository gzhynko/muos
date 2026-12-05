use muos_abi::syscall::{Error, ThreadStart};
use crate::{scheduler};
use crate::thread::{ExitReason};

#[unsafe(no_mangle)]
pub unsafe extern "C" fn syscall_dispatcher(
    lr: usize,
    frame_ptr: usize,
) {
    // SAFETY: frame_ptr points to the valid mutable exception stack frame
    let [id, a1, a2, a3] = unsafe { *(frame_ptr as *const [usize; 4]) };

    let result = match id {
        muos_abi::numbers::SCHEDULER_BOOT => boot_handler(),
        muos_abi::numbers::YIELD_NOW => yield_handler(),
        muos_abi::numbers::SLEEP_MS => sleep_ms_handler(a1),
        muos_abi::numbers::SPAWN_THREAD => spawn_thread_handler(a1, a2, a3),
        muos_abi::numbers::EXIT_THREAD => exit_handler(),
        muos_abi::numbers::GET_TID => get_tid_handler(),
        _ => Err(Error::UnknownSyscall),
    };

    let encoded = result.unwrap_or_else(|e| (e as usize).wrapping_neg());
    // SAFETY: frame_ptr points to the valid mutable exception stack frame
    unsafe {
        (frame_ptr as *mut usize).write_volatile(encoded);
    }
}

fn boot_handler() -> ! {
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

fn yield_handler() -> Result<usize, Error> {
    defmt::trace!("yield handler");
    cortex_m::peripheral::SCB::set_pendsv();
    Ok(0)
}

fn sleep_ms_handler(ms: usize) -> Result<usize, Error> {
    defmt::trace!("sleep_ms handler: {}", ms);
    scheduler::with_scheduler(|sched| sched.syscall_sleep_ms(ms));
    cortex_m::peripheral::SCB::set_pendsv();
    Ok(0)
}

unsafe fn spawn_thread_handler(trampoline: usize, r0: usize, r1: usize) -> Result<usize, Error> {
    // SAFETY: ThreadFn is used as the function's address; address is usize (32 bit on cortex-m33)
    let thread_start = ThreadStart {trampoline, r0, r1};
    scheduler::spawn_thread(thread_start)
}

fn exit_handler() -> Result<usize, Error> {
    defmt::trace!("exit handler");
    scheduler::with_scheduler(|sched| sched.exit_current_thread(ExitReason::Syscall));
    cortex_m::peripheral::SCB::set_pendsv();
    Ok(0)
}

fn get_tid_handler() -> Result<usize, Error> {
    defmt::trace!("get tid handler");
    Ok(scheduler::with_scheduler(|sched| sched.get_current_tid()))
}
