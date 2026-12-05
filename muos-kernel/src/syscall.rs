use core::sync::atomic::Ordering;
use muos_abi::syscall::{Error, ThreadStart};
use crate::{scheduler};
use crate::thread::{ExitReason};

pub(crate) const KERNEL_SVC_IMMEDIATE: u8 = 1;

pub(crate) const SYSCALL_KERNEL_SCHEDULER_BOOT: usize = 200;

#[unsafe(no_mangle)]
pub unsafe extern "C" fn syscall_dispatcher(
    lr: usize,
    frame_ptr: usize,
) {
    // SAFETY: called only from SVCall; frame_ptr points to the valid mutable exception stack frame
    let frame = unsafe { &mut *(frame_ptr as *mut crate::arch::switch::ExceptionFrame) };
    let (id, a1, a2, a3, return_pc) = (
        frame.r0 as usize,
        frame.r1 as usize,
        frame.r2 as usize,
        frame.r3 as usize,
        frame.pc as usize,
    );
    
    let svc_instr_addr = (return_pc & !1) - 2;
    let svc_imm: u8 = unsafe { *(svc_instr_addr as *const u8) };

    let result: Result<usize, Error> = match svc_imm {
        KERNEL_SVC_IMMEDIATE => match id {
            SYSCALL_KERNEL_SCHEDULER_BOOT => Err(boot_handler(lr)),
            _ => Err(Error::UnknownSyscall),
        },
        muos_abi::syscall::USER_SVC_IMMEDIATE => match id {
            muos_abi::numbers::YIELD_NOW => yield_handler(),
            muos_abi::numbers::SLEEP_MS => sleep_ms_handler(a1),
            muos_abi::numbers::SPAWN_THREAD => spawn_thread_handler(a1, a2, a3),
            muos_abi::numbers::EXIT_THREAD => exit_handler(),
            muos_abi::numbers::GET_TID => get_tid_handler(),
            _ => Err(Error::UnknownSyscall),
        },
        _ => Err(Error::UnknownSyscall),
    };

    let encoded = result.unwrap_or_else(|e| (e as usize).wrapping_neg());
    frame.r0 = encoded as u32;
}

fn boot_handler(lr: usize) -> Error {
    defmt::trace!("boot handler");
    let exc_return = crate::arch::exception::ExcReturn(lr as u32);
    if exc_return.uses_psp() || scheduler::SCHEDULER_BOOTED.load(Ordering::Acquire) { // uses PSP == called from user mode
        return Error::NotPermitted;
    }

    // flag as booted
    scheduler::SCHEDULER_BOOTED.store(true, Ordering::Release);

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

fn spawn_thread_handler(trampoline: usize, r0: usize, r1: usize) -> Result<usize, Error> {
    // validate trampoline's addr and the Thumb bit
    let stext = (&raw const crate::arch::memory::__stext) as usize;
    let etext = (&raw const crate::arch::memory::__etext) as usize;
    // TODO: only works for a single-image setup, so switch to checking against the program's code region when programs are in
    let within_text = (trampoline & !1) >= stext && (trampoline & !1) < etext;
    let thumb_set = trampoline & 1 == 1;
    if !within_text || !thumb_set {
        return Err(Error::InvalidArgs);
    }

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
