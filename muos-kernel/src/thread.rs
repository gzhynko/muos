use crate::scheduler::MAX_THREADS;

pub(crate) const STACK_SIZE: u32 = 2048; // bytes

#[repr(align(8))]
pub(crate) struct ThreadStack {
    pub(crate) stack: [u8; STACK_SIZE as usize],
}

// Statically allocate the task stacks.
#[unsafe(link_section = ".uninit.stacks")]
pub(crate) static mut THREAD_STACKS: [ThreadStack; MAX_THREADS] = [
    ThreadStack { stack: [0; STACK_SIZE as usize] },
    ThreadStack { stack: [0; STACK_SIZE as usize] },
    ThreadStack { stack: [0; STACK_SIZE as usize] },
    ThreadStack { stack: [0; STACK_SIZE as usize] },
];

#[derive(Copy, Clone, PartialEq)]
pub enum BlockReason {
    Sleep(usize),
}

#[derive(Copy, Clone, PartialEq)]
pub enum ExitReason {
    Syscall,
    Fault(crate::arch::fault::FaultSummary),
}

#[derive(Copy, Clone, PartialEq)]
pub enum ThreadState {
    Ready,
    Running,
    Blocked(BlockReason),
    Exited(ExitReason),
}

#[derive(Copy, Clone)]
pub struct ThreadContext {
    pub stack_addr: u32,
}

#[derive(Copy, Clone)]
#[repr(C)]
pub struct Thread {
    pub context: ThreadContext,
    pub prio: u32,
    pub privileged: bool,
    pub fp: bool, // whether thread starts with floating point context enabled
    pub state: ThreadState,
}

impl Thread {
    pub fn new(
        thread_start: muos_abi::syscall::ThreadStart,
        stack_addr: u32,
    ) -> Self {
        const CALLEE_REGS_SIZE: u32 = 8 * 4;
        const EXC_FRAME_SIZE: u32 = 8 * 4;
        let stack_top = stack_addr & !0x7;  // enforce 8-byte alignment at top

        // Allocate space for both frames explicitly:
        let frame_start = (stack_top - EXC_FRAME_SIZE) & !0x7;
        let regs_start  = (frame_start - CALLEE_REGS_SIZE) & !0x7;

        assert!(frame_start % 8 == 0 && regs_start % 8 == 0);

        crate::arch::switch::build_thread(regs_start, frame_start, thread_start);

        Thread {
            context: ThreadContext { stack_addr: regs_start },
            prio: 0,
            privileged: false,
            fp: false,
            state: ThreadState::Ready,
        }
    }

    pub fn get_ctrl(&self) -> u32 {
        if self.privileged {
            0x2
        } else {
            0x3
        }
    }
}
