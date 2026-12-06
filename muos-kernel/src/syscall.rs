use core::sync::atomic::Ordering;
use muos_abi::error::Error;
use muos_abi::syscall::{ThreadStart};
use crate::{scheduler, user_slice};
use crate::thread::{ExitReason};

pub(crate) const KERNEL_SVC_IMMEDIATE: u8 = 1;

pub(crate) const SYSCALL_KERNEL_SCHEDULER_BOOT: usize = 200;

#[unsafe(no_mangle)]
pub(crate) unsafe extern "C" fn syscall_dispatcher(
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
            _ => Err(Error::NOT_IMPLEMENTED),
        },
        muos_abi::syscall::USER_SVC_IMMEDIATE => match id {
            muos_abi::numbers::YIELD_NOW => yield_handler(),
            muos_abi::numbers::SLEEP_MS => sleep_ms_handler(a1),
            muos_abi::numbers::SPAWN_THREAD => spawn_thread_handler(a1, a2, a3),
            muos_abi::numbers::SPAWN_THREAD_PRIVILEGED => {
                let control_value = cortex_m::register::control::read().bits();
                let caller_privileged = crate::arch::control::is_privileged(control_value);
                spawn_thread_privileged_handler(caller_privileged, a1, a2, a3)
            },
            muos_abi::numbers::EXIT_THREAD => exit_handler(),
            muos_abi::numbers::GET_TID => get_tid_handler(),
            muos_abi::numbers::DEBUG_WRITE => debug_write_handler(a1, a2),
            _ => Err(Error::NOT_IMPLEMENTED),
        },
        _ => Err(Error::NOT_IMPLEMENTED),
    };

    let encoded = muos_abi::error::encode_result(result);
    frame.r0 = encoded as u32;
}

fn boot_handler(lr: usize) -> Error {
    let exc_return = crate::arch::exception::ExcReturn(lr as u32);
    if exc_return.uses_psp() || scheduler::SCHEDULER_BOOTED.load(Ordering::Acquire) { // uses PSP == called from user mode
        return Error::NOT_PERMITTED;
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
    cortex_m::peripheral::SCB::set_pendsv();
    Ok(0)
}

fn sleep_ms_handler(ms: usize) -> Result<usize, Error> {
    scheduler::with_scheduler(|sched| sched.syscall_sleep_ms(ms));
    cortex_m::peripheral::SCB::set_pendsv();
    Ok(0)
}

fn spawn_validate(trampoline: usize) -> Result<(), Error> {
    // validate trampoline's addr and the Thumb bit
    let stext = (&raw const crate::arch::memory::__stext) as usize;
    let etext = (&raw const crate::arch::memory::__etext) as usize;
    // TODO: only works for a single-image setup, so switch to checking against the program's code region when programs are in
    let within_text = (trampoline & !1) >= stext && (trampoline & !1) < etext;
    let thumb_set = trampoline & 1 == 1;

    if !within_text || !thumb_set {
        Err(Error::INVALID_ARGUMENTS)
    } else {
        Ok(())
    }
}

fn spawn_thread_handler(trampoline: usize, r0: usize, r1: usize) -> Result<usize, Error> {
    spawn_validate(trampoline)?;

    let thread_start = ThreadStart {trampoline, r0, r1};
    scheduler::spawn_thread(thread_start, false)
}

fn spawn_thread_privileged_handler(caller_privileged: bool, trampoline: usize, r0: usize, r1: usize) -> Result<usize, Error> {
    if !caller_privileged {
        // make sure our records are accurate
        scheduler::with_scheduler(|sched| sched.make_current_unprivileged());
        return Err(Error::NOT_PERMITTED);
    }

    spawn_validate(trampoline)?;

    let thread_start = ThreadStart {trampoline, r0, r1};
    scheduler::spawn_thread(thread_start, true)
}

fn exit_handler() -> Result<usize, Error> {
    scheduler::with_scheduler(|sched| sched.exit_current_thread(ExitReason::Syscall));
    cortex_m::peripheral::SCB::set_pendsv();
    Ok(0)
}

fn get_tid_handler() -> Result<usize, Error> {
    Ok(scheduler::with_scheduler(|sched| sched.get_current_tid()))
}

fn debug_write_handler(addr: usize, len: usize) -> Result<usize, Error> {
    let clamped_len = len.min(crate::config::DEBUG_WRITE_PER_CALL_LIMIT);

    let user_buf = user_slice::UserSlice::<user_slice::Read>::new(addr, clamped_len)
        .ok_or(Error::BAD_ADDRESS)?;

    let mut scratch = [0u8; crate::config::DEBUG_WRITE_CHUNK_SIZE];
    let mut written = 0;

    for chunk in user_buf.chunks(crate::config::DEBUG_WRITE_CHUNK_SIZE) {
        let dst = &mut scratch[..chunk.len()];
        chunk.copy_to_kernel(0, dst);

        defmt::debug!("{=[u8]:a}", dst);
        written += dst.len();
    }

    Ok(written)
}
