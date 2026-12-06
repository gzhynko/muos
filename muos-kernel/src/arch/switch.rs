use core::arch::naked_asm;

pub(crate) const XPSR_THUMB_BIT: u32 = 1 << 24;

/// software-saved context frame pushed/popped by PendSV
#[repr(C)]
#[derive(Default)]
pub(crate) struct ContextFrame {
    pub(crate) r4: u32,
    pub(crate) r5: u32,
    pub(crate) r6: u32,
    pub(crate) r7: u32,
    pub(crate) r8: u32,
    pub(crate) r9: u32,
    pub(crate) r10: u32,
    pub(crate) r11: u32,
    pub(crate) exc_return: u32, // LR
}

/// software-saved FPU register frame pushed/popped by PendSV
#[repr(C)]
#[derive(Default)]
pub(crate) struct FpuContextFrame {
    pub(crate) s16: u32,
    pub(crate) s17: u32,
    pub(crate) s18: u32,
    pub(crate) s19: u32,
    pub(crate) s20: u32,
    pub(crate) s21: u32,
    pub(crate) s22: u32,
    pub(crate) s23: u32,
    pub(crate) s24: u32,
    pub(crate) s25: u32,
    pub(crate) s26: u32,
    pub(crate) s27: u32,
    pub(crate) s28: u32,
    pub(crate) s29: u32,
    pub(crate) s30: u32,
    pub(crate) s31: u32,
}

/// hardware-stacked exception frame pushed on exception entry and popped on exc_return
#[repr(C)]
pub(crate) struct ExceptionFrame {
    pub(crate) r0: u32,
    pub(crate) r1: u32,
    pub(crate) r2: u32,
    pub(crate) r3: u32,
    pub(crate) r12: u32,
    pub(crate) lr: u32,
    pub(crate) pc: u32,
    pub(crate) xpsr: u32,
}

pub(crate) const CALLEE_REGS_SIZE: u32 = size_of::<ContextFrame>() as u32;
pub(crate) const FPU_CALLEE_REGS_SIZE: u32 = size_of::<FpuContextFrame>() as u32;
pub(crate) const EXC_FRAME_SIZE: u32 = size_of::<ExceptionFrame>() as u32;

pub(crate) const PSPLIM_BUFFER: u32 =
    (CALLEE_REGS_SIZE + FPU_CALLEE_REGS_SIZE).next_multiple_of(8);

// min usable stack size for assertion; assume min of 128 bytes of call frame headroom for the thread's functions
pub(crate) const MIN_THREAD_USABLE_STACK: u32 =
    EXC_FRAME_SIZE + CALLEE_REGS_SIZE + FPU_CALLEE_REGS_SIZE + 128;
const _: () = assert!(
    PSPLIM_BUFFER + CALLEE_REGS_SIZE + EXC_FRAME_SIZE + 8 + MIN_THREAD_USABLE_STACK
        <= crate::config::STACK_SIZE
);

const STACK_ALIGN_MASK: u32 = !0x7; // 8 byte stack alignment

#[unsafe(naked)]
#[unsafe(no_mangle)]
pub(crate) extern "C" fn do_setup(
    psp:       u32, // r0
    control:   u32, // r1
    exc_return: u32, // r2
    kernel_stack_start: u32, // r3
) -> ! {
    naked_asm!(
    // set up our process‑stack pointer
    "msr PSP, r0",

    // switch CONTROL (privilege/stack)
    "msr CONTROL, r1",
    "isb",

    // prepare EXC_RETURN in LR
    "mov lr, r2",

    // reset MSP to kernel stack start so handlers get the full 4kb
    "msr MSP, r3",

    // exception‑return into the new thread
    "bx lr",
    )
}

pub(crate) fn build_thread(stack_addr: u32, thread_start: muos_abi::syscall::ThreadStart) -> u32 {
    let stack_top = stack_addr & STACK_ALIGN_MASK; // enforce stack alignment

    let frame_start = stack_top - EXC_FRAME_SIZE;
    let regs_start  = frame_start - CALLEE_REGS_SIZE;

    unsafe {
        // init context frame
        (regs_start as *mut ContextFrame).write(ContextFrame {
            exc_return: crate::arch::exception::EXC_RETURN_THREAD_PSP,
            ..Default::default() // all zeroes
        });

        // init hardware exception frame
        (frame_start as *mut ExceptionFrame).write(ExceptionFrame {
            r0: thread_start.r0 as u32,
            r1: thread_start.r1 as u32,
            r2: 0,
            r3: 0,
            r12: 0,
            lr: 0, // thread exits via trampoline exit syscall, never by returning through LR
            pc: (thread_start.trampoline as u32) & !1, // clear thumb bit for stacked PC
            xpsr: XPSR_THUMB_BIT,
        });
    }

    regs_start
}

pub(crate) unsafe fn read_initial_frame(stack_addr: u32) -> (u32, u32) {
    let ctx = unsafe { &*(stack_addr as *const ContextFrame) };
    let psp = stack_addr + CALLEE_REGS_SIZE;
    (psp, ctx.exc_return)
}

unsafe extern "C" fn handle_pend_sv(
    prev_sp: u32, // r0
) -> u32 {
    let prev_control = cortex_m::register::control::read().bits();
    let prev_ctrl_privileged = crate::arch::control::is_privileged(prev_control);
    let (new_sp, new_stack_base, new_stack_size, privileged) = crate::scheduler::switch(prev_sp, prev_ctrl_privileged);

    // set nPRIV bit of CONTROL based on whether thread is privileged
    let new_control = crate::arch::control::with_privilege(prev_control, privileged);
    // SAFETY: new_control configures valid privilege settings, derived from current scheduler state
    unsafe {
        cortex_m::register::control::write(cortex_m::register::control::Control::from_bits(new_control));
    }

    // SAFETY: stack base and size are derived from current scheduler state and are valid memory references
    unsafe { crate::arch::memory::protect_for_thread(new_stack_base, new_stack_size); }

    new_sp
}

#[unsafe(naked)]
#[unsafe(no_mangle)]
unsafe extern "C" fn PendSV() -> ! {
    naked_asm!(
    // tell rust we have FP registers available (this is assembled without crate's FPU feature)
    ".fpu fpv5-sp-d16",

    // save r4-r11 and LR, then hand the scheduler the resulting SP so it can store it as the old thread's stack_addr
    // save old thread context onto its PSP
    "mrs    r3, PSP", // r3 = old SP
    "tst      lr, #0x10", // test bit 4 of EXC_RETURN (0 = FPU active)
    "it       eq",
    "vstmdbeq r3!, {{s16-s31}}", // conditionally push FpuContextFrame
    "stmdb  r3!, {{r4-r11, LR}}", // always push ContextFrame at the bottom

    "mov    r0, r3",
    "bl     {handler}",

    // load the new thread's SP (regs_start), pop its LR and r4–r11, restore PSP
    "mov    r3, r0", // r3 = r0 (next thread's SP)
    "ldmia  r3!, {{r4-r11, LR}}", // always pop ContextFrame first since it restores new thread's LR
    "tst      lr, #0x10", // test bit 4 of the new thread's LR
    "it       eq",
    "vldmiaeq r3!, {{s16-s31}}", // conditionally pop FpuContextFrame
    "msr    PSP, r3",

    // make sure memory is coherent
    "dsb",
    "isb",

    // return from exception
    "bx     LR",
    handler = sym handle_pend_sv,
    )
}
