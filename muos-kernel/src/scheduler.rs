use core::cell::RefCell;
use core::sync::atomic::AtomicBool;
use cortex_m::interrupt::{self, Mutex};

use crate::thread::{BlockReason, ExitReason, Thread, ThreadState, THREAD_STACKS};

pub(crate) struct RRScheduler {
    threads: [Option<Thread>; crate::config::MAX_THREADS],
    current_thread_id: Option<usize>,
    idle_thread_id: Option<usize>,
    tick_count: usize,
}

impl RRScheduler {
    const fn new() -> Self {
        RRScheduler {
            threads: [None; crate::config::MAX_THREADS],
            current_thread_id: None,
            idle_thread_id: None,
            tick_count: 0,
        }
    }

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

    fn create(&mut self, thread_start: muos_abi::syscall::ThreadStart, privileged: bool) -> Option<usize> {
        let slot = self.threads.iter().position(Option::is_none);
        if let Some(slot) = slot {
            let (stack_base, stack_size) = stack_range(slot);
            let stack_top = (stack_base + stack_size) as u32;

            self.threads[slot] = Some(Thread::new(thread_start, stack_top, privileged));
            Some(slot)
        } else {
            None
        }
    }

    fn spawn_idle(&mut self, thread_start: muos_abi::syscall::ThreadStart) {
        if self.idle_thread_id.is_some() {
            panic!("Idle thread already spawned");
        }
        self.idle_thread_id = Some(self.create(thread_start, false).expect("failed to create idle thread - slots full"));
    }

    pub(crate) fn spawn(&mut self, thread_start: muos_abi::syscall::ThreadStart, privileged: bool) -> Result<usize, muos_abi::syscall::Error> {
        let slot = self.create(thread_start, privileged);
        if let Some(slot) = slot {
            defmt::trace!("spawn: slot: {}", slot);
            if self.current_thread_id.is_none() {
                self.current_thread_id = Some(slot);
            }

            Ok(slot)
        } else {
            Err(muos_abi::syscall::Error::NoFreeSlots)
        }
    }

    fn pick_next(&self) -> Option<usize> {
        let curr = self.current();
        let idle = self.idle_thread_id.expect("Idle not spawned");

        // round-robin over the other threads, idle excluded
        for offset in 1..crate::config::MAX_THREADS {
            let next = (curr + offset) % crate::config::MAX_THREADS;
            if next != idle && self.is_ready(next) {
                return Some(next);
            }
        }

        // nobody else is ready: carry on if the current thread still can
        if self.thread(curr).state == ThreadState::Running {
            return None;
        }

        // the current thread blocked or exited: fall back to idle
        assert!(self.is_ready(idle), "nothing to run: idle thread is not ready");
        Some(idle)
    }

    /// called from PendSV with the outgoing thread's stack pointer after r4-r11 were pushed; returns the stack pointer to resume from
    fn switch(&mut self, old_sp: u32, old_ctrl_privileged: bool) -> u32 {
        let curr = self.current();

        // save first while the slot still exists
        {
            let old_thread_mut = self.thread_mut(curr);
            old_thread_mut.context.stack_addr = old_sp;

            // e.g. previously privileged thread set its nPRIV bit
            if old_thread_mut.privileged && !old_ctrl_privileged {
                old_thread_mut.privileged = false;
            }
        }

        let Some(next) = self.pick_next() else {
            return old_sp;
        };

        // retire the outgoing thread
        match self.thread(curr).state {
            ThreadState::Running => self.thread_mut(curr).state = ThreadState::Ready,
            ThreadState::Exited(_) => self.threads[curr] = None,
            ThreadState::Blocked(_) | ThreadState::Ready => {}
        }

        // promote the incoming thread
        let next_thread = self.thread_mut(next);
        next_thread.state = ThreadState::Running;
        let new_sp = next_thread.context.stack_addr;
        self.current_thread_id = Some(next);

        defmt::trace!("switch: {} -> {}, sp {:#x} -> {:#x}", curr, next, old_sp, new_sp);
        new_sp
    }

