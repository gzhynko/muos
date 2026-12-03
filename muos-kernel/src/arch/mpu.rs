use cortex_m::peripheral::{MPU, SCB};
use cortex_m::asm;

/// From your MEMORY block:
const FLASH_BASE: usize = 0x1000_0000;
const FLASH_SIZE: usize = 2 * 1024 * 1024;  // 2048 KiB

const SRAM_BASE:  usize = 0x2000_0000;
const SRAM_SIZE:  usize = 512 * 1024;       //  512 KiB

/// AP & XN are for RBAR, not RLAR
const RBAR_AP_PRIV_RO_USER_RO: u32 = 0b11 << 1;   // Flash
const RBAR_AP_PRIV_RW_USER_NO: u32 = 0b00 << 1;   // SRAM (temp)
const RBAR_AP_PRIV_RW_USER_RW: u32 = 0b01 << 1;   // Stacks
const RBAR_XN:                  u32 = 1 << 0;     // eXecute‑Never

/// AttrIndx0 still lives in RLAR
const RLAR_ATTRIDX0:            u32 = 0 << 1;
const RLAR_ATTRIDX1:            u32 = 1 << 1;     // For device memory
const RLAR_ENABLE:              u32 = 1 << 0;

/// Calculate the minimum required alignment for a region of given size
fn calculate_alignment(size: usize) -> usize {
    // ARMv8-M MPU requires alignment to be at least 32 bytes,
    // and for larger regions, alignment must be at least the next power of 2
    let mut alignment = 32;
    while alignment < size {
        alignment *= 2;
    }
    alignment
}

unsafe fn program_region(region: u8, base: usize, size: usize, rbar_ap: u32, xn: bool, attr_idx: u32) {
    let mpu = &*MPU::PTR;

    // Calculate proper alignment
    let alignment = calculate_alignment(size);
    let aligned_base = (base / alignment) * alignment;

    // Ensure the region covers the intended memory
    let end_addr = base + size;
    let aligned_end = ((end_addr + alignment - 1) / alignment) * alignment;
    let aligned_size = aligned_end - aligned_base;

    let base_reg = aligned_base as u32;
    let limit_reg = (aligned_base + aligned_size - 1) as u32;

    // Select region
    mpu.rnr.write(region as u32);

    // RBAR: base | AP | XN | SH (shareability=0 for now)
    let mut rbar = base_reg | rbar_ap;
    if xn {
        rbar |= RBAR_XN;
    }
    mpu.rbar.write(rbar);

    // RLAR: limit | AttrIndx | ENABLE
    let rlar = limit_reg | attr_idx | RLAR_ENABLE;
    mpu.rlar.write(rlar);
}

/// Static MPU init – no per‐thread slicing yet.
pub unsafe fn mpu_init_static() {
    let mpu = &*MPU::PTR;
    let scb = &*SCB::PTR;

    // 1) Turn MPU off while we program
    mpu.ctrl.write(0);

    // Memory barrier to ensure MPU is disabled before proceeding
    asm::dsb();
    asm::isb();

    // 2) MAIR configuration
    // MAIR[0] = Normal memory, Write-Back Write-Allocate (inner and outer)
    mpu.mair[0].write(0xFF);
    // MAIR[1] = Device-nGnRE memory (for peripherals)
    mpu.mair[1].write(0x04);

    // 3) Region 0 → FLASH (exec OK, RO for all)
    program_region(
        0,
        FLASH_BASE,
        FLASH_SIZE,
        RBAR_AP_PRIV_RO_USER_RO,
        false,
        RLAR_ATTRIDX0
    );

    // 4) Region 1 → SRAM (noexec, PrivRW/UserNA)
    program_region(
        1,
        SRAM_BASE,
        SRAM_SIZE,
        RBAR_AP_PRIV_RW_USER_RW,
        true,
        RLAR_ATTRIDX0
    );

    // 5) Region 3 → SIO (for defmt_rtt and other peripherals)
    const SIO_BASE: usize = 0xD000_0000;
    const SIO_SIZE: usize = 0x4000;        // 16 KiB covers the whole block

    program_region(
        3,
        SIO_BASE,
        SIO_SIZE,
        RBAR_AP_PRIV_RW_USER_RW, // user can read (enough for defmt_rtt)
        true,                    // XN – never execute from a peripheral block
        RLAR_ATTRIDX1           // Use device memory attributes
    );

    // 6) Enable MemManage faults
    scb.shcsr.modify(|r| r | (1 << 16)); // MEMFAULTENA

    // 7) Turn MPU back on with background region disabled for privileged access
    // PRIVDEFENA=1 (privileged default memory map), ENABLE=1
    mpu.ctrl.write((1 << 2) | (1 << 0));

    // Memory barriers to ensure MPU configuration takes effect
    asm::dsb();
    asm::isb();
}

pub unsafe fn mpu_program_thread(stack_addr: usize, stack_size: usize) {
    // Reprogram region 2 for thread stack
    program_region(
        2,
        stack_addr,
        stack_size,
        RBAR_AP_PRIV_RW_USER_RW,
        true,  // XN - stacks should not be executable
        RLAR_ATTRIDX0
    );

    // Memory barriers after changing MPU configuration
    asm::dsb();
    asm::isb();
}