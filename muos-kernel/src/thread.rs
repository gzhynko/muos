#[repr(align(8))]
pub(crate) struct ThreadStack {
    pub(crate) stack: [u8; crate::config::STACK_SIZE as usize],
}

// Statically allocate the task stacks.
#[unsafe(link_section = ".uninit.stacks")]
pub(crate) static mut THREAD_STACKS: [ThreadStack; crate::config::MAX_THREADS] =
    [const { ThreadStack { stack: [0; crate::config::STACK_SIZE as usize] } }; crate::config::MAX_THREADS];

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
        let regs_start = crate::arch::switch::build_thread(stack_addr, thread_start);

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
