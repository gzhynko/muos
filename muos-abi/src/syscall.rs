use core::arch::asm;
use crate::numbers;

pub const USER_SVC_IMMEDIATE: u8 = 0;

#[repr(usize)]
#[derive(Debug, Copy, Clone, PartialEq)]
pub enum Error {
    UnknownError = 1,
    UnknownSyscall = 2,
    InvalidArgs = 3,
    NoFreeSlots = 4,
    NotPermitted = 5,
}

impl From<usize> for Error {
    fn from(code: usize) -> Self {
        match code {
            2 => Error::UnknownSyscall,
            3 => Error::InvalidArgs,
            4 => Error::NoFreeSlots,
            5 => Error::NotPermitted,
            _ => Error::UnknownError,
        }
    }
}

pub fn decode_with_result(result: usize) -> Result<usize, Error> {
    if result > usize::MAX - 4095 {
        Err(result.wrapping_neg().into())
    } else {
        Ok(result)
    }
}

#[inline(always)]
pub fn yield_now() {
    syscall0(numbers::YIELD_NOW);
}

#[inline(always)]
pub fn sleep_ms(ms: u32) -> Result<(), Error> {
    decode_with_result(syscall1(numbers::SLEEP_MS, ms as usize)).map(|_| ()) // discard ok value
}

#[inline(always)]
pub fn exit_thread() -> ! {
    syscall0(numbers::EXIT_THREAD);

    // SAFETY: shouldnt be reachable; trigger undefined instruction fault instead of spinning silently
    unsafe {
        asm!("udf #0");
        loop {}
    }
}

#[inline(always)]
pub fn get_tid() -> Result<usize, Error> {
    decode_with_result(syscall0(numbers::GET_TID))
}

/// the three words the kernel needs to start a thread: trampoline (where it begins executing), and the initial values of its r0 (fn address) and r1 (first arg, if any)
#[derive(Debug, Copy, Clone, PartialEq)]
pub struct ThreadStart {
    pub trampoline: usize,
    pub r0: usize,
    pub r1: usize,
}

impl ThreadStart {
    pub fn new(f: fn()) -> Self {
        Self {
            trampoline: start_no_arg as extern "C" fn(usize) -> ! as usize,
            r0: f as usize,
            r1: 0,
        }
    }

    pub fn with_arg(f: fn(usize), arg: usize) -> Self {
        Self {
            trampoline: start_with_arg as extern "C" fn(usize, usize) -> ! as usize,
            r0: f as usize,
            r1: arg,
        }
    }
}

/// Spawn a thread running `f()`. Returns the new thread's id.
#[inline(always)]
pub fn spawn(f: fn()) -> Result<usize, Error> {
    spawn_start(ThreadStart::new(f))
}

/// Spawn a thread running `f(arg)`. Returns the new thread's id.
#[inline(always)]
pub fn spawn_with(f: fn(usize), arg: usize) -> Result<usize, Error> {
    spawn_start(ThreadStart::with_arg(f, arg))
}

/// Spawn a privileged thread running `f()`. Returns the new thread's id. Returns Error::NotPermitted if the calling thread is unprivileged.
#[inline(always)]
pub fn spawn_privileged(f: fn()) -> Result<usize, Error> {
    spawn_start_privileged(ThreadStart::new(f))
}

/// Spawn a privileged thread running `f(arg)`. Returns the new thread's id. Returns Error::NotPermitted if the calling thread is unprivileged
#[inline(always)]
pub fn spawn_with_privileged(f: fn(usize), arg: usize) -> Result<usize, Error> {
    spawn_start_privileged(ThreadStart::with_arg(f, arg))
}

#[inline(always)]
pub fn spawn_start(start: ThreadStart) -> Result<usize, Error> {
    decode_with_result(syscall3(numbers::SPAWN_THREAD, start.trampoline, start.r0, start.r1))
}

#[inline(always)]
pub fn spawn_start_privileged(start: ThreadStart) -> Result<usize, Error> {
    decode_with_result(syscall3(numbers::SPAWN_THREAD_PRIVILEGED, start.trampoline, start.r0, start.r1))
}

/// the trampoline for 0-argument threads; thread's function is in r0
extern "C" fn start_no_arg(f: usize) -> ! {
    // SAFETY: only producer of this value is ThreadStart::new, which got
    // it from a real fn() => valid, non-null function pointer
    let f = unsafe { core::mem::transmute::<usize, fn()>(f) };
    f();
    exit_thread()
}

/// the trampoline for 0-argument threads; thread's function is in r0, thread's first arg is in r1
extern "C" fn start_with_arg(f: usize, arg: usize) -> ! {
    // SAFETY: only producer of this value is ThreadStart::new, which got
    // it from a real fn(usize) => valid, non-null function pointer
    let f = unsafe { core::mem::transmute::<usize, fn(usize)>(f) };
    f(arg);
    exit_thread()
}

/// asm:

#[inline(always)]
pub fn syscall0(mut id_or_return: usize) -> usize {
    unsafe {
        asm!(
        "svc #{imm}",
        imm = const USER_SVC_IMMEDIATE,
        inlateout("r0") id_or_return,
        options(nostack)
        );

        // this now stores the return value
        id_or_return
    }
}

#[inline(always)]
pub fn syscall1(mut id_or_return: usize, a0: usize) -> usize{
    unsafe {
        asm!(
        "svc #{imm}",
        imm = const USER_SVC_IMMEDIATE,
        inlateout("r0") id_or_return,
        in("r1") a0,
        options(nostack)
        );

        id_or_return
    }
}

#[inline(always)]
pub fn syscall2(mut id_or_return: usize, a0: usize, a1: usize) -> usize {
    unsafe {
        asm!(
        "svc #{imm}",
        imm = const USER_SVC_IMMEDIATE,
        inlateout("r0") id_or_return,
        in("r1") a0,
        in("r2") a1,
        options(nostack)
        );

        id_or_return
    }
}

#[inline(always)]
pub fn syscall3(mut id_or_return: usize, a0: usize, a1: usize, a2: usize) -> usize {
    unsafe {
        asm!(
        "svc #{imm}",
        imm = const USER_SVC_IMMEDIATE,
        inlateout("r0") id_or_return,
        in("r1") a0,
        in("r2") a1,
        in("r3") a2,
        options(nostack)
        );

        id_or_return
    }
}
