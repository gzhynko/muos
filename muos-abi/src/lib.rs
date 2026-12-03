#![no_std]

mod asm;
pub mod numbers;

use crate::asm::{syscall0, syscall1};

#[inline(always)]
pub fn scheduler_boot() {
    syscall0(numbers::SCHEDULER_BOOT)
}

#[inline(always)]
pub fn yield_now() {
    syscall0(numbers::YIELD_NOW)
}

#[inline(always)]
pub fn sleep_ms(ms: u32) {
    syscall1(numbers::SLEEP_MS, ms as usize)
}

#[inline(always)]
pub fn spawn_thread(thread_fn: fn() -> ()) {
    syscall1(numbers::SPAWN_THREAD, thread_fn as usize)
}

#[inline(always)]
pub fn exit_thread() {
    syscall0(numbers::EXIT_THREAD)
}
