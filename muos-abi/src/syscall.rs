use core::arch::asm;
use crate::error::{decode_with_result, Error};
use crate::numbers;

pub const USER_SVC_IMMEDIATE: u8 = 0;

// syscalls:

/// Yield voluntarily to another thread through a context switch.
#[inline(always)]
pub fn yield_now() {
    syscall0(numbers::YIELD_NOW);
}

/// Spawn a thread running f().
/// Returns the new thread's id.
/// Returns Error::TEMPORARILY_UNAVAILABLE if all thread slots are full.
#[inline(always)]
pub fn spawn(f: fn()) -> Result<usize, Error> {
    spawn_start(ThreadStart::new(f))
}

/// Spawn a thread running f(arg).
/// Returns the new thread's id.
/// Returns Error::TEMPORARILY_UNAVAILABLE if all thread slots are full.
#[inline(always)]
pub fn spawn_with(f: fn(usize), arg: usize) -> Result<usize, Error> {
    spawn_start(ThreadStart::with_arg(f, arg))
}

/// Spawn a privileged thread running f().
/// Returns the new thread's id.
/// Returns Error::NOT_PERMITTED if the calling thread is unprivileged, or Error::TEMPORARILY_UNAVAILABLE if all thread slots are full
#[inline(always)]
pub fn spawn_privileged(f: fn()) -> Result<usize, Error> {
    spawn_start_privileged(ThreadStart::new(f))
}

/// Spawn a privileged thread running f(arg).
/// Returns the new thread's id.
/// Returns Error::NOT_PERMITTED if the calling thread is unprivileged, or Error::TEMPORARILY_UNAVAILABLE if all thread slots are full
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

/// Blocks the current thread for at least `ms`.
#[inline(always)]
pub fn sleep_ms(ms: u32) -> Result<(), Error> {
    decode_with_result(syscall1(numbers::SLEEP_MS, ms as usize)).map(|_| ()) // discard ok value
}

/// Marks the current thread as Exited, ending its execution. Automatically handled through spawn's thread trampoline.
#[inline(always)]
pub fn exit_thread() -> ! {
    syscall0(numbers::EXIT_THREAD);

    // SAFETY: shouldnt be reachable; trigger undefined instruction fault instead of spinning silently
    unsafe {
        asm!("udf #0");
        loop {}
    }
}

/// Returns the current thread's thread ID (tid)
#[inline(always)]
pub fn get_tid() -> Result<usize, Error> {
    decode_with_result(syscall0(numbers::GET_TID))
}

/// Writes len bytes from location at ptr into the debug buffer. May write fewer than len bytes.
/// Returns number of bytes written.
#[inline(always)]
pub fn debug_write(ptr: usize, len: usize) -> Result<usize, Error> {
    decode_with_result(syscall2(numbers::DEBUG_WRITE, ptr, len))
}

/// Writes all bytes from slice, calling debug_write until the slice is depleted.
/// NOTE: Loses partial written count on error (e.g. if the first two debug_write calls succeed but the third fails, no number is returned).
/// Returns number of bytes written.
pub fn debug_write_all(mut slice: &[u8]) -> Result<usize, Error> {
    let mut total_written = 0;

    while !slice.is_empty() {
        let written = debug_write(slice.as_ptr() as usize, slice.len())?;
        if written == 0 {
            break;
        }
        total_written += written;
        slice = &slice[written..];
    }

    Ok(total_written)
}

// thread machinery:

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

// asm:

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
