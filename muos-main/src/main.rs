#![no_std]
#![no_main]

use cyw43_min::pio_spi::{PioSpi};
use embedded_hal::digital::PinState;

use rp235x_hal::{self as hal, pio::{PIOExt}, dma::DMAExt, Clock};

use rp235x_hal::dma::{SingleChannel};

#[hal::entry]
fn main() -> ! {
  // grab our singleton objects
  let mut pac = hal::pac::Peripherals::take().unwrap();
  let mut core = cortex_m::peripheral::Peripherals::take().unwrap();

  // configure the clocks
  let clocks = muos_main::init_clocks(
    pac.WATCHDOG,
    pac.XOSC,
    pac.CLOCKS,
    pac.PLL_SYS,
    pac.PLL_USB,
    &mut pac.RESETS,
  );

  let timer = hal::Timer::new_timer0(pac.TIMER0, &mut pac.RESETS, &clocks);

  let sio = hal::Sio::new(pac.SIO);
  // set the pins to their default state
  let pins = hal::gpio::Pins::new(
    pac.IO_BANK0,
    pac.PADS_BANK0,
    sio.gpio_bank0,
    &mut pac.RESETS,
  );

  let mut dma = pac.DMA.split(&mut pac.RESETS);
  dma.ch0.enable_irq0();

  let (mut pio, sm0, _, _, _) = pac.PIO0.split(&mut pac.RESETS);
  let clock_pin = pins.gpio29; // WL_CLK
  let data_pin = pins.gpio24; // WL_D
  let cs_pin_func = pins.gpio25.into_push_pull_output_in_state(PinState::High); // WL_CS
  let on_pin_func = pins.gpio23.into_push_pull_output_in_state(PinState::Low); // WL_ON

  let pio_spi = PioSpi::new(&mut pio, sm0, clock_pin, data_pin, dma.ch0, cs_pin_func);
  //let mut cyw43_driver = cyw43_min::new(on_pin_func, pio_spi, timer.clone());

  muos_kernel::boot(thread1, true, clocks.system_clock.freq().to_Hz(), core.SCB, core.SYST, core.MPU, core.FPU);

  defmt::error!("ERROR: still in main after do_setup!");

  loop {
  }
}

fn thread1() {
  defmt::debug!("hello from thread 1 (tid: {})", muos_abi::syscall::get_tid().expect("failed to get tid"));
  muos_abi::syscall::sleep_ms(5000).expect("failed to sleep");
  defmt::debug!("AFTER from thread 1");
}

fn thread2() {
  defmt::debug!("hello from thread 2");
  //yield_now();
  defmt::debug!("AFTER from thread 2");
  muos_abi::syscall::spawn(thread3).expect("failed to spawn thread3");
}

fn thread3() {
  defmt::debug!("thread 3: yielding");
  //yield_now();
  defmt::debug!("thread 3: inft loop");

  muos_abi::syscall::sleep_ms(1000).expect("failed to sleep");
  defmt::debug!("thread 3: after 1000ms sleep");

  let mut a = 0;
  for _ in 0..1_00 {
    a += 10;
    muos_abi::syscall::sleep_ms(10).expect("failed to sleep");
  }

  defmt::debug!("thread 3: {}", a);
}

fn thread4() {
  defmt::debug!("THREAD 4");
}

