use cortex_m::peripheral::MPU;
use cortex_m_rt::exception;
use crate::scheduler::with_scheduler;
use crate::SYSTICK_FREQ_MS;

const SYST_CSR_ENABLE: u32 = 1 << 0;
const SYST_CSR_TICKINT: u32 = 1 << 1;

pub(crate) fn setup_systick(clock_freq: u32, mut syst: cortex_m::peripheral::SYST) {
    syst.set_clock_source(cortex_m::peripheral::syst::SystClkSource::Core);
    syst.set_reload((clock_freq * SYSTICK_FREQ_MS / 1000) - 1);
}

pub(crate) fn kickstart_systick() {
    // SAFETY: kernel boot consumed the SYST instance; code runs in a handler
    unsafe {
        let syst = &*cortex_m::peripheral::SYST::PTR;
        // clear current counter value and COUNTFLAG
        syst.cvr.write(0);
        // enable counter, enable interrupt
        syst.csr.modify(|r| r | SYST_CSR_ENABLE | SYST_CSR_TICKINT);
    }
}

#[exception]
fn SysTick() {
    with_scheduler(|sched| sched.systick());
    cortex_m::peripheral::SCB::set_pendsv();
}