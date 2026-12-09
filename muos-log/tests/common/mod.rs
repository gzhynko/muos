//! Shared helpers for the muos-log host tests.
//!
//! Run the suite with:
//!     cargo test -p muos-log --target x86_64-unknown-linux-gnu
//! (the workspace default target is thumbv8m, which can't run tests on the host)
#![allow(dead_code)]

use std::sync::mpsc;
use std::time::Duration;

/// Small deterministic PRNG (xorshift64*). The randomized tests need no extra
/// dependencies, and every failure is reproducible from the seed in its message.
pub struct Rng(u64);

impl Rng {
    pub fn new(seed: u64) -> Self {
        Self(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1)
    }

    pub fn next_u64(&mut self) -> u64 {
        let mut x = self.0;
        x ^= x >> 12;
        x ^= x << 25;
        x ^= x >> 27;
        self.0 = x;
        x.wrapping_mul(0x2545_F491_4F6C_DD1D)
    }

    /// Uniform in `0..n`.
    pub fn below(&mut self, n: u64) -> u64 {
        self.next_u64() % n
    }

    /// Uniform in `lo..=hi`.
    pub fn range(&mut self, lo: usize, hi: usize) -> usize {
        lo + self.below((hi - lo + 1) as u64) as usize
    }

    /// True with probability `num / den`.
    pub fn chance(&mut self, num: u64, den: u64) -> bool {
        self.below(den) < num
    }

    pub fn bytes(&mut self, n: usize) -> Vec<u8> {
        (0..n).map(|_| self.next_u64() as u8).collect()
    }
}

/// Runs `f` on another thread and fails if it doesn't finish in time, so an
/// infinite loop shows up as a test failure, not a hung test run.
/// Set MUOS_NO_TIMEOUT=1 (e.g. under gdb) to run `f` inline on the test thread, no timer.
pub fn must_finish<T: Send + 'static>(what: &str, f: impl FnOnce() -> T + Send + 'static) -> T {
    if std::env::var_os("MUOS_NO_TIMEOUT").is_some() {
        return f();
    }
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        let _ = tx.send(f());
    });
    match rx.recv_timeout(Duration::from_secs(2)) {
        Ok(v) => v,
        Err(mpsc::RecvTimeoutError::Timeout) => panic!("{what}: did not finish within 2s (infinite loop?)"),
        Err(mpsc::RecvTimeoutError::Disconnected) => panic!("{what}: panicked"),
    }
}
