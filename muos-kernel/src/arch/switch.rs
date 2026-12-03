use core::arch::naked_asm;
use crate::arch::mpu::mpu_program_thread;
use crate::thread::{ThreadContext, ThreadFn};

#[unsafe(naked)]
#[unsafe(no_mangle)]
pub unsafe extern "C" fn do_setup(
    psp:       u32,  // → r0
    control:   u32,  // → r1
    exc_return: u32, // → r2
) -> ! {
    naked_asm!(
    // 1) set up our process‑stack pointer
    "msr   PSP,  r0",

    // 2) switch CONTROL (privilege/stack)
    "msr   CONTROL, r1",
    "isb",

    // 3) prepare EXC_RETURN in LR
    "mov   lr,   r2",

    // 4) exception‑return into the new thread
    "bx    lr",
    )
}

pub(crate) fn build_thread(regs_start: u32, frame_start: u32, fn_addr: u32,) {
    unsafe {
        // clear callee-saved regs
        let mut ptr = regs_start as *mut u32;
        for _ in 0..8 {
            ptr.write(0);
            ptr = ptr.add(1);
        }

        // write initial exception frame
        let frame_ptr = frame_start as *mut u32;
        let frame = [
            fn_addr,            // R0: argument (thread entry fn)
            0,                  // R1
            0,                  // R2
            0,                  // R3
            0,                  // R12
            0xFFFFFFFD,         // LR (return to thread mode using PSP)
            (thread_trampoline as u32) | 1,  // PC (thread entry point)
            0x01000000,         // xPSR (Thumb mode)
        ];

        for (i, &w) in frame.iter().enumerate() {
            frame_ptr.add(i).write(w);
        }
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn thread_trampoline(f: ThreadFn) {
    //defmt::trace!("thread trampoline start");


    // call the user function
    f();

    // if it ever returns, trap into exit
    muos_abi::exit_thread();

    defmt::trace!("thread trampoline end");
}

pub unsafe extern "C" fn handle_pend_sv(
    prev_sp: u32, // r0
) -> u32 {
    defmt::trace!("handle_pend_sv");

    let (new_sp, new_stack_base, new_stack_size) = crate::scheduler::switch(prev_sp);
    mpu_program_thread(new_stack_base, new_stack_size);

    new_sp
}

#[unsafe(naked)]
#[unsafe(no_mangle)]
pub unsafe extern "C" fn PendSV() -> ! {
    naked_asm!(
    // save r4-r11, then hand the scheduler the resulting SP so it can store it as the old thread's stack_addr
    "mrs    r3, PSP", // r3 = old SP
    "stmdb  r3!, {{r4-r11}}",
    "mov    r0, r3",
    "bl     {handler}",

    // load the new thread's SP (regs_start), pop its r4–r11, restore PSP
    "mov    r3, r0", // r3 = r0 (next thread's SP)
    "ldmia  r3!, {{r4-r11}}",
    "msr    PSP, r3",

    // make sure memory is coherent before EXC_RETURN
    "dsb",
    "isb",

    // return from exception
    "ldr    lr, ={exc_ret}",
    "bx     lr",
    handler = sym handle_pend_sv,
    exc_ret = const 0xFFFF_FFFDu32,
    )
}
