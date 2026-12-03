use cortex_m_rt::exception;
use crate::scheduler::with_scheduler;
use crate::SYSTICK_FREQ_MS;

pub(crate) fn init_systick(clock_freq: u32, core_periph: &mut cortex_m::peripheral::Peripherals) {
    let mut syst = &mut core_periph.SYST;
    syst.set_clock_source(cortex_m::peripheral::syst::SystClkSource::Core);
    syst.set_reload((clock_freq * SYSTICK_FREQ_MS / 1000) - 1);

    syst.clear_current();
    syst.enable_interrupt();
    syst.enable_counter();
}

#[exception]
fn SysTick() {
    with_scheduler(|sched| sched.systick());
    cortex_m::peripheral::SCB::set_pendsv();
}