    /// mark the first thread as running and return what do_setup needs to enter it
    pub(crate) fn get_initial_thread_registers(&mut self) -> (u32, u32, u32) {
        let tid = self.current();
        let thread = self.thread_mut(tid);
        thread.state = ThreadState::Running;

        // SAFETY: thread.context.stack_addr was initialized by build_thread
        let (psp, exc_return) = unsafe { crate::arch::switch::read_initial_frame(thread.context.stack_addr) };
        let mut control = crate::arch::control::with_privilege(0, thread.privileged);
        control = crate::arch::control::with_spsel(control, true); // uses PSP

        (psp, control, exc_return)
    }

    pub(crate) fn get_current_thread_stack(&self) -> (usize, usize) {
        stack_range(self.current())
    }

    pub(crate) fn get_current_tid(&self) -> usize {
        self.current()
    }

    pub(crate) fn is_current_thread_privileged(&self) -> bool {
        let tid = self.current();
        let thread = self.thread(tid);
        thread.privileged
    }

    pub(crate) fn make_current_unprivileged(&mut self) {
        let tid = self.current();
        let thread = self.thread_mut(tid);
        thread.privileged = false;
    }

    pub(crate) fn exit_current_thread(&mut self, exit_reason: ExitReason) -> Option<usize> {
        if self.current_thread_id.is_none_or(|id| Some(id) == self.idle_thread_id) {
            return None;
        }

        let tid = self.current();
        self.thread_mut(tid).state = ThreadState::Exited(exit_reason);
        Some(tid)
    }

    pub(crate) fn syscall_sleep_ms(&mut self, ms: usize) {
        let wakeup_time = self.tick_count + ms;
        let tid = self.current();
        self.thread_mut(tid).state = ThreadState::Blocked(BlockReason::Sleep(wakeup_time));
    }

    pub(crate) fn systick(&mut self) {
        self.tick_count = self.tick_count.wrapping_add(crate::config::SYSTICK_FREQ_MS as usize);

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
    (base, crate::config::STACK_SIZE as usize)
}

/// marked and checked in boot_handler to ensure no duplicate init calls
pub(crate) static SCHEDULER_BOOTED: AtomicBool = AtomicBool::new(false);

static SCHEDULER: Mutex<RefCell<RRScheduler>> = Mutex::new(RefCell::new(RRScheduler::new()));

pub(crate) fn with_scheduler<F, R>(f: F) -> R
where
    F: FnOnce(&mut RRScheduler) -> R,
{
    interrupt::free(|cs| f(&mut SCHEDULER.borrow(cs).borrow_mut()))
}

pub(crate) fn init_scheduler(first_thread_start: muos_abi::syscall::ThreadStart, first_thread_privileged: bool) {
    let idle_thread_start = muos_abi::syscall::ThreadStart::new(idle_thread);
    with_scheduler(|sched| {
        sched.spawn_idle(idle_thread_start);
        sched.spawn(first_thread_start, first_thread_privileged).expect("failed to spawn first thread");
    });
}

pub(crate) fn spawn_thread(thread_start: muos_abi::syscall::ThreadStart, privileged: bool) -> Result<usize, muos_abi::syscall::Error> {
    with_scheduler(|sched| sched.spawn(thread_start, privileged))
}

/// takes the outgoing thread's stack pointer and
/// returns (stack pointer to resume, its stack base, its stack size, whether thread is privileged).
pub(crate) fn switch(old_sp: u32, old_ctrl_privileged: bool) -> (u32, usize, usize, bool) {
    with_scheduler(|sched| {
        let new_sp = sched.switch(old_sp, old_ctrl_privileged);
        let (stack_base, stack_size) = sched.get_current_thread_stack();
        let privileged = sched.is_current_thread_privileged();
        (new_sp, stack_base, stack_size, privileged)
    })
}

fn idle_thread() {
    loop {
        cortex_m::asm::wfi(); // wait for next interrupt
    }
}
