use core::cell::RefCell;
use cortex_m::interrupt::{self, Mutex};

use crate::SYSTICK_FREQ_MS;
use crate::thread::{BlockReason, STACK_SIZE, THREAD_STACKS, Thread, ThreadFn, ThreadState};

pub(crate) const MAX_THREADS: usize = 4;

/// EXC_RETURN: return to thread mode, on the process stack, no FP frame.
const EXC_RETURN_THREAD_PSP: u32 = 0xFFFF_FFFD;
/// Size of the saved r4-r11 block that sits below the hardware frame.
const CALLEE_REGS_SIZE: u32 = 8 * 4;

pub(crate) struct RRScheduler {
    threads: [Option<Thread>; MAX_THREADS],
    current_thread_id: Option<usize>,
    idle_thread_id: Option<usize>,
    /// Milliseconds since boot, advanced by SysTick.
    tick_count: usize,
}

impl RRScheduler {
    const fn new() -> Self {
        RRScheduler {
            threads: [None; MAX_THREADS],
            current_thread_id: None,
            idle_thread_id: None,
            tick_count: 0,
        }
    }

    // ---- thread table ----

    fn current(&self) -> usize {
        self.current_thread_id.expect("no current thread")
    }

    fn thread(&self, tid: usize) -> &Thread {
        self.threads[tid].as_ref().expect("empty thread slot")
    }

    fn thread_mut(&mut self, tid: usize) -> &mut Thread {
        self.threads[tid].as_mut().expect("empty thread slot")
    }

    fn is_ready(&self, tid: usize) -> bool {
        matches!(&self.threads[tid], Some(t) if t.state == ThreadState::Ready)
    }

    /// Put a new thread in the first free slot and return the slot's index.
    fn create(&mut self, thread_fn: ThreadFn) -> usize {
        let slot = self.threads.iter().position(Option::is_none)
            .expect("No available thread slot");
        let (stack_base, stack_size) = stack_range(slot);
        let stack_top = (stack_base + stack_size) as u32;

        self.threads[slot] = Some(Thread::from_thread_fn(thread_fn, stack_top));
        slot
    }

    /// Spawn the idle thread. It only runs when nothing else can.
    fn spawn_idle(&mut self, fn_idle: ThreadFn) {
        if self.idle_thread_id.is_some() {
            panic!("Idle thread already spawned");
        }
        self.idle_thread_id = Some(self.create(fn_idle));
    }

    /// Add a new thread. The first one spawned is the one `boot` starts in.
    pub(crate) fn spawn(&mut self, thread_fn: ThreadFn) {
        let slot = self.create(thread_fn);
        defmt::trace!("spawn: slot: {}", slot);
        if self.current_thread_id.is_none() {
            self.current_thread_id = Some(slot);
        }
    }

    // ---- policy ----

    /// Pick the thread to run next, or `None` to keep running the current one.
    /// Changes nothing.
    fn pick_next(&self) -> Option<usize> {
        let curr = self.current();
        let idle = self.idle_thread_id.expect("Idle not spawned");

        // 1) round-robin over the other threads, idle excluded
        for offset in 1..MAX_THREADS {
            let next = (curr + offset) % MAX_THREADS;
            if next != idle && self.is_ready(next) {
                return Some(next);
            }
        }

        // 2) nobody else is ready: carry on if the current thread still can
        if self.thread(curr).state == ThreadState::Running {
            return None;
        }

        // 3) the current thread blocked or exited: fall back to idle
        assert!(self.is_ready(idle), "nothing to run: idle thread is not ready");
        Some(idle)
    }

    // ---- mechanism ----

