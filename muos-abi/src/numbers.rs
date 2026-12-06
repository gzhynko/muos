/// reserved for garbage/zeroed syscall numbers (r0) - throw UnknownSyscall instead of running whatever is syscall #0
const _RESERVED: usize = 0;

pub const YIELD_NOW: usize = 1;
pub const SPAWN_THREAD: usize = 2;
pub const SPAWN_THREAD_PRIVILEGED: usize = 3;
pub const SLEEP_MS: usize = 4;
pub const EXIT_THREAD: usize = 5;
pub const GET_TID: usize = 6;
pub const DEBUG_WRITE: usize = 7;
