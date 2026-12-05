#![no_std]

pub mod harness;

use {defmt_rtt as _, panic_probe as _};

use rp235x_hal::{self as hal, clocks::ClocksManager, pac, Clock};

#[unsafe(link_section = ".start_block")]
#[used]
pub static IMAGE_DEF: hal::block::ImageDef = hal::block::ImageDef::secure_exe();

const XTAL_FREQ_HZ: u32 = 12_000_000u32;

pub fn init_clocks(
  watchdog: pac::WATCHDOG,
  xosc: pac::XOSC,
  clocks: pac::CLOCKS,
  pll_sys: pac::PLL_SYS,
  pll_usb: pac::PLL_USB,
  resets: &mut pac::RESETS,
) -> ClocksManager {
  let mut watchdog = hal::Watchdog::new(watchdog);

  hal::clocks::init_clocks_and_plls(
    XTAL_FREQ_HZ,
    xosc,
    clocks,
    pll_sys,
    pll_usb,
    resets,
    &mut watchdog,
  )
      .unwrap()
}

pub fn boot_with_initial_thread(initial_thread: fn(), initial_thread_privileged: bool) -> ! {
  let mut pac = pac::Peripherals::take().unwrap();
  let core = cortex_m::peripheral::Peripherals::take().unwrap();

  let clocks = init_clocks(
    pac.WATCHDOG,
    pac.XOSC,
    pac.CLOCKS,
    pac.PLL_SYS,
    pac.PLL_USB,
    &mut pac.RESETS,
  );

  muos_kernel::boot(
    initial_thread,
    initial_thread_privileged,
    clocks.system_clock.freq().to_Hz(),
    core.SCB,
    core.SYST,
    core.MPU,
    core.FPU,
  );
}