    /// Called from PendSV with the outgoing thread's stack pointer (after
    /// r4-r11 were pushed). Returns the stack pointer to resume from.
    fn switch(&mut self, old_sp: u32) -> u32 {
        let curr = self.current();

        // Save first, while the slot still exists.
        self.thread_mut(curr).context.stack_addr = old_sp;

        let Some(next) = self.pick_next() else {
            return old_sp;
        };

        // Retire the outgoing thread.
        match self.thread(curr).state {
            ThreadState::Running => self.thread_mut(curr).state = ThreadState::Ready,
            ThreadState::Exited => self.threads[curr] = None,
            ThreadState::Blocked(_) | ThreadState::Ready => {}
        }

        // Promote the incoming one.
        let next_thread = self.thread_mut(next);
        next_thread.state = ThreadState::Running;
        let new_sp = next_thread.context.stack_addr;
        self.current_thread_id = Some(next);

        defmt::trace!("switch: {} -> {}, sp {:#x} -> {:#x}", curr, next, old_sp, new_sp);
        new_sp
    }

    /// Mark the first thread as running and return what `do_setup` needs to
    /// enter it: (PSP, CONTROL, EXC_RETURN).
    pub(crate) fn get_initial_thread_registers(&mut self) -> (u32, u32, u32) {
        let tid = self.current();
        let thread = self.thread_mut(tid);
        thread.state = ThreadState::Running;

        // `stack_addr` points at the saved r4-r11. The first thread is entered
        // by an exception return, not by PendSV, so skip them and point PSP at
        // the hardware frame.
        let psp = thread.context.stack_addr + CALLEE_REGS_SIZE;
        let control = thread.get_ctrl();

        (psp, control, EXC_RETURN_THREAD_PSP)
    }

    /// (stack base, stack size) of the current thread, for the MPU.
    pub(crate) fn get_current_thread_stack(&self) -> (usize, usize) {
        stack_range(self.current())
    }

    // ---- system calls and the tick ----

    pub(crate) fn syscall_sleep_ms(&mut self, ms: usize) {
        let wakeup_time = self.tick_count + ms;
        let tid = self.current();
        self.thread_mut(tid).state = ThreadState::Blocked(BlockReason::Sleep(wakeup_time));
    }

    pub(crate) fn syscall_exit_thread(&mut self) {
        let tid = self.current();
        self.thread_mut(tid).state = ThreadState::Exited;
    }

    pub(crate) fn systick(&mut self) {
        self.tick_count = self.tick_count.wrapping_add(SYSTICK_FREQ_MS as usize);

        // ready all threads that are sleeping but now past their deadline
        for t in self.threads.iter_mut().flatten() {
            if let ThreadState::Blocked(BlockReason::Sleep(deadline)) = t.state {
                if self.tick_count >= deadline {
                    t.state = ThreadState::Ready;
                }
            }
        }
    }
}

/// (base address, size) of the stack that belongs to thread slot `slot`.
fn stack_range(slot: usize) -> (usize, usize) {
    // Only the address is taken; no reference to the `static mut` is created.
    let base = unsafe { &raw const THREAD_STACKS[slot].stack } as usize;
    (base, STACK_SIZE as usize)
}

// ---- the global instance ----

static SCHEDULER: Mutex<RefCell<RRScheduler>> = Mutex::new(RefCell::new(RRScheduler::new()));

pub(crate) fn with_scheduler<F, R>(f: F) -> R
where
    F: FnOnce(&mut RRScheduler) -> R,
{
    interrupt::free(|cs| f(&mut SCHEDULER.borrow(cs).borrow_mut()))
}

pub(crate) fn init_scheduler(first_thread: ThreadFn) {
    with_scheduler(|sched| {
        sched.spawn_idle(idle_thread);
        sched.spawn(first_thread);
    });
}

pub(crate) fn spawn_thread(thread_fn: ThreadFn) {
    with_scheduler(|sched| sched.spawn(thread_fn));
}

/// takes the outgoing thread's stack pointer and
/// returns (stack pointer to resume, its stack base, its stack size).
pub(crate) fn switch(old_sp: u32) -> (u32, usize, usize) {
    with_scheduler(|sched| {
        let new_sp = sched.switch(old_sp);
        let (stack_base, stack_size) = sched.get_current_thread_stack();
        (new_sp, stack_base, stack_size)
    })
}

fn idle_thread() {
    defmt::debug!("ENTERED IDLE THREAD!");
    loop {
        cortex_m::asm::wfi(); // wait for next interrupt
    }
}
