use cortex_m::peripheral::SCB;
use cortex_m_rt::{exception, ExceptionFrame};

#[exception]
unsafe fn HardFault(ef: &ExceptionFrame) -> ! {
    // SAFETY: kernel boot consumed the SCB instance
    let scb = unsafe{ &*SCB::PTR };

    let hfsr = scb.hfsr.read();
    let cfsr = scb.cfsr.read();       // low byte = MemManage, next = BusFault, next = UsageFault
    let mmfar_valid = (cfsr & (1 << 7)) != 0;       // MemManage Fault Address Valid
    let mmfar       = scb.mmfar.read();
    let bfar_valid  = (cfsr & (1 << 15)) != 0;      // BusFault Address Valid
    let bfar        = scb.bfar.read();

    defmt::error!("HardFault: \
    \n  R0 = {:#010X}\
    \n  R1 = {:#010X}\
    \n  R2 = {:#010X}\
    \n  R3 = {:#010X}\
    \n  R12 = {:#010X}\
    \n  PC = {:#010X}\
    \n  LR = {:#010X}\
    \n  xPSR = {:#010X}\
    \n  HFSR = {:#010X}\
    \n  CFSR = {:#010X}\
    \n  MMFARVALID={} @ {:#010X}\
    \n  BFARVALID={} @ {:#010X}",
    ef.r0(), ef.r1(), ef.r2(), ef.r3(), ef.r12(), ef.pc(), ef.lr(), ef.xpsr(), hfsr, cfsr, mmfar_valid, mmfar, bfar_valid,  bfar);

    loop { }
}

#[exception]
fn UsageFault() -> ! {
    loop {

    }
}

#[exception]
fn BusFault() -> ! {
    loop {

    }
}

#[exception]
fn MemoryManagement() -> ! {
    // SAFETY: kernel boot consumed the SCB instance
    let scb = unsafe{ &*SCB::PTR };

    // The CFSR (Configurable Fault Status Register) lives at offset 0xC;
    // its low byte is the MemManage Status Bits.
    let cfsr = scb.cfsr.read();

    // Bit 7 of CFSR is MMARVALID: indicates MMFAR holds a valid address
    let mmar_valid = (cfsr & (1 << 7)) != 0;

    // Read the MMFAR (Memory Management Fault Address Register)
    let mmar = scb.mmfar.read();

    defmt::error!(
      "MemManage Fault!: {:#x} {}", mmar, mmar_valid
    );
    loop { /* lock up or reset the thread */ }
}
